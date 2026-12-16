//! Synced playlists.

use super::*;
use crate::model::sync::{ItemId, Link, LinkKind, Position};
use crate::spotify::synced::{Changed, Done, Folder, Job, Remote};

const URI: &str = "spotify:playlist:gym";

pub(super) fn item(n: u64) -> ItemId {
    ItemId(format!("{n:04x}"))
}

pub(super) fn ready(rig: &mut Rig) {
    rig.tell(Event::Session(SessionState::Ready { user: "me".into() }));
}

pub(super) fn jobs(rig: &mut Rig) -> Vec<Job> {
    rig.sent()
        .into_iter()
        .filter_map(|command| match command {
            Command::Sync { job, .. } => Some(job),
            _ => None,
        })
        .collect()
}

/// Spotify's answer: these songs (by number: item and track
/// alike), the job's songs given their items by track.
pub(super) fn done(job: &Job, songs: &[u64], position: Option<Position>) -> Done {
    let sent = job
        .local
        .iter()
        .map(|(id, item, uri)| {
            let n: u64 = uri.rsplit(':').next().unwrap().parse().unwrap();
            (*id, item.clone().or(Some(item_n(n, songs))))
        })
        .collect();
    Done {
        remote: Remote {
            revision: songs.iter().map(|&n| n as u8).collect(),
            name: "Gym".into(),
            description: position.as_ref().map(Position::encode).unwrap_or_default(),
            owner: String::new(),
            songs: songs
                .iter()
                .map(|&n| (item(n), format!("spotify:track:{n}")))
                .collect(),
        },
        sent,
        tracks: Vec::new(),
        position,
    }
}

fn item_n(n: u64, _songs: &[u64]) -> ItemId {
    item(n)
}

/// A playlist "Gym" of songs 1 and 2, synced and sent.
fn synced_gym(rig: &mut Rig) -> PlaylistId {
    synced_gym_named(rig, URI)
}

/// The same, as this Spotify playlist.
fn synced_gym_named(rig: &mut Rig, uri: &str) -> PlaylistId {
    ready(rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1, 2])));
    let list = rig.controller.state().viewed;
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Gym".into()));
    rig.sent();
    rig.controller.apply(SyncAction::SetSync(list, true));
    assert!(rig.sent().iter().any(
        |c| matches!(c, Command::CreateSynced { list: l, name, replace: false } if *l == list && name == "Gym")
    ));
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::Waiting)
    );
    rig.tell(Event::SyncCreated {
        list,
        result: Ok(uri.into()),
    });
    let job = jobs(rig).pop().expect("sent whole");
    assert_eq!(job.uri, uri);
    assert!(job.base.is_empty());
    assert!(job.local.iter().all(|(_, item, _)| item.is_none()));
    // Not yet: its song isn't on Spotify.
    assert_eq!(job.position, None);
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], None)),
    });
    // Now that its songs have IDs, where it's up to follows.
    let job = jobs(rig).pop().expect("the position");
    let position = job.position.clone().expect("a position");
    assert_eq!(position.song, Some(item(1)));
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], Some(position))),
    });
    list
}

fn titles(rig: &Rig, list: PlaylistId) -> Vec<String> {
    super::titles(rig, list)
}

#[test]
fn a_playlist_made_synced_is_sent_whole_then_its_position() {
    let mut rig = Rig::new("sync-whole");
    let list = synced_gym(&mut rig);
    let state = rig.controller.state();
    let gym = state.library.get(list).unwrap();
    let items: Vec<_> = gym.entries().iter().map(|e| e.item.clone()).collect();
    assert_eq!(items, [Some(item(1)), Some(item(2))]);
    assert_eq!(state.sync.get(&list), Some(&SyncStatus::UpToDate));
    assert!(state.library.synced_seen.contains(&URI.to_string()));
    // Unchanged, it isn't sent again.
    rig.controller.save();
    assert!(jobs(&mut rig).is_empty());
}

#[test]
fn songs_from_another_device_arrive_with_its_newer_position() {
    let mut rig = Rig::new("sync-arrive");
    let list = synced_gym(&mut rig);
    jobs(&mut rig);
    rig.tell(Event::PlaylistChanged(Changed {
        uri: URI.into(),
        revision: vec![9],
    }));
    let job = jobs(&mut rig).pop().expect("read again");
    let theirs = Position {
        song: Some(item(3)),
        resume_s: 30,
        saved_at: u64::MAX / 2,
        marks: vec![item(2)],
    };
    let mut answer = done(&job, &[1, 3, 2], Some(theirs));
    answer.tracks = vec![(item(3), Some(entry(3).track))];
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    assert_eq!(titles(&rig, list), ["Song 1", "Song 3", "Song 2"]);
    let gym = rig.controller.state().library.get(list).unwrap();
    let cursor = gym.get(gym.cursor().unwrap()).unwrap();
    assert_eq!(cursor.track.title, "Song 3");
    // Stopped, not paused where it was then.
    assert_eq!(gym.resume_ms, 0);
    // Q marks don't sync.
    assert_eq!(gym.mark_number(gym.entries()[2].id), None);
    // Its own change, told back, isn't read again.
    let revision = vec![1, 3, 2];
    rig.tell(Event::PlaylistChanged(Changed {
        uri: URI.into(),
        revision,
    }));
    assert!(jobs(&mut rig).iter().all(|job| job.position.is_some()));
}

#[test]
fn edits_made_offline_wait_and_go_once_connected() {
    let mut rig = Rig::new("sync-offline");
    let list = synced_gym(&mut rig);
    jobs(&mut rig);
    rig.tell(Event::Session(SessionState::Connecting));
    let first = rig.controller.state().library.get(list).unwrap().entries()[0].id;
    rig.controller
        .apply(PlaylistsAction::Remove(list, vec![first]));
    rig.controller.save();
    assert!(jobs(&mut rig).is_empty());
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::Waiting)
    );
    ready(&mut rig);
    assert!(rig.sent().iter().any(|c| matches!(c, Command::SyncFolder { .. })));
    rig.tell(folder(&[(URI, "Gym")], &[]));
    let job = jobs(&mut rig).pop().expect("sent once connected");
    assert_eq!(job.base, [item(1), item(2)]);
    assert_eq!(job.local.len(), 1);
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[2], None)),
    });
    assert_eq!(titles(&rig, list), ["Song 2"]);
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::UpToDate)
    );
}

