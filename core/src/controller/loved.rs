//! The controller's part in the songs loved on ListenBrainz: loving and
//! unloving them, those found on Spotify, to add or play, and the
//! MusicBrainz recordings of the songs in view, which hearts light by
//! first.
//!
//! A song loved or unloved shows so at once: `state.loved` is the loves
//! ListenBrainz last told of with the changes still being made, until
//! ListenBrainz has taken each or refused it.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

use super::Controller;
use crate::action::{LovedAction, PlaybackAction};
use crate::backend::Command;
use crate::listenbrainz::{
    Job, ListenBrainzStatus, LoveOutcome, Lovable, Loved, LovedSong, Work,
};
use crate::model::{PlaylistId, SongUri, TrackRef};

/// Songs being loved or unloved, as they're shown meanwhile.
#[derive(Clone, Debug)]
pub(super) enum Change {
    Love(Vec<LovedSong>),
    Unlove(Vec<LovedSong>),
}

impl Controller {
    /// Loves or unloves songs, and adds or plays songs loved.
    pub(super) fn apply_loved(&mut self, action: LovedAction) {
        match action {
            LovedAction::Love(songs) => self.love(songs),
            LovedAction::Unlove(songs) => {
                let mut seen = HashSet::new();
                let loves: Vec<LovedSong> = songs
                    .iter()
                    .flat_map(|song| self.state.loved.matching(song))
                    .filter(|love| seen.insert(love.key()))
                    .collect();
                self.unlove(loves, songs.len());
            }
            LovedAction::UnloveLoved(loves) => {
                let count = loves.len();
                self.unlove(loves, count);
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

    /// Loves the songs not loved yet, each once: shown loved at once.
    fn love(&mut self, songs: Vec<Lovable>) {
        let mut seen = HashSet::new();
        let songs: Vec<Lovable> = songs
            .into_iter()
            .filter(|song| !self.state.loved.lovable(song) && seen.insert(song.uri.clone()))
            .collect();
        if songs.is_empty() {
            return;
        }
        let date = unix_now();
        let shown = songs
            .iter()
            .map(|song| LovedSong {
                artist: song.artist.clone(),
                title: song.title.clone(),
                date,
                mbid: self.state.loved.recording(&song.uri).cloned(),
                spotify_ids: song.uri.spotify_id().map(String::from).into_iter().collect(),
                loves: Vec::new(),
            })
            .collect();
        let count = songs.len();
        if count > 1 {
            self.state.notice = Some(format!("Loving {count} songs on ListenBrainz…"));
        }
        self.change_loved(Change::Love(shown), Work::Love(songs), count);
    }

    /// Takes these loves back, for `count` songs chosen: shown unloved at
    /// once.
    fn unlove(&mut self, loves: Vec<LovedSong>, count: usize) {
        if loves.is_empty() {
            return;
        }
        if count > 1 {
            self.state.notice = Some(format!("Unloving {count} songs on ListenBrainz…"));
        }
        self.change_loved(Change::Unlove(loves.clone()), Work::Unlove(loves), count);
    }

    /// Shows the change at once and asks for it; `count` songs were
    /// chosen, and only for more than one is it told when done.
    fn change_loved(&mut self, change: Change, work: Work, count: usize) {
        self.last_love += 1;
        let id = self.last_love;
        self.loving.push((id, change, count));
        self.show_loved();
        self.send(Command::Love(Job { id, work }));
    }

    /// What came of loving or unloving songs: the loves as ListenBrainz
    /// now has them came just before.
    pub(super) fn love_done(&mut self, id: u64, outcome: LoveOutcome) {
        let Some(at) = self.loving.iter().position(|(asked, ..)| *asked == id) else {
            return;
        };
        let (_, _, chosen) = self.loving.remove(at);
        self.show_loved();
        let (done, asked) = (outcome.done.len(), outcome.asked);
        let verb = if outcome.loved { "loved" } else { "unloved" };
        if let Some(failed) = outcome.failed {
            self.state.error = Some(match done {
                0 => format!("Songs couldn't be {verb} on ListenBrainz: {failed}"),
                n => format!("Only {n} of the {asked} songs were {verb} on ListenBrainz: {failed}"),
            });
            return;
        }
        let unknown = match (&outcome.unknown[..], outcome.loved) {
            ([], _) => None,
            ([(artist, title)], true) => Some(format!("ListenBrainz doesn't know {artist} - {title}")),
            ([(artist, title)], false) => {
                Some(format!("{artist} - {title} can't be unloved from Spotless"))
            }
            (all, true) => Some(format!("ListenBrainz doesn't know {} of them", all.len())),
            (all, false) => Some(format!("{} of them can't be unloved from Spotless", all.len())),
        };
        self.state.notice = match (chosen, unknown) {
            (1, unknown) => unknown,
            (_, None) => Some(format!("{} {done} songs on ListenBrainz", capitalised(verb))),
            (_, Some(unknown)) => Some(format!(
                "{} {done} of the {asked} songs on ListenBrainz · {unknown}",
                capitalised(verb)
            )),
        };
    }

    /// The loves read again: they keep the songs' recordings learnt.
    pub(super) fn loved_read(&mut self, mut loved: Loved) {
        loved.keep_recordings(&mut self.loved_told);
        self.loved_told = loved;
        self.show_loved();
    }

    /// The loves ListenBrainz told of, with the changes still being made.
    fn show_loved(&mut self) {
        let mut loved = self.loved_told.clone();
        for (_, change, _) in &self.loving {
            match change {
                Change::Love(songs) => loved.add(songs.clone()),
                Change::Unlove(songs) => loved.remove(songs),
            }
        }
        self.state.loved = loved;
    }

    pub(super) fn recordings_found(&mut self, recordings: Vec<(SongUri, String)>) {
        self.loved_told.add_recordings(recordings.clone());
        self.state.loved.add_recordings(recordings);
    }

    /// Asks for the MusicBrainz recordings of the song playing and then
    /// the playlist on screen (not the Spotify tab), whenever those
    /// change, while ListenBrainz is connected; none otherwise.
    pub(super) fn ask_for_recordings(&mut self) {
        let state = &self.state;
        let connected = matches!(state.listenbrainz.status, ListenBrainzStatus::Connected { .. });
        let playing = state.player.track.as_ref().map(|track| &track.uri);
        let shown = match state.viewed {
            PlaylistId::SPOTIFY => None,
            viewed => state.library.get(viewed),
        };
        let songs: Vec<&SongUri> = match connected {
            true => playing
                .into_iter()
                .chain(shown.into_iter().flat_map(|list| list.entries().iter().map(|e| &e.track.uri)))
                .collect(),
            false => Vec::new(),
        };
        let mut hasher = DefaultHasher::new();
        songs.hash(&mut hasher);
        let asked = hasher.finish();
        if asked != self.recordings_asked {
            self.recordings_asked = asked;
            let songs = songs.into_iter().cloned().collect();
            self.send(Command::LookUpRecordings(songs));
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

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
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
