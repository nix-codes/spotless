//! The scrobbler: a task of its own that follows the player, keeps the
//! sign-in, and sends listens, keeping them on disk until Last.fm takes
//! them.

use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::api::{self, Failure, Keys};
use super::{LastFmState, LastFmStatus};
use crate::browser::Browser;
use crate::paths::Paths;
use crate::scrobbling::Delivery;
use crate::scrobbling::listen::Heard;
use crate::scrobbling::outbox::{News, Outbox};
use crate::store::save_private;

/// What the scrobbler tells the interface.
pub enum Report {
    State(LastFmState),
    Error(String),
    /// What became of the newest listen, by its timestamp.
    Delivered(u64, Delivery),
}

pub type Notify = Arc<dyn Fn(Report) + Send + Sync>;

enum Message {
    /// A listen to tell the service of.
    Heard(Heard),
    Connect(Keys),
    Disconnect,
    /// The browser approval ended, for these keys.
    SignedIn(Keys, Result<(String, String), String>),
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

    /// Saves the API account and opens the browser to approve it.
    pub fn connect(&self, keys: Keys) {
        let _ = self.sender.send(Message::Connect(keys));
    }

    pub fn disconnect(&self) {
        let _ = self.sender.send(Message::Disconnect);
    }
}

/// Must be called on the tokio runtime.
pub fn start(paths: &Paths, browser: Browser, notify: Notify) -> Scrobbler {
    let (sender, receiver) = unbounded_channel();
    // Last.fm's loves need Pro since 2026-12-01: hearts are ListenBrainz's.
    let _ = std::fs::remove_file(paths.lastfm_loved());
    let task = Task {
        saved: Saved::load(paths),
        outbox: Outbox::load(paths.lastfm_queue()),
        paths: paths.clone(),
        signing_in: false,
        http: reqwest::Client::new(),
        browser,
        notify,
        sender: sender.clone(),
    };
    tokio::spawn(task.run(receiver));
    Scrobbler { sender }
}

/// `lastfm.json`: the API account and, once approved, the session.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    api_key: String,
    secret: String,
    #[serde(default)]
    session_key: String,
    #[serde(default)]
    user: String,
}

impl Saved {
    fn load(paths: &Paths) -> Self {
        std::fs::read(paths.lastfm())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, paths: &Paths) {
        let result = serde_json::to_vec_pretty(self)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| save_private(&paths.lastfm(), &bytes));
        if let Err(error) = result {
            log::error!("unable to save the Last.fm sign-in: {error:#}");
        }
    }

    fn keys(&self) -> Keys {
        Keys {
            api_key: self.api_key.clone(),
            secret: self.secret.clone(),
        }
    }

    fn connected(&self) -> bool {
        !self.session_key.is_empty()
    }
}

struct Task {
    paths: Paths,
    saved: Saved,
    /// Listens Last.fm hasn't taken yet.
    outbox: Outbox,
    signing_in: bool,
    http: reqwest::Client,
    /// Opens the approval page.
    browser: Browser,
    notify: Notify,
    sender: UnboundedSender<Message>,
}

impl Task {
    async fn run(mut self, mut receiver: UnboundedReceiver<Message>) {
        self.report_state();
        self.flush().await;
        loop {
            let retry = self.outbox.retry_at();
            let message = tokio::select! {
                message = receiver.recv() => match message {
                    Some(message) => message,
                    None => return,
                },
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
            Message::Connect(keys) => {
                if self.signing_in {
                    return;
                }
                if let Err(error) = api::check_keys(&keys) {
                    return (self.notify)(Report::Error(error.to_string()));
                }
                self.saved = Saved {
                    api_key: keys.api_key.clone(),
                    secret: keys.secret.clone(),
                    ..Saved::default()
                };
                self.saved.save(&self.paths);
                self.signing_in = true;
                self.report_state();
                let http = self.http.clone();
                let browser = Arc::clone(&self.browser);
                let sender = self.sender.clone();
                tokio::spawn(async move {
                    let result = api::sign_in(&http, &keys, &browser)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    let _ = sender.send(Message::SignedIn(keys, result));
                });
            }
            Message::SignedIn(keys, result) => {
                self.signing_in = false;
                if keys != self.saved.keys() {
                    return self.report_state();
                }
                match result {
                    Ok((session_key, user)) => {
                        self.saved.session_key = session_key;
                        self.saved.user = user;
                        self.saved.save(&self.paths);
                        self.report_state();
                        self.flush().await;
                    }
                    Err(error) => {
                        self.report_state();
                        (self.notify)(Report::Error(error));
                    }
                }
            }
            Message::Disconnect => self.sign_out(),
        }
    }

    async fn heard(&mut self, heard: Heard) {
        if !self.saved.connected() {
            return;
        }
        match heard {
            Heard::NowPlaying(song, _) => {
                // Only a courtesy: not kept, not retried.
                let (http, keys, session) = (
                    self.http.clone(),
                    self.saved.keys(),
                    self.saved.session_key.clone(),
                );
                tokio::spawn(async move {
                    if let Err(failure) = api::now_playing(&http, &keys, &session, &song).await {
                        log::info!("Last.fm now playing: {failure}");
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
            let result = api::scrobble(
                &self.http,
                &self.saved.keys(),
                &self.saved.session_key,
                batch,
            )
            .await;
            match result {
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
                    log::warn!("Last.fm refused {count} listens: {message}");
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

    /// Forgets the session, keeping the API account and the queue.
    fn sign_out(&mut self) {
        self.saved.session_key.clear();
        self.saved.user.clear();
        self.saved.save(&self.paths);
        self.outbox.now();
        self.report_state();
    }

    fn tell(&self, news: News) {
        if let Some((timestamp, delivery)) = news {
            (self.notify)(Report::Delivered(timestamp, delivery));
        }
    }

    fn report_state(&self) {
        let status = if self.signing_in {
            LastFmStatus::SigningIn
        } else if self.saved.connected() {
            LastFmStatus::Connected {
                user: self.saved.user.clone(),
            }
        } else {
            LastFmStatus::Off
        };
        (self.notify)(Report::State(LastFmState {
            status,
            api_key: self.saved.api_key.clone(),
            secret: self.saved.secret.clone(),
        }));
    }
}
