//! The ListenBrainz scrobbler: a task of its own that follows the player,
//! keeps the token, and sends listens, keeping them on disk until
//! ListenBrainz takes them. It also reads the songs loved, and the Spotify
//! songs they are, and keeps them up to date as songs are loved or
//! unloved from Spotless (`loving.rs`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::api;
use super::loving::{self, Job, LoveOutcome, Lover};
use super::{ListenBrainzState, ListenBrainzStatus, Loved, LovedSong};
use crate::musicbrainz::MusicBrainz;
use crate::paths::Paths;
use crate::scrobbling::Delivery;
use crate::scrobbling::Failure;
use crate::scrobbling::listen::Heard;
use crate::scrobbling::outbox::{News, Outbox};
use crate::store::save_private;

/// How often the newest loved songs are read, catching those loved
/// elsewhere.
const LOVED_CHECK: Duration = Duration::from_secs(5 * 60);
/// How often all of them are, catching those no longer loved.
const LOVED_ALL: Duration = Duration::from_secs(60 * 60);
/// Loved songs read at once: all of them a page at a time, or the newest.
const LOVED_PAGE: usize = 1000;
const LOVED_NEWEST: usize = 50;

/// What the scrobbler tells the interface.
pub enum Report {
    State(ListenBrainzState),
    /// The songs loved, whenever they change; none while not connected.
    Loved(Loved),
    Error(String),
    /// What became of the newest listen, by its timestamp.
    Delivered(u64, Delivery),
    /// What came of loving or unloving songs, by the job's ID; told after
    /// the songs loved, as they now are.
    LoveDone(u64, LoveOutcome),
}

pub type Notify = Arc<dyn Fn(Report) + Send + Sync>;

enum Message {
    /// A listen to tell the service of.
    Heard(Heard),
    Connect(String),
    Disconnect,
    /// Songs to love or unlove.
    Love(Job),
    /// What came of it.
    LoveDone(u64, LoveOutcome),
}

/// The handle the backend feeds.
#[derive(Clone)]
pub struct Scrobbler {
    sender: UnboundedSender<Message>,
}

impl Scrobbler {
    pub fn heard(&self, heard: Heard) {
        let _ = self.sender.send(Message::Heard(heard));
    }

    /// Checks the token with ListenBrainz and scrobbles with it if it's
    /// good.
    pub fn connect(&self, token: String) {
        let _ = self.sender.send(Message::Connect(token));
    }

    pub fn disconnect(&self) {
        let _ = self.sender.send(Message::Disconnect);
    }

    /// Loves songs, or unloves them, while connected.
    pub fn love(&self, job: Job) {
        let _ = self.sender.send(Message::Love(job));
    }
}

/// Must be called on the tokio runtime.
pub fn start(paths: &Paths, musicbrainz: MusicBrainz, notify: Notify) -> Scrobbler {
    let (sender, receiver) = unbounded_channel();
    let back = sender.clone();
    let lover = loving::start(
        musicbrainz,
        Box::new(move |id, outcome| {
            let _ = back.send(Message::LoveDone(id, outcome));
        }),
    );
    let saved = Saved::load(paths);
    let loved = SavedLoved::load(paths, &saved.user);
    let task = Task {
        loved_user: saved.user.clone(),
        loved: loved.songs,
        spotify: loved.spotify,
        loved_read: None,
        saved,
        outbox: Outbox::load(paths.listenbrainz_queue()),
        paths: paths.clone(),
        checking: false,
        http: reqwest::Client::new(),
        lover,
        notify,
    };
    tokio::spawn(task.run(receiver));
    Scrobbler { sender }
}

/// `listenbrainz.json`: the token and, once checked, whose it is.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    token: String,
    #[serde(default)]
    user: String,
}

impl Saved {
    fn load(paths: &Paths) -> Self {
        std::fs::read(paths.listenbrainz())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, paths: &Paths) {
        let result = serde_json::to_vec_pretty(self)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| save_private(&paths.listenbrainz(), &bytes));
        if let Err(error) = result {
            log::error!("unable to save the ListenBrainz token: {error:#}");
        }
    }

    fn connected(&self) -> bool {
        !self.user.is_empty()
    }
}

/// `listenbrainz-loved.json`: the songs `user` loved, as last read, and
/// the Spotify songs each recording asked about is.
#[derive(Default, Serialize, Deserialize)]
struct SavedLoved {
    /// Whose they are.
    user: String,
    songs: Loved,
    /// By MBID; none for a recording ListenBrainz doesn't link to Spotify.
    #[serde(default)]
    spotify: HashMap<String, Vec<String>>,
}

impl SavedLoved {
    /// The songs `user` loved; none if they were someone else's.
    fn load(paths: &Paths, user: &str) -> Self {
        std::fs::read(paths.listenbrainz_loved())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<SavedLoved>(&bytes).ok())
            .filter(|saved| !user.is_empty() && saved.user == user)
            .unwrap_or_default()
    }
}

