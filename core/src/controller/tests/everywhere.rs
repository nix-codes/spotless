//! Playlists on all the account's devices.

use super::sync::{MINE, THEIRS, done, item, jobs, link, opened_gym, opened_theirs, ready};
use super::*;
use crate::model::sync::Position;
use crate::spotify::everywhere::Metas;

const META: &str = "spotify:playlist:meta";

fn metas(lists: &[(&str, &str)], deleted: &[&str]) -> Event {
    Event::MetaFolder(Ok(Metas {
        lists: (lists.iter())
            .map(|(meta, real)| (meta.to_string(), real.to_string()))
            .collect(),
        deleted: deleted.iter().map(|uri| uri.to_string()).collect(),
        gone: Vec::new(),
    }))
}

/// Metadata playlists deleted along with their real playlists.
fn gone(deleted: &[&str]) -> Event {
    let deleted: Vec<String> = deleted.iter().map(|uri| uri.to_string()).collect();
    Event::MetaFolder(Ok(Metas {
        lists: Vec::new(),
        gone: deleted.clone(),
        deleted,
    }))
}

fn ticks(rig: &mut Rig) -> Vec<(PlaylistId, String)> {
    rig.sent()
        .into_iter()
        .filter_map(|command| match command {
            Command::Tick { list, real } => Some((list, real)),
            _ => None,
        })
        .collect()
}

/// What was asked to be deleted, of the playlists and the metadata.
fn deletions(sent: &[Command]) -> (Vec<String>, Vec<String>) {
    let unlisted = (sent.iter())
        .filter_map(|command| match command {
            Command::UnlistSpotifyPlaylist { playlist, .. } => Some(playlist.clone()),
            _ => None,
        })
        .collect();
    let unticked = (sent.iter())
        .filter_map(|command| match command {
            Command::Untick { real } => Some(real.clone()),
            _ => None,
        })
        .collect();
    (unlisted, unticked)
}

/// "Gym", opened as a tab and put on all devices as `META`.
fn gym_everywhere(rig: &mut Rig) -> PlaylistId {
    let list = opened_gym(rig);
    rig.sent();
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    assert_eq!(ticks(rig), [(list, MINE.to_string())]);
    assert_eq!(link(rig, list).unwrap().meta.as_deref(), Some(""));
    rig.tell(Event::Ticked {
        list,
        result: Ok(META.into()),
    });
    list
}

#[test]
fn on_all_devices_its_position_is_written_in_its_metadata_playlist() {
    let mut rig = Rig::new("everywhere-tick");
    let list = gym_everywhere(&mut rig);
    let link = link(&rig, list).unwrap();
    assert_eq!(link.meta.as_deref(), Some(META));
    assert!(!link.by_folder);
    let library = &rig.controller.state().library;
    assert!(library.everywhere_seen.contains(&META.to_string()));
    let job = jobs(&mut rig).pop().expect("its position written");
    assert_eq!(job.meta.as_deref(), Some(META));
    let position = job.position.clone().expect("a position");
    assert_eq!(position.song, Some(item(1)));
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], Some(position))),
    });
    // Another device's newer position moves it, as a synced one's does.
    let theirs = Position {
        song: Some(item(2)),
        resume_s: 0,
        saved_at: u64::MAX / 2,
        marks: Vec::new(),
    };
    rig.tell(Event::PlaylistChanged(crate::spotify::synced::Changed {
        uri: META.into(),
        revision: vec![9],
    }));
    let job = jobs(&mut rig).pop().expect("read again");
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], Some(theirs))),
    });
    let gym = rig.controller.state().library.get(list).unwrap();
    assert_eq!(gym.get(gym.cursor().unwrap()).unwrap().item, Some(item(2)));
}

#[test]
fn only_its_account_signed_in_puts_a_tab_on_all_devices() {
    let mut rig = Rig::new("everywhere-who");
    let list = opened_gym(&mut rig);
    rig.tell(Event::Session(SessionState::Ready {
        user: "someone".into(),
    }));
    rig.sent();
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    assert!(ticks(&mut rig).is_empty());
    assert_eq!(link(&rig, list).unwrap().meta, None);
    assert!(rig.controller.state().error.is_some());
    rig.tell(Event::Session(SessionState::SignedOut));
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    assert!(ticks(&mut rig).is_empty());
    // A local tab has nothing to put there.
    ready(&mut rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1])));
    let local = rig.controller.state().viewed;
    rig.controller.apply(SyncAction::SetEverywhere(local, true));
    assert!(ticks(&mut rig).is_empty());
    assert_eq!(link(&rig, local), None);
}

