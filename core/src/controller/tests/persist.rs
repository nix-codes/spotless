//! Saving.

use super::*;

#[test]
fn changes_are_saved_once_they_rest() {
    let mut rig = Rig::new("save");
    assert_eq!(rig.controller.tick(), None);
    rig.controller.apply(BrowseAction::AddTracks(tracks([1])));
    assert!(rig.controller.tick().is_some());
    rig.controller.unsaved = Some(Instant::now() - SAVE_DELAY);
    assert_eq!(rig.controller.tick(), None);
    let (library, _) = store::load_library(&rig.controller.paths);
    let saved = library.get(PlaylistId::DEFAULT).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved.entries()[0].track.title, "Song 1");
}

#[test]
fn playlists_saved_by_a_newer_spotless_are_left_as_they_are() {
    let first = Rig::new("save-newer");
    let file = first.controller.paths.playlists();
    let newer = r#"{"version":999,"playlists":[]}"#;
    std::fs::write(&file, newer).unwrap();
    let mut rig = first.restart();
    assert_eq!(rig.controller.state().session, SessionState::Outdated);
    rig.controller.apply(BrowseAction::AddTracks(tracks([1])));
    rig.controller.save();
    rig.controller.close();
    assert!(rig.sent().is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), newer);
}
