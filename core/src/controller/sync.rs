//! The controller's part in synced playlists (see `model::sync`): when
//! each is sent, what comes back, and the Spotless folder's playlists
//! found on Spotify.
//!
//! A synced playlist's changes are sent once they rest, as they're saved,
//! a sync at a time per playlist. Its position, the song alone, is
//! written once a song has played a few seconds (skipping through songs
//! writes only the one stopped at), as it's paused or stopped, and as the
//! app is left; never when it's the song written last.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::Controller;
use crate::action::{PlaylistsAction, SyncAction};
use crate::backend::{Command, SessionState};
use crate::model::sync::{EPOCH, ItemId, Link, LinkKind, Position, merge};
use crate::model::{AlbumRef, Entry, EntryId, PlaylistId, TrackRef};
use crate::playback::engine::Status;
use crate::spotify::synced::{Changed, Done, Folder, Job};

/// While a synced playlist plays, its position is written once it has
/// stayed the same this long.
pub(super) const SETTLE: Duration = Duration::from_secs(10);

/// How a synced playlist stands, for its tab's mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStatus {
    UpToDate,
    /// Changes wait to be sent, as Spotless is offline or sending them.
    Waiting,
    /// Spotify refused them, for this reason.
    Failed(String),
}

/// What the controller keeps of each synced playlist while it runs.
#[derive(Debug, Default)]
pub(super) struct Syncing {
    /// A sync was sent and hasn't answered.
    in_flight: bool,
    /// Another is due once it does.
    again: bool,
    /// A position not written yet as it plays, and since when it's been
    /// the one.
    pub(super) moved: Option<(Position, Instant)>,
}

/// A tab opened from the account's playlists, made local as its playlist
/// was deleted from Browse: tied again should UNDO put it back.
#[derive(Debug)]
pub(super) struct Unlinked {
    list: PlaylistId,
    link: Link,
    /// Its songs' Spotify IDs then.
    items: Vec<(EntryId, ItemId)>,
}

impl Controller {
    /// Syncs a playlist or stops, and opens the Spotless folder's.
    pub(super) fn apply_sync(&mut self, action: SyncAction) {
        match action {
            SyncAction::SetSync(list, on) => self.set_sync(list, on, false),
            SyncAction::ReplaceSynced(list) => self.set_sync(list, true, true),
            SyncAction::DismissSyncNameTaken => self.state.sync_name_taken = None,
            SyncAction::OpenSynced(uri, name) => self.open_synced(uri, name),
            SyncAction::OpenAsTab(uri, name) => self.open_as_tab(uri, name),
            SyncAction::RemoveFromSpotify(id) => self.remove_tab_from_spotify(id),
            SyncAction::SetEverywhere(id, on) => self.set_everywhere(id, on),
            SyncAction::PutOnSpotify(id) => self.put_on_spotify(id),
        }
    }

    /// Sends the synced playlists' changes, and their positions when due.
    /// `leaving`: the app closes or goes to the background, so positions
    /// are written whatever plays.
    pub(super) fn sync_all(&mut self, leaving: bool) {
        for id in self.synced_ids() {
            self.sync_if_due(id, leaving, false);
        }
    }

    fn synced_ids(&self) -> Vec<PlaylistId> {
        self.state
            .library
            .playlists()
            .iter()
            .filter(|list| list.sync.is_some())
            .map(|list| list.id)
            .collect()
    }

