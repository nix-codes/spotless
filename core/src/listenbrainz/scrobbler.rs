//! The ListenBrainz scrobbler: a task of its own that follows the player,
//! keeps the token, and sends listens, keeping them on disk until
//! ListenBrainz takes them.

use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::api;
use super::{ListenBrainzState, ListenBrainzStatus};
use crate::paths::Paths;
use crate::scrobbling::Delivery;
use crate::scrobbling::Failure;
use crate::scrobbling::listen::Heard;
use crate::scrobbling::outbox::{News, Outbox};
use crate::store::save_private;

/// What the scrobbler tells the interface.
pub enum Report {
    State(ListenBrainzState),
    Error(String),
    /// What became of the newest listen, by its timestamp.
    Delivered(u64, Delivery),
}

pub type Notify = Arc<dyn Fn(Report) + Send + Sync>;

enum Message {
    /// A listen to tell the service of.
    Heard(Heard),
    Connect(String),
    Disconnect,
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
}

/// Must be called on the tokio runtime.
pub fn start(paths: &Paths, notify: Notify) -> Scrobbler {
    let (sender, receiver) = unbounded_channel();
    let task = Task {
        saved: Saved::load(paths),
        outbox: Outbox::load(paths.listenbrainz_queue()),
        paths: paths.clone(),
        checking: false,
        http: reqwest::Client::new(),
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

struct Task {
    paths: Paths,
    saved: Saved,
    /// Listens ListenBrainz hasn't taken yet.
    outbox: Outbox,
    checking: bool,
    http: reqwest::Client,
    notify: Notify,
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
            Message::Connect(token) => self.connect(token).await,
            Message::Disconnect => self.sign_out(),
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
                self.saved.user = user;
                self.saved.save(&self.paths);
                self.report_state();
                self.outbox.now();
                self.flush().await;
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
            Heard::NowPlaying(song) => {
                // Only a courtesy: not kept, not retried.
                let (http, token) = (self.http.clone(), self.saved.token.clone());
                tokio::spawn(async move {
                    if let Err(failure) = api::now_playing(&http, &token, &song).await {
                        log::info!("ListenBrainz now playing: {failure}");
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

    /// Stops scrobbling, keeping the token and the queue.
    fn sign_out(&mut self) {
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
