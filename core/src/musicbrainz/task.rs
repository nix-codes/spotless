//! The lookup task: reads the songs' ISRCs from Spotify and asks
//! MusicBrainz about them at its pace, by the rules in `lookups.rs`,
//! keeping what it learns in `musicbrainz.json`; and finds artists, for
//! their similar artists, by the rules in `artists.rs`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use librespot_core::session::Session;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use super::api::{self, Later};
use super::artists::{self, Artists, Miss, SONGS_TRIED};
use super::cache::{By, Cache, Entry};
use super::lookups::{Lookups, Next};
use crate::model::SongUri;
use crate::paths::Paths;
use crate::spotify::catalog;

/// How long what was learnt may wait to be saved while lookups go on.
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// Refusals in a row the log tells of: MusicBrainz sheds some requests
/// when busy, each answered on the next try, and those aren't news.
const REFUSALS_TOLD: u32 = 5;
/// Tries for each request while finding an artist, someone waiting.
const ARTIST_TRIES: u32 = 4;
/// The longest wait for MusicBrainz while finding an artist: longer, and
/// it's busy for now.
const ARTIST_WAIT: Duration = Duration::from_secs(10);

/// Songs' recordings found, by the songs' URIs: all of them at the start,
/// then each as it's found.
pub type Notify = Arc<dyn Fn(Vec<(SongUri, String)>) + Send + Sync>;

enum Message {
    Want(Vec<SongUri>),
    Session(Option<Session>),
    Resolve(SongUri, oneshot::Sender<Option<String>>),
    Learnt {
        song: SongUri,
        recording: String,
        artists: Vec<String>,
    },
    Artist {
        uri: String,
        name: String,
        songs: Vec<SongUri>,
        answer: oneshot::Sender<Result<String, Miss>>,
    },
}

/// The handle the backend feeds.
#[derive(Clone)]
pub struct MusicBrainz {
    sender: UnboundedSender<Message>,
}

impl MusicBrainz {
    /// Looks these songs up, in order, instead of those asked for before;
    /// those looked up already are skipped, and only Spotify songs are
    /// looked up for now (by their ISRC).
    pub fn want(&self, songs: Vec<SongUri>) {
        let _ = self.sender.send(Message::Want(songs));
    }

    /// The session to read the songs' ISRCs on, or none.
    pub fn session(&self, session: Option<Session>) {
        let _ = self.sender.send(Message::Session(session));
    }

    /// The song's recording, for loving it: as known, or looked up at
    /// once if it's due; None if it isn't found, is unclear, or can't be
    /// looked up now. Only Spotify songs are looked up.
    pub async fn resolve(&self, song: SongUri) -> Option<String> {
        let (answer, answered) = oneshot::channel();
        self.sender.send(Message::Resolve(song, answer)).ok()?;
        answered.await.ok().flatten()
    }

    /// The MBID of the Spotify artist with this URI and name, whose most
    /// played songs are `songs`: as known, or looked up at once.
    pub async fn artist(&self, uri: String, name: String, songs: Vec<SongUri>) -> Result<String, Miss> {
        let (answer, answered) = oneshot::channel();
        let message = Message::Artist {
            uri,
            name,
            songs,
            answer,
        };
        self.sender.send(message).map_err(|_| Miss::Busy)?;
        answered.await.unwrap_or(Err(Miss::Busy))
    }

    /// The song's recording, as ListenBrainz's lookup found it by the
    /// song's names, to keep.
    pub fn learnt(&self, song: SongUri, recording: String, artists: Vec<String>) {
        let _ = self.sender.send(Message::Learnt {
            song,
            recording,
            artists,
        });
    }
}

/// Must be called on the tokio runtime.
pub fn start(paths: &Paths, notify: Notify) -> MusicBrainz {
    let (sender, receiver) = unbounded_channel();
    let task = Task {
        cache: Cache::load(paths),
        artists: Artists::load(paths),
        lookups: Lookups::default(),
        session: None,
        http: reqwest::Client::new(),
        saved: Instant::now(),
        refused: 0,
        tally: Tally::default(),
        waiting: Vec::new(),
        notify,
    };
    tokio::spawn(task.run(receiver));
    MusicBrainz { sender }
}

struct Task {
    cache: Cache,
    artists: Artists,
    lookups: Lookups,
    session: Option<Session>,
    http: reqwest::Client,
    /// When the cache was last saved.
    saved: Instant,
    /// Requests MusicBrainz refused in a row, up to now.
    refused: u32,
    /// What the lookups gave since the songs left were last none.
    tally: Tally,
    /// Songs being loved, waiting for their lookup, and who to tell.
    waiting: Vec<(SongUri, oneshot::Sender<Option<String>>)>,
    notify: Notify,
}

