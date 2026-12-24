//! Playlists on Spotify.

use super::*;
use crate::controller::sync::{GAP, SETTLE};
use crate::model::sync::{Doing, ItemId, Link, Position, Turn};
use crate::spotify::synced::{Changed, Done, Job, Remote};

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

/// Gym's metadata playlist, on all devices.
const GYM_META: &str = "spotify:playlist:gym-meta";

/// A playlist "Gym" of songs 1 and 2, put on Spotify and on all devices,
/// its songs and position sent.
fn synced_gym(rig: &mut Rig) -> PlaylistId {
    ready(rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1, 2])));
    let list = rig.controller.state().viewed;
    rig.controller
        .apply(PlaylistsAction::RenamePlaylist(list, "Gym".into()));
    rig.controller.apply(SyncAction::PutOnSpotify(list));
    rig.tell(Event::PutOnSpotify {
        list,
        result: Ok(URI.into()),
    });
    let job = jobs(rig).pop().expect("sent whole");
    assert_eq!(job.uri, URI);
    assert!(job.base.is_empty());
    assert!(job.local.iter().all(|(_, item, _)| item.is_none()));
    assert_eq!(job.position, None);
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], None)),
    });
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    rig.tell(Event::Ticked {
        list,
        result: Ok(GYM_META.into()),
    });
    // On all devices, where it's up to follows.
    let job = jobs(rig).pop().expect("the position");
    assert_eq!(job.meta.as_deref(), Some(GYM_META));
    let position = job.position.clone().expect("a position");
    assert_eq!(position.song, Some(item(1)));
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], Some(position))),
    });
    rig.sent();
    list
}

fn titles(rig: &Rig, list: PlaylistId) -> Vec<String> {
    super::titles(rig, list)
}

