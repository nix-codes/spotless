//! A playlist and its cursor.
//!
//! Songs are never consumed: the cursor moves over them. The cursor and the
//! play-next marks hold entry IDs, so they follow their songs through
//! inserts, moves and removals.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

mod order;

pub(crate) use order::Snapshot;
pub use order::{Order, SortHeaders};

use super::song::SongUri;
use super::sync::{Doing, Here, ItemId, Link, Position};

/// Unique for the app's lifetime and persisted, so the same song added twice
/// is two entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntryId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PlaylistId(pub u64);

impl PlaylistId {
    /// The playlist a new library starts with.
    pub const DEFAULT: Self = Self(0);
    /// The Spotify tab's, which shows the account's queue: no playlist of
    /// the library has it.
    pub const SPOTIFY: Self = Self(u64::MAX);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistRef {
    pub uri: String,
    pub name: String,
    /// The artist's picture's URL, about 300 px, where the catalog gave one
    /// (never for a song's artists).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumRef {
    pub uri: String,
    pub name: String,
}

impl ArtistRef {
    /// An artist with no page anywhere, as a MEGA song's: told apart by
    /// its name alone (`name:artist:<name>`).
    pub fn by_name(name: &str) -> Self {
        let name = plain_name(name);
        Self {
            uri: format!("name:artist:{name}"),
            name,
            image: None,
        }
    }
}

impl AlbumRef {
    /// An album with no page anywhere, told apart by its name and its
    /// album artist's (`name:album:<artist>/<album>`), so that every
    /// "Greatest Hits" isn't one album. No name: no album.
    pub fn by_name(artist: &str, name: &str) -> Self {
        let name = plain_name(name);
        let uri = match name.is_empty() {
            true => String::new(),
            false => format!("name:album:{}/{name}", plain_name(artist)),
        };
        Self { uri, name }
    }
}

/// A name changed as little as can be to tell it apart: Unicode NFC, its
/// ends trimmed, runs of spaces made one. Its case and accents stay.
fn plain_name(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let name: String = name.nfc().collect();
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where songs were added from: an album, a Spotify playlist, Liked
/// Songs or an artist, by URI, with its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub uri: String,
    pub name: String,
}

impl Source {
    pub fn album(album: &AlbumRef) -> Self {
        Self {
            uri: album.uri.clone(),
            name: album.name.clone(),
        }
    }
}

/// Enough to draw a row without asking Spotify.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackRef {
    pub uri: SongUri,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: AlbumRef,
    pub duration_ms: u32,
    /// Where it was added from, which it keeps when copied or moved to
    /// another playlist. None for a song added on its own, as from a
    /// search, or added before Spotless kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// Its place in its album. None for a song saved before Spotless kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_album: Option<AlbumPlace>,
}

/// What a song's file says of it, once it's opened: a MEGA song's tags
/// and its real length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDetails {
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: u32,
}

impl TrackRef {
    /// Fills in what the song lacked from its file: its artists and album
    /// where it had none, its length where it was wrong. What it had
    /// (as a MEGA folder's M3U gave it) stays. Whether anything changed.
    pub fn fill_from(&mut self, file: &FileDetails) -> bool {
        let before = self.clone();
        if self.artists.is_empty() {
            self.artists = (file.artists.iter())
                .filter(|name| !name.trim().is_empty())
                .map(|name| ArtistRef::by_name(name))
                .collect();
        }
        if self.album.name.is_empty() {
            let artist = self.artists.first().map_or("", |artist| artist.name.as_str());
            self.album = AlbumRef::by_name(artist, &file.album);
        }
        if file.duration_ms > 0 {
            self.duration_ms = file.duration_ms;
        }
        *self != before
    }
}

/// A song's place in its album, which a sort goes by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumPlace {
    /// The album's release date: "YYYY-MM-DD", the first of the month or
    /// year where Spotify doesn't know the day.
    pub date: Option<String>,
    pub disc: u32,
    pub number: u32,
}

