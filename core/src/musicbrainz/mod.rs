//! Songs' MusicBrainz recordings, which ListenBrainz loves by: each song
//! is looked up by the ISRC Spotify gives it, exactly. An ISRC that is
//! more than one recording is kept as unclear, with no guessing. Songs are
//! looked up while ListenBrainz is connected: a song being loved, the song
//! playing, then the playlist on screen, at MusicBrainz's pace (one
//! request a second). A song loved that isn't found so is kept as the
//! recording ListenBrainz's lookup found by its names, marked as such.
//! What is learnt is kept in `musicbrainz.json`, by the songs' URIs; a
//! song not found is looked up again a month later.
//!
//! Artists are looked up too, for their similar artists, when asked for:
//! by their most played songs' ISRCs, else by name (`artists.rs`), kept
//! in `musicbrainz-artists.json`.

mod api;
mod artists;
mod cache;
mod lookups;
mod task;

pub(crate) use artists::Miss;
pub(crate) use task::{MusicBrainz, start};
