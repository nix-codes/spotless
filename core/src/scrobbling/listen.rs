//! When a song counts as listened to, by Last.fm's rules, which
//! ListenBrainz shares: it is longer than 30 s and has played for half its
//! length or 4 minutes, whichever comes first. Time spent paused or skipped
//! over by a seek doesn't count.
//!
//! The player's snapshots are fed in as they come; what a scrobbling
//! service should hear comes out. Time is passed in, so the rules are
//! tested without waiting.

use std::time::{Duration, Instant};

use super::lamp::Progress;
use crate::model::{SongSource, SongUri};
use crate::playback::engine::{PlayerSnapshot, Status};

/// Songs this short are never scrobbled.
const MIN_LENGTH_MS: u32 = 30_000;
/// Played this long, any longer song counts.
const ENOUGH_MS: u64 = 240_000;

/// A song as a scrobbling service takes it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Song {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration_s: u32,
    /// Its Spotify ID, for ListenBrainz to link the listen to the song.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spotify_id: Option<String>,
}

/// A listen to send: the song, and when it started (Unix seconds).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Scrobble {
    pub song: Song,
    pub timestamp: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// A song started playing, and where it is.
    NowPlaying(Song, SongUri),
    Scrobble(Scrobble),
}

/// How the listen in progress stands, for the SCROBBLED lamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listening {
    /// Which listen: a song played again is a new one.
    pub serial: u64,
    /// When it first played (Unix seconds), as its scrobble has it.
    pub started: Option<u64>,
    pub progress: Progress,
    pub playing: bool,
}

/// The listen in progress.
struct Listen {
    serial: u64,
    uri: SongUri,
    song: Song,
    duration_ms: u32,
    /// When it first played, Unix seconds; None until it has.
    started: Option<u64>,
    played_ms: u64,
    /// While playing: since when, to add to `played_ms`.
    playing_since: Option<Instant>,
    /// The position last seen, to notice a jump back to the start.
    position_ms: u32,
    scrobbled: bool,
}

#[derive(Default)]
pub struct Listens {
    current: Option<Listen>,
    /// The last listen's serial.
    serial: u64,
}

impl Listens {
    /// Takes the player's latest snapshot, at `now` (`unix_s` on the wall
    /// clock), and tells what a scrobbling service should hear of it.
    pub fn observe(&mut self, snapshot: &PlayerSnapshot, now: Instant, unix_s: u64) -> Vec<Heard> {
        let mut heard = Vec::new();
        if let Some(listen) = &mut self.current {
            listen.add_played(now);
            heard.extend(listen.check());
        }
        let Some(track) = snapshot.track.as_ref().filter(|t| is_song(&t.uri)) else {
            self.current = None;
            return heard;
        };
        let same = self.current.as_ref().is_some_and(|listen| {
            listen.uri == track.uri
                && snapshot.status != Status::Loading
                // Back at the start after a good while: played again.
                && !(snapshot.position_ms < 3_000 && listen.position_ms > 30_000)
        });
        if !same {
            self.serial += 1;
            self.current = Some(Listen {
                serial: self.serial,
                uri: track.uri.clone(),
                song: Song {
                    artist: track.main_artist.clone(),
                    title: track.title.clone(),
                    album: track.album.clone(),
                    duration_s: track.duration_ms / 1000,
                    spotify_id: track.uri.spotify_id().map(String::from),
                },
                duration_ms: track.duration_ms,
                started: None,
                played_ms: 0,
                playing_since: None,
                position_ms: snapshot.position_ms,
                scrobbled: false,
            });
        }
        let listen = self.current.as_mut().expect("set above");
        listen.position_ms = snapshot.position_ms;
        if snapshot.status == Status::Playing {
            if listen.started.is_none() {
                listen.started = Some(unix_s);
                heard.push(Heard::NowPlaying(listen.song.clone(), listen.uri.clone()));
            }
            listen.playing_since.get_or_insert(now);
        } else {
            listen.playing_since = None;
        }
        heard
    }

    /// Counts the time played up to `now`, for when no snapshot comes
    /// for a while.
    pub fn tick(&mut self, now: Instant) -> Option<Heard> {
        let listen = self.current.as_mut()?;
        listen.add_played(now);
        listen.check()
    }

