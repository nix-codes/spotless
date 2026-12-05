//! Loving songs on ListenBrainz, and unloving them, a task of its own so
//! the lookups it waits for don't hold up scrobbling.
//!
//! ListenBrainz loves a recording, so each song is first found as one, in
//! this order ([`steps`]): its MusicBrainz recording by its ISRC, exactly
//! (Spotify songs, looked up at once if they haven't been); else the
//! recording ListenBrainz's lookup takes its names to be, kept as the
//! song's from then on; else, for the song playing, ListenBrainz's own ID
//! for it (its MSID), given when it was sent as playing. A song none of
//! these finds isn't loved: ListenBrainz doesn't know it.
//!
//! Unloving takes back every love the song's heart lights by, by what
//! each was given.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::api;
use super::loved::{Lovable, LoveId, LovedSong};
use crate::model::SongUri;
use crate::musicbrainz::MusicBrainz;
use crate::scrobbling::Failure;

/// The longest a song being loved waits for MusicBrainz, which may be
/// busy, before ListenBrainz's lookup is asked instead.
const MUSICBRAINZ_WAIT: Duration = Duration::from_secs(15);
/// Before each of ListenBrainz's lookups: it takes 30 every 10 seconds.
const LOOKUP_GAP: Duration = Duration::from_millis(400);

/// Songs to love or unlove, by the ID the controller asked with.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: u64,
    pub work: Work,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Work {
    Love(Vec<Lovable>),
    /// The loves to take back.
    Unlove(Vec<LovedSong>),
}

/// What came of loving or unloving songs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoveOutcome {
    /// Whether they were loved, or unloved.
    pub loved: bool,
    /// How many were asked for.
    pub asked: usize,
    /// Those loved, as now kept, or unloved.
    pub done: Vec<LovedSong>,
    /// Those ListenBrainz doesn't know, by artist and title.
    pub unknown: Vec<(String, String)>,
    /// Why the rest weren't, if something failed: they stopped there.
    pub failed: Option<String>,
}

/// One way to find a song's recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Its MusicBrainz recording by its ISRC.
    Isrc,
    /// ListenBrainz's lookup by its names.
    Lookup,
    /// ListenBrainz's own ID for the song playing.
    Msid(String),
}

/// The ways to find `song`'s recording, in order: by ISRC only for a
/// Spotify song (others have none), and by MSID only for the song
/// `playing`, if ListenBrainz gave it one.
pub(super) fn steps(song: &Lovable, playing: Option<&(SongUri, String)>) -> Vec<Step> {
    let mut steps = Vec::new();
    if song.uri.is_spotify() {
        steps.push(Step::Isrc);
    }
    steps.push(Step::Lookup);
    if let Some((_, msid)) = playing.filter(|(uri, _)| *uri == song.uri) {
        steps.push(Step::Msid(msid.clone()));
    }
    steps
}

pub(super) type Done = Box<dyn Fn(u64, LoveOutcome) + Send + Sync>;

enum Message {
    Job {
        token: String,
        job: Job,
    },
    /// The song playing, and its MSID if ListenBrainz gave one.
    Playing(SongUri, Option<String>),
}

/// The handle the scrobbler feeds.
#[derive(Clone)]
pub(super) struct Lover {
    sender: UnboundedSender<Message>,
}

impl Lover {
    pub(super) fn job(&self, token: String, job: Job) {
        let _ = self.sender.send(Message::Job { token, job });
    }

    pub(super) fn playing(&self, song: SongUri, msid: Option<String>) {
        let _ = self.sender.send(Message::Playing(song, msid));
    }
}

/// Must be called on the tokio runtime. `done` is told what came of each
/// job, in the order they came.
pub(super) fn start(musicbrainz: MusicBrainz, done: Done) -> Lover {
    let (sender, receiver) = unbounded_channel();
    let task = Task {
        musicbrainz,
        http: reqwest::Client::new(),
        playing: None,
        done,
    };
    tokio::spawn(task.run(receiver));
    Lover { sender }
}

struct Task {
    musicbrainz: MusicBrainz,
    http: reqwest::Client,
    /// The song playing and its MSID.
    playing: Option<(SongUri, String)>,
    done: Done,
}

impl Task {
    async fn run(mut self, mut receiver: UnboundedReceiver<Message>) {
        while let Some(message) = receiver.recv().await {
            match message {
                Message::Playing(song, msid) => self.playing = msid.map(|msid| (song, msid)),
                Message::Job { token, job } => {
                    let outcome = match job.work {
                        Work::Love(songs) => self.love(&token, songs).await,
                        Work::Unlove(songs) => self.unlove(&token, songs).await,
                    };
                    (self.done)(job.id, outcome);
                }
            }
        }
    }