/// What the lookups gave, for the log once no song is left.
#[derive(Default)]
struct Tally {
    found: usize,
    not_found: usize,
    unclear: usize,
    refused: usize,
}

impl Task {
    async fn run(mut self, mut receiver: UnboundedReceiver<Message>) {
        (self.notify)(self.cache.recordings());
        loop {
            let next = self.lookups.next(Instant::now());
            let due = match &next {
                Next::Ask(_, at) => Some(tokio::time::Instant::from_std(*at)),
                Next::Idle => None,
            };
            tokio::select! {
                message = receiver.recv() => match message {
                    Some(Message::Want(songs)) => self.want(songs).await,
                    Some(Message::Session(session)) => {
                        self.session = session;
                        self.read_isrcs().await;
                    }
                    Some(Message::Resolve(song, answer)) => self.resolve(song, answer).await,
                    Some(Message::Learnt { song, recording, artists }) => {
                        self.learnt(song, recording, artists);
                    }
                    Some(Message::Artist { uri, name, songs, answer }) => {
                        let _ = answer.send(self.artist(uri, name, songs).await);
                    }
                    None => break,
                },
                () = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)),
                    if due.is_some() =>
                {
                    if let Next::Ask(isrc, _) = next {
                        self.ask(&isrc).await;
                    }
                }
            }
        }
        if self.cache.changed() {
            self.cache.save();
        }
    }

    async fn want(&mut self, songs: Vec<SongUri>) {
        let today = unix_now();
        let songs: Vec<SongUri> = songs
            .into_iter()
            .filter(|song| song.is_spotify() && self.cache.due(song, today))
            .collect();
        if !songs.is_empty() {
            log::info!("MusicBrainz: {} songs to look up", songs.len());
        }
        self.lookups.want(songs);
        self.read_isrcs().await;
    }

    /// Answers with the song's recording if known or not due; otherwise
    /// looks it up first and answers once it's done.
    async fn resolve(&mut self, song: SongUri, answer: oneshot::Sender<Option<String>>) {
        let due = song.is_spotify() && self.cache.due(&song, unix_now());
        if !due || self.session.is_none() {
            let _ = answer.send(self.cache.recording(&song).cloned());
            return;
        }
        self.lookups.hurry(song.clone());
        self.waiting.push((song, answer));
        self.read_isrcs().await;
    }

    fn learnt(&mut self, song: SongUri, recording: String, artists: Vec<String>) {
        log::debug!("MusicBrainz: {song}: recording {recording}, by its names");
        let entry = Entry::Found {
            recording: recording.clone(),
            artists,
            by: By::Lookup,
        };
        self.cache.insert(song.clone(), entry);
        self.cache.save();
        self.saved = Instant::now();
        (self.notify)(vec![(song, recording)]);
    }

    /// The artist's MBID, as known or looked up now, and kept unless
    /// MusicBrainz couldn't answer.
    async fn artist(&mut self, uri: String, name: String, songs: Vec<SongUri>) -> Result<String, Miss> {
        if let Some(entry) = self.artists.known(&uri, unix_now()) {
            return entry.artist();
        }
        let entry = self.find_artist(&name, songs).await?;
        let found = entry.artist();
        log::info!("MusicBrainz: artist {name}: {found:?}");
        self.artists.insert(uri, entry);
        found
    }

    /// Finds the artist by its songs' ISRCs, then by its name.
    async fn find_artist(&mut self, name: &str, songs: Vec<SongUri>) -> Result<artists::Entry, Miss> {
        let songs: Vec<SongUri> = songs
            .into_iter()
            .filter(SongUri::is_spotify)
            .take(SONGS_TRIED)
            .collect();
        let read = match &self.session {
            Some(session) if !songs.is_empty() => catalog::isrcs(session, &songs)
                .await
                .inspect_err(|error| log::info!("MusicBrainz: artist's ISRCs unread: {error:#}"))
                .unwrap_or_default(),
            _ => HashMap::new(),
        };
        let isrcs = songs
            .iter()
            .filter_map(|song| read.get(song)?.as_deref().and_then(api::isrc));
        for isrc in isrcs {
            let recordings = self
                .paced(|http| {
                    let isrc = isrc.clone();
                    async move { api::by_isrc(&http, &isrc).await }
                })
                .await?;
            if let Some(artist) = artists::credited(&recordings, name) {
                return Ok(artists::Entry::Found { artist });
            }
        }
        let name_owned = name.to_owned();
        let found = self
            .paced(|http| {
                let name = name_owned.clone();
                async move { api::artists_named(&http, &name).await }
            })
            .await?;
        Ok(artists::named(&found, name, unix_now()))
    }

    /// Asks MusicBrainz at its pace, again when it's busy, while someone
    /// waits: busy if it doesn't answer soon.
    async fn paced<T, F, Fut>(&mut self, ask: F) -> Result<T, Miss>
    where
        F: Fn(reqwest::Client) -> Fut,
        Fut: Future<Output = Result<T, Later>>,
    {
        for _ in 0..ARTIST_TRIES {
            let now = Instant::now();
            let at = self.lookups.ready_at(now);
            if at - now > ARTIST_WAIT {
                break;
            }
            tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
            let answer = ask(self.http.clone()).await;
            self.lookups.asked(answer.as_ref().err(), Instant::now());
            match answer {
                Ok(answer) => return Ok(answer),
                Err(later) => log::debug!("MusicBrainz: {}; asking again", later.why),
            }
        }
        Err(Miss::Busy)
    }

    /// Answers the songs being loved whose lookup is done.
    fn answer_waiting(&mut self) {
        let (done, waiting) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(song, _)| !self.lookups.is_pending(song));
        self.waiting = waiting;
        for (song, answer) in done {
            let _ = answer.send(self.cache.recording(&song).cloned());
        }
    }

    /// Reads the ISRCs of the songs wanted that haven't theirs yet, if
    /// signed in; songs without one are not found.
    async fn read_isrcs(&mut self) {
        let Some(session) = &self.session else { return };
        let asked = self.lookups.without_isrc();
        if asked.is_empty() {
            return;
        }
        let read = match catalog::isrcs(session, &asked).await {
            Ok(read) => read,
            Err(error) => {
                log::info!("MusicBrainz: songs' ISRCs unread: {error:#}");
                return;
            }
        };
        let read: HashMap<SongUri, Option<String>> = read
            .into_iter()
            .map(|(song, isrc)| (song, isrc.as_deref().and_then(api::isrc)))
            .collect();
        let today = unix_now();
        for song in self.lookups.isrcs_read(&asked, read) {
            log::debug!("MusicBrainz: {song} has no ISRC");
            self.tally.not_found += 1;
            self.cache.insert(song, Entry::NotFound { date: today });
        }
        self.answer_waiting();
        self.tell_when_done();
        self.save_now_and_then();
    }

    async fn ask(&mut self, isrc: &str) {
        let answer = api::by_isrc(&self.http, isrc).await;
        let found = match &answer {
            Ok(recordings) => {
                if std::mem::take(&mut self.refused) >= REFUSALS_TOLD {
                    log::info!("MusicBrainz answers again; {} left", self.lookups.left());
                }
                recordings.len()
            }
            Err(later) => {
                self.refused += 1;
                self.tally.refused += 1;
                log::debug!("MusicBrainz: {isrc}: {}; asking again later", later.why);
                if self.refused == REFUSALS_TOLD {
                    log::info!(
                        "{} {REFUSALS_TOLD} times in a row; asking again later, as it allows",
                        later.why
                    );
                }
                0
            }
        };
        let done = self
            .lookups
            .answered(isrc, answer, Instant::now(), unix_now());
        let mut recordings = Vec::new();
        for (song, entry) in done {
            let what = match &entry {
                Entry::Found { recording, .. } => {
                    self.tally.found += 1;
                    recordings.push((song.clone(), recording.clone()));
                    format!("recording {recording}")
                }
                Entry::NotFound { .. } => {
                    self.tally.not_found += 1;
                    "not found".into()
                }
                Entry::Unclear { .. } => {
                    self.tally.unclear += 1;
                    format!("unclear, {found} recordings")
                }
            };
            log::debug!(
                "MusicBrainz: {song} ({isrc}): {what}; {} left",
                self.lookups.left()
            );
            self.cache.insert(song, entry);
        }
        if !recordings.is_empty() {
            (self.notify)(recordings);
        }
        self.answer_waiting();
        self.tell_when_done();
        self.save_now_and_then();
    }

    /// Once no song is left, logs what the lookups gave.
    fn tell_when_done(&mut self) {
        if self.lookups.left() > 0 {
            return;
        }
        let tally = std::mem::take(&mut self.tally);
        if tally.found + tally.not_found + tally.unclear > 0 {
            log::info!(
                "MusicBrainz: done; {} found, {} not found, {} unclear, {} refusals",
                tally.found,
                tally.not_found,
                tally.unclear,
                tally.refused
            );
        }
    }

    /// Saves once no song is left to look up, and every while meanwhile.
    fn save_now_and_then(&mut self) {
        if self.cache.changed() && (self.lookups.left() == 0 || self.saved.elapsed() >= SAVE_EVERY)
        {
            self.cache.save();
            self.saved = Instant::now();
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}