    /// Sends playlist `id`'s changes, if it has any, or whatever it has
    /// with `force` (Spotify's side may have changed).
    pub(super) fn sync_if_due(&mut self, id: PlaylistId, leaving: bool, force: bool) {
        let position = self.position_due(id, leaving);
        let Some(list) = self.state.library.get(id) else {
            return;
        };
        let Some(link) = &list.sync else {
            return;
        };
        // Still being made.
        if link.uri.is_empty() {
            return;
        }
        let songs_changed = list
            .entries()
            .iter()
            .map(|entry| entry.item.as_ref())
            .ne(link.base.iter().map(Some));
        let renamed = list.name != link.name;
        if !(force || songs_changed || renamed || position.is_some()) {
            return;
        }
        if songs_changed || renamed {
            self.state.sync.insert(id, SyncStatus::Waiting);
        }
        if !matches!(self.state.session, SessionState::Ready { .. }) {
            self.state.sync.insert(id, SyncStatus::Waiting);
            return;
        }
        let syncing = self.syncing.entry(id).or_default();
        if syncing.in_flight {
            syncing.again = true;
            return;
        }
        syncing.in_flight = true;
        // Someone else's sends nothing: none of its songs is new here.
        let followed = link.followed;
        let job = Job {
            uri: link.uri.clone(),
            base: link.base.clone(),
            local: (list.entries().iter())
                .filter(|entry| !followed || entry.item.is_some())
                .map(|entry| (entry.id, entry.item.clone(), entry.track.uri.to_string()))
                .collect(),
            rename: (renamed && !followed).then(|| list.name.clone()),
            position,
            meta: link.meta_uri().map(String::from),
        };
        self.send(Command::Sync { list: id, job });
    }

    /// Writes the positions that have played long enough to be due.
    /// Returns how long until the next one is.
    pub(super) fn settle_tick(&mut self) -> Option<Duration> {
        let mut due = Vec::new();
        let mut wait: Option<Duration> = None;
        for (&id, syncing) in &self.syncing {
            let Some((_, since)) = &syncing.moved else {
                continue;
            };
            match SETTLE.checked_sub(since.elapsed()) {
                Some(left) if !left.is_zero() => {
                    wait = Some(wait.map_or(left, |wait| wait.min(left)));
                }
                _ => due.push(id),
            }
        }
        for id in due {
            self.sync_if_due(id, false, false);
        }
        wait
    }

    /// Playlist `id`'s position, if it's to be written now.
    fn position_due(&mut self, id: PlaylistId, leaving: bool) -> Option<Position> {
        // Kept again below only while it waits to be written.
        let moved = self
            .syncing
            .get_mut(&id)
            .and_then(|syncing| syncing.moved.take());
        let list = self.state.library.get(id)?;
        let link = list.sync.as_ref()?;
        if !link.keeps_position() {
            return None;
        }
        // Not before Spotify's has been read: until then it isn't where
        // the playlist is up to, but where an empty tab is.
        if link.revision.is_empty() {
            return None;
        }
        let position = list.position(saved_now())?;
        if link
            .position
            .as_ref()
            .is_some_and(|known| known.same_song(&position))
        {
            return None;
        }
        // A song still loading, as it's skipped to, waits as one playing.
        let playing = self.state.transport.playing_list() == Some(id)
            && matches!(self.state.player.status, Status::Playing | Status::Loading);
        if leaving || !playing {
            return Some(position);
        }
        let since = match moved {
            Some((waiting, since)) if waiting.same_song(&position) => since,
            _ => Instant::now(),
        };
        if since.elapsed() >= SETTLE {
            return Some(position);
        }
        self.syncing.entry(id).or_default().moved = Some((position, since));
        None
    }