/// These songs, as added from `source`.
pub fn from_source(tracks: Vec<TrackRef>, source: &Source) -> Vec<TrackRef> {
    tracks
        .into_iter()
        .map(|track| TrackRef {
            source: Some(source.clone()),
            ..track
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: EntryId,
    pub track: TrackRef,
    /// In a synced playlist, the song's ID in its Spotify playlist: None
    /// until Spotify has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) item: Option<ItemId>,
}

/// A run of songs the list shows together. Two or more in a row from one
/// source, or one group of the last sort, are a `header` run, under a
/// header with its name. The songs between those, each alone there, make
/// one plain run, set off from the header run before it by a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub start: usize,
    pub len: usize,
    pub header: bool,
}

/// Invariant: unless `detached`, the cursor is set exactly when the
/// playlist has entries.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Playlist {
    pub id: PlaylistId,
    pub name: String,
    entries: Vec<Entry>,
    cursor: Option<EntryId>,
    /// The cursor's song was removed. The cursor already stands on the song
    /// that followed it (`None` if it was the last), so the next step plays
    /// the cursor instead of moving past it. Not saved: after a restart the
    /// cursor is simply on that song.
    #[serde(skip)]
    detached: bool,
    /// Where to resume the cursor's song, in ms.
    pub resume_ms: u32,
    /// The Q marks, in the order they play.
    #[serde(default)]
    play_next: Vec<EntryId>,
    /// Kept on Spotify too, in this playlist: synced, or opened as a tab
    /// (saved as `sync` or `spotify`, by its kind).
    #[serde(flatten, with = "link_key")]
    pub(crate) sync: Option<Link>,
    /// What the last sort left its songs grouped by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sorted: Option<SortHeaders>,
    /// Its headers are switched off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    headers_off: bool,
}

/// A playlist's link, saved under `spotify`: a Spotless older than
/// playlists on Spotify, not knowing the key, keeps the tab as a plain one.
/// One saved by such a Spotless under `sync` (a synced playlist) is read
/// moved ([`Link::moved`]).
mod link_key {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::model::sync::Link;

    #[derive(Serialize)]
    enum Saving<'a> {
        #[serde(rename = "spotify")]
        Opened(&'a Link),
    }

    #[derive(Deserialize)]
    enum Saved {
        #[serde(rename = "sync")]
        Synced(Link),
        #[serde(rename = "spotify")]
        Opened(Link),
    }

    pub fn serialize<S: Serializer>(link: &Option<Link>, serializer: S) -> Result<S::Ok, S::Error> {
        link.as_ref().map(Saving::Opened).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Link>, D::Error> {
        Ok(Option::<Saved>::deserialize(deserializer)?.map(|saved| match saved {
            Saved::Synced(link) => link.moved(),
            Saved::Opened(link) => link,
        }))
    }
}

impl Playlist {
    pub fn new(id: PlaylistId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            entries: Vec::new(),
            cursor: None,
            detached: false,
            resume_ms: 0,
            play_next: Vec::new(),
            sync: None,
            sorted: None,
            headers_off: false,
        }
    }

    /// A plain copy under a new ID and name, with `entries` (its songs, in
    /// its order, with IDs of their own): its headers go with it, not its
    /// cursor's place, Q marks or sync.
    pub(super) fn copy(&self, id: PlaylistId, name: String, entries: Vec<Entry>) -> Self {
        let mut copy = Self::new(id, name);
        copy.sorted = self.sorted;
        copy.headers_off = self.headers_off;
        copy.append(entries);
        copy
    }

