//! Follows the player for the scrobbling services: each listen is counted
//! once, by `scrobbling::listen`'s rules, and handed to every service;
//! how it stands goes to the controller, for the SCROBBLED lamp.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::super::{Emit, Event};
use crate::lastfm;
use crate::listenbrainz;
use crate::playback::engine::PlayerSnapshot;
use crate::scrobbling::listen::{Heard, Listens};

/// The handle the engine's snapshots are fed to.
#[derive(Clone)]
pub(super) struct Listener {
    sender: UnboundedSender<(PlayerSnapshot, Instant, u64)>,
}

impl Listener {
    pub(super) fn snapshot(&self, snapshot: PlayerSnapshot) {
        let _ = self.sender.send((snapshot, Instant::now(), unix_now()));
    }
}

/// Must be called on the tokio runtime.
pub(super) fn start(
    lastfm: lastfm::Scrobbler,
    listenbrainz: listenbrainz::Scrobbler,
    emit: Emit,
) -> Listener {
    let (sender, receiver) = unbounded_channel();
    tokio::spawn(run(receiver, lastfm, listenbrainz, emit));
    Listener { sender }
}

async fn run(
    mut receiver: UnboundedReceiver<(PlayerSnapshot, Instant, u64)>,
    lastfm: lastfm::Scrobbler,
    listenbrainz: listenbrainz::Scrobbler,
    emit: Emit,
) {
    let mut listens = Listens::default();
    let hand = |heard: Heard| {
        lastfm.heard(heard.clone());
        listenbrainz.heard(heard);
    };
    loop {
        let due = listens.due(Instant::now());
        tokio::select! {
            message = receiver.recv() => {
                let Some((snapshot, at, unix_s)) = message else {
                    return;
                };
                listens.observe(&snapshot, at, unix_s).into_iter().for_each(hand);
            }
            _ = async {
                match due {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            } => {
                listens.tick(Instant::now()).into_iter().for_each(hand);
            }
        }
        emit(Event::Listening(listens.listening(Instant::now())));
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
