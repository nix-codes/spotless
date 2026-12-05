//! The controller's part in ListenBrainz: connecting with the user's token.

use super::Controller;
use crate::action::ListenBrainzAction;
use crate::backend::Command;
use crate::listenbrainz::{ListenBrainzState, ListenBrainzStatus};

impl Controller {
    /// Connects ListenBrainz or not.
    pub(super) fn apply_listenbrainz(&mut self, action: ListenBrainzAction) {
        let state = &mut self.state;
        match action {
            ListenBrainzAction::ConnectListenBrainz(token) => {
                state.error = None;
                self.send(Command::ListenBrainzConnect(token.trim().into()));
            }
            ListenBrainzAction::DisconnectListenBrainz => {
                state.notice = Some("ListenBrainz disconnected.".into());
                self.send(Command::ListenBrainzDisconnect);
            }
        }
    }

    pub(super) fn listenbrainz_changed(&mut self, listenbrainz: ListenBrainzState) {
        if self.state.listenbrainz.status == ListenBrainzStatus::Checking
            && let ListenBrainzStatus::Connected { user } = &listenbrainz.status
        {
            self.state.notice = Some(format!("Scrobbling to ListenBrainz as {user}."));
        }
        self.state.listenbrainz = listenbrainz;
    }
}
