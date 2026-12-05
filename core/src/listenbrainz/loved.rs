//! The songs loved on ListenBrainz, for the hearts in the playlists and the
//! player, and for Browse's LOVED tab.
//!
//! A song is loved if its MusicBrainz recording (`musicbrainz`) is one
//! loved, or else its Spotify ID is one ListenBrainz gives for a loved
//! recording, or else by its artist and title, compared by their letters
//! and digits alone: case, accents, spaces and punctuation are set aside,
//! so "AC/DC" is "ACDC" and "Beyoncé" is "Beyonce", and a remaster ending
//! ("- 2017 Remaster", "(Remastered 2009)") is dropped. Other words stay,
//! so a live version or one featuring someone else is a song of its own,
//! loved or not on its own. The artist is the first credited, as Spotless
//! scrobbles it.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::model::{SongUri, TrackRef};
use crate::playback::engine::TrackInfo;

/// A song loved, as ListenBrainz has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LovedSong {
    pub artist: String,
    pub title: String,
    /// When it was loved, in Unix seconds (0: not known).
    #[serde(default)]
    pub date: u64,
    /// The MusicBrainz recording loved, if ListenBrainz knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mbid: Option<String>,
    /// The Spotify songs that recording is, as ListenBrainz knows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spotify_ids: Vec<String>,
    /// The loves on ListenBrainz this song stands for, to unlove it by:
    /// more than one when the same song was loved as several recordings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loves: Vec<LoveId>,
}

impl LovedSong {
    /// Who and what it is, by which songs are told apart.
    pub fn key(&self) -> String {
        key(&self.artist, &self.title)
    }

    /// The loves to take back to unlove it: those known, or else the one
    /// by its recording.
    pub fn love_ids(&self) -> Vec<LoveId> {
        if !self.loves.is_empty() {
            return self.loves.clone();
        }
        self.mbid
            .iter()
            .map(|mbid| LoveId {
                mbid: Some(mbid.clone()),
                msid: None,
            })
            .collect()
    }

    /// Every recording it was loved as.
    fn mbids(&self) -> impl Iterator<Item = &String> {
        self.mbid
            .iter()
            .chain(self.loves.iter().filter_map(|love| love.mbid.as_ref()))
    }
}

/// One love on ListenBrainz, by what it was given: a MusicBrainz
/// recording, ListenBrainz's own ID for a song sent as playing (its
/// MSID), or both.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LoveId {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mbid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msid: Option<String>,
}

/// A song to love or unlove: where it is, and who and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lovable {
    pub uri: SongUri,
    /// The first credited.
    pub artist: String,
    pub title: String,
    /// The album's name, or empty.
    pub album: String,
}

impl From<&TrackRef> for Lovable {
    fn from(track: &TrackRef) -> Self {
        Self {
            uri: track.uri.clone(),
            artist: track.artists.first().map_or("", |a| a.name.as_str()).into(),
            title: track.title.clone(),
            album: track.album.name.clone(),
        }
    }
}

impl From<&TrackInfo> for Lovable {
    fn from(track: &TrackInfo) -> Self {
        Self {
            uri: track.uri.clone(),
            artist: track.main_artist.clone(),
            title: track.title.clone(),
            album: track.album.clone(),
        }
    }
}

/// The songs loved, each once, by artist and then title as they are
/// compared.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<LovedSong>", into = "Vec<LovedSong>")]
pub struct Loved {
    songs: Vec<LovedSong>,
    keys: HashSet<String>,
    /// Every song's Spotify IDs.
    ids: HashSet<String>,
    /// Every song's recording MBID.
    mbids: HashSet<String>,
    /// Songs' recordings, by the songs' URIs, as MusicBrainz has them:
    /// not loves but what the songs are, so they're kept when the loves
    /// are read again (see [`Self::keep_recordings`]), and not saved with
    /// them.
    recordings: HashMap<SongUri, String>,
}

impl Loved {
    pub fn contains(&self, artist: &str, title: &str) -> bool {
        self.keys.contains(&key(artist, title))
    }