    /// How the listen in progress stands at `now`; None while no song is
    /// loaded.
    pub fn listening(&self, now: Instant) -> Option<Listening> {
        let listen = self.current.as_ref()?;
        Some(Listening {
            serial: listen.serial,
            started: listen.started,
            progress: listen.progress(now),
            playing: listen.playing_since.is_some(),
        })
    }

    /// When the listen in progress counts, if it keeps playing.
    pub fn due(&self, now: Instant) -> Option<Instant> {
        let listen = self.current.as_ref()?;
        listen.playing_since?;
        match listen.progress(now) {
            Progress::Left(left) => Some(now + left),
            Progress::TooShort | Progress::Counted => None,
        }
    }
}

impl Listen {
    fn enough_ms(&self) -> u64 {
        (self.duration_ms as u64 / 2).min(ENOUGH_MS)
    }

    fn progress(&self, now: Instant) -> Progress {
        if self.duration_ms <= MIN_LENGTH_MS {
            return Progress::TooShort;
        }
        if self.scrobbled {
            return Progress::Counted;
        }
        let playing = self
            .playing_since
            .map_or(0, |since| now.saturating_duration_since(since).as_millis() as u64);
        let played = self.played_ms + playing;
        Progress::Left(Duration::from_millis(self.enough_ms().saturating_sub(played)))
    }

    fn add_played(&mut self, now: Instant) {
        // Only while playing: stopped or paused, there is no clock to move.
        if let Some(since) = self.playing_since.as_mut() {
            self.played_ms += now.saturating_duration_since(*since).as_millis() as u64;
            *since = now;
        }
    }

    fn check(&mut self) -> Option<Heard> {
        if self.scrobbled || self.duration_ms <= MIN_LENGTH_MS || self.played_ms < self.enough_ms() {
            return None;
        }
        self.scrobbled = true;
        Some(Heard::Scrobble(Scrobble {
            song: self.song.clone(),
            timestamp: self.started?,
        }))
    }
}