#[test]
fn a_playlist_on_all_devices_is_sent_whole_then_its_position() {
    let mut rig = Rig::new("sync-whole");
    let list = synced_gym(&mut rig);
    let state = rig.controller.state();
    let gym = state.library.get(list).unwrap();
    let items: Vec<_> = gym.entries().iter().map(|e| e.item.clone()).collect();
    assert_eq!(items, [Some(item(1)), Some(item(2))]);
    assert_eq!(state.sync.get(&list), Some(&SyncStatus::UpToDate));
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
        turn: None,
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

/// As if `by` had gone by since the positions of `list` last changed and
/// were last sent.
fn later(rig: &mut Rig, list: PlaylistId, by: Duration) {
    let syncing = rig.controller.syncing.get_mut(&list).unwrap();
    if let Some(moved) = &mut syncing.moved {
        *moved -= by;
    }
    if let Some((_, sent)) = &mut syncing.sent {
        *sent -= by;
    }
}

/// The player says this of the song loaded, `at_ms` into it.
fn player_at(rig: &mut Rig, status: Status, at_ms: u32) {
    rig.tell(Event::Player(PlayerSnapshot {
        status,
        position_ms: at_ms,
        ..PlayerSnapshot::default()
    }));
}

fn play_song(rig: &mut Rig, list: PlaylistId, n: usize) {
    let song = rig.controller.state().library.get(list).unwrap().entries()[n - 1].id;
    rig.controller.apply(PlaybackAction::PlayEntry(list, song));
    player_at(rig, Status::Playing, 0);
}

/// The positions written as of now, each taken by Spotify.
fn written(rig: &mut Rig, list: PlaylistId) -> Vec<Position> {
    let mut written = Vec::new();
    loop {
        rig.controller.tick();
        let sent = jobs(rig);
        if sent.is_empty() {
            return written;
        }
        for job in sent {
            written.extend(job.position.clone());
            let position = job.position.clone();
            rig.tell(Event::Synced {
                list,
                result: Ok(done(&job, &[1, 2], position)),
            });
        }
    }
}

fn doing(position: &Position) -> Doing {
    position.turn.expect("a turn").doing
}

#[test]
fn play_is_written_at_once_and_the_next_song_once_it_has_played_a_few_seconds() {
    let mut rig = Rig::new("sync-settle");
    let list = synced_gym(&mut rig);
    play_song(&mut rig, list, 1);
    later(&mut rig, list, GAP);
    let wrote = written(&mut rig, list);
    assert_eq!(wrote.len(), 1);
    assert_eq!(
        (wrote[0].song.clone(), doing(&wrote[0])),
        (Some(item(1)), Doing::Playing)
    );
    play_song(&mut rig, list, 2);
    assert!(written(&mut rig, list).is_empty(), "not as it starts");
    later(&mut rig, list, GAP);
    assert!(written(&mut rig, list).is_empty(), "nor skipping through");
    assert!(rig.controller.tick().is_some_and(|wait| wait <= SETTLE));
    later(&mut rig, list, SETTLE);
    let wrote = written(&mut rig, list);
    assert_eq!(wrote.len(), 1);
    assert_eq!(wrote[0].song, Some(item(2)));
}

#[test]
fn moving_within_the_song_writes_nothing() {
    let mut rig = Rig::new("sync-seek");
    let list = synced_gym(&mut rig);
    play_song(&mut rig, list, 1);
    later(&mut rig, list, GAP);
    written(&mut rig, list);
    for at in [60_000, 5_000, 90_000] {
        rig.controller.apply(PlaybackAction::Seek(at));
        player_at(&mut rig, Status::Playing, at);
        later(&mut rig, list, SETTLE * 10);
        rig.controller.unsaved = Some(Instant::now() - SAVE_DELAY);
        assert!(written(&mut rig, list).is_empty());
    }
    // It goes along with the pause.
    rig.controller.apply(PlaybackAction::TogglePause);
    player_at(&mut rig, Status::Paused, 90_000);
    let wrote = written(&mut rig, list);
    assert_eq!((wrote[0].resume_s, doing(&wrote[0])), (90, Doing::Paused));
}

#[test]
fn play_and_pause_over_and_over_are_written_seldom() {
    let mut rig = Rig::new("sync-toggle");
    let list = synced_gym(&mut rig);
    play_song(&mut rig, list, 1);
    later(&mut rig, list, GAP);
    assert_eq!(written(&mut rig, list).len(), 1);
    for _ in 0..10 {
        player_at(&mut rig, Status::Paused, 1_000);
        assert!(written(&mut rig, list).is_empty());
        player_at(&mut rig, Status::Playing, 1_000);
        assert!(written(&mut rig, list).is_empty());
    }
    player_at(&mut rig, Status::Paused, 1_000);
    assert!(written(&mut rig, list).is_empty());
    later(&mut rig, list, GAP);
    let wrote = written(&mut rig, list);
    assert_eq!(wrote.len(), 1);
    assert_eq!(doing(&wrote[0]), Doing::Paused);
}

#[test]
fn a_position_spotify_doesnt_take_isnt_sent_again_at_once() {
    let mut rig = Rig::new("sync-refused");
    let list = synced_gym(&mut rig);
    play_song(&mut rig, list, 2);
    later(&mut rig, list, GAP);
    rig.controller.tick();
    let job = jobs(&mut rig).pop().expect("play");
    assert!(job.position.is_some());
    // Its metadata playlist couldn't be read.
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], None)),
    });
    assert!(written(&mut rig, list).is_empty());
    later(&mut rig, list, SETTLE);
    assert!(written(&mut rig, list).is_empty());
    later(&mut rig, list, Duration::from_secs(60));
    assert_eq!(written(&mut rig, list).len(), 1);
}

#[test]
fn closing_the_app_leaves_it_paused_where_it_was() {
    let mut rig = Rig::new("sync-close");
    let list = synced_gym(&mut rig);
    play_song(&mut rig, list, 2);
    player_at(&mut rig, Status::Playing, 42_000);
    rig.controller.close();
    let job = jobs(&mut rig).pop().expect("written as it closes");
    let position = job.position.unwrap();
    assert_eq!(
        (position.song.clone(), position.resume_s, doing(&position)),
        (Some(item(2)), 42, Doing::Paused)
    );
}