    async fn love(&mut self, token: &str, songs: Vec<Lovable>) -> LoveOutcome {
        let mut outcome = LoveOutcome {
            loved: true,
            asked: songs.len(),
            ..LoveOutcome::default()
        };
        for song in songs {
            let found = match self.find(token, &song).await {
                Ok(found) => found,
                Err(failure) => {
                    outcome.failed = Some(failure.to_string());
                    break;
                }
            };
            let Some(love) = found else {
                log::info!("ListenBrainz doesn't know {} - {}", song.artist, song.title);
                outcome.unknown.push((song.artist, song.title));
                continue;
            };
            if let Err(failure) = api::feedback(&self.http, token, &love, true).await {
                outcome.failed = Some(failure.to_string());
                break;
            }
            log::info!(
                "ListenBrainz: loved {} - {} as {love:?}",
                song.artist,
                song.title
            );
            outcome.done.push(LovedSong {
                artist: song.artist,
                title: song.title,
                date: unix_now(),
                mbid: love.mbid.clone(),
                spotify_ids: song
                    .uri
                    .spotify_id()
                    .map(String::from)
                    .into_iter()
                    .collect(),
                loves: vec![love],
            });
        }
        outcome
    }

    /// The song's recording, or its MSID, by the first of its [`steps`]
    /// that finds it.
    async fn find(&self, token: &str, song: &Lovable) -> Result<Option<LoveId>, Failure> {
        for step in steps(song, self.playing.as_ref()) {
            match step {
                Step::Isrc => {
                    let resolved = self.musicbrainz.resolve(song.uri.clone());
                    if let Ok(Some(recording)) =
                        tokio::time::timeout(MUSICBRAINZ_WAIT, resolved).await
                    {
                        return Ok(Some(LoveId {
                            mbid: Some(recording),
                            msid: None,
                        }));
                    }
                }
                Step::Lookup => {
                    tokio::time::sleep(LOOKUP_GAP).await;
                    let (artist, title, album) = (&song.artist, &song.title, &song.album);
                    let found = api::lookup(&self.http, token, artist, title, album).await?;
                    if let Some(found) = found {
                        let recording = found.recording.clone();
                        self.musicbrainz
                            .learnt(song.uri.clone(), found.recording, found.artists);
                        return Ok(Some(LoveId {
                            mbid: Some(recording),
                            msid: None,
                        }));
                    }
                }
                Step::Msid(msid) => {
                    return Ok(Some(LoveId {
                        mbid: None,
                        msid: Some(msid),
                    }));
                }
            }
        }
        Ok(None)
    }

    async fn unlove(&mut self, token: &str, songs: Vec<LovedSong>) -> LoveOutcome {
        let mut outcome = LoveOutcome {
            loved: false,
            asked: songs.len(),
            ..LoveOutcome::default()
        };
        'songs: for song in songs {
            let loves = song.love_ids();
            if loves.is_empty() {
                outcome.unknown.push((song.artist, song.title));
                continue;
            }
            for love in &loves {
                if let Err(failure) = api::feedback(&self.http, token, love, false).await {
                    outcome.failed = Some(failure.to_string());
                    break 'songs;
                }
            }
            log::info!("ListenBrainz: unloved {} - {}", song.artist, song.title);
            outcome.done.push(song);
        }
        outcome
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(uri: SongUri) -> Lovable {
        Lovable {
            uri,
            artist: "Radiohead".into(),
            title: "Creep".into(),
            album: String::new(),
        }
    }

    #[test]
    fn a_spotify_song_goes_by_isrc_then_its_names() {
        let creep = song(SongUri::spotify("a"));
        assert_eq!(steps(&creep, None), [Step::Isrc, Step::Lookup]);
    }

    #[test]
    fn a_song_from_elsewhere_has_no_isrc() {
        let mega = song(SongUri::mega("folder", "song.mp3", "key"));
        assert_eq!(steps(&mega, None), [Step::Lookup]);
    }

    #[test]
    fn only_the_song_playing_goes_by_its_msid_last() {
        let creep = song(SongUri::spotify("a"));
        let playing = (SongUri::spotify("a"), "msid".to_string());
        assert_eq!(
            steps(&creep, Some(&playing)),
            [Step::Isrc, Step::Lookup, Step::Msid("msid".into())]
        );
        let other = (SongUri::spotify("b"), "msid".to_string());
        assert_eq!(steps(&creep, Some(&other)), [Step::Isrc, Step::Lookup]);
    }
}