/// Songs only: podcast episodes aren't scrobbled. The services go by the
/// artist and title, so a song of any source known counts.
fn is_song(uri: &SongUri) -> bool {
    match uri.source() {
        SongSource::Spotify { .. } | SongSource::Mega { .. } => true,
        SongSource::Unknown => false,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::playback::engine::TrackInfo;

    fn snapshot(uri: &str, length_s: u32, status: Status, position_s: u32) -> PlayerSnapshot {
        PlayerSnapshot {
            status,
            track: Some(TrackInfo {
                uri: uri.into(),
                title: "Roygbiv".into(),
                artists: "Boards of Canada, Someone".into(),
                main_artist: "Boards of Canada".into(),
                album: "Music Has the Right to Children".into(),
                duration_ms: length_s * 1000,
                cover_url: None,
            }),
            position_ms: position_s * 1000,
            reported_at: None,
            error: None,
        }
    }

    /// Plays a song from the start, reporting every second for `seconds`.
    fn play(
        listens: &mut Listens,
        start: Instant,
        uri: &str,
        length_s: u32,
        seconds: u32,
    ) -> Vec<Heard> {
        let mut heard = Vec::new();
        for s in 0..=seconds {
            let at = start + Duration::from_secs(s.into());
            heard.extend(listens.observe(
                &snapshot(uri, length_s, Status::Playing, s),
                at,
                1_000 + s as u64,
            ));
        }
        heard
    }

    fn scrobbles(heard: &[Heard]) -> usize {
        heard
            .iter()
            .filter(|h| matches!(h, Heard::Scrobble(_)))
            .count()
    }

    #[test]
    fn a_song_counts_at_half_its_length() {
        let mut listens = Listens::default();
        let start = Instant::now();
        let heard = play(&mut listens, start, "spotify:track:a", 100, 49);
        assert!(matches!(&heard[0], Heard::NowPlaying(song, _) if song.artist == "Boards of Canada"));
        assert_eq!(scrobbles(&heard), 0);
        let heard = listens.tick(start + Duration::from_secs(50));
        assert_eq!(
            heard,
            Some(Heard::Scrobble(Scrobble {
                song: Song {
                    artist: "Boards of Canada".into(),
                    title: "Roygbiv".into(),
                    album: "Music Has the Right to Children".into(),
                    duration_s: 100,
                    spotify_id: Some("a".into()),
                },
                timestamp: 1_000,
            }))
        );
        // Once only.
        assert_eq!(listens.tick(start + Duration::from_secs(90)), None);
    }

    #[test]
    fn the_listen_says_how_long_is_left_and_when_it_is_due() {
        let mut listens = Listens::default();
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let uri = "spotify:track:a";
        listens.observe(&snapshot(uri, 100, Status::Playing, 0), at(0), 1_000);
        let listening = listens.listening(at(20)).unwrap();
        assert_eq!(listening.progress, Progress::Left(Duration::from_secs(30)));
        assert_eq!((listening.started, listening.playing), (Some(1_000), true));
        assert_eq!(listens.due(at(20)), Some(at(50)));
        listens.observe(&snapshot(uri, 100, Status::Paused, 20), at(20), 1_020);
        assert_eq!(listens.due(at(30)), None);
        assert_eq!(
            listens.listening(at(30)).unwrap().progress,
            Progress::Left(Duration::from_secs(30))
        );
        listens.observe(&snapshot(uri, 100, Status::Playing, 20), at(40), 1_040);
        assert!(listens.tick(at(70)).is_some());
        assert_eq!(listens.listening(at(70)).unwrap().progress, Progress::Counted);
        let short = "spotify:track:b";
        listens.observe(&snapshot(short, 30, Status::Playing, 0), at(71), 1_071);
        let listening = listens.listening(at(71)).unwrap();
        assert_eq!((listening.progress, listening.serial), (Progress::TooShort, 2));
    }

    #[test]
    fn a_long_song_counts_at_four_minutes() {
        let mut listens = Listens::default();
        let heard = play(&mut listens, Instant::now(), "spotify:track:a", 1200, 240);
        assert_eq!(scrobbles(&heard), 1);
    }

    #[test]
    fn short_songs_and_episodes_never_count() {
        let mut listens = Listens::default();
        assert_eq!(
            scrobbles(&play(
                &mut listens,
                Instant::now(),
                "spotify:track:a",
                30,
                30
            )),
            0
        );
        let heard = play(&mut listens, Instant::now(), "spotify:episode:b", 600, 300);
        assert!(heard.is_empty());
    }

    #[test]
    fn paused_time_and_seeks_do_not_count() {
        let mut listens = Listens::default();
        let start = Instant::now();
        let uri = "spotify:track:a";
        let at = |s: u64| start + Duration::from_secs(s);
        listens.observe(&snapshot(uri, 100, Status::Playing, 0), at(0), 1_000);
        listens.observe(&snapshot(uri, 100, Status::Paused, 20), at(20), 1_020);
        // An hour paused, then a seek near the end and a little play.
        let heard = listens.observe(&snapshot(uri, 100, Status::Playing, 90), at(3600), 4_600);
        assert!(heard.is_empty());
        let heard = listens.tick(at(3609));
        assert_eq!(heard, None);
        assert!(listens.tick(at(3630)).is_some());
    }

    #[test]
    fn a_stopped_song_does_not_count_while_it_waits() {
        let mut listens = Listens::default();
        let start = Instant::now();
        let uri = "spotify:track:a";
        let at = |s: u64| start + Duration::from_secs(s);
        assert_eq!(scrobbles(&play(&mut listens, start, uri, 100, 8)), 0);
        listens.observe(&snapshot(uri, 100, Status::Stopped, 0), at(8), 1_008);
        // The scrobbler ticks every few seconds while nothing plays.
        for s in (10..600).step_by(5) {
            assert_eq!(listens.tick(at(s)), None, "at {s} s");
        }
    }

    #[test]
    fn a_song_played_again_counts_again() {
        let mut listens = Listens::default();
        let start = Instant::now();
        let uri = "spotify:track:a";
        assert_eq!(scrobbles(&play(&mut listens, start, uri, 60, 59)), 1);
        // Loaded afresh, as repeat or a double-click does.
        let later = start + Duration::from_secs(60);
        listens.observe(&snapshot(uri, 60, Status::Loading, 0), later, 2_000);
        assert_eq!(scrobbles(&play(&mut listens, later, uri, 60, 59)), 1);
    }

    #[test]
    fn the_next_song_starts_its_own_listen() {
        let mut listens = Listens::default();
        let start = Instant::now();
        let heard = play(&mut listens, start, "spotify:track:a", 100, 10);
        assert_eq!(scrobbles(&heard), 0);
        let heard = play(
            &mut listens,
            start + Duration::from_secs(11),
            "spotify:track:b",
            100,
            10,
        );
        assert!(matches!(&heard[0], Heard::NowPlaying(..)));
        assert_eq!(scrobbles(&heard), 0);
    }
}