#[test]
fn in_the_background_it_plays_on() {
    let mut rig = Rig::new("sync-background");
    let list = synced_gym(&mut rig);
    play_song(&mut rig, list, 2);
    rig.controller.save();
    let job = jobs(&mut rig).pop().expect("written at once");
    assert_eq!(doing(&job.position.unwrap()), Doing::Playing);
    assert_eq!(rig.controller.state().transport.playing_list(), Some(list));
}

/// A device, and Spotify's copy of Gym's position that it shares.
fn exchange(devices: &mut [(&mut Rig, PlaylistId)], spotify: &mut Option<Position>) -> usize {
    let mut writes = 0;
    for _ in 0..20 {
        let before = spotify.clone();
        for (rig, list) in devices.iter_mut() {
            rig.controller.tick();
            for job in jobs(rig) {
                if let Some(position) = &job.position
                    && spotify.as_ref().is_none_or(|now| position.newer_than(now))
                {
                    *spotify = Some(position.clone());
                    writes += 1;
                }
                rig.tell(Event::Synced {
                    list: *list,
                    result: Ok(done(&job, &[1, 2], spotify.clone())),
                });
            }
        }
        if *spotify == before {
            return writes;
        }
        for (rig, _) in devices.iter_mut() {
            rig.tell(Event::PlaylistChanged(Changed {
                uri: GYM_META.into(),
                revision: vec![9],
            }));
        }
    }
    panic!("they never stop writing");
}

fn sounds(rig: &Rig, list: PlaylistId) -> bool {
    let state = rig.controller.state();
    state.transport.playing_list() == Some(list) && state.player.status != Status::Paused
}

#[test]
fn play_on_one_device_pauses_the_other_at_its_song_and_back() {
    let mut a = Rig::new("sync-turns-a");
    let mut b = Rig::new("sync-turns-b");
    let (in_a, in_b) = (synced_gym(&mut a), synced_gym(&mut b));
    let mut spotify = None;
    later(&mut a, in_a, SETTLE);
    later(&mut b, in_b, SETTLE);

    play_song(&mut a, in_a, 1);
    assert_eq!(exchange(&mut [(&mut a, in_a), (&mut b, in_b)], &mut spotify), 1);
    assert!(sounds(&a, in_a) && !sounds(&b, in_b));
    // Shown paused there.
    let shown = b.controller.state().now_playing();
    assert_eq!(shown.status, Status::Paused);

    play_song(&mut b, in_b, 2);
    assert_eq!(exchange(&mut [(&mut a, in_a), (&mut b, in_b)], &mut spotify), 1);
    assert!(!sounds(&a, in_a) && sounds(&b, in_b));
    assert_eq!(cursor_title(&a, in_a), "Song 2");
    assert!(a.sent().iter().any(|c| matches!(c, Command::Player(Request::Stop))));
    let notice = a.controller.state().notice.clone();
    assert_eq!(notice.as_deref(), Some("Paused: playing on another device."));

    // However long both wait, neither writes again.
    for _ in 0..5 {
        later(&mut a, in_a, SETTLE * 10);
        later(&mut b, in_b, SETTLE * 10);
        assert_eq!(exchange(&mut [(&mut a, in_a), (&mut b, in_b)], &mut spotify), 0);
    }

    // B pauses: A shows it paused there, and Play goes on from there.
    b.controller.apply(PlaybackAction::TogglePause);
    player_at(&mut b, Status::Paused, 61_000);
    assert_eq!(exchange(&mut [(&mut a, in_a), (&mut b, in_b)], &mut spotify), 1);
    let gym = a.controller.state().library.get(in_a).unwrap();
    assert_eq!(gym.resume_ms, 61_000);
    a.sent();
    a.controller.apply(PlaybackAction::Play);
    assert!(a.sent().iter().any(|c| matches!(
        c,
        Command::Player(Request::Load { position_ms: 61_000, .. })
    )));
    assert_eq!(exchange(&mut [(&mut a, in_a), (&mut b, in_b)], &mut spotify), 1);
    assert!(sounds(&a, in_a));
    assert_eq!(b.controller.state().transport.playing_list(), None);
}