    /// Adds the songs not here yet.
    pub fn add(&mut self, songs: Vec<LovedSong>) {
        for song in songs {
            let key = song.key();
            self.ids.extend(song.spotify_ids.iter().cloned());
            self.mbids.extend(song.mbids().cloned());
            if self.keys.insert(key.clone()) {
                let at = self.place(&key);
                self.songs.insert(at, song);
            } else if let Some(kept) = self.songs.iter_mut().find(|kept| kept.key() == key) {
                merge(kept, song);
            }
        }
    }

    /// Takes these songs out, by who and what they are.
    pub fn remove(&mut self, gone: &[LovedSong]) {
        let gone: HashSet<String> = gone.iter().map(LovedSong::key).collect();
        self.songs.retain(|song| !gone.contains(&song.key()));
        self.keys.clear();
        self.ids.clear();
        self.mbids.clear();
        for song in &self.songs {
            self.keys.insert(song.key());
            self.ids.extend(song.spotify_ids.iter().cloned());
            self.mbids.extend(song.mbids().cloned());
        }
    }

    /// The loved songs `song` is taken for, by which its heart lights: by
    /// its recording, its Spotify ID, or its name.
    pub fn matching(&self, song: &Lovable) -> Vec<LovedSong> {
        let recording = self.recordings.get(&song.uri);
        let id = song.uri.spotify_id();
        let key = key(&song.artist, &song.title);
        self.songs
            .iter()
            .filter(|loved| {
                recording.is_some_and(|mbid| loved.mbids().any(|m| m == mbid))
                    || id.is_some_and(|id| loved.spotify_ids.iter().any(|i| i == id))
                    || loved.key() == key
            })
            .cloned()
            .collect()
    }

    /// The song's recording, as MusicBrainz has it, if learnt.
    pub fn recording(&self, uri: &SongUri) -> Option<&String> {
        self.recordings.get(uri)
    }

    /// Where a song not here goes, by its key.
    fn place(&self, key: &str) -> usize {
        self.songs.partition_point(|song| song.key().as_str() < key)
    }

    /// Learns songs' recordings, by the songs' URIs.
    pub fn add_recordings(&mut self, recordings: Vec<(SongUri, String)>) {
        self.recordings.extend(recordings);
    }

    /// Keeps the recordings `before` had learnt: these loves replace
    /// those.
    pub fn keep_recordings(&mut self, before: &mut Self) {
        self.recordings = std::mem::take(&mut before.recordings);
    }

    /// Whether the song at `uri`, by `artist` first and called `title`, is
    /// loved: by its recording, its Spotify ID, or its name.
    fn is_loved(&self, uri: &SongUri, artist: &str, title: &str) -> bool {
        self.recordings
            .get(uri)
            .is_some_and(|mbid| self.mbids.contains(mbid))
            || uri.spotify_id().is_some_and(|id| self.ids.contains(id))
            || self.contains(artist, title)
    }

    /// A playlist's song.
    pub fn track(&self, track: &TrackRef) -> bool {
        let artist = track.artists.first().map_or("", |a| a.name.as_str());
        self.is_loved(&track.uri, artist, &track.title)
    }

    /// The player's song.
    pub fn playing(&self, track: &TrackInfo) -> bool {
        self.is_loved(&track.uri, &track.main_artist, &track.title)
    }

    /// A song to love or unlove.
    pub fn lovable(&self, song: &Lovable) -> bool {
        self.is_loved(&song.uri, &song.artist, &song.title)
    }

    /// By artist, then title.
    pub fn songs(&self) -> &[LovedSong] {
        &self.songs
    }

    pub fn len(&self) -> usize {
        self.songs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.songs.is_empty()
    }
}

/// Adds the IDs and loves of `same`, the same song, that `kept` doesn't
/// have yet.
fn merge(kept: &mut LovedSong, same: LovedSong) {
    let loves = same.love_ids();
    for id in same.spotify_ids {
        if !kept.spotify_ids.contains(&id) {
            kept.spotify_ids.push(id);
        }
    }
    if kept.loves.is_empty() && !loves.is_empty() {
        kept.loves = kept.love_ids();
    }
    for love in loves {
        if !kept.loves.contains(&love) {
            kept.loves.push(love);
        }
    }
}

