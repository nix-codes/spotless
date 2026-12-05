//! `musicbrainz.json`: each song's MusicBrainz recording, by the song's
//! URI, once looked up, or that it wasn't found or was unclear, with when,
//! to look it up again later.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::model::SongUri;
use crate::paths::Paths;
use crate::store::write_atomically;

/// How long a song not found, or unclear, waits to be looked up again:
/// MusicBrainz grows.
pub const AGAIN_AFTER: u64 = 30 * 24 * 60 * 60;

/// What a song's lookup gave.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum Entry {
    /// Its recording, and the recording's artists as credited, by MBID.
    Found {
        recording: String,
        artists: Vec<String>,
        /// How it was found.
        #[serde(default, skip_serializing_if = "By::is_isrc")]
        by: By,
    },
    /// Spotify gives it no ISRC, or MusicBrainz doesn't know its ISRC; on
    /// this date, in Unix seconds.
    NotFound { date: u64 },
    /// Its ISRC is more than one recording, so which isn't known.
    Unclear { date: u64 },
}

/// How a song's recording was found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum By {
    /// By its ISRC on MusicBrainz: exactly.
    #[default]
    Isrc,
    /// By its names, with ListenBrainz's lookup, when it was loved: a
    /// good guess, perhaps another version.
    Lookup,
}

impl By {
    fn is_isrc(&self) -> bool {
        *self == Self::Isrc
    }
}

impl Entry {
    /// Whether to look the song up again, at `now` in Unix seconds.
    pub fn due(&self, now: u64) -> bool {
        match self {
            Self::Found { .. } => false,
            Self::NotFound { date } | Self::Unclear { date } => {
                now.saturating_sub(*date) >= AGAIN_AFTER
            }
        }
    }
}

pub struct Cache {
    paths: Paths,
    entries: HashMap<SongUri, Entry>,
    /// Changed since saved.
    changed: bool,
}

impl Cache {
    pub fn load(paths: &Paths) -> Self {
        let entries = std::fs::read(paths.musicbrainz())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            paths: paths.clone(),
            entries,
            changed: false,
        }
    }

    /// Whether to look `song` up, at `now` in Unix seconds: never looked
    /// up, or not found long enough ago.
    pub fn due(&self, song: &SongUri, now: u64) -> bool {
        self.entries.get(song).is_none_or(|entry| entry.due(now))
    }

    pub fn insert(&mut self, song: SongUri, entry: Entry) {
        self.entries.insert(song, entry);
        self.changed = true;
    }

    /// The song's recording, if found.
    pub fn recording(&self, song: &SongUri) -> Option<&String> {
        match self.entries.get(song)? {
            Entry::Found { recording, .. } => Some(recording),
            Entry::NotFound { .. } | Entry::Unclear { .. } => None,
        }
    }

    /// Every song's recording found.
    pub fn recordings(&self) -> Vec<(SongUri, String)> {
        self.entries
            .iter()
            .filter_map(|(song, entry)| match entry {
                Entry::Found { recording, .. } => Some((song.clone(), recording.clone())),
                Entry::NotFound { .. } | Entry::Unclear { .. } => None,
            })
            .collect()
    }

    pub fn changed(&self) -> bool {
        self.changed
    }

    pub fn save(&mut self) {
        let result = serde_json::to_vec(&self.entries)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| write_atomically(&self.paths.musicbrainz(), &bytes));
        match result {
            Ok(()) => self.changed = false,
            Err(error) => log::error!("unable to save the MusicBrainz recordings: {error:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn misses_are_looked_up_again_after_a_while() {
        let found = Entry::Found {
            recording: "r".into(),
            artists: Vec::new(),
            by: By::Isrc,
        };
        assert!(!found.due(u64::MAX));
        for miss in [Entry::NotFound { date: 1000 }, Entry::Unclear { date: 1000 }] {
            assert!(!miss.due(1000 + AGAIN_AFTER - 1));
            assert!(miss.due(1000 + AGAIN_AFTER));
        }
    }

    #[test]
    fn it_is_kept_by_song() {
        let dir = std::env::temp_dir().join(format!("spotless-musicbrainz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::from_dirs(dir.join("config"), dir.join("cache")).unwrap();
        let mut cache = Cache::load(&paths);
        let [a, b, c] = ["a", "b", "c"].map(SongUri::spotify);
        cache.insert(
            a.clone(),
            Entry::Found {
                recording: "ra".into(),
                artists: vec!["x".into(), "y".into()],
                by: By::Isrc,
            },
        );
        cache.insert(b.clone(), Entry::Unclear { date: 5 });
        let d = SongUri::spotify("d");
        cache.insert(
            d.clone(),
            Entry::Found {
                recording: "rd".into(),
                artists: Vec::new(),
                by: By::Lookup,
            },
        );
        assert!(cache.changed());
        cache.save();
        assert!(!cache.changed());
        let read = Cache::load(&paths);
        assert_eq!(read.entries, cache.entries);
        let mut recordings = read.recordings();
        recordings.sort_by(|x, y| x.0.as_str().cmp(y.0.as_str()));
        assert_eq!(
            recordings,
            [(a.clone(), "ra".to_string()), (d.clone(), "rd".to_string())]
        );
        assert_eq!(read.recording(&d).map(String::as_str), Some("rd"));
        assert_eq!(read.recording(&b), None);
        assert!(!read.due(&a, 10));
        assert!(!read.due(&b, 10));
        assert!(read.due(&c, 10));
        let json = std::fs::read_to_string(paths.musicbrainz()).unwrap();
        assert!(json.contains(r#""result":"unclear""#), "{json}");
        assert!(json.contains(r#""by":"lookup""#), "{json}");
        assert_eq!(json.matches(r#""by""#).count(), 1, "{json}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
