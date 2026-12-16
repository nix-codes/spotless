//! All the playlists, never none, and the ID counters.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::playlist::{Entry, EntryId, Playlist, PlaylistId, TrackRef};

/// The name of the playlist a library starts with, and of the one that
/// takes the last one's place.
const DEFAULT_NAME: &str = "Default";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Library {
    playlists: Vec<Playlist>,
    next_entry_id: u64,
    next_playlist_id: u64,
    /// The synced playlists this device had before they were moved to
    /// playlists on Spotify on all devices (see `Link::moved`), by URI:
    /// one closed here then stays closed as another device moves it.
    #[serde(
        default,
        rename = "synced_seen",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub synced_before: Vec<String>,
    /// The metadata playlists of the [spotless-sync] folder this device
    /// has known, by URI: the playlist of one not among them opens as a
    /// tab; one closed here stays closed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub everywhere_seen: Vec<String>,
}

impl Default for Library {
    fn default() -> Self {
        Self::new()
    }
}

impl Library {
    pub fn new() -> Self {
        Self {
            playlists: vec![Playlist::new(PlaylistId::DEFAULT, DEFAULT_NAME)],
            next_entry_id: 1,
            next_playlist_id: 1,
            synced_before: Vec::new(),
            everywhere_seen: Vec::new(),
        }
    }

    /// Restores the invariants of a library read from disk: there's a
    /// playlist, IDs are unique and the counters are past every ID in use.
    pub fn repair(&mut self) {
        let mut seen = HashSet::new();
        self.playlists.retain(|list| seen.insert(list.id));
        if self.playlists.is_empty() {
            self.playlists
                .push(Playlist::new(PlaylistId::DEFAULT, DEFAULT_NAME));
        }
        // An entry ID in two playlists is kept in the first only.
        let mut entries = HashSet::new();
        for list in &mut self.playlists {
            list.repair();
            let duplicates: Vec<EntryId> = list
                .entries()
                .iter()
                .map(|entry| entry.id)
                .filter(|&id| !entries.insert(id))
                .collect();
            list.remove(&duplicates);
            list.repair();
        }
        let max_entry = entries.iter().map(|id| id.0).max().unwrap_or(0);
        self.next_entry_id = self.next_entry_id.max(max_entry + 1);
        let max_list = self
            .playlists
            .iter()
            .map(|list| list.id.0)
            .max()
            .unwrap_or(0);
        self.next_playlist_id = self.next_playlist_id.max(max_list + 1);
    }

    /// In tab order. Never empty.
    pub fn playlists(&self) -> &[Playlist] {
        &self.playlists
    }

    /// The first tab's playlist, for want of another.
    pub fn first(&self) -> PlaylistId {
        self.playlists[0].id
    }

    pub fn get(&self, id: PlaylistId) -> Option<&Playlist> {
        self.playlists.iter().find(|list| list.id == id)
    }

    pub fn playlists_mut(&mut self) -> impl Iterator<Item = &mut Playlist> {
        self.playlists.iter_mut()
    }

    pub fn get_mut(&mut self, id: PlaylistId) -> Option<&mut Playlist> {
        self.playlists.iter_mut().find(|list| list.id == id)
    }

    /// Wraps a track in an entry with a new ID.
    pub fn entry(&mut self, track: TrackRef) -> Entry {
        let id = EntryId(self.next_entry_id);
        self.next_entry_id += 1;
        Entry {
            id,
            track,
            item: None,
        }
    }

    /// The playlist synced with this Spotify playlist, by URI.
    pub fn synced(&self, uri: &str) -> Option<&Playlist> {
        self.playlists
            .iter()
            .find(|list| list.sync.as_ref().is_some_and(|link| link.uri == uri))
    }

