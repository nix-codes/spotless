//! Songs loved on ListenBrainz.

use super::*;
use crate::listenbrainz::{Job, LoveId, LoveOutcome, Lovable, Work};

#[test]
fn loved_songs_land_where_they_were_dropped_once_found() {
    let mut rig = Rig::new("loved");
    rig.controller
        .apply(BrowseAction::AddTracks(tracks([1, 2])));
    let loved = |title: &str| LovedSong {
        artist: "A".into(),
        title: title.into(),
        date: 0,
        mbid: None,
        spotify_ids: Vec::new(),
        loves: Vec::new(),
    };
    rig.controller.apply(LovedAction::DropLoved(
        vec![loved("Song 7"), loved("Gone"), loved("Song 8")],
        1,
    ));
    let id = rig
        .sent()
        .into_iter()
        .find_map(|c| match c {
            Command::FindSongs { id, songs } if songs.len() == 3 => Some(id),
            _ => None,
        })
        .expect("asked for");
    // An answer to something else changes nothing.
    rig.tell(Event::SongsFound {
        id: id + 1,
        result: Ok(vec![Some(entry(9).track)]),
    });
    assert_eq!(rig.songs(), ["Song 1", "Song 2"]);
    let [seven, eight] = [7, 8].map(|id| Some(entry(id).track));
    rig.tell(Event::SongsFound {
        id,
        result: Ok(vec![seven, None, eight]),
    });
    assert_eq!(rig.songs(), ["Song 1", "Song 7", "Song 8", "Song 2"]);
    let notice = rig.controller.state().notice.clone().unwrap_or_default();
    assert!(
        notice.ends_with("1 of the 3 songs isn't on Spotify"),
        "{notice}"
    );
    // Told twice, it's added once.
    rig.tell(Event::SongsFound {
        id,
        result: Ok(vec![Some(entry(9).track)]),
    });
    assert_eq!(rig.songs().len(), 4);
}

/// The job last sent to ListenBrainz.
fn job_sent(rig: &mut Rig) -> Job {
    rig.sent()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            Command::Love(job) => Some(job),
            _ => None,
        })
        .expect("sent")
}

/// A playlist's song, by an artist.
fn song(id: u64) -> TrackRef {
    let mut track = entry(id).track;
    track.artists = vec![ArtistRef {
        uri: String::new(),
        name: "Artist".into(),
        image: None,
    }];
    track
}

fn loved_song(artist: &str, title: &str, mbid: &str) -> LovedSong {
    LovedSong {
        artist: artist.into(),
        title: title.into(),
        date: 0,
        mbid: Some(mbid.into()),
        spotify_ids: Vec::new(),
        loves: vec![LoveId {
            mbid: Some(mbid.into()),
            msid: None,
        }],
    }
}

#[test]
fn a_song_loved_shows_so_at_once_and_stays_once_done() {
    let mut rig = Rig::new("love");
    let song = song(1);
    rig.controller
        .apply(LovedAction::Love(vec![Lovable::from(&song)]));
    assert!(rig.controller.state().loved.track(&song));
    let job = job_sent(&mut rig);
    assert!(matches!(&job.work, Work::Love(songs) if songs.len() == 1));
    // The loves read meanwhile, without it: still shown loved.
    rig.tell(Event::Loved(Loved::default()));
    assert!(rig.controller.state().loved.track(&song));
    // Done: the loves as now kept come first.
    let loved = loved_song(&Lovable::from(&song).artist, &song.title, "rec");
    rig.tell(Event::Loved(Loved::from(vec![loved.clone()])));
    rig.tell(Event::LoveDone {
        id: job.id,
        outcome: LoveOutcome {
            loved: true,
            asked: 1,
            done: vec![loved],
            ..LoveOutcome::default()
        },
    });
    assert!(rig.controller.state().loved.track(&song));
    assert_eq!(rig.controller.state().notice, None);
    // Loved already: not sent again.
    rig.controller
        .apply(LovedAction::Love(vec![Lovable::from(&song)]));
    assert!(!rig.sent().iter().any(|c| matches!(c, Command::Love(_))));
}

#[test]
fn a_love_refused_goes_out_again() {
    let mut rig = Rig::new("love-refused");
    let song = song(1);
    rig.controller
        .apply(LovedAction::Love(vec![Lovable::from(&song)]));
    let job = job_sent(&mut rig);
    rig.tell(Event::LoveDone {
        id: job.id,
        outcome: LoveOutcome {
            loved: true,
            asked: 1,
            failed: Some("ListenBrainz is busy (HTTP 503)".into()),
            ..LoveOutcome::default()
        },
    });
    assert!(!rig.controller.state().loved.track(&song));
    let error = rig.controller.state().error.clone().unwrap_or_default();
    assert!(error.contains("busy"), "{error}");
}