    /// Takes in a sync's answer: the songs as Spotify has them now, with
    /// this device's changes made since, and Spotify's position if newer.
    pub(super) fn synced(&mut self, id: PlaylistId, result: Result<Done, String>) {
        let syncing = self.syncing.entry(id).or_default();
        syncing.in_flight = false;
        let again = std::mem::take(&mut syncing.again);
        let done = match result {
            Ok(done) => done,
            Err(error) => {
                let status = if matches!(self.state.session, SessionState::Ready { .. }) {
                    SyncStatus::Failed(error)
                } else {
                    SyncStatus::Waiting
                };
                self.state.sync.insert(id, status);
                return;
            }
        };
        let state = &mut self.state;
        let playing_here = state.transport.playing_list() == Some(id);
        let library = &mut state.library;
        let Some(list) = library.get_mut(id) else {
            return;
        };
        if list.sync.is_none() {
            return;
        }

        // The songs sent get their IDs; what was sent is what this
        // device's changes since are told from.
        let given: Vec<(EntryId, ItemId)> = done
            .sent
            .iter()
            .filter_map(|(entry, item)| Some((*entry, item.clone()?)))
            .collect();
        list.set_items(&given);
        let base: Vec<ItemId> = done
            .sent
            .iter()
            .filter_map(|(_, item)| item.clone())
            .collect();
        let remote: Vec<ItemId> = done
            .remote
            .songs
            .iter()
            .map(|(item, _)| item.clone())
            .collect();
        let merged = merge(&base, &list.sync_rows(), &remote);
        let mut by_item: HashMap<ItemId, Entry> = list
            .entries()
            .iter()
            .filter_map(|entry| Some((entry.item.clone()?, entry.clone())))
            .collect();
        let by_id: HashMap<EntryId, Entry> = list
            .entries()
            .iter()
            .map(|entry| (entry.id, entry.clone()))
            .collect();
        let mut tracks: HashMap<ItemId, Option<TrackRef>> = done.tracks.into_iter().collect();
        let uris: HashMap<&ItemId, &str> = done
            .remote
            .songs
            .iter()
            .map(|(item, uri)| (item, uri.as_str()))
            .collect();
        let mut arrived: Vec<(ItemId, TrackRef)> = Vec::new();
        let slots: Vec<Result<Entry, ItemId>> = merged
            .iter()
            .filter_map(|slot| match slot {
                crate::model::sync::Slot::Item(item) => Some(match by_item.remove(item) {
                    Some(entry) => Ok(entry),
                    None => {
                        let track = tracks
                            .remove(item)
                            .flatten()
                            .unwrap_or_else(|| unavailable(uris.get(item).copied().unwrap_or("")));
                        arrived.push((item.clone(), track));
                        Err(item.clone())
                    }
                }),
                crate::model::sync::Slot::New(entry) => by_id.get(entry).cloned().map(Ok),
            })
            .collect();
        let mut new_entries: HashMap<ItemId, Entry> = arrived
            .into_iter()
            .map(|(item, track)| {
                let mut entry = library.entry(track);
                entry.item = Some(item.clone());
                (item, entry)
            })
            .collect();
        let entries: Vec<Entry> = slots
            .into_iter()
            .filter_map(|slot| match slot {
                Ok(entry) => Some(entry),
                Err(item) => new_entries.remove(&item),
            })
            .collect();
        let Some(list) = library.get_mut(id) else {
            return;
        };
        list.replace_entries(entries);

        // Its name: Spotify's, unless renamed here since it was sent.
        let link = list.sync.get_or_insert_with(Link::default);
        let renamed_here = list.name != link.name;
        if !renamed_here && !done.remote.name.is_empty() {
            list.name = done.remote.name.clone();
        }
        let link = list.sync.get_or_insert_with(Link::default);
        link.name = done.remote.name.clone();
        // Whose it is, as Spotify says: one opened by itself on another
        // device's word isn't known until read.
        if link.kind == LinkKind::Opened && !done.remote.owner.is_empty() {
            link.followed = done.remote.owner != link.account;
        }
        link.base = remote;
        link.revision = ItemId::from_bytes(&done.remote.revision).0;

        // The position: Spotify's, if newer, unless it plays here.
        if let Some(theirs) = done.position.filter(|_| link.keeps_position()) {
            let newer = link
                .position
                .as_ref()
                .is_none_or(|known| theirs.saved_at > known.saved_at);
            if newer {
                link.position = Some(theirs.clone());
                // Even at the same song: it shows stopped, not paused
                // where it was here.
                if !playing_here {
                    list.set_position(&theirs);
                }
            }
        }

        let requests = state.transport.edited(&mut state.library, id);
        self.carry_out(requests);
        self.state.sync.insert(id, SyncStatus::UpToDate);
        self.sync_if_due(id, false, again);
    }

    /// Spotify told of a playlist's change: a synced one's is read, unless
    /// it's the revision Spotless has; one's metadata playlist's (its
    /// position, on all devices), it's read.
    pub(super) fn playlist_changed(&mut self, changed: Changed) {
        if let Some(list) = self.state.library.by_meta(&changed.uri) {
            let id = list.id;
            return self.sync_if_due(id, false, true);
        }
        let revision = ItemId::from_bytes(&changed.revision).0;
        let Some(list) = self.state.library.synced(&changed.uri) else {
            return;
        };
        if list
            .sync
            .as_ref()
            .is_some_and(|link| link.revision != revision)
        {
            let id = list.id;
            self.sync_if_due(id, false, true);
        }
    }

