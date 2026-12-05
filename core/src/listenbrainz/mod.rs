//! Scrobbling to ListenBrainz, beside or instead of Last.fm, and the songs
//! loved there: the hearts and Browse's LOVED tab.
//!
//! ListenBrainz is free and run by the non-profit MetaBrainz Foundation.
//! The user pastes the token from their ListenBrainz settings page; Spotless
//! checks it once and keeps it, with the user's name, in a private
//! `listenbrainz.json`. Listens ListenBrainz hasn't taken yet wait in
//! `listenbrainz-queue.json`, by the same rules as Last.fm's. The songs
//! loved are kept in `listenbrainz-loved.json`, read again in full now and
//! then and their newest more often.

internal! {
    mod api;
    mod found;
    mod loved;
}
mod scrobbler;

pub use api::is_token;
pub use loved::{Loved, LovedSong, name_key, title_key};
pub(crate) use scrobbler::{Report, Scrobbler, start};

/// Where ListenBrainz stands, as Settings shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListenBrainzState {
    pub status: ListenBrainzStatus,
    /// The user token, as last saved (empty: none).
    pub token: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ListenBrainzStatus {
    #[default]
    Off,
    /// Asking ListenBrainz whose the token is.
    Checking,
    Connected {
        user: String,
    },
}