#[test]
fn a_followed_playlist_goes_on_all_devices_too() {
    let mut rig = Rig::new("everywhere-followed");
    let list = opened_theirs(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    assert_eq!(ticks(&mut rig), [(list, THEIRS.to_string())]);
}

#[test]
fn taking_it_off_deletes_only_its_metadata_through_the_folder() {
    let mut rig = Rig::new("everywhere-untick");
    let list = gym_everywhere(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::SetEverywhere(list, false));
    let (unlisted, unticked) = deletions(&rig.sent());
    assert!(unlisted.is_empty());
    assert_eq!(unticked, [MINE]);
    let link = link(&rig, list).expect("still on Spotify");
    assert_eq!(link.meta, None);
    // Its position is this device's again.
    rig.controller.save();
    assert!(jobs(&mut rig).iter().all(|job| job.meta.is_none()));
    // A folder read from before it went doesn't put it back.
    rig.tell(metas(&[(META, MINE)], &[]));
    assert_eq!(super::sync::link(&rig, list).unwrap().meta, None);
    rig.tell(Event::Unticked(Ok(())));
    assert_eq!(rig.controller.state().error, None);
}

#[test]
fn taken_off_while_being_put_on_it_goes_again() {
    let mut rig = Rig::new("everywhere-untick-early");
    let list = opened_gym(&mut rig);
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    rig.controller.apply(SyncAction::SetEverywhere(list, false));
    rig.sent();
    rig.tell(Event::Ticked {
        list,
        result: Ok(META.into()),
    });
    assert_eq!(deletions(&rig.sent()).1, [MINE]);
    assert_eq!(link(&rig, list).unwrap().meta, None);
}

#[test]
fn not_put_on_all_devices_it_says_why() {
    let mut rig = Rig::new("everywhere-tick-fails");
    let list = opened_gym(&mut rig);
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    rig.tell(Event::Ticked {
        list,
        result: Err("refused".into()),
    });
    assert_eq!(link(&rig, list).unwrap().meta, None);
    assert_eq!(
        rig.controller.state().error.as_deref(),
        Some("Couldn't put “Gym” on all your devices: refused")
    );
}

#[test]
fn put_on_offline_it_is_made_once_back() {
    let mut rig = Rig::new("everywhere-tick-offline");
    let list = opened_gym(&mut rig);
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    rig.tell(Event::Ticked {
        list,
        result: Err("offline".into()),
    });
    assert_eq!(link(&rig, list).unwrap().meta.as_deref(), Some(""));
    rig.sent();
    rig.tell(metas(&[], &[]));
    assert_eq!(ticks(&mut rig), [(list, MINE.to_string())]);
}

#[test]
fn signing_in_reads_the_folder() {
    let mut rig = Rig::new("everywhere-connect");
    let list = gym_everywhere(&mut rig);
    let _ = list;
    rig.sent();
    rig.tell(Event::PlaylistsChanged);
    let ticked = rig.sent().into_iter().find_map(|command| match command {
        Command::MetaFolder { ticked } => Some(ticked),
        _ => None,
    });
    assert_eq!(ticked, Some(vec![(META.to_string(), MINE.to_string())]));
}

#[test]
fn a_playlist_put_on_all_devices_elsewhere_opens_by_itself() {
    let mut rig = Rig::new("everywhere-arrives");
    ready(&mut rig);
    let viewed = rig.controller.state().viewed;
    let tabs = rig.controller.state().library.playlists().len();
    rig.sent();
    rig.tell(metas(&[(META, MINE)], &[]));
    let library = &rig.controller.state().library;
    assert_eq!(library.playlists().len(), tabs + 1);
    // It doesn't take the view.
    assert_eq!(rig.controller.state().viewed, viewed);
    let list = library.synced(MINE).expect("opened").id;
    let link = link(&rig, list).unwrap();
    assert_eq!(link.meta.as_deref(), Some(META));
    assert!(link.by_folder);
    assert_eq!(link.account, "me");
    let job = jobs(&mut rig).pop().expect("read at once");
    assert_eq!(job.uri, MINE);
    assert_eq!(job.meta.as_deref(), Some(META));
    // Its name, whose it is and its songs come as it's read.
    let mut answer = done(&job, &[1, 2], None);
    answer.remote.owner = "them".into();
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    let gym = rig.controller.state().library.get(list).unwrap();
    assert_eq!(gym.name, "Gym");
    assert!(gym.read_only());
    // Closed here, it stays closed.
    rig.controller.apply(PlaylistsAction::ClosePlaylist(list));
    rig.tell(metas(&[(META, MINE)], &[]));
    assert!(rig.controller.state().library.synced(MINE).is_none());
}

#[test]
fn a_tab_open_here_is_ticked_as_another_device_ticks_it() {
    let mut rig = Rig::new("everywhere-open-here");
    let list = opened_gym(&mut rig);
    let tabs = rig.controller.state().library.playlists().len();
    rig.tell(metas(&[(META, MINE)], &[]));
    assert_eq!(rig.controller.state().library.playlists().len(), tabs);
    let link = link(&rig, list).unwrap();
    assert_eq!(link.meta.as_deref(), Some(META));
    assert!(!link.by_folder);
}

#[test]
fn another_accounts_folder_ticks_nothing() {
    let mut rig = Rig::new("everywhere-other-account");
    let list = opened_gym(&mut rig);
    rig.tell(Event::Session(SessionState::Ready {
        user: "someone".into(),
    }));
    rig.tell(metas(&[(META, MINE)], &[]));
    assert_eq!(link(&rig, list).unwrap().meta, None);
}

#[test]
fn taken_off_elsewhere_it_closes_if_it_opened_by_itself() {
    let mut rig = Rig::new("everywhere-taken-off");
    ready(&mut rig);
    rig.tell(metas(&[(META, MINE)], &[]));
    let list = rig.controller.state().library.synced(MINE).unwrap().id;
    // Not in the folder alone, nothing changes.
    rig.tell(metas(&[], &[]));
    assert!(rig.controller.state().library.get(list).is_some());
    rig.tell(metas(&[], &[META]));
    assert!(rig.controller.state().library.get(list).is_none());
    assert_eq!(
        rig.controller.state().notice.as_deref(),
        Some("“” was taken off your other devices, so it's closed here too.")
    );
    assert!(!rig.controller.state().library.everywhere_seen.contains(&META.to_string()));
}

#[test]
fn taken_off_elsewhere_one_opened_here_stays_unticked() {
    let mut rig = Rig::new("everywhere-taken-off-mine");
    let list = gym_everywhere(&mut rig);
    rig.tell(metas(&[], &[META]));
    let link = link(&rig, list).expect("still open, on Spotify");
    assert_eq!(link.meta, None);
}

#[test]
fn removed_from_spotify_elsewhere_a_tab_opened_by_itself_stays_local() {
    let mut rig = Rig::new("everywhere-removed-elsewhere");
    ready(&mut rig);
    rig.tell(metas(&[(META, MINE)], &[]));
    let list = rig.controller.state().library.synced(MINE).unwrap().id;
    rig.sent();
    rig.tell(gone(&[META]));
    let state = rig.controller.state();
    assert!(state.library.get(list).is_some(), "not closed");
    assert_eq!(link(&rig, list), None);
    assert!(state.notice.as_deref().unwrap().contains("removed from Spotify"));
    // Nothing more to delete: it's gone already.
    assert_eq!(deletions(&rig.sent()), (Vec::new(), Vec::new()));
}

#[test]
fn removed_from_spotify_elsewhere_a_tab_opened_here_stays_local() {
    let mut rig = Rig::new("everywhere-removed-elsewhere-mine");
    let list = gym_everywhere(&mut rig);
    rig.tell(gone(&[META]));
    assert!(rig.controller.state().library.get(list).is_some());
    assert_eq!(link(&rig, list), None);
}

#[test]
fn deleted_on_spotify_its_metadata_goes_too() {
    let mut rig = Rig::new("everywhere-gone");
    let list = gym_everywhere(&mut rig);
    rig.sent();
    rig.tell(Event::SyncGone { list });
    assert_eq!(link(&rig, list), None);
    assert_eq!(deletions(&rig.sent()), (Vec::new(), vec![MINE.to_string()]));
}

#[test]
fn removed_from_spotify_its_metadata_goes_and_undo_puts_it_back() {
    let mut rig = Rig::new("everywhere-removed");
    let list = gym_everywhere(&mut rig);
    rig.controller.apply(SyncAction::RemoveFromSpotify(list));
    let notice = rig
        .sent()
        .into_iter()
        .find_map(|c| match c {
            Command::UnlistSpotifyPlaylist { notice, .. } => Some(notice),
            _ => None,
        })
        .expect("deleted on Spotify");
    let unlisted = Unlisted {
        playlist: MINE.into(),
        name: "Gym".into(),
        at: 0,
        item: vec![1],
        notice,
    };
    rig.tell(Event::SpotifyUnlisted {
        result: Ok(unlisted.clone()),
        undo: false,
    });
    assert_eq!(deletions(&rig.sent()).1, [MINE]);
    rig.tell(Event::Unticked(Ok(())));
    rig.controller.apply(SpotifyListsAction::UndoSpotifyRemoval);
    rig.tell(Event::SpotifyUnlisted {
        result: Ok(unlisted),
        undo: true,
    });
    assert_eq!(link(&rig, list).unwrap().meta.as_deref(), Some(""));
    assert_eq!(ticks(&mut rig), [(list, MINE.to_string())]);
}

#[test]
fn a_tab_on_all_devices_is_saved_so() {
    let mut rig = Rig::new("everywhere-saved");
    let list = gym_everywhere(&mut rig);
    let saved = serde_json::to_value(rig.controller.state().library.get(list).unwrap()).unwrap();
    assert_eq!(saved["spotify"]["meta"], META);
    let back: Playlist = serde_json::from_value(saved).unwrap();
    assert_eq!(back.sync.unwrap().meta.as_deref(), Some(META));
}