    /// Restores the invariants of a playlist read from disk: unique
    /// entries, a cursor on one of them, marks only on its entries.
    pub(super) fn repair(&mut self) {
        let mut seen = HashSet::new();
        self.entries.retain(|entry| seen.insert(entry.id));
        self.detached = false;
        if self.cursor.is_none_or(|cursor| !seen.contains(&cursor)) {
            self.reset_cursor();
        }
        let mut marked = HashSet::new();
        self.play_next
            .retain(|id| seen.contains(id) && marked.insert(*id));
        // Put on Spotify as the app closed, its playlist never known here:
        // it stays local.
        if (self.sync.as_ref()).is_some_and(|link| link.uri.is_empty()) {
            self.sync = None;
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// It's kept the same as a Spotify playlist, opened from it or put
    /// there.
    pub fn on_spotify(&self) -> bool {
        self.sync.is_some()
    }

    /// On all the account's devices: whether its metadata playlist is made
    /// yet (None: not on them).
    pub fn everywhere(&self) -> Option<bool> {
        let link = self.sync.as_ref()?;
        link.meta.as_ref().map(|meta| !meta.is_empty())
    }

    /// On Spotify, its playlist made there (not still being put there).
    pub fn on_spotify_made(&self) -> bool {
        self.on_spotify() && self.sync.as_ref().is_some_and(|link| !link.uri.is_empty())
    }

    /// It's someone else's Spotify playlist, opened as a tab: its songs
    /// and name can't be changed here (its Q marks and headers can).
    pub fn read_only(&self) -> bool {
        self.sync.as_ref().is_some_and(|link| link.followed)
    }

    /// The Spotify playlist it's synced with, by URI, once made.
    #[cfg(feature = "probes")]
    pub fn synced_uri(&self) -> Option<&str> {
        self.sync
            .as_ref()
            .map(|link| link.uri.as_str())
            .filter(|uri| !uri.is_empty())
    }

    /// Its metadata playlist, by URI, once on all devices.
    #[cfg(feature = "probes")]
    pub fn meta_uri(&self) -> Option<&str> {
        self.sync.as_ref()?.meta_uri()
    }

    /// Every song has been sent to its Spotify playlist.
    #[cfg(feature = "probes")]
    pub fn all_sent(&self) -> bool {
        self.entries().iter().all(|entry| entry.item.is_some())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn index_of(&self, id: EntryId) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    pub fn get(&self, id: EntryId) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn first(&self) -> Option<EntryId> {
        self.entries.first().map(|entry| entry.id)
    }

    pub fn cursor(&self) -> Option<EntryId> {
        self.cursor
    }

    pub fn detached(&self) -> bool {
        self.detached
    }

    /// Puts the cursor on `id` at the start of the song.
    pub fn set_cursor(&mut self, id: EntryId) -> bool {
        if self.index_of(id).is_none() {
            return false;
        }
        self.cursor = Some(id);
        self.detached = false;
        self.resume_ms = 0;
        true
    }

    /// Back to the first song, as at the end of the list.
    pub fn reset_cursor(&mut self) {
        self.cursor = self.first();
        self.detached = false;
        self.resume_ms = 0;
    }

    /// Moves a detached cursor without attaching it: shuffle's successor
    /// replaces the one that follows in the list.
    pub(super) fn detach_to(&mut self, id: Option<EntryId>) {
        debug_assert!(self.detached);
        self.cursor = id;
    }

    pub fn play_next(&self) -> &[EntryId] {
        &self.play_next
    }

    /// The 1-based number of `id`'s Q mark, if it has one.
    pub fn mark_number(&self, id: EntryId) -> Option<usize> {
        self.play_next.iter().position(|&m| m == id).map(|i| i + 1)
    }

    /// Adds a Q mark at the back, or removes the one `id` has.
    pub fn toggle_mark(&mut self, id: EntryId) {
        if let Some(i) = self.play_next.iter().position(|&m| m == id) {
            self.play_next.remove(i);
        } else if self.index_of(id).is_some() {
            self.play_next.push(id);
        }
    }

    pub fn unmark(&mut self, id: EntryId) {
        self.play_next.retain(|&m| m != id);
    }

    pub fn clear_marks(&mut self) {
        self.play_next.clear();
    }

    pub fn append(&mut self, entries: Vec<Entry>) {
        self.insert(self.entries.len(), entries);
    }

    /// Inserts `entries` before the entry at `index` (clamped to the end).
    pub fn insert(&mut self, index: usize, entries: Vec<Entry>) {
        let Some(first) = entries.first().map(|entry| entry.id) else {
            return;
        };
        let index = index.min(self.entries.len());
        let at_end = index == self.entries.len();
        self.entries.splice(index..index, entries);
        // An empty list gets a cursor. A removed last song is followed by
        // what is added after it.
        if self.cursor.is_none() && (!self.detached || at_end) {
            self.cursor = Some(first);
        }
    }

    /// Removes the entries with these IDs. A removed cursor moves to the
    /// next surviving entry and detaches.
    pub fn remove(&mut self, ids: &[EntryId]) {
        let ids: HashSet<EntryId> = ids.iter().copied().collect();
        if let Some(cursor) = self.cursor.filter(|cursor| ids.contains(cursor)) {
            let after = self.index_of(cursor).map_or(0, |i| i + 1);
            self.cursor = self.entries[after..]
                .iter()
                .map(|entry| entry.id)
                .find(|id| !ids.contains(id));
            self.detached = true;
            self.resume_ms = 0;
        }
        self.entries.retain(|entry| !ids.contains(&entry.id));
        self.play_next.retain(|id| !ids.contains(id));
        if self.entries.is_empty() {
            self.cursor = None;
            self.detached = false;
        }
    }

    /// Moves the entries with these IDs, keeping their order, to just before
    /// the entry now at `index` (clamped to the end).
    pub fn move_to(&mut self, ids: &[EntryId], index: usize) {
        let ids: HashSet<EntryId> = ids.iter().copied().collect();
        let anchor = self
            .entries
            .iter()
            .skip(index)
            .map(|entry| entry.id)
            .find(|id| !ids.contains(id));
        let (moved, kept): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(|entry| ids.contains(&entry.id));
        self.entries = kept;
        let at = anchor
            .and_then(|anchor| self.index_of(anchor))
            .unwrap_or(self.entries.len());
        self.entries.splice(at..at, moved);
    }
}

/// Synced playlists' part.
impl Playlist {
    /// Each song by entry, with its Spotify ID if it has one.
    pub(crate) fn sync_rows(&self) -> Vec<(EntryId, Option<ItemId>)> {
        self.entries
            .iter()
            .map(|entry| (entry.id, entry.item.clone()))
            .collect()
    }

    /// Gives songs their Spotify IDs.
    pub(crate) fn set_items(&mut self, items: &[(EntryId, ItemId)]) {
        for (id, item) in items {
            if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == *id) {
                entry.item = Some(item.clone());
            }
        }
    }

    /// Fills in every entry of the song at `uri` from its file (see
    /// `TrackRef::fill_from`). Whether any changed.
    pub fn fill_song(&mut self, uri: &SongUri, file: &FileDetails) -> bool {
        let mut changed = false;
        for entry in self.entries.iter_mut().filter(|entry| entry.track.uri == *uri) {
            changed |= entry.track.fill_from(file);
        }
        changed
    }

    /// Takes the Spotify IDs off, as the playlist stops being synced.
    pub fn clear_items(&mut self) {
        for entry in &mut self.entries {
            entry.item = None;
        }
    }

    /// Where it is on this device, `doing` this, `at_ms` into its song. None
    /// while its song isn't on Spotify yet.
    pub(crate) fn here(&self, doing: Doing, at_ms: u32) -> Option<Here> {
        let song = match self.cursor {
            Some(cursor) => Some(self.get(cursor)?.item.clone()?),
            None => None,
        };
        Some(Here {
            song,
            doing,
            resume_s: match doing {
                Doing::Stopped => 0,
                _ => at_ms / 1_000,
            },
        })
    }

    /// Goes to `position`'s song, if it's here: paused where it is at
    /// `now`, or stopped. The Q marks here stay as they are.
    pub(crate) fn set_position(&mut self, position: &Position, now: u64) {
        let found = self
            .entries
            .iter()
            .find(|entry| entry.item.is_some() && entry.item == position.song)
            .map(|entry| (entry.id, entry.track.duration_ms));
        if let Some((cursor, duration_ms)) = found {
            self.cursor = Some(cursor);
            self.detached = false;
            self.resume_ms = position.place_ms(now, duration_ms);
        }
    }

    /// Takes these songs, in this order, in place of the ones it has, as
    /// another device changed them. A song gone moves the cursor as
    /// [`Playlist::remove`] does.
    pub fn replace_entries(&mut self, entries: Vec<Entry>) {
        let kept: HashSet<EntryId> = entries.iter().map(|entry| entry.id).collect();
        let gone: Vec<EntryId> = self
            .entries
            .iter()
            .map(|entry| entry.id)
            .filter(|id| !kept.contains(id))
            .collect();
        self.remove(&gone);
        self.entries = entries;
        if self.cursor.is_none() && !self.detached {
            self.cursor = self.first();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn entry(id: u64) -> Entry {
        Entry {
            id: EntryId(id),
            track: TrackRef {
                uri: format!("spotify:track:{id}").into(),
                title: format!("Song {id}"),
                artists: vec![],
                album: AlbumRef {
                    uri: String::new(),
                    name: String::new(),
                },
                duration_ms: 180_000,
                in_album: None,
                source: None,
            },
            item: None,
        }
    }

    /// A playlist with entries 1..=n.
    pub fn list(n: u64) -> Playlist {
        let mut list = Playlist::new(PlaylistId(1), "Test");
        list.append((1..=n).map(entry).collect());
        list
    }

    pub fn ids(list: &Playlist) -> Vec<u64> {
        list.entries().iter().map(|entry| entry.id.0).collect()
    }

    #[test]
    fn a_link_is_saved_under_the_spotify_key() {
        let mut list = list(1);
        let saved = serde_json::to_value(&list).unwrap();
        assert!(saved.get("sync").is_none() && saved.get("spotify").is_none());
        assert_eq!(serde_json::from_value::<Playlist>(saved).unwrap().sync, None);

        list.sync = Some(Link::opened(
            "spotify:playlist:b".into(),
            "B".into(),
            "me".into(),
        ));
        let saved = serde_json::to_value(&list).unwrap();
        assert_eq!(saved["spotify"]["uri"], "spotify:playlist:b");
        assert!(saved.get("sync").is_none());
        let read: Playlist = serde_json::from_value(saved).unwrap();
        assert_eq!(read.sync, list.sync);
        assert!(saved_read_only(&list).is_none());

        // Someone else's: read-only once read again.
        list.sync.as_mut().unwrap().followed = true;
        assert_eq!(saved_read_only(&list), Some(true));
        let read: Playlist = serde_json::from_value(serde_json::to_value(&list).unwrap()).unwrap();
        assert!(read.read_only());
    }

    #[test]
    fn a_synced_playlist_is_read_moved_to_one_on_spotify_on_all_devices() {
        // As a Spotless before playlists on Spotify saved it.
        let mut saved = serde_json::to_value(list(2)).unwrap();
        saved["sync"] = serde_json::json!({
            "uri": "spotify:playlist:a",
            "name": "Test",
            "revision": "0a",
            "base": ["01", "02"],
            "position": {"song": "02", "resume_s": 0, "saved_at": 7, "marks": []},
            "account": "me",
        });
        let read: Playlist = serde_json::from_value(saved).unwrap();
        let link = read.sync.as_ref().unwrap();
        assert_eq!(link.uri, "spotify:playlist:a");
        assert_eq!((link.name.as_str(), link.revision.as_str()), ("Test", "0a"));
        assert_eq!(link.base, [ItemId("01".into()), ItemId("02".into())]);
        assert_eq!(link.account, "me");
        // Its metadata playlist waits to be made, the position to be
        // written there.
        assert_eq!(link.meta.as_deref(), Some(""));
        assert_eq!(link.position, None);
        assert!(read.on_spotify() && !read.read_only());
        assert_eq!(read.everywhere(), Some(false));
        // Saved again under the new key.
        let saved = serde_json::to_value(&read).unwrap();
        assert!(saved.get("sync").is_none());
        assert_eq!(saved["spotify"]["meta"], "");
    }

    fn saved_read_only(list: &Playlist) -> Option<bool> {
        serde_json::to_value(list).unwrap()["spotify"]["followed"].as_bool()
    }

    #[test]
    fn songs_from_one_source_get_a_run_whatever_their_albums() {
        let mut list = Playlist::new(PlaylistId(1), "Test");
        let late = Source {
            uri: "spotify:playlist:late".into(),
            name: "Late Trains".into(),
        };
        let on = |id, album: &str, source: Option<&Source>| {
            let mut entry = entry(id);
            entry.track.album.uri = album.to_string();
            entry.track.album.name = album.to_uppercase();
            entry.track.source = source.cloned();
            entry
        };
        let a = Source {
            uri: "a".into(),
            name: "A".into(),
        };
        list.append(vec![
            on(1, "x", Some(&late)),
            on(2, "y", Some(&late)),
            on(3, "z", Some(&late)),
            on(4, "a", Some(&a)),
            on(5, "a", Some(&a)),
            on(6, "a", None),
            on(7, "a", None),
        ]);
        let run = |start, len, header| Run { start, len, header };
        let runs = list.song_runs();
        assert_eq!(runs, [run(0, 3, true), run(3, 2, true), run(5, 2, false)]);
        assert_eq!(
            list.song_heading(runs[0]),
            ("Late Trains".into(), Some("Spotify playlist".into()))
        );
    }

    #[test]
    fn an_empty_list_gets_a_cursor_on_its_first_song() {
        let mut list = Playlist::new(PlaylistId(1), "Test");
        assert_eq!(list.cursor(), None);
        list.append(vec![entry(1), entry(2)]);
        assert_eq!(list.cursor(), Some(EntryId(1)));
        list.insert(0, vec![entry(3)]);
        assert_eq!(list.cursor(), Some(EntryId(1)), "an insert keeps it");
    }

    #[test]
    fn a_removed_cursor_moves_to_the_next_survivor() {
        let mut list = list(5);
        list.set_cursor(EntryId(2));
        list.remove(&[EntryId(2), EntryId(3)]);
        assert_eq!(list.cursor(), Some(EntryId(4)));
        assert!(list.detached());
        assert_eq!(ids(&list), [1, 4, 5]);
    }

    #[test]
    fn a_removed_last_cursor_is_followed_by_what_is_appended() {
        let mut list = list(3);
        list.set_cursor(EntryId(3));
        list.remove(&[EntryId(3)]);
        assert_eq!(list.cursor(), None);
        list.insert(0, vec![entry(7)]);
        assert_eq!(list.cursor(), None, "not added after it");
        list.append(vec![entry(8)]);
        assert_eq!(list.cursor(), Some(EntryId(8)));
    }

    #[test]
    fn removing_everything_clears_the_cursor() {
        let mut list = list(2);
        list.remove(&[EntryId(1), EntryId(2)]);
        assert_eq!(list.cursor(), None);
        assert!(!list.detached());
    }

    #[test]
    fn marks_are_numbered_toggled_and_pruned() {
        let mut list = list(4);
        list.toggle_mark(EntryId(3));
        list.toggle_mark(EntryId(1));
        list.toggle_mark(EntryId(9));
        assert_eq!(list.mark_number(EntryId(1)), Some(2));
        list.toggle_mark(EntryId(3));
        assert_eq!(list.mark_number(EntryId(1)), Some(1));
        list.remove(&[EntryId(1)]);
        assert!(list.play_next().is_empty());
    }

    #[test]
    fn moves_keep_order_and_follow_the_anchor() {
        let mut list = list(6);
        list.set_cursor(EntryId(2));
        list.move_to(&[EntryId(5), EntryId(2)], 1);
        assert_eq!(ids(&list), [1, 2, 5, 3, 4, 6]);
        list.move_to(&[EntryId(1)], 99);
        assert_eq!(ids(&list), [2, 5, 3, 4, 6, 1]);
        // Down by one: before the entry two below.
        list.move_to(&[EntryId(3)], 4);
        assert_eq!(ids(&list), [2, 5, 4, 3, 6, 1]);
        assert_eq!(list.cursor(), Some(EntryId(2)));
    }

    #[test]
    fn names_tell_apart_with_their_case_and_accents_kept() {
        let decomposed = "Metro\u{301}poli";
        assert_eq!(ArtistRef::by_name(&format!("  {decomposed}  ")).uri, "name:artist:Metrópoli");
        assert_eq!(ArtistRef::by_name("The   Band").name, "The Band");
        assert_ne!(ArtistRef::by_name("the band"), ArtistRef::by_name("The Band"));
        assert_eq!(AlbumRef::by_name("A", "Greatest Hits").uri, "name:album:A/Greatest Hits");
        assert_ne!(AlbumRef::by_name("A", "Hits"), AlbumRef::by_name("B", "Hits"));
        assert_eq!(AlbumRef::by_name("A", " ").uri, "");
    }

    #[test]
    fn a_files_details_fill_in_only_what_the_song_lacked() {
        let mut track = entry(1).track;
        track.artists.clear();
        track.album = AlbumRef::by_name("", "");
        let file = FileDetails {
            artists: vec!["Someone".into(), "Other".into()],
            album: "Ciudad".into(),
            duration_ms: 0,
        };
        assert!(track.fill_from(&file));
        assert_eq!(track.artists, [ArtistRef::by_name("Someone"), ArtistRef::by_name("Other")]);
        assert_eq!(track.album, AlbumRef::by_name("Someone", "Ciudad"));
        let length = track.duration_ms;
        assert!(!track.fill_from(&file), "filled once, nothing more changes");
        assert_eq!(track.duration_ms, length, "no length from the file: kept");
    }
}
