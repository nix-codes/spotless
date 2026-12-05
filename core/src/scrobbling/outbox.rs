//! The listens a service hasn't taken yet: kept on disk, oldest first, and
//! sent again later when the service or the network is down, waiting
//! longer after each failure.

use std::path::PathBuf;
use std::time::{Duration, Instant};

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
}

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
        }
    }

    /// Keeps a listen to send.
    pub fn push(&mut self, scrobble: Scrobble) {
        self.queue.push(scrobble);
        if self.queue.len() > LIMIT {
            let extra = self.queue.len() - LIMIT;
            self.queue.drain(..extra);
        }
        self.save();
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

    /// The oldest `count` listens were taken, or refused for good: they go.
    pub fn sent(&mut self, count: usize) {
        self.queue.drain(..count.min(self.queue.len()));
        self.delay = FIRST_RETRY;
        self.save();
    }

    /// The service couldn't take them: waits before trying again, longer
    /// each time. Returns how long.
    pub fn later(&mut self, now: Instant) -> Duration {
        let wait = self.delay;
        self.retry = Some(now + wait);
        self.delay = (self.delay * 2).min(LAST_RETRY);
        wait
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
        assert_eq!(outbox.later(now), FIRST_RETRY);
        assert_eq!(outbox.retry_at(), Some(now + FIRST_RETRY));
        assert_eq!(outbox.later(now), FIRST_RETRY * 2);
        for _ in 0..10 {
            outbox.later(now);
        }
        assert_eq!(outbox.later(now), LAST_RETRY);
        outbox.now();
        assert!(!outbox.waiting());
        outbox.push(listen(1));
        outbox.sent(1);
        assert_eq!(outbox.later(now), FIRST_RETRY);
    }
}