/// The Spotless folder as read: its playlists, and those Spotify said
/// were deleted.
fn folder(lists: &[(&str, &str)], deleted: &[&str]) -> Event {
    Event::SyncFolder(Ok(Folder {
        lists: (lists.iter())
            .map(|(uri, name)| (uri.to_string(), name.to_string()))
            .collect(),
        deleted: deleted.iter().map(|uri| uri.to_string()).collect(),
    }))
}

fn account(rig: &Rig, list: PlaylistId) -> String {
    let list = rig.controller.state().library.get(list).unwrap();
    list.sync.as_ref().unwrap().account.clone()
}

#[test]
fn the_folder_opens_new_playlists_and_takes_away_deleted_ones() {
    let mut rig = Rig::new("sync-folder");
    let list = synced_gym(&mut rig);
    rig.sent();
    rig.tell(folder(&[("spotify:playlist:road", "Road trip")], &[URI]));
    let state = rig.controller.state();
    assert!(state.library.get(list).is_none());
    assert!(state.library.synced(URI).is_none());
    assert_eq!(
        state.notice.as_deref(),
        Some(
            "“Gym” stopped being synced or was deleted on another device, so it's gone from here too."
        )
    );
    let road = state
        .library
        .synced("spotify:playlist:road")
        .expect("opened");
    assert_eq!(road.name, "Road trip");
    let road = road.id;
    // Seen in this account's folder, it's this account's.
    assert_eq!(account(&rig, road), "me");
    // Read, with no position written before it has read Spotify's.
    let road_jobs: Vec<Job> = jobs(&mut rig)
        .into_iter()
        .filter(|job| job.uri == "spotify:playlist:road")
        .collect();
    assert_eq!(road_jobs.len(), 1);
    assert_eq!(road_jobs[0].position, None);

    // Closed here, it doesn't open again.
    rig.controller.apply(PlaylistsAction::ClosePlaylist(road));
    rig.tell(folder(&[("spotify:playlist:road", "Road trip")], &[]));
    assert!(
        rig.controller
            .state()
            .library
            .synced("spotify:playlist:road")
            .is_none()
    );
    // Deleted, then put back on Spotify: it opens again.
    rig.tell(folder(&[], &[URI]));
    rig.tell(folder(&[(URI, "Gym")], &[]));
    assert!(rig.controller.state().library.synced(URI).is_some());
}

#[test]
fn the_folder_asks_about_the_synced_playlists_here() {
    let mut rig = Rig::new("sync-folder-asks");
    synced_gym(&mut rig);
    rig.sent();
    rig.tell(Event::PlaylistsChanged);
    assert!(rig.sent().iter().any(
        |c| matches!(c, Command::SyncFolder { linked } if linked == &[URI.to_string()])
    ));
}

#[test]
fn only_spotify_saying_it_was_deleted_takes_a_synced_playlist_away() {
    let mut rig = Rig::new("sync-folder-safe");
    let list = synced_gym(&mut rig);
    rig.controller.state.notice = None;
    // Not in the folder, but not said deleted: it stays, synced.
    rig.tell(folder(&[], &[]));
    // The folder unread: nothing changes.
    rig.tell(Event::SyncFolder(Err("no Spotless folder".into())));
    let state = rig.controller.state();
    assert!(state.library.get(list).unwrap().sync.is_some());
    assert_eq!(state.notice, None);

    // Seen by another account (or none yet): that account's word
    // doesn't take it away.
    rig.controller
        .state
        .library
        .get_mut(list)
        .unwrap()
        .sync
        .as_mut()
        .unwrap()
        .account = "someone".into();
    rig.tell(folder(&[], &[URI]));
    assert!(rig.controller.state().library.synced(URI).is_some());
    // Seen in this account's folder, it's this account's.
    rig.tell(folder(&[(URI, "Gym")], &[]));
    assert_eq!(account(&rig, list), "me");
    rig.tell(folder(&[], &[URI]));
    assert!(rig.controller.state().library.get(list).is_none());
}

#[test]
fn renamed_here_or_there_the_name_follows() {
    let mut rig = Rig::new("sync-rename");
    let list = synced_gym(&mut rig);
    jobs(&mut rig);
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Gym days".into()));
    rig.controller.save();
    let job = jobs(&mut rig).pop().expect("renamed");
    assert_eq!(job.rename.as_deref(), Some("Gym days"));
    let mut answer = done(&job, &[1, 2], None);
    answer.remote.name = "Gym days".into();
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    rig.tell(Event::PlaylistChanged(Changed {
        uri: URI.into(),
        revision: vec![7],
    }));
    let job = jobs(&mut rig).pop().expect("read again");
    assert_eq!(job.rename, None);
    let mut answer = done(&job, &[1, 2], None);
    answer.remote.name = "Leg day".into();
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    assert_eq!(
        rig.controller.state().library.get(list).unwrap().name,
        "Leg day"
    );
}

#[test]
fn a_name_taken_in_the_folder_is_asked_about_then_replaced() {
    let mut rig = Rig::new("sync-taken");
    ready(&mut rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1, 2])));
    let list = rig.controller.state().viewed;
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Gym".into()));
    rig.controller.apply(SyncAction::SetSync(list, true));
    rig.sent();
    rig.tell(Event::SyncNameTaken { list });
    let state = rig.controller.state();
    assert_eq!(state.sync_name_taken, Some(list));
    assert!(state.library.get(list).unwrap().sync.is_none());
    assert_eq!(state.sync.get(&list), None);
    // Renamed, it's synced by its new name.
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Leg day".into()));
    assert_eq!(rig.controller.state().sync_name_taken, None);
    assert!(rig.sent().iter().any(|c| matches!(
        c,
        Command::CreateSynced { list: l, name, replace: false } if *l == list && name == "Leg day"
    )));
    rig.tell(Event::SyncNameTaken { list });
    // Dismissed, nothing is sent; replaced, it's made anew.
    rig.controller.apply(SyncAction::DismissSyncNameTaken);
    assert_eq!(rig.controller.state().sync_name_taken, None);
    assert!(rig.sent().is_empty());
    rig.tell(Event::SyncNameTaken { list });
    rig.controller.apply(SyncAction::ReplaceSynced(list));
    assert_eq!(rig.controller.state().sync_name_taken, None);
    assert!(rig.sent().iter().any(|c| matches!(
        c,
        Command::CreateSynced { list: l, replace: true, .. } if *l == list
    )));
}