    /// Signed in, or the account's list of playlists changed: reads the
    /// Spotless folder, for playlists new to this device or deleted, then
    /// catches up with every synced playlist; and the [spotless-sync]
    /// folder, for those on all devices.
    pub(super) fn sync_on_connect(&mut self) {
        self.read_meta_folder();
        let linked = (self.state.library.playlists().iter())
            .filter_map(|list| list.sync.as_ref())
            .filter(|link| link.kind == LinkKind::Synced && !link.uri.is_empty())
            .map(|link| link.uri.clone())
            .collect();
        self.send(Command::SyncFolder { linked });
    }

    /// Reconnected: as signed in, if any playlist is synced.
    pub(super) fn sync_on_reconnect(&mut self) {
        if !self.synced_ids().is_empty() {
            self.sync_on_connect();
        }
    }

    /// Takes in the Spotless folder's playlists: one this device never had
    /// opens, and one Spotify says was deleted (sync stopped or deleted on
    /// another device) is taken away. Not being in the folder alone takes
    /// nothing away: only Spotify's word, for the account it was seen in.
    pub(super) fn sync_folder_read(&mut self, result: Result<Folder, String>) {
        let Folder {
            lists: folder,
            deleted,
        } = match result {
            Ok(folder) => folder,
            Err(error) => {
                log::warn!("unable to read the Spotless folder: {error}");
                return self.sync_caught_up();
            }
        };
        let SessionState::Ready { user } = &self.state.session else {
            return;
        };
        let user = user.clone();
        for uri in deleted {
            let Some(list) = self.state.library.synced(&uri) else {
                continue;
            };
            if list.sync.as_ref().is_none_or(|link| link.account != user) {
                continue;
            }
            let (id, name) = (list.id, list.name.clone());
            // Should it come back (put back with UNDO), it opens again.
            self.state.library.synced_seen.retain(|seen| *seen != uri);
            self.apply(PlaylistsAction::ClosePlaylist(id));
            self.state.notice = Some(format!(
                "“{name}” stopped being synced or was deleted on another device, so it's gone from here too."
            ));
        }
        // One being made here may be in the folder before it's known here.
        let making = (self.state.library.playlists().iter())
            .filter_map(|list| list.sync.as_ref())
            .any(|link| link.kind == LinkKind::Synced && link.uri.is_empty());
        for (uri, name) in folder.iter().filter(|_| !making) {
            let library = &self.state.library;
            if library.synced(uri).is_none() && !library.synced_seen.contains(uri) {
                self.open_synced(uri.clone(), name.clone());
            }
        }
        // In this account's folder, it's this account's.
        let seen: Vec<PlaylistId> = (self.state.library.playlists().iter())
            .filter(|list| {
                list.sync.as_ref().is_some_and(|link| {
                    link.account != user && folder.iter().any(|(uri, _)| *uri == link.uri)
                })
            })
            .map(|list| list.id)
            .collect();
        for id in seen {
            if let Some(link) = self.state.library.get_mut(id).and_then(|l| l.sync.as_mut()) {
                link.account = user.clone();
                self.mark_unsaved();
            }
        }
        self.sync_caught_up();
    }

    /// Reads every synced playlist again, for what changed meanwhile.
    fn sync_caught_up(&mut self) {
        for id in self.synced_ids() {
            self.sync_if_due(id, false, true);
        }
    }

    /// Opens a playlist of the Spotless folder as a synced tab, last.
    pub(super) fn open_synced(&mut self, uri: String, name: String) {
        if let Some(list) = self.state.library.synced(&uri) {
            self.state.viewed = list.id;
            return;
        }
        let library = &mut self.state.library;
        let id = library.create(name.clone());
        if !library.synced_seen.contains(&uri) {
            library.synced_seen.push(uri.clone());
        }
        if let Some(list) = library.get_mut(id) {
            list.sync = Some(Link {
                uri,
                name,
                ..Link::default()
            });
        }
        self.state.sync.insert(id, SyncStatus::Waiting);
        self.state.viewed = id;
        self.mark_unsaved();
        self.sync_if_due(id, false, true);
    }

