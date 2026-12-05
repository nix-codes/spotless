//! What the scrobbling services share: when a song counts as listened to
//! (`listen`), the listens kept on disk until a service takes them
//! (`outbox`), and the SCROBBLED lamp that shows how the song playing
//! stands with them (`lamp`).

internal! {
    mod listen;
    mod outbox;
}
mod lamp;

pub use lamp::{Delivery, Lamp, Light, Progress, Service};

use crate::lastfm::{LastFmState, LastFmStatus};
use crate::listenbrainz::{ListenBrainzState, ListenBrainzStatus};

/// The scrobbling services connected, which the SCROBBLED lamp speaks of.
pub fn connected(lastfm: &LastFmState, listenbrainz: &ListenBrainzState) -> Vec<Service> {
    [
        matches!(lastfm.status, LastFmStatus::Connected { .. }).then_some(Service::LastFm),
        matches!(listenbrainz.status, ListenBrainzStatus::Connected { .. })
            .then_some(Service::ListenBrainz),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// What a failed call to a service means for what comes next.
#[derive(Debug)]
pub enum Failure {
    /// The approval was withdrawn or the keys changed: sign in again.
    SignedOut(String),
    /// The service or the network is down for now: try again later.
    Later(String),
    /// The service won't take this request; trying again won't help.
    Refused(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::SignedOut(m) | Failure::Later(m) | Failure::Refused(m) => f.write_str(m),
        }
    }
}
