//! Connecting ListenBrainz.

use super::*;
use crate::action::ListenBrainzAction;
use crate::listenbrainz::{ListenBrainzState, ListenBrainzStatus};

fn state(status: ListenBrainzStatus) -> ListenBrainzState {
    ListenBrainzState {
        status,
        token: "0d2b7a84-0f4c-4a5e-9b7d-3c2a1f0e9d8c".into(),
    }
}

#[test]
fn connecting_sends_the_token_as_typed_without_spaces() {
    let mut rig = Rig::new("listenbrainz-connect");
    rig.sent();
    rig.controller
        .apply(ListenBrainzAction::ConnectListenBrainz(
            "  0d2b7a84-0f4c-4a5e-9b7d-3c2a1f0e9d8c \n".into(),
        ));
    assert!(rig.sent().into_iter().any(|c| matches!(
        c,
        Command::ListenBrainzConnect(token) if token == "0d2b7a84-0f4c-4a5e-9b7d-3c2a1f0e9d8c"
    )));
}

#[test]
fn a_token_checked_says_whose_it_is_but_a_start_says_nothing() {
    let mut rig = Rig::new("listenbrainz-checked");
    let connected = || ListenBrainzStatus::Connected {
        user: "nix".into(),
    };
    // Connected already when Spotless starts: no notice.
    rig.tell(Event::ListenBrainz(state(connected())));
    assert_eq!(rig.controller.state().notice, None);
    rig.tell(Event::ListenBrainz(state(ListenBrainzStatus::Checking)));
    rig.tell(Event::ListenBrainz(state(connected())));
    assert_eq!(
        rig.controller.state().notice.as_deref(),
        Some("Scrobbling to ListenBrainz as nix.")
    );
    assert_eq!(rig.controller.state().listenbrainz.status, connected());
}

#[test]
fn disconnecting_tells_the_backend() {
    let mut rig = Rig::new("listenbrainz-disconnect");
    rig.sent();
    rig.controller
        .apply(ListenBrainzAction::DisconnectListenBrainz);
    assert!(
        rig.sent()
            .into_iter()
            .any(|c| matches!(c, Command::ListenBrainzDisconnect))
    );
}
