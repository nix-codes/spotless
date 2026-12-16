//! The controller's part in playlists on all the account's devices: a
//! tab opened from the account's playlists, ticked, has a metadata
//! playlist in the [spotless-sync] folder (see `spotify::everywhere`),
//! which the other devices read to open it too, at the same song.
//!
//! Spotless deletes a metadata playlist only by asking for the real
//! playlist's to go (`Command::Untick`): the worker finds it in the
//! folder, so nothing outside it can be deleted.

use super::Controller;
use super::sync::SyncStatus;
use crate::action::PlaylistsAction;
use crate::backend::{Command, SessionState};
use crate::model::PlaylistId;
use crate::model::sync::Link;
use crate::spotify::everywhere::Metas;

impl Controller {
    /// Puts tab `id`'s playlist on all devices, or takes it off them.
    /// Only a tab opened from the account's playlists, by that account.
    pub(super) fn set_everywhere(&mut self, id: PlaylistId, on: bool) {
        let Some(list) = self.state.library.get(id) else {
            return;
        };
        // Still being put on Spotify: nothing there yet.
        let Some(link) = list.sync.as_ref().filter(|link| !link.uri.is_empty()) else {
            return;
        };
        if on == link.meta.is_some() {
            return;
        }
        let name = list.name.clone();
        let SessionState::Ready { user } = &self.state.session else {
            self.state.error = Some(match on {
                true => "Sign in to put a playlist on all your devices.".into(),
                false => "Sign in to take a playlist off your other devices.".into(),
            });
            return;
        };
        if *user != link.account {
            self.state.error = Some(format!(
                "“{name}” is on another account's Spotify: sign in to it to change that."
            ));
            return;
        }
        if on {
            if let Some(link) = self.link_mut(id) {
                link.meta = Some(String::new());
            }
            self.send_tick(id);
        } else {
            self.take_off_everywhere(id);
            if let Some(link) = self.link_mut(id) {
                link.meta = None;
                link.by_folder = false;
            }
        }
        self.mark_unsaved();
    }

    /// Asks for tab `id`'s metadata playlist to be made, unless it's
    /// being made.
    fn send_tick(&mut self, id: PlaylistId) {
        let Some(link) = self.state.library.get(id).and_then(|list| list.sync.as_ref()) else {
            return;
        };
        let real = link.uri.clone();
        if self.ticking.insert(id) {
            self.unticking.remove(&real);
            self.send(Command::Tick { list: id, real });
        }
    }

    /// Asks for tab `id`'s playlist to be taken off all devices, if it's
    /// on them.
    pub(super) fn take_off_everywhere(&mut self, id: PlaylistId) {
        let Some(link) = self.state.library.get(id).and_then(|list| list.sync.as_ref()) else {
            return;
        };
        if link.meta.is_some() {
            let real = link.uri.clone();
            self.untick(real);
        }
    }

    fn untick(&mut self, real: String) {
        self.unticking.insert(real.clone());
        self.send(Command::Untick { real });
    }

    /// Tab `id`'s metadata playlist made, or found, or not.
    pub(super) fn ticked(&mut self, id: PlaylistId, result: Result<String, String>) {
        self.ticking.remove(&id);
        let list = self.state.library.get(id);
        let name = list.map(|list| list.name.clone()).unwrap_or_default();
        let link = list.and_then(|list| list.sync.as_ref());
        let (meta, real) = match link {
            Some(link) => (link.meta.clone(), link.uri.clone()),
            None => (None, String::new()),
        };
        match result {
            Ok(made) if meta.as_deref() == Some("") => {
                if let Some(link) = self.link_mut(id) {
                    link.meta = Some(made.clone());
                }
                self.seen_everywhere(made);
                self.mark_unsaved();
                // Its position, written there.
                self.sync_if_due(id, false, true);
            }
            // Taken off meanwhile: it goes again.
            Ok(_) if link.is_some() && meta.is_none() => self.untick(real),
            // Closed meanwhile, or made local: it stays closed here.
            Ok(made) => self.seen_everywhere(made),
            // Made once Spotless is back online.
            Err(error) if error == "offline" => {}
            Err(error) if meta.as_deref() == Some("") => {
                if let Some(link) = self.link_mut(id) {
                    link.meta = None;
                }
                self.mark_unsaved();
                self.state.error = Some(format!(
                    "Couldn't put “{name}” on all your devices: {error}"
                ));
            }
            Err(_) => {}
        }
    }

    fn seen_everywhere(&mut self, meta: String) {
        let seen = &mut self.state.library.everywhere_seen;
        if !seen.contains(&meta) {
            seen.push(meta);
            self.mark_unsaved();
        }
    }

    /// A playlist taken off all devices, or not.
    pub(super) fn unticked(&mut self, result: Result<(), String>) {
        // A folder read from now on sees what came of it.
        self.unticking.clear();
        if let Err(error) = result {
            self.state.error = Some(format!(
                "Couldn't take a playlist off your other devices: {error}"
            ));
        }
    }