    /// Opens one of the account's Spotify playlists as a tab, last, kept
    /// the same as it both ways; or shows it if it's open. One of the
    /// Spotless folder's opens synced, as it always did. One it follows
    /// opens read-only: it takes Spotify's changes, and makes none.
    pub(super) fn open_as_tab(&mut self, uri: String, name: String) {
        if let Some(list) = self.state.library.synced(&uri) {
            self.state.viewed = list.id;
            return;
        }
        if self.state.library.synced_seen.contains(&uri) {
            return self.open_synced(uri, name);
        }
        if !uri.starts_with("spotify:playlist:") {
            return;
        }
        let SessionState::Ready { user } = &self.state.session else {
            self.state.error = Some("Sign in to open a Spotify playlist as a tab.".into());
            return;
        };
        let followed = (self.state.browse.spotify_playlist(&uri))
            .is_some_and(|playlist| playlist.owner.is_some());
        let link = Link {
            followed,
            ..Link::opened(uri, name.clone(), user.clone())
        };
        let library = &mut self.state.library;
        let id = library.create(name);
        if let Some(list) = library.get_mut(id) {
            list.sync = Some(link);
        }
        self.state.sync.insert(id, SyncStatus::Waiting);
        self.state.viewed = id;
        self.mark_unsaved();
        self.sync_if_due(id, false, true);
    }

    /// Deletes the Spotify playlist of tab `id`, opened from the account's
    /// playlists, as YOUR SPOTIFY does, or unfollows it if it's someone
    /// else's: the tab stays, as a local one, and UNDO puts the playlist
    /// back and ties it again. Only the account that opened it does.
    fn remove_tab_from_spotify(&mut self, id: PlaylistId) {
        let Some(list) = self.state.library.get(id) else {
            return;
        };
        // Still being put on Spotify: nothing there yet.
        let Some(link) = (list.sync.as_ref())
            .filter(|link| link.kind == LinkKind::Opened && !link.uri.is_empty())
        else {
            return;
        };
        let name = list.name.clone();
        let uri = link.uri.clone();
        let followed = link.followed;
        let SessionState::Ready { user } = &self.state.session else {
            self.state.error = Some(match followed {
                true => "Sign in to unfollow a playlist.".into(),
                false => "Sign in to remove a playlist from Spotify.".into(),
            });
            return;
        };
        if *user != link.account {
            let what = if followed { "unfollow" } else { "remove" };
            self.state.error = Some(format!(
                "“{name}” is on another account's Spotify: sign in to it to {what} it."
            ));
            return;
        }
        if self.state.browse.unlistable(&uri) {
            return self.unlist_spotify_playlist(uri);
        }
        self.send(Command::UnlistSpotifyPlaylist {
            playlist: uri,
            notice: match followed {
                true => opened_unfollowed(&name),
                false => opened_deleted(&name),
            },
            name,
        });
    }

    /// Spotify says playlist `id`'s playlist doesn't exist: a tab opened
    /// from the account's playlists stays, as a local one. A synced one
    /// waits for the Spotless folder's word, as always.
    pub(super) fn sync_gone(&mut self, id: PlaylistId) {
        let syncing = self.syncing.entry(id).or_default();
        syncing.in_flight = false;
        syncing.again = false;
        let Some(link) = self.state.library.get(id).and_then(|list| list.sync.as_ref()) else {
            return;
        };
        let theirs = matches!(&self.state.session, SessionState::Ready { user } if *user == link.account);
        if link.kind != LinkKind::Opened || !theirs {
            let error = "Spotify says there's no such playlist.".to_string();
            self.state.sync.insert(id, SyncStatus::Failed(error));
            return;
        }
        let name = self.state.library.get(id).map(|list| list.name.clone());
        self.take_off_everywhere(id);
        self.unsync(id);
        self.state.notice = Some(format!(
            "“{}” was deleted on Spotify, so it's only here now.",
            name.unwrap_or_default()
        ));
    }

