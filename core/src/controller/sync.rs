//! The controller's part in playlists on Spotify (see `model::sync`):
//! when each is sent, and what comes back.
//!
//! A playlist's changes are sent once they rest, as they're saved, a sync
//! at a time per playlist. On all devices, its position, the song alone,
//! is written once a song has played a few seconds (skipping through
//! songs writes only the one stopped at), as it's paused or stopped, and
//! as the app is left; never when it's the song written last. Another
//! device's newer position moves it, unless it plays here; paused here,
//! it stops at the other device's song.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::Controller;
use crate::action::SyncAction;
use crate::backend::{Command, SessionState};
use crate::model::sync::{EPOCH, ItemId, Link, Position, merge};
use crate::model::{AlbumRef, Entry, EntryId, Playlist, PlaylistId, TrackRef};
use crate::playback::engine::Status;
use crate::spotify::synced::{Changed, Done, Job};

/// While a playlist on all devices plays, its position is written once it has
/// stayed the same this long.
pub(super) const SETTLE: Duration = Duration::from_secs(10);

/// How a playlist on Spotify stands, for its tab's mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStatus {
    UpToDate,
    /// Changes wait to be sent, as Spotless is offline or sending them.
    Waiting,
    /// Spotify refused them, for this reason.
    Failed(String),
}

/// What the controller keeps of each playlist on Spotify while it runs.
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
    /// Opens a Spotify playlist as a tab, puts one on Spotify or all
    /// devices, or takes it off.
    pub(super) fn apply_sync(&mut self, action: SyncAction) {
        match action {
            SyncAction::OpenAsTab(uri, name) => self.open_as_tab(uri, name),
            SyncAction::RemoveFromSpotify(id) => self.remove_tab_from_spotify(id),
            SyncAction::SetEverywhere(id, on) => self.set_everywhere(id, on),
            SyncAction::PutOnSpotify(id) => self.put_on_spotify(id),
        }
    }

    /// Sends the changes of the playlists on Spotify, and their positions
    /// when due.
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
        let paused_here = playing_here && state.player.status == Status::Paused;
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
        if !done.remote.owner.is_empty() && !link.account.is_empty() {
            link.followed = done.remote.owner != link.account;
        }
        link.base = remote;
        link.revision = ItemId::from_bytes(&done.remote.revision).0;

        // The position: Spotify's, if newer, unless it plays here. Paused
        // here on another song, it stops there: another device has moved
        // on since.
        let mut stop_at = None;
        if let Some(theirs) = done.position.filter(|_| link.keeps_position()) {
            let newer = link
                .position
                .as_ref()
                .is_none_or(|known| theirs.saved_at > known.saved_at);
            if newer {
                link.position = Some(theirs.clone());
                if !playing_here {
                    // Even at the same song: it shows stopped, not paused
                    // where it was here.
                    list.set_position(&theirs);
                } else if paused_here && moves(list, &theirs) {
                    stop_at = Some(theirs);
                }
            }
        }

        let mut requests = Vec::new();
        if let Some(theirs) = stop_at {
            requests = state.transport.stop(&mut state.library);
            if let Some(list) = state.library.get_mut(id) {
                list.set_position(&theirs);
            }
        }
        requests.extend(state.transport.edited(&mut state.library, id));
        self.carry_out(requests);
        self.state.sync.insert(id, SyncStatus::UpToDate);
        self.sync_if_due(id, false, again);
    }

    /// Spotify told of a playlist's change: one on Spotify is read, unless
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
    /// [spotless-sync] folder, for those on all devices, then catches up
    /// with every playlist on Spotify.
    pub(super) fn sync_on_connect(&mut self) {
        self.claim_moved();
        self.read_meta_folder();
        self.sync_caught_up();
    }

    /// Reconnected: as signed in, if any playlist is on Spotify.
    pub(super) fn sync_on_reconnect(&mut self) {
        if !self.synced_ids().is_empty() {
            self.sync_on_connect();
        }
    }

    /// A synced playlist moved with no account known (see `Link::moved`)
    /// is the account signed in's: it was in that account's Spotless
    /// folder, which only a signed-in device read.
    fn claim_moved(&mut self) {
        let SessionState::Ready { user } = &self.state.session else {
            return;
        };
        let user = user.clone();
        let mut claimed = false;
        for list in self.state.library.playlists_mut() {
            if let Some(link) = list.sync.as_mut().filter(|link| link.account.is_empty()) {
                link.account = user.clone();
                claimed = true;
            }
        }
        if claimed {
            self.mark_unsaved();
        }
    }

    /// Reads every playlist on Spotify again, for what changed meanwhile.
    fn sync_caught_up(&mut self) {
        for id in self.synced_ids() {
            self.sync_if_due(id, false, true);
        }
    }

    /// Opens one of the account's Spotify playlists as a tab, last, kept
    /// the same as it both ways; or shows it if it's open. One it follows
    /// opens read-only: it takes Spotify's changes, and makes none.
    pub(super) fn open_as_tab(&mut self, uri: String, name: String) {
        if let Some(list) = self.state.library.synced(&uri) {
            self.state.viewed = list.id;
            return;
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
        let Some(link) = list.sync.as_ref().filter(|link| !link.uri.is_empty()) else {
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

    /// Spotify says playlist `id`'s playlist doesn't exist: the tab stays,
    /// as a local one. Only on the word of the account that opened it.
    pub(super) fn sync_gone(&mut self, id: PlaylistId) {
        let syncing = self.syncing.entry(id).or_default();
        syncing.in_flight = false;
        syncing.again = false;
        let Some(link) = self.state.library.get(id).and_then(|list| list.sync.as_ref()) else {
            return;
        };
        let theirs = matches!(&self.state.session, SessionState::Ready { user } if *user == link.account);
        if !theirs {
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
    /// out: a playlist on Spotify takes only Spotify's songs, as Spotify
    /// does.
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
            self.state.error = Some(format!(
                "{} is on Spotify, which takes only its own songs.",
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
            // IDs left from a playlist it was before would read as songs
            // taken out of the new one since, and go from here too.
            list.clear_items();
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
            .is_some_and(|link| link.uri.is_empty());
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

    /// Playlist `id` stays here as it is, no longer on Spotify.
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
/// Whether `position` is on another song of `list` than its cursor's.
fn moves(list: &Playlist, position: &Position) -> bool {
    let here = list.cursor().and_then(|cursor| list.get(cursor)?.item.clone());
    here != position.song
        && (list.entries().iter()).any(|entry| entry.item.is_some() && entry.item == position.song)
}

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