#[test]
fn a_song_playing_is_written_once_it_has_played_a_few_seconds() {
    let mut rig = Rig::new("sync-settle");
    let list = synced_gym(&mut rig);
    jobs(&mut rig);
    let second = rig.controller.state().library.get(list).unwrap().entries()[1].id;
    // Still loading as it saves, it waits all the same.
    rig.controller
        .apply(PlaybackAction::PlayEntry(list, second));
    assert_eq!(rig.controller.state().player.status, Status::Loading);
    rig.controller.unsaved = Some(Instant::now() - SAVE_DELAY);
    assert!(
        rig.controller
            .tick()
            .is_some_and(|wait| wait <= crate::controller::sync::SETTLE)
    );
    assert!(jobs(&mut rig).is_empty(), "not as it starts");
    rig.tell(Event::Player(PlayerSnapshot {
        status: Status::Playing,
        ..PlayerSnapshot::default()
    }));
    let syncing = rig.controller.syncing.get_mut(&list).unwrap();
    syncing.moved.as_mut().unwrap().1 -= crate::controller::sync::SETTLE;
    rig.controller.tick();
    let job = jobs(&mut rig).pop().expect("written once settled");
    assert_eq!(job.position.unwrap().song, Some(item(2)));
    assert!(rig.controller.syncing[&list].moved.is_none());
}

#[test]
fn the_same_song_and_q_marks_alone_are_not_written() {
    let mut rig = Rig::new("sync-same");
    let list = synced_gym(&mut rig);
    jobs(&mut rig);
    let entries = rig
        .controller
        .state()
        .library
        .get(list)
        .unwrap()
        .entries()
        .to_vec();
    rig.controller
        .apply(PlaybackAction::PlayEntry(list, entries[0].id));
    rig.controller.apply(PlaybackAction::Stop);
    rig.controller
        .apply(PlaylistsAction::ToggleMarks(vec![entries[1].id]));
    rig.tell(Event::Player(PlayerSnapshot::default()));
    rig.controller.unsaved = Some(Instant::now() - SAVE_DELAY);
    rig.controller.tick();
    assert!(jobs(&mut rig).iter().all(|job| job.position.is_none()));
}

#[test]
fn stopping_writes_the_song_at_once() {
    let mut rig = Rig::new("sync-stop");
    let list = synced_gym(&mut rig);
    jobs(&mut rig);
    let second = rig.controller.state().library.get(list).unwrap().entries()[1].id;
    rig.controller
        .apply(PlaybackAction::PlayEntry(list, second));
    rig.controller.apply(PlaybackAction::Stop);
    rig.tell(Event::Player(PlayerSnapshot::default()));
    rig.controller.unsaved = Some(Instant::now() - SAVE_DELAY);
    rig.controller.tick();
    let job = jobs(&mut rig).pop().expect("written as it stops");
    assert_eq!(job.position.unwrap().song, Some(item(2)));
}

#[test]
fn coming_back_reads_the_synced_playlists_again() {
    let mut rig = Rig::new("sync-back");
    synced_gym(&mut rig);
    rig.sent();
    rig.controller.apply(SettingsAction::NetworkBack);
    assert!(rig.sent().iter().any(|c| matches!(c, Command::SyncFolder { .. })));
}

#[test]
fn a_change_to_the_list_of_playlists_reads_the_folder() {
    let mut rig = Rig::new("sync-list");
    ready(&mut rig);
    rig.sent();
    rig.tell(Event::PlaylistsChanged);
    assert!(rig.sent().iter().any(|c| matches!(c, Command::SyncFolder { .. })));
    // One being made here, in the folder before Spotify answered,
    // isn't opened as another tab.
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1, 2])));
    let list = rig.controller.state().viewed;
    rig.controller.apply(SyncAction::SetSync(list, true));
    let tabs = rig.controller.state().library.playlists().len();
    rig.tell(folder(&[(URI, "Playlist")], &[]));
    rig.tell(Event::SyncCreated {
        list,
        result: Ok(URI.into()),
    });
    let library = &rig.controller.state().library;
    assert_eq!(library.playlists().len(), tabs);
    assert_eq!(library.synced(URI).map(|l| l.id), Some(list));
}