    /// Playlist `id`, opened from the account's playlists, stays here as
    /// it is, its playlist deleted from Browse: kept to tie it again
    /// should UNDO put the playlist back.
    pub(super) fn unlink_opened(&mut self, id: PlaylistId) {
        let Some(list) = self.state.library.get(id) else {
            return;
        };
        let Some(link) = list.sync.clone() else {
            return;
        };
        let items = (list.entries().iter())
            .filter_map(|entry| Some((entry.id, entry.item.clone()?)))
            .collect();
        self.take_off_everywhere(id);
        self.unsync(id);
        self.unlinked = Some(Unlinked {
            list: id,
            link,
            items,
        });
    }

    /// Playlist `uri` was put back (UNDO): the tab made local as it was
    /// deleted is tied to it again, if it's still there, not opened again
    /// meanwhile, and has only Spotify's songs.
    pub(super) fn relink(&mut self, uri: &str) {
        let Some(unlinked) = self.unlinked.take_if(|unlinked| unlinked.link.uri == uri) else {
            return;
        };
        let library = &mut self.state.library;
        if library.synced(uri).is_some() {
            return;
        }
        let Some(list) = library.get_mut(unlinked.list) else {
            return;
        };
        let others = (list.entries().iter()).any(|entry| !entry.track.uri.is_spotify());
        if list.sync.is_some() || others {
            return;
        }
        list.set_items(&unlinked.items);
        let everywhere = unlinked.link.meta.is_some();
        list.sync = Some(Link {
            meta: None,
            ..unlinked.link
        });
        let id = unlinked.list;
        self.state.sync.insert(id, SyncStatus::Waiting);
        self.mark_unsaved();
        self.sync_if_due(id, false, true);
        // Its metadata playlist went with it: made again.
        if everywhere {
            self.set_everywhere(id, true);
        }
    }

    /// The songs of `tracks` playlist `id` takes, and how many it leaves
    /// out: a synced playlist takes only Spotify's songs, as Spotify does.
    /// Says why when it takes none.
    pub(super) fn takes_songs(
        &mut self,
        id: PlaylistId,
        tracks: Vec<TrackRef>,
    ) -> (Vec<TrackRef>, usize) {
        let Some(list) = self.state.library.get(id) else {
            return (tracks, 0);
        };
        if list.read_only() {
            let count = tracks.len();
            self.refuse_read_only(id);
            return (Vec::new(), count);
        }
        if list.sync.is_none() {
            return (tracks, 0);
        }
        let count = tracks.len();
        let taken: Vec<_> = tracks
            .into_iter()
            .filter(|track| track.uri.is_spotify())
            .collect();
        if taken.is_empty() && count > 0 {
            let kept = match list.sync.as_ref().map(|link| link.kind) {
                Some(LinkKind::Opened) => "is on Spotify",
                _ => "is synced with Spotify",
            };
            self.state.error = Some(format!(
                "{} {kept}, which takes only its own songs.",
                list.name
            ));
        }
        let left_out = count - taken.len();
        (taken, left_out)
    }

    /// Whether playlist `id` takes `track`.
    pub(super) fn takes_song(&self, id: PlaylistId, track: &TrackRef) -> bool {
        self.state
            .library
            .get(id)
            .is_none_or(|list| list.sync.is_none() || track.uri.is_spotify() && !list.read_only())
    }

    /// Whether playlist `id` is someone else's, its songs and name not to
    /// be changed: if so, says to Duplicate it to change it.
    pub(super) fn refuse_read_only(&mut self, id: PlaylistId) -> bool {
        let Some(list) = self.state.library.get(id).filter(|list| list.read_only()) else {
            return false;
        };
        self.state.error = Some(format!(
            "“{}” is someone else's playlist: Duplicate it to change it.",
            list.name
        ));
        true
    }