struct Task {
    paths: Paths,
    saved: Saved,
    /// Whose `loved` and `spotify` are.
    loved_user: String,
    loved: Loved,
    /// The Spotify IDs of the recordings asked about, by MBID.
    spotify: HashMap<String, Vec<String>>,
    /// When all the loved songs were last read.
    loved_read: Option<Instant>,
    /// Listens ListenBrainz hasn't taken yet.
    outbox: Outbox,
    checking: bool,
    http: reqwest::Client,
    lover: Lover,
    notify: Notify,
}

impl Task {
    async fn run(mut self, mut receiver: UnboundedReceiver<Message>) {
        self.report_state();
        self.report_loved();
        self.flush().await;
        // Its first tick, at once, reads them all.
        let mut loved_checks = tokio::time::interval(LOVED_CHECK);
        loved_checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let retry = self.outbox.retry_at();
            let message = tokio::select! {
                message = receiver.recv() => match message {
                    Some(message) => message,
                    None => return,
                },
                _ = loved_checks.tick() => {
                    self.check_loved().await;
                    continue;
                }
                _ = async {
                    match retry {
                        Some(at) => tokio::time::sleep_until(at.into()).await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.outbox.now();
                    self.flush().await;
                    continue;
                }
            };
            self.handle(message).await;
        }
    }

    async fn handle(&mut self, message: Message) {
        match message {
            Message::Heard(heard) => self.heard(heard).await,
            Message::Connect(token) => self.connect(token).await,
            Message::Disconnect => self.sign_out(),
            Message::Love(job) => self.love(job),
            Message::LoveDone(id, outcome) => self.love_done(id, outcome).await,
        }
    }

    /// Asks ListenBrainz whose the token is; scrobbles with it if it
    /// knows. The token is kept either way, for Settings to show.
    async fn connect(&mut self, token: String) {
        if !api::is_token(&token) {
            return (self.notify)(Report::Error(
                "A ListenBrainz token is 36 letters, digits and dashes.".into(),
            ));
        }
        self.saved = Saved {
            token,
            user: String::new(),
        };
        self.saved.save(&self.paths);
        self.checking = true;
        self.report_state();
        let result = api::validate(&self.http, &self.saved.token).await;
        self.checking = false;
        match result {
            Ok(user) => {
                if user != self.loved_user {
                    self.loved = Loved::default();
                    self.spotify.clear();
                    self.loved_user.clone_from(&user);
                }
                self.saved.user = user;
                self.saved.save(&self.paths);
                self.report_state();
                self.report_loved();
                self.outbox.now();
                self.flush().await;
                self.loved_read = None;
                self.check_loved().await;
            }
            Err(failure) => {
                self.report_state();
                (self.notify)(Report::Error(failure.to_string()));
            }
        }
    }

    async fn heard(&mut self, heard: Heard) {
        if !self.saved.connected() {
            return;
        }
        match heard {
            Heard::NowPlaying(song, uri) => {
                // Only a courtesy: not kept, not retried. Its answer is
                // what the song can be loved by if nothing else is found.
                let (http, token) = (self.http.clone(), self.saved.token.clone());
                let lover = self.lover.clone();
                tokio::spawn(async move {
                    match api::now_playing(&http, &token, &song).await {
                        Ok(msid) => lover.playing(uri, msid),
                        Err(failure) => log::info!("ListenBrainz now playing: {failure}"),
                    }
                });
            }
            Heard::Scrobble(scrobble) => {
                // While waiting to retry, the listen waits with the rest.
                let news = self.outbox.push(scrobble);
                self.tell(news);
                if !self.outbox.waiting() {
                    self.flush().await;
                }
            }
        }
    }

    /// Sends what is queued, a batch at a time, until done or refused.
    async fn flush(&mut self) {
        while self.saved.connected() && !self.outbox.is_empty() {
            let batch = self.outbox.first(api::BATCH);
            let count = batch.len();
            match api::listens(&self.http, &self.saved.token, batch).await {
                Ok(()) => {
                    let news = self.outbox.sent(count);
                    self.tell(news);
                }
                Err(Failure::Later(message)) => {
                    let (wait, news) = self.outbox.later(Instant::now(), &message);
                    self.tell(news);
                    log::info!("{message}; trying again in {} s", wait.as_secs());
                    return;
                }
                Err(Failure::Refused(message)) => {
                    // Dropped: kept, they would block every later listen.
                    log::warn!("ListenBrainz refused {count} listens: {message}");
                    let news = self.outbox.refused(count, &message);
                    self.tell(news);
                }
                Err(Failure::SignedOut(message)) => {
                    let news = self
                        .outbox
                        .held(&format!("{message} Connect again in Settings."));
                    self.tell(news);
                    self.sign_out();
                    (self.notify)(Report::Error(format!(
                        "{message} Connect again in Settings, Scrobbling."
                    )));
                    return;
                }
            }
        }
    }

    /// Hands songs to love or unlove to the lover, with the token; while
    /// not connected, says so at once.
    fn love(&self, job: Job) {
        if self.saved.connected() {
            self.lover.job(self.saved.token.clone(), job);
            return;
        }
        let outcome = LoveOutcome {
            failed: Some("ListenBrainz isn't connected.".into()),
            ..LoveOutcome::default()
        };
        (self.notify)(Report::LoveDone(job.id, outcome));
    }