#[test]
fn stopped_it_goes_from_spotify_closed_it_stays_and_deleted_it_closes() {
    let mut rig = Rig::new("sync-stop-unlist");
    let list = synced_gym(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::SetSync(list, false));
    let gym = rig.controller.state().library.get(list).unwrap();
    assert!(gym.sync.is_none());
    assert_eq!(gym.len(), 2);
    assert!(gym.entries().iter().all(|e| e.item.is_none()));
    // Stopped, its Spotify playlist is deleted, and it stays here,
    // with nothing for UNDO to put back.
    let notice = rig
        .sent()
        .into_iter()
        .find_map(|c| match c {
            Command::UnlistSpotifyPlaylist {
                playlist, notice, ..
            } if playlist == URI => Some(notice),
            _ => None,
        })
        .expect("deleted on Spotify");
    assert_eq!(
        notice,
        "Gym isn't synced any more: it's gone from Spotify, and only here."
    );
    rig.tell(Event::SpotifyUnlisted {
        result: Ok(Unlisted {
            playlist: URI.into(),
            name: "Gym".into(),
            at: 1,
            item: vec![1],
            notice,
        }),
        undo: false,
    });
    assert!(rig.controller.state().library.get(list).is_some());
    assert_eq!(rig.controller.state().browse.undo, None);

    let list = {
        rig.controller.apply(SyncAction::SetSync(list, true));
        rig.tell(Event::SyncCreated {
            list,
            result: Ok(URI.into()),
        });
        list
    };
    rig.sent();
    // Closed here, it's only gone from here.
    rig.controller.apply(PlaylistsAction::ClosePlaylist(list));
    assert!(rig.controller.state().library.get(list).is_none());
    assert!(rig.sent().is_empty());
    // Deleted from Browse, its open tab closes too.
    let road = synced_gym_named(&mut rig, "spotify:playlist:road");
    rig.tell(Event::SpotifyPlaylists(Ok(vec![SpotifyPlaylist {
        uri: "spotify:playlist:road".into(),
        name: "Gym".into(),
        tracks: 2,
        owner: None,
        private: true,
    }])));
    rig.controller
        .apply(SpotifyListsAction::UnlistSpotifyPlaylist(
            "spotify:playlist:road".into(),
        ));
    let notice = rig
        .sent()
        .into_iter()
        .find_map(|c| match c {
            Command::UnlistSpotifyPlaylist { notice, .. } => Some(notice),
            _ => None,
        })
        .expect("sent to Spotify");
    assert_eq!(notice, "Deleted “Gym” on Spotify and every device.");
    rig.tell(Event::SpotifyUnlisted {
        result: Ok(Unlisted {
            playlist: "spotify:playlist:road".into(),
            name: "Gym".into(),
            at: 1,
            item: vec![1],
            notice,
        }),
        undo: false,
    });
    let list = road;
    assert!(rig.controller.state().library.get(list).is_none());
}

#[test]
fn a_reorder_of_a_synced_playlist_is_sent_and_so_is_its_undo_keeping_the_ids() {
    let mut rig = Rig::new("sync-reorder");
    let list = synced_gym(&mut rig);
    rig.controller
        .apply(PlaylistsAction::Reorder(list, Order::Reversed));
    rig.controller.save();
    let job = jobs(&mut rig).pop().expect("sent");
    let sent: Vec<_> = job.local.iter().map(|(_, id, _)| id.clone()).collect();
    assert_eq!(sent, [Some(item(2)), Some(item(1))]);
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[2, 1], None)),
    });
    assert!(rig.controller.state().can_undo_reorder(), "only sent");

    rig.controller.apply(PlaylistsAction::UndoReorder);
    rig.controller.save();
    let job = jobs(&mut rig).pop().expect("sent back");
    let sent: Vec<_> = job.local.iter().map(|(_, id, _)| id.clone()).collect();
    assert_eq!(sent, [Some(item(1)), Some(item(2))]);
}

#[test]
fn a_change_from_another_device_ends_the_undo() {
    let mut rig = Rig::new("sync-reorder-remote");
    let list = synced_gym(&mut rig);
    rig.controller
        .apply(PlaylistsAction::Reorder(list, Order::Reversed));
    rig.controller.save();
    let job = jobs(&mut rig).pop().expect("sent");
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], None)),
    });
    assert!(!rig.controller.state().can_undo_reorder());
}

/// Song `n`, as from a source other than Spotify.
fn not_spotify(n: u64) -> TrackRef {
    TrackRef {
        uri: format!("mega:folder:{n}#key").into(),
        ..entry(n).track
    }
}

#[test]
fn a_playlist_with_songs_not_from_spotify_isnt_synced() {
    let mut rig = Rig::new("sync-not-spotify");
    ready(&mut rig);
    let mut songs = tracks([1]);
    songs.push(not_spotify(2));
    rig.controller.apply(PlaylistsAction::NewPlaylistWith(songs));
    let list = rig.controller.state().viewed;
    rig.sent();
    rig.controller.apply(SyncAction::SetSync(list, true));
    let state = rig.controller.state();
    assert!(state.library.get(list).unwrap().sync.is_none());
    assert!(state.error.as_deref().unwrap().contains("a song not from Spotify"));
    assert!(!rig.sent().iter().any(|c| matches!(c, Command::CreateSynced { .. })));
}

#[test]
fn a_synced_playlist_takes_only_the_songs_from_spotify() {
    let mut rig = Rig::new("sync-takes-spotify");
    let list = synced_gym(&mut rig);
    let mut songs = tracks([3]);
    songs.push(not_spotify(4));
    songs.extend(tracks([5]));
    songs.push(not_spotify(6));
    rig.controller.apply(PlaylistsAction::CopyTo(list, songs));
    assert_eq!(titles(&rig, list), titles_of([1, 2, 3, 5]));
    let notice = rig.controller.state().notice.clone().unwrap();
    assert_eq!(notice, "Added 2 songs to Gym, leaving out 2 not from Spotify");
    // None from Spotify: nothing added, and why.
    rig.controller
        .apply(PlaylistsAction::CopyTo(list, vec![not_spotify(7)]));
    rig.controller.apply(BrowseAction::SetTarget(list));
    rig.controller
        .apply(PlaybackAction::PlayNow(not_spotify(8)));
    assert_eq!(titles(&rig, list), titles_of([1, 2, 3, 5]));
    let error = rig.controller.state().error.clone().unwrap();
    assert!(error.contains("synced with Spotify"), "{error}");
}

#[test]
fn songs_a_synced_playlist_leaves_out_stay_where_they_were() {
    let mut rig = Rig::new("sync-move-spotify");
    let list = synced_gym(&mut rig);
    let mut songs = tracks([3]);
    songs.push(not_spotify(4));
    rig.controller.apply(PlaylistsAction::NewPlaylistWith(songs));
    let from = rig.controller.state().viewed;
    let rows: Vec<_> = rig.controller.state().library.get(from).unwrap()
        .entries()
        .iter()
        .map(|entry| entry.id)
        .collect();
    rig.controller
        .apply(PlaylistsAction::MoveTo(from, list, rows.clone()));
    assert_eq!(titles(&rig, list), titles_of([1, 2, 3]));
    assert_eq!(titles(&rig, from), vec![not_spotify(4).title]);
    let notice = rig.controller.state().notice.clone().unwrap();
    assert_eq!(notice, "Moved 1 song to Gym, leaving out 1 not from Spotify");
    // None of them taken: none moved.
    rig.controller
        .apply(PlaylistsAction::MoveTo(from, list, vec![rows[1]]));
    assert_eq!(titles(&rig, from), vec![not_spotify(4).title]);
    assert!(rig.controller.state().error.is_some());
}

