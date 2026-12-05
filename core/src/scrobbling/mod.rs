//! What the scrobbling services share: when a song counts as listened to
//! (`listen`), and the listens kept on disk until a service takes them
//! (`outbox`).

pub mod listen;
pub mod outbox;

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
