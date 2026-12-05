//! The controller's part in the songs loved on ListenBrainz: those found
//! on Spotify, to add or play. Loving a song from Spotless isn't there
//! yet.

use super::Controller;
use crate::action::{LovedAction, PlaybackAction};
use crate::backend::Command;
use crate::listenbrainz::LovedSong;
use crate::model::{PlaylistId, TrackRef};

impl Controller {
    /// Adds or plays songs loved.
    pub(super) fn apply_loved(&mut self, action: LovedAction) {
        match action {
            LovedAction::SetLoved { .. } => {
                self.state.notice =
                    Some("Loving songs on ListenBrainz from Spotless isn't there yet.".into());
            }
            LovedAction::AddLoved(songs) => {
                let target = self.state.browse.target;
                self.find_loved(songs, FoundFor::Insert(target, None));
            }
            LovedAction::DropLoved(songs, at) => {
                let target = self.state.browse.target;
                self.find_loved(songs, FoundFor::Insert(target, Some(at)));
            }
            LovedAction::PlayLoved(song) => self.find_loved(vec![song], FoundFor::Play),
        }
    }

    /// Asks for loved songs on Spotify, for `then` once found.
    pub(super) fn find_loved(&mut self, songs: Vec<LovedSong>, then: FoundFor) {
        if songs.is_empty() {
            return;
        }
        if songs.len() > 1 {
            self.state.notice = Some(format!("Finding {} songs on Spotify…", songs.len()));
        }
        self.last_find += 1;
        let id = self.last_find;
        self.finding.push((id, songs.clone(), then));
        self.send(Command::FindSongs { id, songs });
    }

    /// Adds or plays loved songs found on Spotify, saying which weren't.
    pub(super) fn songs_found(&mut self, id: u64, result: Result<Vec<Option<TrackRef>>, String>) {
        let Some(at) = self.finding.iter().position(|(asked, ..)| *asked == id) else {
            return;
        };
        let (_, songs, then) = self.finding.remove(at);
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                self.state.error = Some(format!("Songs couldn't be found on Spotify: {error}"));
                return;
            }
        };
        let tracks: Vec<TrackRef> = found.into_iter().flatten().collect();
        let missing = songs.len() - tracks.len();
        match then {
            FoundFor::Play => {
                if let Some(track) = tracks.into_iter().next() {
                    self.apply(PlaybackAction::PlayNow(track));
                }
            }
            FoundFor::Insert(list, at) => {
                if !tracks.is_empty() {
                    self.insert_tracks(list, at, tracks);
                }
            }
        }
        if missing == 0 {
            return;
        }
        let state = &mut self.state;
        let not_found = match (&songs[..], missing) {
            ([song], _) => format!("{} - {} isn't on Spotify", song.artist, song.title),
            (all, n) if n == all.len() => format!("None of the {n} songs are on Spotify"),
            (all, 1) => format!("1 of the {} songs isn't on Spotify", all.len()),
            (all, n) => format!("{n} of the {} songs aren't on Spotify", all.len()),
        };
        state.notice = Some(match state.notice.take() {
            Some(added) if missing < songs.len() => format!("{added} · {not_found}"),
            _ => not_found,
        });
    }
}

/// What loved songs are found on Spotify for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FoundFor {
    /// A playlist, at an index or at the end.
    Insert(PlaylistId, Option<usize>),
    /// Playing the song, as PlayNow.
    Play,
}

impl FoundFor {
    pub(super) fn goes_to(self, list: PlaylistId) -> bool {
        matches!(self, Self::Insert(to, _) if to == list)
    }
}