fn titles_of(ids: impl IntoIterator<Item = u64>) -> Vec<String> {
    tracks(ids).into_iter().map(|track| track.title).collect()
}

#[test]
fn a_synced_playlist_s_duplicate_is_local() {
    let mut rig = Rig::new("sync-duplicate");
    let list = synced_gym(&mut rig);
    rig.sent();
    rig.controller.apply(PlaylistsAction::DuplicatePlaylist(list));
    let state = rig.controller.state();
    let copy = state.library.get(state.viewed).unwrap();
    assert_eq!(copy.name, "Gym (copy)");
    assert!(!copy.synced());
    assert!(copy.entries().iter().all(|entry| entry.item.is_none()));
    assert_eq!(titles(&rig, copy.id), titles(&rig, list));
    assert!(state.library.get(list).unwrap().synced());
    // Nothing for Spotify.
    rig.controller.save();
    assert!(jobs(&mut rig).is_empty());
}

pub(super) const MINE: &str = "spotify:playlist:mine";

/// The account's playlists as Browse read them: "Mine", and someone
/// else's "Theirs".
pub(super) fn listed(rig: &mut Rig) {
    let playlist = |uri: &str, name: &str, owner: Option<&str>| SpotifyPlaylist {
        uri: uri.into(),
        name: name.into(),
        tracks: 2,
        owner: owner.map(String::from),
        private: false,
    };
    rig.tell(Event::SpotifyPlaylists(Ok(vec![
        playlist(MINE, "Gym", None),
        playlist("spotify:playlist:theirs", "Theirs", Some("Them")),
    ])));
}

/// The account's playlist "Gym", of songs 1 and 2, opened as a tab.
pub(super) fn opened_gym(rig: &mut Rig) -> PlaylistId {
    ready(rig);
    listed(rig);
    open_gym(rig)
}

/// "Gym" opened as a tab, whether YOUR SPOTIFY was read or not.
fn open_gym(rig: &mut Rig) -> PlaylistId {
    rig.sent();
    rig.controller
        .apply(SyncAction::OpenAsTab(MINE.into(), "Gym".into()));
    let list = rig.controller.state().viewed;
    assert_eq!(rig.controller.state().library.get(list).unwrap().name, "Gym");
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::Waiting)
    );
    let job = jobs(rig).pop().expect("read at once");
    assert_eq!(job.uri, MINE);
    assert!(job.base.is_empty() && job.local.is_empty());
    assert_eq!(job.rename, None);
    // Whatever its description says, it isn't a position.
    let theirs = Position {
        song: Some(item(2)),
        resume_s: 0,
        saved_at: u64::MAX / 2,
        marks: Vec::new(),
    };
    let mut answer = done(&job, &[1, 2], Some(theirs));
    answer.tracks = vec![
        (item(1), Some(entry(1).track)),
        (item(2), Some(entry(2).track)),
    ];
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    list
}

pub(super) fn link(rig: &Rig, list: PlaylistId) -> Option<Link> {
    rig.controller.state().library.get(list)?.sync.clone()
}

#[test]
fn a_playlist_opened_as_a_tab_comes_in_whole_and_keeps_its_position_here() {
    let mut rig = Rig::new("opened-whole");
    let list = opened_gym(&mut rig);
    assert_eq!(titles(&rig, list), ["Song 1", "Song 2"]);
    let gym = rig.controller.state().library.get(list).unwrap();
    // Spotify's description moved nothing.
    assert_eq!(gym.get(gym.cursor().unwrap()).unwrap().track.title, "Song 1");
    let link = link(&rig, list).unwrap();
    assert_eq!(link.kind, LinkKind::Opened);
    assert_eq!(link.account, "me");
    assert_eq!(link.base, [item(1), item(2)]);
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::UpToDate)
    );
    // Not one of the Spotless folder's.
    assert!(!rig.controller.state().library.synced_seen.contains(&MINE.to_string()));
    // No position written, now or as it moves on.
    rig.controller.save();
    assert!(jobs(&mut rig).is_empty());
    let second = rig.controller.state().library.get(list).unwrap().entries()[1].id;
    rig.controller.apply(PlaybackAction::PlayEntry(list, second));
    rig.controller.save();
    assert!(jobs(&mut rig).iter().all(|job| job.position.is_none()));
}

#[test]
fn a_tab_opened_from_spotify_sends_its_edits_and_takes_spotifys() {
    let mut rig = Rig::new("opened-two-way");
    let list = opened_gym(&mut rig);
    let first = rig.controller.state().library.get(list).unwrap().entries()[0].id;
    rig.controller
        .apply(PlaylistsAction::Remove(list, vec![first]));
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Gym 2".into()));
    rig.controller.save();
    let job = jobs(&mut rig).pop().expect("sent");
    assert_eq!(job.base, [item(1), item(2)]);
    assert_eq!(job.local.len(), 1);
    assert_eq!(job.rename.as_deref(), Some("Gym 2"));
    assert_eq!(job.position, None);
    let mut answer = done(&job, &[2], None);
    answer.remote.name = "Gym 2".into();
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    assert_eq!(titles(&rig, list), ["Song 2"]);

    // Changed on Spotify: added to and renamed there.
    rig.tell(Event::PlaylistChanged(Changed {
        uri: MINE.into(),
        revision: vec![9],
    }));
    let job = jobs(&mut rig).pop().expect("read again");
    let mut answer = done(&job, &[2, 3], None);
    answer.remote.name = "Leg day".into();
    answer.tracks = vec![(item(3), Some(entry(3).track))];
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    assert_eq!(titles(&rig, list), ["Song 2", "Song 3"]);
    let gym = rig.controller.state().library.get(list).unwrap();
    assert_eq!(gym.name, "Leg day");
}

#[test]
fn opening_a_playlist_open_already_shows_its_tab() {
    let mut rig = Rig::new("opened-again");
    let list = opened_gym(&mut rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([5])));
    let count = rig.controller.state().library.playlists().len();
    rig.controller
        .apply(SyncAction::OpenAsTab(MINE.into(), "Gym".into()));
    assert_eq!(rig.controller.state().viewed, list);
    assert_eq!(rig.controller.state().library.playlists().len(), count);
}

