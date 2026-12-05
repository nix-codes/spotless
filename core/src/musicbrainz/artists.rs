//! A Spotify artist's MusicBrainz ID, for its similar artists: the rules,
//! with no network or clock, and `musicbrainz-artists.json`, where what
//! is learnt is kept by the artists' Spotify URIs.
//!
//! An artist is found by the ISRCs of its most played songs, the first
//! [`SONGS_TRIED`] of them: the artist credited on the recordings with
//! the Spotify artist's name, if that is one artist (the ISRC may be more
//! than one recording, as long as they agree on it). If none gives it, the
//! artists MusicBrainz finds by the name are taken only if exactly one has
//! that very name. Names are compared without case, accents or
//! punctuation. An artist not found, or with more than one by its name,
//! is looked up again a month later.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::api::{Artist, Recording};
use super::cache::AGAIN_AFTER;
use crate::listenbrainz::name_key;
use crate::paths::Paths;
use crate::store::write_atomically;

/// An artist's most played songs looked up by their ISRCs, at most.
pub const SONGS_TRIED: usize = 3;

/// What an artist's lookup gave.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum Entry {
    /// Its MBID.
    Found { artist: String },
    /// MusicBrainz knows no artist by it; on this date, in Unix seconds.
    NotFound { date: u64 },
    /// MusicBrainz knows more than one artist by its name.
    Several { date: u64 },
}

/// Why an artist's MBID isn't known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miss {
    /// MusicBrainz knows no artist by it.
    NotFound,
    /// MusicBrainz knows more than one artist by its name.
    Several,
    /// MusicBrainz couldn't answer now.
    Busy,
}

impl Entry {
    /// The artist's MBID, or why there's none.
    pub fn artist(&self) -> Result<String, Miss> {
        match self {
            Self::Found { artist } => Ok(artist.clone()),
            Self::NotFound { .. } => Err(Miss::NotFound),
            Self::Several { .. } => Err(Miss::Several),
        }
    }

    /// Whether to look the artist up again, at `now` in Unix seconds.
    pub fn due(&self, now: u64) -> bool {
        match self {
            Self::Found { .. } => false,
            Self::NotFound { date } | Self::Several { date } => {
                now.saturating_sub(*date) >= AGAIN_AFTER
            }
        }
    }
}

/// The artist credited by `name` on an ISRC's recordings, if exactly one
/// is.
pub fn credited(recordings: &[Recording], name: &str) -> Option<String> {
    let key = name_key(name);
    let ids: BTreeSet<&String> = recordings
        .iter()
        .flat_map(|recording| &recording.artists)
        .filter(|artist| name_key(&artist.name) == key)
        .map(|artist| &artist.id)
        .collect();
    match <[&String; 1]>::try_from(ids.into_iter().collect::<Vec<_>>()) {
        Ok([id]) => Some(id.clone()),
        Err(_) => None,
    }
}

/// What a search by name gave, `found` being MusicBrainz's answer, at
/// `now` in Unix seconds.
pub fn named(found: &[Artist], name: &str, now: u64) -> Entry {
    let key = name_key(name);
    let ids: BTreeSet<&String> = found
        .iter()
        .filter(|artist| name_key(&artist.name) == key)
        .map(|artist| &artist.id)
        .collect();
    match ids.len() {
        0 => Entry::NotFound { date: now },
        1 => Entry::Found {
            artist: ids.into_iter().next().cloned().unwrap_or_default(),
        },
        _ => Entry::Several { date: now },
    }
}

pub struct Artists {
    paths: Paths,
    entries: HashMap<String, Entry>,
}

impl Artists {
    pub fn load(paths: &Paths) -> Self {
        let entries = std::fs::read(paths.musicbrainz_artists())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            paths: paths.clone(),
            entries,
        }
    }

    /// What is known of the artist, unless it's due to be looked up
    /// (again) at `now` in Unix seconds.
    pub fn known(&self, uri: &str, now: u64) -> Option<&Entry> {
        self.entries.get(uri).filter(|entry| !entry.due(now))
    }

    /// Keeps what the artist's lookup gave, and saves it.
    pub fn insert(&mut self, uri: String, entry: Entry) {
        self.entries.insert(uri, entry);
        let result = serde_json::to_vec(&self.entries)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| write_atomically(&self.paths.musicbrainz_artists(), &bytes));
        if let Err(error) = result {
            log::error!("unable to save the MusicBrainz artists: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(id: &str, name: &str) -> Artist {
        Artist {
            id: id.into(),
            name: name.into(),
        }
    }

    fn recording(artists: &[(&str, &str)]) -> Recording {
        Recording {
            id: "r".into(),
            artists: artists.iter().map(|(id, name)| artist(id, name)).collect(),
        }
    }

    #[test]
    fn the_artist_credited_by_its_name_is_found() {
        // A song with a guest: the one asked about is picked by name.
        let feat = recording(&[("daft", "Daft Punk"), ("pharrell", "Pharrell Williams")]);
        assert_eq!(credited(std::slice::from_ref(&feat), "Daft Punk").as_deref(), Some("daft"));
        assert_eq!(
            credited(std::slice::from_ref(&feat), "pharrell williams").as_deref(),
            Some("pharrell")
        );
        // Accents and punctuation aside.
        let accents = recording(&[("bjork", "Björk")]);
        assert_eq!(credited(&[accents], "Bjork").as_deref(), Some("bjork"));
        // Several recordings agreeing on the artist are fine.
        let again = recording(&[("daft", "Daft Punk")]);
        assert_eq!(credited(&[feat.clone(), again], "Daft Punk").as_deref(), Some("daft"));
        // Not credited, or two artists by the name: none.
        assert_eq!(credited(&[feat], "Nile Rodgers"), None);
        let two = [recording(&[("a", "Nirvana")]), recording(&[("b", "Nirvana")])];
        assert_eq!(credited(&two, "Nirvana"), None);
        assert_eq!(credited(&[], "Nirvana"), None);
    }

    #[test]
    fn a_search_counts_only_if_one_artist_has_the_name() {
        let found = [
            artist("1", "Los Planetas"),
            artist("2", "Planetas"),
            artist("1", "Los Planetas"),
        ];
        assert_eq!(
            named(&found, "los planetas", 7),
            Entry::Found { artist: "1".into() }
        );
        assert_eq!(named(&found, "Lori Meyers", 7), Entry::NotFound { date: 7 });
        let two = [artist("1", "Nirvana"), artist("2", "Nirvana")];
        assert_eq!(named(&two, "Nirvana", 7), Entry::Several { date: 7 });
    }

    #[test]
    fn misses_are_looked_up_again_after_a_while() {
        assert!(!Entry::Found { artist: "a".into() }.due(u64::MAX));
        assert!(!Entry::NotFound { date: 10 }.due(10 + AGAIN_AFTER - 1));
        assert!(Entry::NotFound { date: 10 }.due(10 + AGAIN_AFTER));
        assert!(Entry::Several { date: 10 }.due(10 + AGAIN_AFTER));
    }
}