    /// The playlist on all devices whose metadata playlist this is, by URI.
    pub fn by_meta(&self, meta: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|list| {
            (list.sync.as_ref()).is_some_and(|link| link.meta_uri() == Some(meta))
        })
    }

    /// Adds a playlist as the last tab.
    pub fn create(&mut self, name: impl Into<String>) -> PlaylistId {
        let id = PlaylistId(self.next_playlist_id);
        self.next_playlist_id += 1;
        self.playlists.push(Playlist::new(id, name));
        id
    }

    /// Copies a playlist into a new, plain one right after it, named
    /// "… (copy)" (see [`Playlist::copy`]). None if there's no such
    /// playlist.
    pub fn duplicate(&mut self, id: PlaylistId) -> Option<PlaylistId> {
        let at = self.playlists.iter().position(|list| list.id == id)?;
        let original = &self.playlists[at];
        let tracks: Vec<TrackRef> = (original.entries().iter())
            .map(|entry| entry.track.clone())
            .collect();
        let name = self.copy_name(&original.name);
        let entries = tracks.into_iter().map(|track| self.entry(track)).collect();
        let copy_id = PlaylistId(self.next_playlist_id);
        self.next_playlist_id += 1;
        let copy = self.playlists[at].copy(copy_id, name, entries);
        self.playlists.insert(at + 1, copy);
        Some(copy_id)
    }

    /// A copy's name no playlist has yet: "Mix (copy)", "Mix (copy 2)"…
    fn copy_name(&self, name: &str) -> String {
        std::iter::once(format!("{name} (copy)"))
            .chain((2..).map(|n| format!("{name} (copy {n})")))
            .find(|copy| self.playlists.iter().all(|list| list.name != *copy))
            .unwrap_or_default()
    }

    /// Deletes a playlist. The last one leaves a new, empty Default in
    /// its place, with an ID of its own.
    pub fn delete(&mut self, id: PlaylistId) -> bool {
        let Some(at) = self.playlists.iter().position(|list| list.id == id) else {
            return false;
        };
        self.playlists.remove(at);
        if self.playlists.is_empty() {
            self.create(DEFAULT_NAME);
        }
        true
    }

    /// Renames a playlist. A blank name is refused.
    pub fn rename(&mut self, id: PlaylistId, name: &str) -> bool {
        let name = name.trim();
        match self.get_mut(id) {
            Some(list) if !name.is_empty() => {
                list.name = name.to_string();
                true
            }
            _ => false,
        }
    }

    /// Moves a playlist's tab to `index` (clamped), counted after it is
    /// taken out.
    pub fn move_playlist(&mut self, id: PlaylistId, index: usize) {
        let Some(from) = self.playlists.iter().position(|list| list.id == id) else {
            return;
        };
        let list = self.playlists.remove(from);
        let index = index.min(self.playlists.len());
        self.playlists.insert(index, list);
    }

    /// A name no playlist has yet: "Playlist 2", "Playlist 3"…
    pub fn fresh_name(&self) -> String {
        (2..)
            .map(|n| format!("Playlist {n}"))
            .find(|name| self.playlists.iter().all(|list| list.name != *name))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::playlist::tests::entry;

    #[test]
    fn the_last_playlist_deleted_leaves_a_new_default() {
        let mut library = Library::new();
        assert_eq!(library.playlists()[0].id, PlaylistId::DEFAULT);
        let mix = library.create("Mix");
        assert!(library.delete(PlaylistId::DEFAULT));
        assert!(!library.delete(PlaylistId::DEFAULT));
        assert_eq!(library.first(), mix);
        assert!(library.delete(mix));
        let [fresh] = library.playlists() else {
            panic!("one playlist");
        };
        assert_eq!(fresh.name, "Default");
        assert!(fresh.is_empty());
        assert!(fresh.id != mix && fresh.id != PlaylistId::DEFAULT);
    }

    #[test]
    fn repair_restores_a_playlist_and_counters() {
        let mut library = Library::new();
        let mix = library.create("Mix");
        let list = library.get_mut(mix).unwrap();
        list.append(vec![entry(40), entry(40), entry(41)]);
        library.playlists.retain(|list| list.id == mix);
        library.next_entry_id = 1;
        library.repair();
        assert_eq!(library.first(), mix);
        assert_eq!(library.get(mix).unwrap().len(), 2);
        assert_eq!(library.entry(entry(0).track).id, EntryId(42));
        library.playlists.clear();
        library.repair();
        assert_eq!(library.playlists()[0].name, "Default");
    }

    #[test]
    fn playlists_rename_and_move() {
        let mut library = Library::new();
        let a = library.create(library.fresh_name());
        let b = library.create(library.fresh_name());
        assert_eq!(library.get(b).unwrap().name, "Playlist 3");
        assert!(!library.rename(a, "  "));
        assert!(library.rename(a, " Mix "));
        assert_eq!(library.get(a).unwrap().name, "Mix");
        library.move_playlist(b, 0);
        let order: Vec<_> = library.playlists().iter().map(|l| l.id).collect();
        assert_eq!(order, [b, PlaylistId::DEFAULT, a]);
        library.move_playlist(b, 99);
        assert_eq!(library.playlists().last().unwrap().id, b);
    }

    #[test]
    fn ids_are_never_reused() {
        let mut library = Library::new();
        let track = entry(0).track;
        let a = library.entry(track.clone());
        let b = library.entry(track);
        assert_ne!(a.id, b.id);
        let mix = library.create("Mix");
        library.delete(mix);
        assert_ne!(library.create("Mix"), mix);
    }
}