#[test]
fn a_song_listenbrainz_doesnt_know_says_so() {
    let mut rig = Rig::new("love-unknown");
    let [one, two] = [1, 2].map(song);
    rig.controller.apply(LovedAction::Love(vec![
        Lovable::from(&one),
        Lovable::from(&two),
        Lovable::from(&one),
    ]));
    let job = job_sent(&mut rig);
    assert!(matches!(&job.work, Work::Love(songs) if songs.len() == 2));
    let loved = loved_song(&Lovable::from(&one).artist, &one.title, "rec");
    rig.tell(Event::Loved(Loved::from(vec![loved.clone()])));
    rig.tell(Event::LoveDone {
        id: job.id,
        outcome: LoveOutcome {
            loved: true,
            asked: 2,
            done: vec![loved],
            unknown: vec![(Lovable::from(&two).artist, two.title.clone())],
            failed: None,
        },
    });
    assert!(rig.controller.state().loved.track(&one));
    assert!(!rig.controller.state().loved.track(&two));
    assert_eq!(
        rig.controller.state().notice.as_deref(),
        Some("Loved 1 of the 2 songs on ListenBrainz · ListenBrainz doesn't know Artist - Song 2")
    );
}

#[test]
fn unloving_takes_back_every_love_the_heart_lights_by() {
    let mut rig = Rig::new("unlove");
    let song = song(1);
    let by_name = loved_song(&Lovable::from(&song).artist, &song.title, "a");
    let by_recording = loved_song("Someone", "Else", "b");
    let other = loved_song("Other", "Song", "c");
    rig.tell(Event::Loved(Loved::from(vec![
        by_name.clone(),
        by_recording.clone(),
        other.clone(),
    ])));
    rig.tell(Event::Recordings(vec![(song.uri.clone(), "b".into())]));
    rig.controller
        .apply(LovedAction::Unlove(vec![Lovable::from(&song)]));
    let job = job_sent(&mut rig);
    let Work::Unlove(loves) = &job.work else {
        panic!("{job:?}")
    };
    let mut titles: Vec<&str> = loves.iter().map(|love| love.title.as_str()).collect();
    titles.sort();
    assert_eq!(titles, ["Else", song.title.as_str()]);
    assert!(!rig.controller.state().loved.track(&song));
    assert_eq!(rig.controller.state().loved.len(), 1);
    rig.tell(Event::Loved(Loved::from(vec![other])));
    rig.tell(Event::LoveDone {
        id: job.id,
        outcome: LoveOutcome {
            loved: false,
            asked: 2,
            done: loves.clone(),
            ..LoveOutcome::default()
        },
    });
    assert!(!rig.controller.state().loved.track(&song));
    // One heart clicked: nothing to tell.
    assert_eq!(rig.controller.state().notice, None);
}

/// The songs last asked to be looked up on MusicBrainz, if any were.
fn recordings_asked(rig: &mut Rig) -> Option<Vec<String>> {
    rig.controller.tick();
    rig.sent().into_iter().rev().find_map(|c| match c {
        Command::LookUpRecordings(songs) => {
            Some(songs.iter().map(|song| song.as_str().to_owned()).collect())
        }
        _ => None,
    })
}

#[test]
fn the_playlist_on_screen_is_looked_up_while_listenbrainz_is_connected() {
    use crate::listenbrainz::{ListenBrainzState, ListenBrainzStatus};
    let mut rig = Rig::new("recordings");
    rig.controller
        .apply(BrowseAction::AddTracks(tracks([1, 2])));
    assert_eq!(recordings_asked(&mut rig), Some(vec![]));
    let connected = ListenBrainzState {
        status: ListenBrainzStatus::Connected { user: "nix".into() },
        token: String::new(),
    };
    rig.tell(Event::ListenBrainz(connected.clone()));
    assert_eq!(
        recordings_asked(&mut rig),
        Some(vec!["spotify:track:1".into(), "spotify:track:2".into()])
    );
    // Asked once until the songs change.
    assert_eq!(recordings_asked(&mut rig), None);
    rig.controller.apply(BrowseAction::AddTracks(tracks([3])));
    assert_eq!(recordings_asked(&mut rig).map(|songs| songs.len()), Some(3));
    rig.tell(Event::ListenBrainz(ListenBrainzState::default()));
    assert_eq!(recordings_asked(&mut rig), Some(vec![]));
}

#[test]
fn recordings_learnt_stay_when_the_loves_are_read_again() {
    let mut rig = Rig::new("recordings-kept");
    let song = entry(1).track;
    let loved = || {
        Loved::from(vec![LovedSong {
            artist: "Someone".into(),
            title: "Something else".into(),
            date: 0,
            mbid: Some("rec".into()),
            spotify_ids: Vec::new(),
            loves: Vec::new(),
        }])
    };
    rig.tell(Event::Loved(loved()));
    assert!(!rig.controller.state().loved.track(&song));
    rig.tell(Event::Recordings(vec![(song.uri.clone(), "rec".into())]));
    assert!(rig.controller.state().loved.track(&song));
    rig.tell(Event::Loved(loved()));
    assert!(rig.controller.state().loved.track(&song));
}