    /// Keeps the songs loved or unloved as the loves now are, then tells
    /// what came of it.
    async fn love_done(&mut self, id: u64, outcome: LoveOutcome) {
        if !outcome.done.is_empty() && self.saved.connected() {
            if outcome.loved {
                let songs = self.with_spotify_ids(outcome.done.clone()).await;
                self.loved.add(songs);
            } else {
                self.loved.remove(&outcome.done);
            }
            self.save_loved();
        }
        self.report_loved();
        (self.notify)(Report::LoveDone(id, outcome));
    }

    /// Stops scrobbling, keeping the token and the queue. The hearts go
    /// out; the loves are kept for connecting again.
    fn sign_out(&mut self) {
        self.saved.user.clear();
        self.saved.save(&self.paths);
        self.outbox.now();
        self.loved_read = None;
        self.report_state();
        self.report_loved();
    }

    /// Reads the newest loved songs, or all of them once in a while.
    async fn check_loved(&mut self) {
        if !self.saved.connected() {
            return;
        }
        let all = self
            .loved_read
            .is_none_or(|read| read.elapsed() >= LOVED_ALL);
        let result = if all {
            self.read_loved().await
        } else {
            let user = &self.saved.user;
            api::loved_page(&self.http, &self.saved.token, user, 0, LOVED_NEWEST)
                .await
                .map(|(songs, _)| songs)
        };
        let songs = match result {
            Ok(songs) => songs,
            Err(failure) => return log::info!("ListenBrainz loved songs: {failure}"),
        };
        if all {
            self.loved_read = Some(Instant::now());
        }
        let asked = self.spotify.len();
        let songs = self.with_spotify_ids(songs).await;
        let loved = if all {
            Loved::from(songs)
        } else {
            let mut loved = self.loved.clone();
            loved.add(songs);
            loved
        };
        if loved != self.loved || self.spotify.len() != asked {
            self.loved = loved;
            self.save_loved();
            self.report_loved();
        }
    }

    /// All the songs loved, a page at a time.
    async fn read_loved(&self) -> Result<Vec<LovedSong>, Failure> {
        let mut loved = Vec::new();
        let mut offset = 0;
        loop {
            let (songs, total) = api::loved_page(
                &self.http,
                &self.saved.token,
                &self.saved.user,
                offset,
                LOVED_PAGE,
            )
            .await?;
            offset += LOVED_PAGE;
            let last = songs.is_empty() || offset >= total;
            loved.extend(songs);
            if last {
                return Ok(loved);
            }
        }
    }

    /// The songs with the Spotify songs their recordings are, asking
    /// ListenBrainz only about recordings not asked about yet. Those it
    /// can't be asked about now are asked about the next time.
    async fn with_spotify_ids(&mut self, mut songs: Vec<LovedSong>) -> Vec<LovedSong> {
        let mut new: Vec<String> = songs
            .iter()
            .filter_map(|song| song.mbid.clone())
            .filter(|mbid| !self.spotify.contains_key(mbid))
            .collect();
        new.sort();
        new.dedup();
        for batch in new.chunks(api::SPOTIFY_BATCH) {
            match api::spotify_ids(&self.http, batch).await {
                Ok(ids) => self.spotify.extend(ids),
                Err(failure) => {
                    log::info!("ListenBrainz Spotify IDs: {failure}");
                    break;
                }
            }
        }
        for song in &mut songs {
            if let Some(ids) = song.mbid.as_ref().and_then(|mbid| self.spotify.get(mbid)) {
                for id in ids {
                    if !song.spotify_ids.contains(id) {
                        song.spotify_ids.push(id.clone());
                    }
                }
            }
        }
        songs
    }

    fn save_loved(&self) {
        let saved = SavedLoved {
            user: self.loved_user.clone(),
            songs: self.loved.clone(),
            spotify: self.spotify.clone(),
        };
        let result = serde_json::to_vec(&saved)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| save_private(&self.paths.listenbrainz_loved(), &bytes));
        if let Err(error) = result {
            log::error!("unable to save the ListenBrainz loved songs: {error:#}");
        }
    }

    /// The songs loved while connected; none otherwise.
    fn report_loved(&self) {
        let loved = if self.saved.connected() {
            self.loved.clone()
        } else {
            Loved::default()
        };
        (self.notify)(Report::Loved(loved));
    }

    fn tell(&self, news: News) {
        if let Some((timestamp, delivery)) = news {
            (self.notify)(Report::Delivered(timestamp, delivery));
        }
    }

    fn report_state(&self) {
        let status = if self.checking {
            ListenBrainzStatus::Checking
        } else if self.saved.connected() {
            ListenBrainzStatus::Connected {
                user: self.saved.user.clone(),
            }
        } else {
            ListenBrainzStatus::Off
        };
        (self.notify)(Report::State(ListenBrainzState {
            status,
            token: self.saved.token.clone(),
        }));
    }
}