#[test]
fn only_spotify_playlists_open_as_tabs_signed_in() {
    let mut rig = Rig::new("opened-refused");
    let count = rig.controller.state().library.playlists().len();
    rig.controller
        .apply(SyncAction::OpenAsTab(MINE.into(), "Gym".into()));
    assert!(rig.controller.state().error.is_some());
    ready(&mut rig);
    listed(&mut rig);
    // Nor Liked Songs.
    rig.controller.apply(SyncAction::OpenAsTab(
        crate::spotify::catalog::LIKED_SONGS.into(),
        "Liked Songs".into(),
    ));
    assert_eq!(rig.controller.state().library.playlists().len(), count);
    assert!(jobs(&mut rig).is_empty());
}

pub(super) const THEIRS: &str = "spotify:playlist:theirs";

/// Someone else's playlist "Theirs", of songs 1 and 2, opened as a tab.
pub(super) fn opened_theirs(rig: &mut Rig) -> PlaylistId {
    ready(rig);
    listed(rig);
    rig.sent();
    rig.controller
        .apply(SyncAction::OpenAsTab(THEIRS.into(), "Theirs".into()));
    let list = rig.controller.state().viewed;
    let job = jobs(rig).pop().expect("read at once");
    assert_eq!(job.uri, THEIRS);
    let mut answer = done(&job, &[1, 2], None);
    answer.remote.name = "Theirs".into();
    answer.tracks = vec![
        (item(1), Some(entry(1).track)),
        (item(2), Some(entry(2).track)),
    ];
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    list
}

#[test]
fn a_followed_playlist_opens_read_only_and_takes_spotifys_changes() {
    let mut rig = Rig::new("followed-read-only");
    let list = opened_theirs(&mut rig);
    assert_eq!(titles(&rig, list), ["Song 1", "Song 2"]);
    let tab = rig.controller.state().library.get(list).unwrap();
    assert!(tab.read_only());
    let (first, second) = (tab.entries()[0].id, tab.entries()[1].id);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([5])));
    let other = rig.controller.state().viewed;
    let fifth = rig.controller.state().library.get(other).unwrap().entries()[0].id;

    let refused = |rig: &mut Rig, action: Action| {
        rig.controller.apply(PlaylistsAction::SelectPlaylist(list));
        rig.controller.state.error = None;
        rig.controller.apply(action);
        let error = rig.controller.state().error.clone().expect("refused");
        assert_eq!(
            error,
            "“Theirs” is someone else's playlist: Duplicate it to change it."
        );
        assert_eq!(titles(rig, list), ["Song 1", "Song 2"]);
        assert_eq!(rig.controller.state().library.get(list).unwrap().name, "Theirs");
    };
    refused(&mut rig, PlaylistsAction::Remove(list, vec![first]).into());
    refused(&mut rig, PlaylistsAction::Move(vec![second], 0).into());
    refused(&mut rig, PlaylistsAction::RenamePlaylist(list, "Mine".into()).into());
    refused(&mut rig, PlaylistsAction::Reorder(list, Order::Shuffled).into());
    refused(&mut rig, PlaylistsAction::CopyTo(list, tracks([3])).into());
    refused(&mut rig, PlaylistsAction::MoveTo(list, other, vec![first]).into());
    let before = rig.controller.state().library.get(other).unwrap().len();
    refused(&mut rig, PlaylistsAction::MoveTo(other, list, vec![fifth]).into());
    assert_eq!(rig.controller.state().library.get(other).unwrap().len(), before);

    // Q marks are this device's.
    rig.controller.apply(PlaylistsAction::ToggleMarks(vec![second]));
    assert_eq!(rig.controller.state().library.get(list).unwrap().mark_number(second), Some(1));

    // Nothing is sent but a read; Spotify's changes come in.
    rig.controller.save();
    assert!(jobs(&mut rig).is_empty());
    rig.tell(Event::PlaylistChanged(Changed {
        uri: THEIRS.into(),
        revision: vec![9],
    }));
    let job = jobs(&mut rig).pop().expect("read again");
    assert_eq!(job.rename, None);
    let mut answer = done(&job, &[2, 3], None);
    answer.remote.name = "Theirs now".into();
    answer.tracks = vec![(item(3), Some(entry(3).track))];
    rig.tell(Event::Synced {
        list,
        result: Ok(answer),
    });
    assert_eq!(titles(&rig, list), ["Song 2", "Song 3"]);
    assert_eq!(rig.controller.state().library.get(list).unwrap().name, "Theirs now");

    // Its copy is a plain one, to change at will.
    rig.controller.apply(PlaylistsAction::DuplicatePlaylist(list));
    let copy = rig.controller.state().viewed;
    assert!(!rig.controller.state().library.get(copy).unwrap().read_only());
}

#[test]
fn unfollowing_a_tab_keeps_it_here_and_undo_ties_it_again() {
    let mut rig = Rig::new("followed-unfollow");
    let list = opened_theirs(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::RemoveFromSpotify(list));
    let notice = rig
        .sent()
        .into_iter()
        .find_map(|c| match c {
            Command::UnlistSpotifyPlaylist {
                playlist, notice, ..
            } if playlist == THEIRS => Some(notice),
            _ => None,
        })
        .expect("unfollowed on Spotify");
    assert_eq!(notice, "Unfollowed “Theirs”: its tab stays, only here.");
    let unlisted = Unlisted {
        playlist: THEIRS.into(),
        name: "Theirs".into(),
        at: 1,
        item: vec![1],
        notice,
    };
    rig.tell(Event::SpotifyUnlisted {
        result: Ok(unlisted.clone()),
        undo: false,
    });
    assert_eq!(link(&rig, list), None);
    assert_eq!(titles(&rig, list), ["Song 1", "Song 2"]);
    // Local now: changed at will.
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Mine".into()));
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Theirs".into()));
    assert_eq!(rig.controller.state().error, None);
    rig.controller.apply(SpotifyListsAction::UndoSpotifyRemoval);
    rig.tell(Event::SpotifyUnlisted {
        result: Ok(unlisted),
        undo: true,
    });
    let link = link(&rig, list).expect("tied again");
    assert!(link.followed);
}