#[test]
fn play_goes_on_from_where_the_other_device_is_by_then() {
    let mut rig = Rig::new("sync-catch-up");
    let list = synced_gym(&mut rig);
    let now = super::super::sync::saved_now();
    let turn = Some(Turn {
        doing: Doing::Playing,
        since: now + 5,
    });
    let theirs = Position {
        song: Some(item(2)),
        resume_s: 0,
        saved_at: now + 5,
        marks: Vec::new(),
        turn,
    };
    arrives(&mut rig, list, theirs);
    // Heard a while ago: they're 30 seconds in by now.
    let link = rig.controller.state.library.get_mut(list).unwrap().sync.as_mut();
    link.unwrap().position.as_mut().unwrap().saved_at = now - 30;
    let again = |rig: &mut Rig| {
        rig.sent();
        rig.controller.apply(PlaybackAction::TogglePause);
        let sent = rig.sent();
        sent.iter().find_map(|command| match command {
            Command::Player(Request::Load { position_ms, .. }) => Some(*position_ms),
            _ => None,
        })
    };
    let at = again(&mut rig).expect("plays");
    assert!((30_000..35_000).contains(&at), "{at}");
}

#[test]
fn moved_within_while_paused_it_plays_from_there() {
    let mut rig = Rig::new("sync-sought");
    let list = synced_gym(&mut rig);
    let now = super::super::sync::saved_now();
    let theirs = Position {
        song: Some(item(2)),
        resume_s: 20,
        saved_at: now + 5,
        marks: Vec::new(),
        turn: Some(Turn {
            doing: Doing::Playing,
            since: now + 5,
        }),
    };
    arrives(&mut rig, list, theirs);
    rig.controller.apply(PlaybackAction::Seek(90_000));
    rig.sent();
    rig.controller.apply(PlaybackAction::TogglePause);
    assert!(rig.sent().iter().any(|c| matches!(
        c,
        Command::Player(Request::Load { position_ms: 90_000, .. })
    )));
}

#[test]
fn another_playlist_playing_here_plays_on() {
    let mut rig = Rig::new("sync-other-list");
    let list = synced_gym(&mut rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([3, 4])));
    let other = rig.controller.state().viewed;
    play_song(&mut rig, other, 1);
    let theirs = Position {
        song: Some(item(2)),
        resume_s: 20,
        saved_at: u64::MAX / 2,
        marks: Vec::new(),
        turn: Some(Turn {
            doing: Doing::Playing,
            since: u64::MAX / 2,
        }),
    };
    arrives(&mut rig, list, theirs);
    assert!(sounds(&rig, other));
    assert_eq!(cursor_title(&rig, list), "Song 2");
}

#[test]
fn waiting_for_the_connection_it_doesnt_go_on_once_another_device_plays() {
    let mut rig = Rig::new("sync-offline-taken");
    let list = synced_gym(&mut rig);
    play_song(&mut rig, list, 1);
    later(&mut rig, list, GAP);
    written(&mut rig, list);
    rig.tell(Event::Cut { position_ms: 9_000 });
    assert!(rig.controller.state().offline);
    // It isn't a pause: it goes on by itself.
    later(&mut rig, list, SETTLE);
    assert!(written(&mut rig, list).is_empty());
    let theirs = Position {
        song: Some(item(2)),
        resume_s: 20,
        saved_at: u64::MAX / 2,
        marks: Vec::new(),
        turn: Some(Turn {
            doing: Doing::Playing,
            since: u64::MAX / 2,
        }),
    };
    arrives(&mut rig, list, theirs);
    assert!(!rig.controller.state().offline);
    rig.sent();
    rig.tell(Event::Reconnected);
    assert!(!rig.sent().iter().any(|c| matches!(c, Command::Player(Request::Load { .. }))));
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
    later(&mut rig, list, GAP);
    rig.controller.tick();
    let job = jobs(&mut rig).pop().expect("written as it stops");
    assert_eq!(job.position.unwrap().song, Some(item(2)));
}