    /// Starts syncing playlist `id`, or stops. Started, it makes no
    /// playlist when the Spotless folder has one by its name, unless told
    /// to `replace` it.
    pub(super) fn set_sync(&mut self, id: PlaylistId, on: bool, replace: bool) {
        self.state.sync_name_taken = None;
        let Some(list) = self.state.library.get(id) else {
            return;
        };
        if on == list.sync.is_some() {
            return;
        }
        // Not one of Spotless's own to delete: only closing it is.
        if list.sync.as_ref().is_some_and(|link| !link.keeps_position()) {
            return;
        }
        let signed_in = matches!(self.state.session, SessionState::Ready { .. });
        if !on {
            // Its Spotify playlist is deleted, so that must be possible now.
            if !signed_in {
                self.state.error = Some("Sign in to stop syncing a playlist.".into());
                return;
            }
            let name = list.name.clone();
            let uri = list.sync.as_ref().map(|link| link.uri.clone());
            self.unsync(id);
            match uri.filter(|uri| !uri.is_empty()) {
                Some(uri) => {
                    self.desynced.insert(uri.clone());
                    self.send(Command::UnlistSpotifyPlaylist {
                        playlist: uri,
                        name: name.clone(),
                        notice: format!(
                            "{name} isn't synced any more: it's gone from Spotify, and only here."
                        ),
                    });
                }
                // Not made on Spotify yet: nothing to delete there.
                None => {
                    self.state.notice = Some(format!("{name} isn't synced any more."));
                }
            }
            return;
        }
        if !signed_in {
            self.state.error = Some("Sign in to sync a playlist.".into());
            return;
        }
        let others = (list.entries().iter())
            .filter(|entry| !entry.track.uri.is_spotify())
            .count();
        if others > 0 {
            let songs = match others {
                1 => "a song".to_string(),
                n => format!("{n} songs"),
            };
            self.state.error = Some(format!(
                "{} has {songs} not from Spotify, so it can't be synced: Spotify takes only its own songs.",
                list.name
            ));
            return;
        }
        let name = list.name.clone();
        if let Some(list) = self.state.library.get_mut(id) {
            // Made on Spotify first: the URI follows.
            list.sync = Some(Link::default());
        }
        self.state.sync.insert(id, SyncStatus::Waiting);
        self.mark_unsaved();
        self.send(Command::CreateSynced {
            list: id,
            name,
            replace,
        });
    }

    /// Playlist `id` wasn't synced: the Spotless folder has one by its
    /// name. The user is asked what to do.
    pub(super) fn sync_name_taken(&mut self, id: PlaylistId) {
        let Some(list) = self.state.library.get_mut(id) else {
            return;
        };
        list.sync = None;
        self.state.sync.remove(&id);
        self.state.sync_name_taken = Some(id);
    }

    /// Playlist `id`'s Spotify playlist was made, or not.
    pub(super) fn sync_created(&mut self, id: PlaylistId, result: Result<String, String>) {
        let library = &mut self.state.library;
        let Some(list) = library.get_mut(id) else {
            return;
        };
        match result {
            // Sync was turned off meanwhile: it goes again.
            Ok(uri) if list.sync.is_none() => {
                let name = list.name.clone();
                self.desynced.insert(uri.clone());
                self.send(Command::UnlistSpotifyPlaylist {
                    playlist: uri,
                    notice: format!("{name} isn't synced any more."),
                    name,
                });
            }
            Ok(uri) => {
                let account = match &self.state.session {
                    SessionState::Ready { user } => user.clone(),
                    _ => String::new(),
                };
                list.sync = Some(Link {
                    uri: uri.clone(),
                    // Sent as a rename would be, should it change meanwhile.
                    name: list.name.clone(),
                    account,
                    ..Link::default()
                });
                library.synced_seen.push(uri);
                self.state.notice = Some("Synced: it's the same on your other devices.".into());
                self.mark_unsaved();
                self.sync_if_due(id, false, true);
            }
            Err(error) => {
                list.sync = None;
                self.state.sync.remove(&id);
                self.state.error = Some(format!("Couldn't sync the playlist: {error}"));
            }
        }
    }

