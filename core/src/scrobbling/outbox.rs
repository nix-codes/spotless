//! The listens a service hasn't taken yet: kept on disk, oldest first, and
//! sent again later when the service or the network is down, waiting
//! longer after each failure. It also says what became of the newest
//! listen, for the SCROBBLED lamp.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::lamp::Delivery;
use super::listen::Scrobble;
use crate::store::save_private;

/// Listens kept at most; the oldest go first.
const LIMIT: usize = 2000;
const FIRST_RETRY: Duration = Duration::from_secs(60);
const LAST_RETRY: Duration = Duration::from_secs(30 * 60);

pub struct Outbox {
    path: PathBuf,
    queue: Vec<Scrobble>,
    /// When to send again after the service couldn't take them.
    retry: Option<Instant>,
    delay: Duration,
    /// The newest listen, by its timestamp, until the service has taken
    /// or refused it.
    newest: Option<u64>,
    /// Why the listens wait, while they do.
    why: String,
}

/// What became of the newest listen: its timestamp, and how it went.
pub type News = Option<(u64, Delivery)>;

impl Outbox {
    /// The listens kept at `path`, if any.
    pub fn load(path: PathBuf) -> Self {
        let queue = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            queue,
            retry: None,
            delay: FIRST_RETRY,
            newest: None,
            why: String::new(),
        }
    }

    /// Keeps a listen to send. While the others wait to be sent again,
    /// it waits with them, and says so.
    pub fn push(&mut self, scrobble: Scrobble) -> News {
        self.newest = Some(scrobble.timestamp);
        self.queue.push(scrobble);
        if self.queue.len() > LIMIT {
            let extra = self.queue.len() - LIMIT;
            self.queue.drain(..extra);
        }
        self.save();
        self.waiting().then(|| self.wait_news()).flatten()
    }

    /// The oldest listens, up to `most`.
    pub fn first(&self, most: usize) -> &[Scrobble] {
        &self.queue[..self.queue.len().min(most)]
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Waiting to send again after a failure.
    pub fn waiting(&self) -> bool {
        self.retry.is_some()
    }

    /// When to send again, if waiting.
    pub fn retry_at(&self) -> Option<Instant> {
        self.retry
    }

    /// The oldest `count` listens were taken: they go.
    pub fn sent(&mut self, count: usize) -> News {
        self.drop_first(count, Delivery::Sent)
    }

    /// The service refused the oldest `count` listens; sending them again
    /// wouldn't help, and they'd hold up the rest, so they go too.
    pub fn refused(&mut self, count: usize, why: &str) -> News {
        self.drop_first(count, Delivery::Refused(why.into()))
    }

    fn drop_first(&mut self, count: usize, delivery: Delivery) -> News {
        let count = count.min(self.queue.len());
        let newest = self
            .newest
            .filter(|t| self.queue[..count].iter().any(|s| s.timestamp == *t));
        self.queue.drain(..count);
        self.delay = FIRST_RETRY;
        self.save();
        newest.map(|t| {
            self.newest = None;
            (t, delivery)
        })
    }

    /// The listens can't be sent for now, because of `why`: they wait
    /// for [`Self::later`] or [`Self::now`].
    pub fn held(&mut self, why: &str) -> News {
        self.why = why.into();
        self.wait_news()
    }

    fn wait_news(&self) -> News {
        self.newest
            .map(|t| (t, Delivery::Waiting(self.why.clone())))
    }

    /// The service couldn't take them, because of `why`: waits before
    /// trying again, longer each time. Returns how long.
    pub fn later(&mut self, now: Instant, why: &str) -> (Duration, News) {
        let news = self.held(why);
        let wait = self.delay;
        self.retry = Some(now + wait);
        self.delay = (self.delay * 2).min(LAST_RETRY);
        (wait, news)
    }

    /// Sends at once next time, as after signing in again.
    pub fn now(&mut self) {
        self.retry = None;
    }

    fn save(&self) {
        let result = if self.queue.is_empty() {
            match std::fs::remove_file(&self.path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            }
        } else {
            serde_json::to_vec(&self.queue)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| save_private(&self.path, &bytes))
        };
        if let Err(error) = result {
            log::error!("unable to save {}: {error:#}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrobbling::listen::Song;

    fn listen(n: u64) -> Scrobble {
        Scrobble {
            song: Song {
                artist: "A".into(),
                title: format!("Song {n}"),
                album: String::new(),
                duration_s: 100,
                spotify_id: None,
            },
            timestamp: n,
        }
    }

    fn outbox(name: &str) -> (Outbox, PathBuf) {
        let dir = std::env::temp_dir().join(format!("spotless-outbox-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("queue.json");
        let _ = std::fs::remove_file(&path);
        (Outbox::load(path.clone()), path)
    }

    #[test]
    fn listens_wait_on_disk_until_sent() {
        let (mut outbox, path) = outbox("disk");
        outbox.push(listen(1));
        outbox.push(listen(2));
        let again = Outbox::load(path.clone());
        assert_eq!(again.first(10), [listen(1), listen(2)]);
        outbox.sent(1);
        assert_eq!(Outbox::load(path.clone()).first(10), [listen(2)]);
        outbox.sent(1);
        assert!(outbox.is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn the_oldest_go_past_the_limit() {
        let (mut outbox, _) = outbox("limit");
        for n in 0..LIMIT as u64 + 3 {
            outbox.queue.push(listen(n));
        }
        outbox.push(listen(9999));
        assert_eq!(outbox.queue.len(), LIMIT);
        assert_eq!(outbox.first(1), [listen(4)]);
    }

    #[test]
    fn each_failure_waits_longer_until_one_is_sent() {
        let (mut outbox, _) = outbox("retry");
        let now = Instant::now();
        assert_eq!(outbox.later(now, "down").0, FIRST_RETRY);
        assert_eq!(outbox.retry_at(), Some(now + FIRST_RETRY));
        assert_eq!(outbox.later(now, "down").0, FIRST_RETRY * 2);
        for _ in 0..10 {
            outbox.later(now, "down");
        }
        assert_eq!(outbox.later(now, "down").0, LAST_RETRY);
        outbox.now();
        assert!(!outbox.waiting());
        outbox.push(listen(1));
        outbox.sent(1);
        assert_eq!(outbox.later(now, "down").0, FIRST_RETRY);
    }

    #[test]
    fn it_tells_what_became_of_the_newest_listen() {
        let (mut outbox, _) = outbox("news");
        let now = Instant::now();
        assert_eq!(outbox.push(listen(1)), None);
        assert_eq!(outbox.push(listen(2)), None);
        // An older listen sent says nothing.
        assert_eq!(outbox.sent(1), None);
        assert_eq!(
            outbox.later(now, "down").1,
            Some((2, Delivery::Waiting("down".into())))
        );
        // One more while they wait: it waits too.
        assert_eq!(
            outbox.push(listen(3)),
            Some((3, Delivery::Waiting("down".into())))
        );
        outbox.now();
        assert_eq!(outbox.sent(2), Some((3, Delivery::Sent)));
        // Told once.
        assert_eq!(outbox.held("signed out"), None);
        outbox.push(listen(4));
        assert_eq!(
            outbox.refused(1, "bad"),
            Some((4, Delivery::Refused("bad".into())))
        );
    }
}