/// Gym plays its first song here, then is `status` (Playing or Paused).
fn first_song_here(rig: &mut Rig, list: PlaylistId, status: Status) {
    let first = rig.controller.state().library.get(list).unwrap().entries()[0].id;
    rig.controller
        .apply(PlaybackAction::PlayEntry(list, first));
    rig.tell(Event::Player(PlayerSnapshot {
        status: Status::Playing,
        ..PlayerSnapshot::default()
    }));
    if status == Status::Paused {
        rig.controller.apply(PlaybackAction::TogglePause);
        rig.tell(Event::Player(PlayerSnapshot {
            status: Status::Paused,
            ..PlayerSnapshot::default()
        }));
    }
    rig.sent();
}

/// A Spotless before turns writes, later, that Gym is up to song `n`.
fn another_device_at(rig: &mut Rig, list: PlaylistId, n: u64) {
    let theirs = Position {
        song: Some(item(n)),
        resume_s: 0,
        saved_at: u64::MAX / 2,
        marks: Vec::new(),
        turn: None,
    };
    arrives(rig, list, theirs);
}

/// Another device wrote this position.
fn arrives(rig: &mut Rig, list: PlaylistId, theirs: Position) {
    rig.tell(Event::PlaylistChanged(Changed {
        uri: GYM_META.into(),
        revision: vec![9],
    }));
    let job = jobs(rig).pop().expect("read again");
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], Some(theirs))),
    });
}

fn cursor_title(rig: &Rig, list: PlaylistId) -> String {
    let gym = rig.controller.state().library.get(list).unwrap();
    gym.get(gym.cursor().unwrap()).unwrap().track.title.clone()
}

#[test]
fn paused_here_it_stops_at_the_song_another_device_moved_on_to() {
    let mut rig = Rig::new("sync-paused-moved");
    let list = synced_gym(&mut rig);
    first_song_here(&mut rig, list, Status::Paused);
    another_device_at(&mut rig, list, 2);
    assert!(rig.sent().iter().any(|c| matches!(c, Command::Player(Request::Stop))));
    rig.tell(Event::Player(PlayerSnapshot::default()));
    assert_eq!(cursor_title(&rig, list), "Song 2");
    let gym = rig.controller.state().library.get(list).unwrap();
    assert_eq!(gym.resume_ms, 0);
    assert_eq!(rig.controller.state().transport.playing_list(), None);
    // What it took in isn't written back.
    rig.controller.unsaved = Some(Instant::now() - SAVE_DELAY);
    rig.controller.tick();
    assert!(jobs(&mut rig).iter().all(|job| job.position.is_none()));
}

#[test]
fn paused_here_at_the_song_another_device_wrote_it_stays_paused() {
    let mut rig = Rig::new("sync-paused-same");
    let list = synced_gym(&mut rig);
    first_song_here(&mut rig, list, Status::Paused);
    another_device_at(&mut rig, list, 1);
    assert!(!rig.sent().iter().any(|c| matches!(c, Command::Player(Request::Stop))));
    assert_eq!(rig.controller.state().transport.playing_list(), Some(list));
    assert_eq!(cursor_title(&rig, list), "Song 1");
}

#[test]
fn playing_here_it_keeps_its_song_whatever_another_device_wrote() {
    let mut rig = Rig::new("sync-playing");
    let list = synced_gym(&mut rig);
    first_song_here(&mut rig, list, Status::Playing);
    another_device_at(&mut rig, list, 2);
    assert!(!rig.sent().iter().any(|c| matches!(c, Command::Player(Request::Stop))));
    assert_eq!(rig.controller.state().transport.playing_list(), Some(list));
    assert_eq!(cursor_title(&rig, list), "Song 1");
    // Nor does it write its song over that one's, over and over.
    later(&mut rig, list, GAP);
    written(&mut rig, list);
    for _ in 0..3 {
        another_device_at(&mut rig, list, 2);
        later(&mut rig, list, SETTLE * 10);
        assert!(written(&mut rig, list).is_empty());
    }
}