    /// Puts local tab `id` on Spotify: a new private playlist, first in the
    /// account's list, which the tab is then kept the same as, as if
    /// opened from it. Only a tab of Spotify songs, as Spotify takes only
    /// its own.
    fn put_on_spotify(&mut self, id: PlaylistId) {
        let Some(list) = self.state.library.get(id) else {
            return;
        };
        if list.sync.is_some() {
            return;
        }
        let SessionState::Ready { user } = &self.state.session else {
            self.state.error = Some("Sign in to put a playlist on Spotify.".into());
            return;
        };
        let others = (list.entries().iter())
            .filter(|entry| !entry.track.uri.is_spotify())
            .count();
        if others > 0 {
            let songs = match others {
                1 => "a song".to_string(),
                n => format!("{n} songs"),
            };
            self.state.error = Some(format!(
                "“{}” has {songs} not from Spotify, so it can't be put there: Spotify takes only its own songs.",
                list.name
            ));
            return;
        }
        let name = list.name.clone();
        // Made on Spotify first: the URI follows. Never saved without it.
        let link = Link::opened(String::new(), name.clone(), user.clone());
        if let Some(list) = self.state.library.get_mut(id) {
            list.sync = Some(link);
        }
        self.state.sync.insert(id, SyncStatus::Waiting);
        self.mark_unsaved();
        self.send(Command::PutOnSpotify { list: id, name });
    }

    /// Tab `id`'s Spotify playlist was made, or not: its songs follow.
    pub(super) fn put_on_spotify_done(&mut self, id: PlaylistId, result: Result<String, String>) {
        let making = (self.state.library.get(id))
            .and_then(|list| list.sync.as_ref())
            .is_some_and(|link| link.kind == LinkKind::Opened && link.uri.is_empty());
        match result {
            Ok(uri) if making => {
                let Some(list) = self.state.library.get_mut(id) else {
                    return;
                };
                let name = list.name.clone();
                if let Some(link) = list.sync.as_mut() {
                    link.uri = uri;
                    // Sent as a rename would be, should it change meanwhile.
                    link.name = name.clone();
                }
                self.state.notice =
                    Some(format!("“{name}” is on Spotify now: kept the same both ways."));
                self.mark_unsaved();
                self.sync_if_due(id, false, true);
            }
            // Closed meanwhile: the empty playlist stays on Spotify, harmless.
            Ok(uri) => log::info!("a playlist put on Spotify was closed first: {uri}"),
            Err(error) => {
                if making && let Some(list) = self.state.library.get_mut(id) {
                    list.sync = None;
                    self.state.sync.remove(&id);
                    self.mark_unsaved();
                }
                self.state.error = Some(format!("Couldn't put the playlist on Spotify: {error}"));
            }
        }
    }

    /// Waits, at most `most`, for the syncs sent to answer: as the app
    /// closes, so that what [`Controller::save`] sent arrives.
    pub fn wait_for_syncs(&mut self, most: Duration) {
        let until = Instant::now() + most;
        while self.syncing.values().any(|syncing| syncing.in_flight) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            self.receive();
        }
    }

    /// Playlist `id` stays here as it is, not synced.
    pub(super) fn unsync(&mut self, id: PlaylistId) {
        if let Some(list) = self.state.library.get_mut(id) {
            list.sync = None;
            list.clear_items();
        }
        self.syncing.remove(&id);
        self.state.sync.remove(&id);
        self.mark_unsaved();
    }
}

/// Seconds since [`EPOCH`], as a position is saved at.
fn saved_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs())
        .saturating_sub(EPOCH)
}

/// A song Spotify doesn't know any more, kept so that it isn't taken out
/// of the other devices' lists.
fn unavailable(uri: &str) -> TrackRef {
    TrackRef {
        uri: uri.into(),
        title: "Unavailable song".into(),
        artists: Vec::new(),
        album: AlbumRef {
            uri: String::new(),
            name: String::new(),
        },
        duration_ms: 0,
        source: None,
        in_album: None,
    }
}

/// What deleting the playlist of a tab opened from it says.
pub(super) fn opened_deleted(name: &str) -> String {
    format!("Deleted “{name}” on Spotify: its tab stays, only here.")
}

/// What unfollowing the playlist of a tab opened from it says.
pub(super) fn opened_unfollowed(name: &str) -> String {
    format!("Unfollowed “{name}”: its tab stays, only here.")
}