#[test]
fn a_playlist_of_the_spotless_folder_opens_synced() {
    let mut rig = Rig::new("opened-folder");
    ready(&mut rig);
    rig.tell(folder(&[(URI, "Gym")], &[]));
    let list = rig.controller.state().viewed;
    rig.controller
        .apply(PlaylistsAction::ClosePlaylist(list));
    rig.controller
        .apply(SyncAction::OpenAsTab(URI.into(), "Gym".into()));
    let list = rig.controller.state().viewed;
    assert_eq!(link(&rig, list).unwrap().kind, LinkKind::Synced);
}

#[test]
fn a_tab_whose_playlist_was_deleted_on_spotify_stays_as_a_local_one() {
    let mut rig = Rig::new("opened-gone");
    let list = opened_gym(&mut rig);
    rig.tell(Event::SyncGone { list });
    assert_eq!(link(&rig, list), None);
    assert_eq!(titles(&rig, list), ["Song 1", "Song 2"]);
    let gym = rig.controller.state().library.get(list).unwrap();
    assert!(gym.entries().iter().all(|entry| entry.item.is_none()));
    assert_eq!(rig.controller.state().sync.get(&list), None);
    assert_eq!(
        rig.controller.state().notice.as_deref(),
        Some("“Gym” was deleted on Spotify, so it's only here now.")
    );
}

#[test]
fn only_the_account_that_opened_it_says_its_playlist_is_gone() {
    let mut rig = Rig::new("opened-gone-other");
    let list = opened_gym(&mut rig);
    rig.tell(Event::Session(SessionState::Ready {
        user: "someone".into(),
    }));
    rig.tell(Event::SyncGone { list });
    assert!(link(&rig, list).is_some());
    assert!(matches!(
        rig.controller.state().sync.get(&list),
        Some(SyncStatus::Failed(_))
    ));
}

#[test]
fn a_synced_playlist_gone_waits_for_the_folders_word() {
    let mut rig = Rig::new("synced-gone");
    let list = synced_gym(&mut rig);
    rig.tell(Event::SyncGone { list });
    assert!(link(&rig, list).is_some());
    assert!(matches!(
        rig.controller.state().sync.get(&list),
        Some(SyncStatus::Failed(_))
    ));
}

#[test]
fn a_tab_whose_playlist_is_deleted_from_browse_stays_and_undo_ties_it_again() {
    let mut rig = Rig::new("opened-unlisted");
    let list = opened_gym(&mut rig);
    rig.sent();
    rig.controller
        .apply(SpotifyListsAction::UnlistSpotifyPlaylist(MINE.into()));
    let notice = rig
        .sent()
        .into_iter()
        .find_map(|c| match c {
            Command::UnlistSpotifyPlaylist { notice, .. } => Some(notice),
            _ => None,
        })
        .expect("sent to Spotify");
    assert_eq!(notice, "Deleted “Gym” on Spotify: its tab stays, only here.");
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
    assert_eq!(link(&rig, list), None);
    assert_eq!(titles(&rig, list), ["Song 1", "Song 2"]);

    rig.controller.apply(SpotifyListsAction::UndoSpotifyRemoval);
    rig.tell(Event::SpotifyUnlisted {
        result: Ok(unlisted),
        undo: true,
    });
    let link = link(&rig, list).expect("tied again");
    assert_eq!(link.kind, LinkKind::Opened);
    let job = jobs(&mut rig).pop().expect("read again");
    assert_eq!(job.base, [item(1), item(2)]);
    let sent: Vec<_> = job.local.iter().map(|(_, item, _)| item.clone()).collect();
    assert_eq!(sent, [Some(item(1)), Some(item(2))]);
}

#[test]
fn stopping_syncing_never_deletes_a_playlist_opened_as_a_tab() {
    let mut rig = Rig::new("opened-no-stop");
    let list = opened_gym(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::SetSync(list, false));
    assert!(link(&rig, list).is_some());
    assert!(rig.sent().is_empty());
}

#[test]
fn the_folder_read_leaves_tabs_opened_from_spotify_alone() {
    let mut rig = Rig::new("opened-folder-read");
    let list = opened_gym(&mut rig);
    rig.tell(Event::Session(SessionState::Connecting));
    ready(&mut rig);
    let linked = rig
        .sent()
        .into_iter()
        .find_map(|c| match c {
            Command::SyncFolder { linked } => Some(linked),
            _ => None,
        })
        .expect("the folder read");
    assert!(linked.is_empty());
    rig.tell(folder(&[], &[]));
    // Caught up with all the same.
    assert!(jobs(&mut rig).iter().any(|job| job.uri == MINE));
    assert!(link(&rig, list).is_some());
}

#[test]
fn songs_from_elsewhere_are_left_out_of_a_tab_on_spotify() {
    let mut rig = Rig::new("opened-mixed");
    let list = opened_gym(&mut rig);
    rig.controller
        .apply(PlaylistsAction::CopyTo(list, vec![not_spotify(7)]));
    assert_eq!(
        rig.controller.state().error.as_deref(),
        Some("Gym is on Spotify, which takes only its own songs.")
    );
}

#[test]
fn removing_a_tab_from_spotify_deletes_its_playlist_and_keeps_the_tab() {
    let mut rig = Rig::new("opened-remove");
    // YOUR SPOTIFY not read: sent all the same.
    ready(&mut rig);
    let list = open_gym(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::RemoveFromSpotify(list));
    let (playlist, notice) = rig
        .sent()
        .into_iter()
        .find_map(|c| match c {
            Command::UnlistSpotifyPlaylist {
                playlist, notice, ..
            } => Some((playlist, notice)),
            _ => None,
        })
        .expect("sent to Spotify");
    assert_eq!(playlist, MINE);
    assert_eq!(notice, "Deleted “Gym” on Spotify: its tab stays, only here.");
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
    assert_eq!(link(&rig, list), None);
    assert_eq!(titles(&rig, list), ["Song 1", "Song 2"]);
    rig.controller.apply(SpotifyListsAction::UndoSpotifyRemoval);
    rig.tell(Event::SpotifyUnlisted {
        result: Ok(unlisted),
        undo: true,
    });
    assert_eq!(link(&rig, list).map(|link| link.kind), Some(LinkKind::Opened));
}