#[test]
fn coming_back_reads_the_playlists_on_spotify_again() {
    let mut rig = Rig::new("sync-back");
    synced_gym(&mut rig);
    rig.sent();
    rig.controller.apply(SettingsAction::NetworkBack);
    let sent = rig.sent();
    assert!(sent.iter().any(|c| matches!(c, Command::MetaFolder { .. })));
    assert!(sent.iter().any(|c| matches!(c, Command::Sync { job, .. } if job.uri == URI)));
}

#[test]
fn a_change_to_the_list_of_playlists_reads_the_metadata_folder() {
    let mut rig = Rig::new("sync-list");
    ready(&mut rig);
    rig.sent();
    rig.tell(Event::PlaylistsChanged);
    assert!(rig.sent().iter().any(|c| matches!(c, Command::MetaFolder { .. })));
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
    assert!(error.contains("is on Spotify"), "{error}");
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
    assert!(!copy.on_spotify());
    assert!(copy.entries().iter().all(|entry| entry.item.is_none()));
    assert_eq!(titles(&rig, copy.id), titles(&rig, list));
    assert!(state.library.get(list).unwrap().on_spotify());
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

/// "Gym" opened as a tab, whether YOUR SPOTIFY was read or not (if not,
/// it's followed first, which changes nothing: it's in the list).
fn open_gym(rig: &mut Rig) -> PlaylistId {
    rig.sent();
    rig.controller
        .apply(SyncAction::OpenAsTab(MINE.into(), "Gym".into()));
    let mut sent = rig.sent();
    if sent
        .iter()
        .any(|c| matches!(c, Command::FollowSpotifyPlaylist { .. }))
    {
        rig.tell(Event::SpotifyFollowed {
            playlist: MINE.into(),
            name: "Gym".into(),
            result: Ok(()),
        });
        sent = rig.sent();
    }
    let list = rig.controller.state().viewed;
    assert_eq!(rig.controller.state().library.get(list).unwrap().name, "Gym");
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::Waiting)
    );
    let job = (sent.into_iter())
        .filter_map(|command| match command {
            Command::Sync { job, .. } => Some(job),
            _ => None,
        })
        .next_back()
        .expect("read at once");
    assert_eq!(job.uri, MINE);
    assert!(job.base.is_empty() && job.local.is_empty());
    assert_eq!(job.rename, None);
    // Whatever its description says, it isn't a position.
    let theirs = Position {
        song: Some(item(2)),
        resume_s: 0,
        saved_at: u64::MAX / 2,
        marks: Vec::new(),
        turn: None,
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
    assert_eq!(link.account, "me");
    assert_eq!(link.base, [item(1), item(2)]);
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::UpToDate)
    );
    // Not on all devices: no position written, now or as it moves on.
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
fn a_playlist_from_a_code_is_followed_then_opens_read_only() {
    use crate::spotify::code::CodeTarget;
    let mut rig = Rig::new("code-follow");
    ready(&mut rig);
    listed(&mut rig);
    const CODE: &str = "spotify:playlist:code";
    rig.controller
        .apply(BrowseAction::ReadCode(crate::spotify::CodeImage::File(vec![1])));
    let playlist = SpotifyPlaylist {
        uri: CODE.into(),
        name: "Late Night Drive".into(),
        tracks: 2,
        owner: Some("Max".into()),
        private: false,
    };
    rig.tell(Event::CodeRead(1, Ok((1, CodeTarget::Playlist(playlist)))));
    rig.sent();
    let count = rig.controller.state().library.playlists().len();
    let open = || SyncAction::OpenAsTab(CODE.into(), "Late Night Drive".into());

    // Not in the account's list: followed first, no tab yet.
    rig.controller.apply(open());
    let sent = rig.sent();
    assert!(sent.iter().any(|c| matches!(c,
        Command::FollowSpotifyPlaylist { playlist, name }
            if playlist == CODE && name == "Late Night Drive")));
    assert!(!sent.iter().any(|c| matches!(c, Command::Sync { .. })));
    assert_eq!(rig.controller.state().library.playlists().len(), count);

    // Refused: said, and nothing opens.
    rig.tell(Event::SpotifyFollowed {
        playlist: CODE.into(),
        name: "Late Night Drive".into(),
        result: Err("Spotify didn't follow the playlist".into()),
    });
    let state = rig.controller.state();
    assert_eq!(state.error.as_deref(), Some("Spotify didn't follow the playlist"));
    assert_eq!(state.library.playlists().len(), count);

    // Followed: it opens, read-only, and the account's list is read again.
    rig.controller.apply(open());
    rig.sent();
    rig.tell(Event::SpotifyFollowed {
        playlist: CODE.into(),
        name: "Late Night Drive".into(),
        result: Ok(()),
    });
    let state = rig.controller.state();
    let tab = state.library.synced(CODE).expect("opened as a tab");
    assert_eq!(state.viewed, tab.id);
    assert!(tab.read_only());
    let id = tab.id;
    let sent = rig.sent();
    assert!(sent.iter().any(|c| matches!(c, Command::Sync { .. })));
    assert!(sent.iter().any(|c| matches!(c, Command::SpotifyPlaylists)));

    // Open already: shown, not followed again.
    rig.controller.apply(PlaylistsAction::SelectPlaylist(PlaylistId::DEFAULT));
    rig.controller.apply(open());
    assert_eq!(rig.controller.state().viewed, id);
    assert!(!rig.sent().iter().any(|c| matches!(c, Command::FollowSpotifyPlaylist { .. })));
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
    link(&rig, list).expect("tied again");
    let job = jobs(&mut rig).pop().expect("read again");
    assert_eq!(job.base, [item(1), item(2)]);
    let sent: Vec<_> = job.local.iter().map(|(_, item, _)| item.clone()).collect();
    assert_eq!(sent, [Some(item(1)), Some(item(2))]);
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
    assert!(link(&rig, list).is_some());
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
fn only_their_account_removes_tabs_from_spotify() {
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
    assert_eq!(link.account, "me");
    assert!(!link.followed && link.meta.is_none());
    assert_eq!(link.base, [item(1), item(2)]);
    assert_eq!(
        rig.controller.state().sync.get(&list),
        Some(&SyncStatus::UpToDate)
    );
    // Not on all devices: its position stays here.
    let second = rig.controller.state().library.get(list).unwrap().entries()[1].id;
    rig.controller.apply(PlaybackAction::PlayEntry(list, second));
    rig.controller.save();
    assert!(jobs(&mut rig).iter().all(|job| job.position.is_none()));
    // And it can go on all devices now.
    rig.controller.apply(SyncAction::SetEverywhere(list, true));
    assert!(rig.sent().iter().any(|c| matches!(c, Command::Tick { real, .. } if real == MINE)));
}

/// A Spotless before playlists on Spotify saved the file: the tab lost its
/// link, and its songs kept the IDs of the playlist it was.
#[test]
fn a_tab_whose_songs_kept_old_ids_is_put_on_spotify_whole() {
    let mut rig = Rig::new("sync-put-old-ids");
    ready(&mut rig);
    rig.controller
        .apply(PlaylistsAction::NewPlaylistWith(tracks([1, 2])));
    let list = rig.controller.state().viewed;
    let gym = rig.controller.state.library.get_mut(list).unwrap();
    let old: Vec<_> = (gym.entries().iter().zip([71, 72]))
        .map(|(entry, n)| (entry.id, item(n)))
        .collect();
    gym.set_items(&old);
    rig.sent();

    rig.controller.apply(SyncAction::PutOnSpotify(list));
    rig.tell(Event::PutOnSpotify {
        list,
        result: Ok(URI.into()),
    });
    let job = jobs(&mut rig).pop().expect("sent whole");
    assert!(job.local.iter().all(|(_, item, _)| item.is_none()));
    rig.tell(Event::Synced {
        list,
        result: Ok(done(&job, &[1, 2], None)),
    });
    assert_eq!(titles(&rig, list), ["Song 1", "Song 2"]);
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
