//! The controller's part in Last.fm: connecting, to scrobble.

use super::Controller;
use crate::action::LastFmAction;
use crate::backend::Command;
use crate::lastfm::{LastFmState, LastFmStatus, api::Keys};

impl Controller {
    /// Connects Last.fm or not.
    pub(super) fn apply_lastfm(&mut self, action: LastFmAction) {
        let state = &mut self.state;
        match action {
            LastFmAction::ConnectLastFm(api_key, secret) => {
                state.error = None;
                state.notice = Some("Allow Spotless in the Last.fm page that opens.".into());
                self.send(Command::LastFmConnect(Keys {
                    api_key: api_key.trim().into(),
                    secret: secret.trim().into(),
                }));
            }
            LastFmAction::DisconnectLastFm => {
                state.notice = Some("Last.fm disconnected.".into());
                self.send(Command::LastFmDisconnect);
            }
        }
    }

    pub(super) fn lastfm_changed(&mut self, lastfm: LastFmState) {
        if self.state.lastfm.status == LastFmStatus::SigningIn
            && let LastFmStatus::Connected { user } = &lastfm.status
        {
            self.state.notice = Some(format!("Scrobbling to Last.fm as {user}."));
        }
        self.state.lastfm = lastfm;
    }
}
