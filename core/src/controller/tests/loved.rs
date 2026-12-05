//! Songs loved on ListenBrainz.

use super::*;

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

#[test]
fn loving_a_song_only_says_it_isnt_there_yet() {
    let mut rig = Rig::new("love");
    rig.controller.apply(LovedAction::SetLoved {
        artist: "A".into(),
        title: "Song".into(),
        loved: true,
    });
    assert!(rig.controller.state().loved.is_empty());
    assert!(rig.controller.state().notice.is_some());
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
        }])
    };
    rig.tell(Event::Loved(loved()));
    assert!(!rig.controller.state().loved.track(&song));
    rig.tell(Event::Recordings(vec![(song.uri.clone(), "rec".into())]));
    assert!(rig.controller.state().loved.track(&song));
    rig.tell(Event::Loved(loved()));
    assert!(rig.controller.state().loved.track(&song));
}