    /// Asks for the [spotless-sync] folder, with which of this device's
    /// metadata playlists were deleted.
    pub(super) fn read_meta_folder(&mut self) {
        let ticked = (self.state.library.playlists().iter())
            .filter_map(|list| {
                let link = list.sync.as_ref()?;
                Some((link.meta_uri()?.to_string(), link.uri.clone()))
            })
            .collect();
        self.send(Command::MetaFolder { ticked });
    }

    /// Takes in the [spotless-sync] folder: a playlist on all devices not
    /// known here opens as a tab, one open here is ticked, and one taken
    /// off them closes if it opened by itself (else it stays, unticked).
    /// One that was synced, closed here then, stays closed.
    /// Only for the account that opened the tab; only Spotify's word that
    /// a metadata playlist was deleted takes one off.
    pub(super) fn meta_folder_read(&mut self, result: Result<Metas, String>) {
        let Metas {
            lists,
            deleted,
            gone,
        } = match result {
            Ok(metas) => metas,
            Err(error) => return log::warn!("unable to read the [spotless-sync] folder: {error}"),
        };
        let SessionState::Ready { user } = &self.state.session else {
            return;
        };
        let user = user.clone();
        let ours = |link: &Link| link.account == user;
        for (meta, real) in lists {
            if self.unticking.contains(&real) {
                continue;
            }
            let library = &mut self.state.library;
            match library.synced(&real).map(|list| list.id) {
                Some(id) => {
                    let Some(link) = library.get_mut(id).and_then(|list| list.sync.as_mut()) else {
                        continue;
                    };
                    if !ours(link) || link.meta.as_deref() == Some(meta.as_str()) {
                        continue;
                    }
                    link.meta = Some(meta.clone());
                    self.seen_everywhere(meta);
                    self.ticking.remove(&id);
                    self.mark_unsaved();
                    self.sync_if_due(id, false, true);
                }
                // Closed here while it was synced: it stays closed as
                // another device moves it.
                None if !library.everywhere_seen.contains(&meta)
                    && !library.synced_before.contains(&real) =>
                {
                    self.open_everywhere(meta, real, user.clone());
                }
                None => {}
            }
        }
        for meta in deleted {
            self.state.library.everywhere_seen.retain(|seen| *seen != meta);
            let Some(list) = self.state.library.by_meta(&meta) else {
                continue;
            };
            let Some(link) = list.sync.as_ref().filter(|link| ours(link)) else {
                continue;
            };
            let (id, name, by_folder) = (list.id, list.name.clone(), link.by_folder);
            if gone.contains(&meta) {
                // Its playlist deleted or unfollowed: the tab stays, local,
                // on every device.
                if let Some(link) = self.link_mut(id) {
                    link.meta = None;
                }
                self.unsync(id);
                self.state.notice = Some(format!(
                    "“{name}” was removed from Spotify, so it's only here now."
                ));
            } else if by_folder {
                self.apply(PlaylistsAction::ClosePlaylist(id));
                self.state.notice = Some(format!(
                    "“{name}” was taken off your other devices, so it's closed here too."
                ));
            } else if let Some(link) = self.link_mut(id) {
                link.meta = None;
                self.mark_unsaved();
            }
        }
        // Ticked here and not made yet (offline, or the app closed first).
        let waiting: Vec<PlaylistId> = (self.state.library.playlists().iter())
            .filter(|list| {
                (list.sync.as_ref()).is_some_and(|link| ours(link) && link.meta.as_deref() == Some(""))
            })
            .map(|list| list.id)
            .collect();
        for id in waiting {
            self.send_tick(id);
        }
    }

    /// Opens playlist `real` as a tab, last, on all devices by metadata
    /// playlist `meta`, as another device put it there: its name and
    /// songs come as it's read.
    fn open_everywhere(&mut self, meta: String, real: String, user: String) {
        let known = self.state.browse.spotify_playlist(&real);
        let name = known.map(|playlist| playlist.name.clone()).unwrap_or_default();
        let followed = known.is_some_and(|playlist| playlist.owner.is_some());
        let link = Link {
            followed,
            meta: Some(meta.clone()),
            by_folder: true,
            ..Link::opened(real, name.clone(), user)
        };
        let library = &mut self.state.library;
        library.everywhere_seen.push(meta);
        let id = library.create(name);
        if let Some(list) = library.get_mut(id) {
            list.sync = Some(link);
        }
        self.state.sync.insert(id, SyncStatus::Waiting);
        self.mark_unsaved();
        self.sync_if_due(id, false, true);
    }

    fn link_mut(&mut self, id: PlaylistId) -> Option<&mut Link> {
        self.state.library.get_mut(id)?.sync.as_mut()
    }
}