impl FromIterator<LovedSong> for Loved {
    fn from_iter<I: IntoIterator<Item = LovedSong>>(songs: I) -> Self {
        let mut loved = Self::default();
        let mut songs: Vec<LovedSong> = songs.into_iter().collect();
        songs.sort_by_cached_key(LovedSong::key);
        for song in songs {
            loved.ids.extend(song.spotify_ids.iter().cloned());
            loved.mbids.extend(song.mbids().cloned());
            let key = song.key();
            if loved.keys.insert(key) {
                loved.songs.push(song);
            } else if let Some(kept) = loved.songs.last_mut() {
                // Sorted: the song it is the same as is the last.
                merge(kept, song);
            }
        }
        loved
    }
}

impl From<Vec<LovedSong>> for Loved {
    fn from(songs: Vec<LovedSong>) -> Self {
        songs.into_iter().collect()
    }
}

impl From<Loved> for Vec<LovedSong> {
    fn from(loved: Loved) -> Self {
        loved.songs
    }
}

/// An artist's or a title's letters and digits, lowercase and without
/// accents: what is left to compare. A name with none is kept whole,
/// lowercase.
pub fn name_key(name: &str) -> String {
    let key: String = name
        .nfkd()
        .filter(|&c| !is_combining_mark(c) && c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if key.is_empty() {
        name.trim().to_lowercase()
    } else {
        key
    }
}

/// A title's key, without a remaster ending: "Heroes - 2017 Remaster" is
/// "Heroes".
pub fn title_key(title: &str) -> String {
    name_key(without_remaster(title))
}

/// The title without its last part, ` - …`, `(…)` or `[…]`, if that part
/// only says it's remastered: a word starting "remaster" (remastered,
/// remasterizado…), and otherwise only years, "digital(ly)" or "version".
/// "- Live / Remastered 2011" or "(Original Mix 2024 Remaster)" stay.
fn without_remaster(title: &str) -> &str {
    let trimmed = title.trim_end();
    let bracketed = [('(', ')'), ('[', ']')].into_iter().find_map(|(open, close)| {
        let inner = trimmed.strip_suffix(close)?;
        let at = inner.rfind(open)?;
        Some((&inner[..at], &inner[at + 1..]))
    });
    let dashed = || {
        let at = trimmed.rfind(" - ")?;
        Some((&trimmed[..at], &trimmed[at + 3..]))
    };
    let Some((rest, part)) = bracketed.or_else(dashed) else {
        return title;
    };
    let words: Vec<String> = part
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(name_key)
        .collect();
    let remaster = words.iter().any(|word| word.starts_with("remaster"));
    let only = words.iter().all(|word| {
        word.starts_with("remaster")
            || word.chars().all(|c| c.is_ascii_digit())
            || ["digital", "digitally", "version"].contains(&word.as_str())
    });
    let rest = rest.trim_end();
    if remaster && only && !rest.is_empty() {
        rest
    } else {
        title
    }
}

fn key(artist: &str, title: &str) -> String {
    format!("{}\u{1f}{}", name_key(artist), title_key(title))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AlbumRef, ArtistRef};

    fn song(artist: &str, title: &str) -> LovedSong {
        LovedSong {
            artist: artist.into(),
            title: title.into(),
            date: 0,
            mbid: None,
            spotify_ids: Vec::new(),
            loves: Vec::new(),
        }
    }

    fn with_ids(artist: &str, title: &str, ids: &[&str]) -> LovedSong {
        LovedSong {
            spotify_ids: ids.iter().map(|id| id.to_string()).collect(),
            ..song(artist, title)
        }
    }

    fn track(id: &str, artist: &str, title: &str) -> TrackRef {
        TrackRef {
            uri: SongUri::spotify(id),
            title: title.into(),
            artists: vec![ArtistRef {
                uri: String::new(),
                name: artist.into(),
                image: None,
            }],
            album: AlbumRef {
                uri: String::new(),
                name: String::new(),
            },
            duration_ms: 0,
            source: None,
            in_album: None,
        }
    }

    #[test]
    fn only_letters_and_digits_count_without_accents() {
        let same = [
            ("Don't Stop Me Now", "Dont Stop Me Now"),
            ("AC/DC", "AC DC"),
            ("Mr. Brightside", "mr brightside"),
            ("Beyoncé", "Beyonce"),
            ("Sigur Rós", "Sigur Ros"),
            ("Ｆｕｌｌ　Ｗｉｄｔｈ", "Full Width"),
        ];
        for (a, b) in same {
            assert_eq!(name_key(a), name_key(b), "{a} / {b}");
        }
        let different = [
            ("Creep", "Creep - Live"),
            ("Get Lucky", "Get Lucky (feat. Pharrell Williams)"),
            ("Simon & Garfunkel", "Simon and Garfunkel"),
            ("Part 2", "Pt. 2"),
        ];
        for (a, b) in different {
            assert_ne!(name_key(a), name_key(b), "{a} / {b}");
        }
        assert_eq!(name_key("Кино"), "кино");
        assert_eq!(name_key(" ... "), "...");
        assert_ne!(name_key("..."), name_key("?"));
    }

    #[test]
    fn remaster_endings_are_dropped() {
        let remasters = [
            "Heroes - 2017 Remaster",
            "Heroes (Remastered 2009)",
            "Heroes - Remasterizado 2007",
            "Heroes - Remastered",
            "Heroes - 2009 Remastered Version",
            "Heroes - Digitally Remastered 1999",
            "Heroes [2011 Remaster]",
            "Heroes (2019 - Remaster)",
            "Héroes - Remasterizada",
        ];
        for title in remasters {
            assert_eq!(title_key(title), "heroes", "{title}");
        }
        let kept = [
            "Heroes - Live / Remastered 2011",
            "Heroes - Radio Edit",
            "Heroes - Acoustic",
            "Heroes (feat. Someone)",
            "Heroes (Original Mix 2024 Remaster)",
            "Heroes - 2017",
            "Remastered",
            "(Remastered)",
        ];
        for title in kept {
            assert_eq!(title_key(title), name_key(title), "{title}");
        }
    }

    #[test]
    fn versions_are_songs_of_their_own() {
        let loved: Loved = [song("Radiohead", "Creep")].into_iter().collect();
        assert!(loved.contains("radiohead", "CREEP"));
        assert!(loved.contains("Radiohead", "Creep - 2008 Remaster"));
        assert!(!loved.contains("Radiohead", "Creep - Live"));
        assert!(!loved.contains("Radio", "headCreep"));
    }

    #[test]
    fn a_spotify_id_loves_the_song_whatever_its_name() {
        let loved: Loved = [with_ids("Daft Punk feat. Pharrell", "Get Lucky", &["abc"])]
            .into_iter()
            .collect();
        assert!(loved.track(&track("abc", "Daft Punk", "Get Lucky - Radio Edit")));
        assert!(!loved.track(&track("xyz", "Daft Punk", "Get Lucky")));
        assert!(loved.track(&track("xyz", "Daft Punk feat. Pharrell", "Get Lucky")));
    }

    #[test]
    fn a_recording_loves_the_song_whatever_its_name_or_id() {
        let mut heroes = song("David Bowie", "Helden");
        heroes.mbid = Some("rec".into());
        let mut loved: Loved = [heroes].into_iter().collect();
        let remaster = track("abc", "David Bowie", "Heroes - 2017 Remaster");
        let other = track("xyz", "David Bowie", "Heroes - Live");
        assert!(!loved.track(&remaster));
        loved.add_recordings(vec![
            (remaster.uri.clone(), "rec".into()),
            (other.uri.clone(), "live".into()),
        ]);
        assert!(loved.track(&remaster));
        assert!(!loved.track(&other));
        // Read again, the loves keep what the songs are.
        let mut again: Loved = [song("David Bowie", "Helden")].into_iter().collect();
        again.add(vec![LovedSong {
            mbid: Some("rec".into()),
            ..song("Bowie", "Heroes (other)")
        }]);
        again.keep_recordings(&mut loved);
        assert!(again.track(&remaster));
    }

    #[test]
    fn they_go_by_artist_then_title_once_each() {
        let mut loved: Loved = [song("Björk", "2"), song("Abba", "1")]
            .into_iter()
            .collect();
        loved.add(vec![
            song("björk", "1"),
            song("The Cure", "1"),
            song("Bjork", "2"),
            song("B-52's", "1"),
        ]);
        let songs: Vec<(&str, &str)> = loved
            .songs()
            .iter()
            .map(|s| (s.artist.as_str(), s.title.as_str()))
            .collect();
        assert_eq!(
            songs,
            [
                ("Abba", "1"),
                ("B-52's", "1"),
                ("björk", "1"),
                ("Björk", "2"),
                ("The Cure", "1"),
            ]
        );
    }

    #[test]
    fn the_same_song_twice_keeps_the_ids_of_both() {
        let mut loved: Loved = [
            with_ids("A", "Song", &["1"]),
            with_ids("a", "Song - Remastered", &["2"]),
        ]
        .into_iter()
        .collect();
        assert_eq!(loved.len(), 1);
        assert_eq!(loved.songs()[0].spotify_ids, ["1", "2"]);
        loved.add(vec![with_ids("A", "song", &["3", "1"])]);
        assert_eq!(loved.songs()[0].spotify_ids, ["1", "2", "3"]);
        assert!(loved.track(&track("3", "Other", "Other")));
    }

    fn love(mbid: Option<&str>, msid: Option<&str>) -> LoveId {
        LoveId {
            mbid: mbid.map(String::from),
            msid: msid.map(String::from),
        }
    }

    #[test]
    fn the_same_song_loved_twice_is_unloved_by_both_loves() {
        let heroes = LovedSong {
            mbid: Some("a".into()),
            loves: vec![love(Some("a"), None)],
            ..song("David Bowie", "Heroes")
        };
        let remaster = LovedSong {
            loves: vec![love(None, Some("s"))],
            ..song("David Bowie", "Heroes - 2017 Remaster")
        };
        let loved: Loved = [heroes, remaster].into_iter().collect();
        assert_eq!(loved.len(), 1);
        assert_eq!(
            loved.songs()[0].love_ids(),
            [love(Some("a"), None), love(None, Some("s"))]
        );
        // Kept from before loves were, by its recording alone.
        let old = LovedSong {
            mbid: Some("b".into()),
            ..song("A", "1")
        };
        assert_eq!(old.love_ids(), [love(Some("b"), None)]);
        assert!(song("A", "1").love_ids().is_empty());
    }

    #[test]
    fn a_song_matches_the_loves_its_heart_lights_by_and_they_go() {
        let mut by_recording = song("Someone", "Else");
        by_recording.mbid = Some("rec".into());
        let mut loved: Loved = [
            song("Radiohead", "Creep"),
            by_recording,
            with_ids("X", "Y", &["abc"]),
            song("Other", "Song"),
        ]
        .into_iter()
        .collect();
        let creep = track("abc", "Radiohead", "Creep - 2008 Remaster");
        loved.add_recordings(vec![(creep.uri.clone(), "rec".into())]);
        let lovable = Lovable::from(&creep);
        let mut found: Vec<String> = loved
            .matching(&lovable)
            .iter()
            .map(|s| s.title.clone())
            .collect();
        found.sort();
        assert_eq!(found, ["Creep", "Else", "Y"]);
        assert!(loved.lovable(&lovable));
        loved.remove(&loved.matching(&lovable));
        assert!(!loved.lovable(&lovable));
        assert_eq!(loved.len(), 1);
        assert!(loved.contains("Other", "Song"));
    }

    #[test]
    fn it_is_kept_as_its_songs() {
        let loved: Loved = [song("A", "1"), with_ids("B", "2", &["x"])]
            .into_iter()
            .collect();
        let json = serde_json::to_string(&loved).unwrap();
        let read = serde_json::from_str::<Loved>(&json).unwrap();
        assert_eq!(read, loved);
        assert!(read.contains("b", "2"));
        assert!(read.track(&track("x", "C", "3")));
    }
}