#[test]
fn removing_from_spotify_takes_the_playlist_off_your_spotify_at_once() {
    let mut rig = Rig::new("opened-remove-listed");
    let list = opened_gym(&mut rig);
    listed(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::RemoveFromSpotify(list));
    assert!(
        rig.sent()
            .iter()
            .any(|c| matches!(c, Command::UnlistSpotifyPlaylist { playlist, .. } if playlist == MINE))
    );
    assert!(rig.controller.state().browse.spotify_playlist(MINE).is_none());
}

#[test]
fn only_tabs_opened_from_spotify_and_by_their_account_are_removed() {
    let mut rig = Rig::new("opened-remove-not");
    let synced = synced_gym(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::RemoveFromSpotify(synced));
    assert!(rig.sent().is_empty());

    let mut rig = Rig::new("opened-remove-other");
    let list = opened_gym(&mut rig);
    rig.tell(Event::Session(SessionState::Ready {
        user: "someone".into(),
    }));
    rig.sent();
    rig.controller.apply(SyncAction::RemoveFromSpotify(list));
    assert!(
        !rig.sent()
            .iter()
            .any(|c| matches!(c, Command::UnlistSpotifyPlaylist { .. }))
    );
    assert!(rig.controller.state().error.is_some());
    assert!(link(&rig, list).is_some());
}

/// A local tab "Gym" of songs 1 and 2, put on Spotify, its songs sent.
fn put_gym(rig: &mut Rig) -> PlaylistId {
    ready(rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1, 2])));
    let list = rig.controller.state().viewed;
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Gym".into()));
    rig.sent();
    rig.controller.apply(SyncAction::PutOnSpotify(list));
    assert!(rig.sent().iter().any(
        |c| matches!(c, Command::PutOnSpotify { list: l, name } if *l == list && name == "Gym")
    ));
    let gym = rig.controller.state().library.get(list).unwrap();
    // The cloud at once, waiting.
    assert!(gym.on_spotify() && !gym.on_spotify_made());
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::Waiting)
    );
    rig.tell(Event::PutOnSpotify {
        list,
        result: Ok(MINE.into()),
    });
    assert!(rig.controller.state().notice.as_deref().unwrap().contains("on Spotify now"));
    let job = jobs(rig).pop().expect("its songs sent");
    assert_eq!(job.uri, MINE);
    assert!(job.base.is_empty());
    assert_eq!(job.local.len(), 2);
    assert_eq!(job.position, None);
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], None)),
    });
    list
}

#[test]
fn a_tab_put_on_spotify_is_kept_the_same_as_its_new_playlist() {
    let mut rig = Rig::new("put-on-spotify");
    let list = put_gym(&mut rig);
    let link = link(&rig, list).unwrap();
    assert_eq!(link.kind, LinkKind::Opened);
    assert_eq!(link.account, "me");
    assert!(!link.followed && link.meta.is_none());
    assert_eq!(link.base, [item(1), item(2)]);
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::UpToDate)
    );
    // Not one of the Spotless folder's: its position stays here.
    assert!(!rig.controller.state().library.synced_seen.contains(&MINE.to_string()));
    let second = rig.controller.state().library.get(list).unwrap().entries()[1].id;
    rig.controller.apply(PlaybackAction::PlayEntry(list, second));
    rig.controller.save();
    assert!(jobs(&mut rig).iter().all(|job| job.position.is_none()));
    // And it can go on all devices now.
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    assert!(rig.sent().iter().any(|c| matches!(c, Command::Tick { real, .. } if real == MINE)));
}

#[test]
fn only_a_tab_of_spotify_songs_is_put_on_spotify_signed_in() {
    let mut rig = Rig::new("put-on-spotify-refused");
    let mut songs = tracks([1]);
    songs.push(not_spotify(2));
    songs.push(not_spotify(3));
    rig.controller.apply(PlaylistsAction::NewPlaylistWith(songs));
    let list = rig.controller.state().viewed;
    rig.controller.apply(SyncAction::PutOnSpotify(list));
    assert!(rig.controller.state().error.as_deref().unwrap().contains("Sign in"));
    ready(&mut rig);
    rig.sent();
    rig.controller.apply(SyncAction::PutOnSpotify(list));
    let state = rig.controller.state();
    assert!(state.library.get(list).unwrap().sync.is_none());
    assert!(state.error.as_deref().unwrap().contains("2 songs not from Spotify"));
    assert!(!rig.sent().iter().any(|c| matches!(c, Command::PutOnSpotify { .. })));
}

#[test]
fn not_put_on_spotify_the_tab_stays_local_and_says_why() {
    let mut rig = Rig::new("put-on-spotify-fails");
    ready(&mut rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1])));
    let list = rig.controller.state().viewed;
    rig.controller.apply(SyncAction::PutOnSpotify(list));
    // Nothing to remove or tick while it's being made.
    rig.sent();
    rig.controller.apply(SyncAction::RemoveFromSpotify(list));
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    assert!(rig.sent().is_empty());
    rig.tell(Event::PutOnSpotify {
        list,
        result: Err("no".into()),
    });
    let state = rig.controller.state();
    assert!(state.library.get(list).unwrap().sync.is_none());
    assert_eq!(state.sync.get(&list), None);
    assert!(state.error.as_deref().unwrap().contains("Couldn't put"));
}

#[test]
fn a_tab_still_being_put_on_spotify_as_the_app_closes_stays_local() {
    let mut rig = Rig::new("put-on-spotify-closed");
    ready(&mut rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1])));
    let list = rig.controller.state().viewed;
    rig.controller.apply(SyncAction::PutOnSpotify(list));
    rig.controller.save();
    let (library, _) = store::load_library(&rig.controller.paths);
    let saved = library.get(list).unwrap();
    assert!(saved.sync.is_none());
    assert_eq!(saved.len(), 1);
}
