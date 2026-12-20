//! Saving: once changes have rested a moment, and at once as the app
//! closes or goes to the background.

use std::time::{Duration, Instant};

use super::Controller;
use crate::backend::SessionState;
use crate::store::{self, Tabs};

/// Changes are saved this long after the last one.
pub(super) const SAVE_DELAY: Duration = Duration::from_secs(1);

impl Controller {
    pub(super) fn save_tick(&mut self) -> Option<Duration> {
        let since = self.unsaved?;
        match SAVE_DELAY.checked_sub(since.elapsed()) {
            Some(wait) if !wait.is_zero() => Some(wait),
            _ => {
                self.write_files();
                self.sync_all(false);
                None
            }
        }
    }

    pub(super) fn mark_unsaved(&mut self) {
        self.unsaved.get_or_insert_with(Instant::now);
    }

    /// Saves now, and sends the synced playlists' positions, as the app
    /// closes or goes to the background.
    pub fn save(&mut self) {
        self.write_files();
        self.sync_all(true);
    }

    /// The app closes: the song playing is let go, so that a playlist on
    /// all devices is paused where it was, for the others too.
    pub fn close(&mut self) {
        let state = &mut self.state;
        let at = state.player.position_now();
        let requests = state.transport.release(&mut state.library, at);
        if !requests.is_empty() {
            self.carry_out(requests);
        }
        self.save();
    }

    /// Writes the playlists, the settings and the history to their files.
    pub(super) fn write_files(&mut self) {
        self.unsaved = None;
        // The files are a newer Spotless's.
        if self.state.session == SessionState::Outdated {
            return;
        }
        let state = &mut self.state;
        state
            .transport
            .remember_position(&mut state.library, state.player.position_now());
        self.note_positions();
        let state = &mut self.state;
        let tabs = Tabs {
            playing: state.transport.playback.playing(),
            viewed: Some(state.viewed),
            spotify_at: state.spotify_at,
        };
        if let Err(error) = store::save_library(&self.paths, &state.library, tabs) {
            log::error!("{error:#}");
            state.error = Some("Couldn't save the playlists.".into());
        }
        if let Err(error) = state.settings.save(&self.paths) {
            log::error!("{error:#}");
        }
        let history = store::History {
            searches: state.browse.recent_searches.clone(),
            artists: state.browse.recent.clone(),
            tab: state.browse.shown,
            spotify_playlist: state.browse.spotify_open.clone(),
        };
        if let Err(error) = store::save_history(&self.paths, &history) {
            log::error!("{error:#}");
        }
    }
}
