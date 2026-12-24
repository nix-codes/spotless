//! What the screens show, read off the controller's state as plain records.

use spotless_core::browse::{self as core_browse, Find, Loadable, Page};
use spotless_core::lastfm::LastFmStatus;
use spotless_core::listenbrainz::{ListenBrainzStatus, LovedSong as CoreLovedSong};
use spotless_core::model::catalog::{self, ReleaseGroup as CoreGroup, ReleaseTab as CoreTab};
use spotless_core::model::{
    AlbumRef, ArtistRef, Playlist, PlaylistId, Source as CoreSource, TrackRef,
};
use spotless_core::model::{Order, from_source};
use spotless_core::playback;
use spotless_core::scrobbling::{self, Light};
use spotless_core::session::{SearchState as CoreSearchState, SessionState};
use spotless_core::settings::AUDIO_CACHE_SIZES;
use spotless_core::settings::Phosphor;
use spotless_core::spotify::SpotifyQueue;
use spotless_core::{State, SyncStatus};

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Artist {
    pub uri: String,
    pub name: String,
    /// The artist's picture's URL, where the catalogue gave one.
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Album {
    pub uri: String,
    pub name: String,
}

/// Where songs were added from: an album, a Spotify playlist, Liked
/// Songs or an artist, by URI, with its name.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Source {
    pub uri: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Track {
    pub uri: String,
    pub title: String,
    pub artists: Vec<Artist>,
    pub album: Album,
    pub duration_ms: u32,
    /// Where it was added from, kept when it's copied or moved; None for
    /// a song added on its own, as from a search.
    pub source: Option<Source>,
}

impl From<&ArtistRef> for Artist {
    fn from(artist: &ArtistRef) -> Self {
        Self {
            uri: artist.uri.clone(),
            name: artist.name.clone(),
            image: artist.image.clone(),
        }
    }
}

impl From<Artist> for ArtistRef {
    fn from(artist: Artist) -> Self {
        Self {
            uri: artist.uri,
            name: artist.name,
            image: artist.image,
        }
    }
}

impl From<&TrackRef> for Track {
    fn from(track: &TrackRef) -> Self {
        Self {
            uri: track.uri.to_string(),
            title: track.title.clone(),
            artists: track.artists.iter().map(Into::into).collect(),
            album: Album {
                uri: track.album.uri.clone(),
                name: track.album.name.clone(),
            },
            duration_ms: track.duration_ms,
            source: track.source.as_ref().map(|source| Source {
                uri: source.uri.clone(),
                name: source.name.clone(),
            }),
        }
    }
}

impl From<Track> for TrackRef {
    fn from(track: Track) -> Self {
        Self {
            uri: track.uri.into(),
            title: track.title,
            artists: track.artists.into_iter().map(Into::into).collect(),
            album: AlbumRef {
                uri: track.album.uri,
                name: track.album.name,
            },
            duration_ms: track.duration_ms,
            in_album: None,
            source: track.source.map(|source| CoreSource {
                uri: source.uri,
                name: source.name,
            }),
        }
    }
}

fn tracks(tracks: &[TrackRef]) -> Vec<Track> {
    tracks.iter().map(Into::into).collect()
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum Session {
    Connecting,
    SignedOut,
    /// Waiting for the browser approval.
    SigningIn,
    Ready {
        user: String,
    },
    Failed {
        message: String,
    },
    /// The playlists were saved by a newer Spotless: this one is to be
    /// updated.
    Outdated,
}

pub(crate) fn session(state: &State) -> Session {
    match &state.session {
        SessionState::Connecting => Session::Connecting,
        SessionState::SignedOut => Session::SignedOut,
        SessionState::SigningIn => Session::SigningIn,
        SessionState::Ready { user } => Session::Ready { user: user.clone() },
        SessionState::Failed(message) => Session::Failed {
            message: message.clone(),
        },
        SessionState::Outdated => Session::Outdated,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Status {
    Stopped,
    Loading,
    Playing,
    Paused,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct NowPlaying {
    pub uri: String,
    pub title: String,
    pub artists: String,
    /// The first artist, as the scrobbling services know the song by.
    pub main_artist: String,
    pub album: String,
    pub duration_ms: u32,
    pub cover_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Player {
    pub status: Status,
    pub track: Option<NowPlaying>,
    pub position_ms: u32,
    pub shuffle: bool,
    pub repeat: bool,
    /// Playback stops once the playing song ends.
    pub stop_after: bool,
    /// 0–100.
    pub volume: u8,
    /// The playlist the song shown is from, loaded or not.
    pub playlist: Option<u64>,
    /// Paused for want of a connection to Spotify; it goes on when there
    /// is one again.
    pub offline: bool,
    /// The display's heart, while a song is shown, not loading.
    pub heart: Option<Heart>,
    /// The SCROBBLED lamp, while a song is playing or paused.
    pub scrobble: Option<Scrobble>,
    /// The sound comes from this phone: a song is loaded, and it's not
    /// the Spotify tab's queue playing on another device. A song shown
    /// paused with nothing loaded (as after a restart) isn't.
    pub here: bool,
}

pub(crate) fn player(state: &State) -> Player {
    let snapshot = &state.now_playing();
    Player {
        status: match snapshot.status {
            playback::Status::Stopped => Status::Stopped,
            playback::Status::Loading => Status::Loading,
            playback::Status::Playing => Status::Playing,
            playback::Status::Paused => Status::Paused,
        },
        track: snapshot.track.as_ref().map(|track| NowPlaying {
            uri: track.uri.to_string(),
            title: track.title.clone(),
            artists: track.artists.clone(),
            main_artist: track.main_artist.clone(),
            album: track.album.clone(),
            duration_ms: track.duration_ms,
            cover_url: track.cover_url.clone(),
        }),
        position_ms: snapshot.position_now(),
        shuffle: state.settings.shuffle,
        repeat: state.settings.repeat,
        stop_after: state.stop_after(),
        volume: state.settings.volume,
        playlist: state
            .playing_list()
            .or(state.waiting().map(|(list, _)| list))
            .or(state.offline_list())
            .map(|id| id.0),
        offline: state.offline,
        heart: snapshot
            .track
            .as_ref()
            .filter(|_| snapshot.status != playback::Status::Loading)
            .map(|track| match listenbrainz_connected(state) {
                false => Heart::Unset,
                true if state.loved.playing(track) => Heart::Loved,
                true => Heart::NotLoved,
            }),
        scrobble: scrobble(state),
        here: state.waiting().is_none()
            && (!state.spotify_playing()
                || state.spotify_starting.is_some()
                || state.spotify.as_ref().is_some_and(|queue| queue.here)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Heart {
    /// ListenBrainz isn't connected: dim, saying how to.
    Unset,
    Loved,
    NotLoved,
}

/// The SCROBBLED lamp: how the song playing stands with the scrobbling
/// services.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Scrobble {
    pub light: ScrobbleLight,
    /// How long ago the first service answered, while it's news: the lamp
    /// blinks three times from then.
    pub answered_ms_ago: Option<u64>,
    /// What a tap on the lamp tells: how long until the song counts, or
    /// what each service made of it.
    pub tip: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ScrobbleLight {
    /// No scrobbling service is connected.
    Unset,
    /// Not scrobbled (yet).
    Dim,
    /// Every service that answered took it.
    Lit,
    /// A service is keeping it to send later, or refused it.
    Trouble,
}

/// Long enough ago, an answer is no longer news to blink at.
const ANSWER_NEWS: std::time::Duration = std::time::Duration::from_secs(5);

fn scrobble(state: &State) -> Option<Scrobble> {
    let lamp = &state.scrobble;
    if !lamp.shown() {
        return None;
    }
    let services = scrobbling::connected(&state.lastfm, &state.listenbrainz);
    if services.is_empty() {
        return Some(Scrobble {
            light: ScrobbleLight::Unset,
            answered_ms_ago: None,
            tip: "Not scrobbling: connect Last.fm or ListenBrainz in Settings, Scrobbling.".into(),
        });
    }
    let now = std::time::Instant::now();
    Some(Scrobble {
        light: match lamp.light() {
            Light::Dim => ScrobbleLight::Dim,
            Light::Lit => ScrobbleLight::Lit,
            Light::Trouble => ScrobbleLight::Trouble,
        },
        answered_ms_ago: lamp
            .answered
            .map(|answered| now.saturating_duration_since(answered))
            .filter(|ago| *ago < ANSWER_NEWS)
            .map(|ago| ago.as_millis() as u64),
        tip: lamp.tip(&services, now),
    })
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Message {
    pub text: String,
    /// Something went wrong, rather than a note on what was done.
    pub error: bool,
}

pub(crate) fn message(state: &State) -> Option<Message> {
    let (text, error) = match (&state.error, &state.notice) {
        (Some(error), _) => (error, true),
        (None, Some(notice)) => (notice, false),
        (None, None) => return None,
    };
    Some(Message {
        text: text.clone(),
        error,
    })
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Tab {
    pub id: u64,
    pub name: String,
    /// The Spotify tab's: the songs to come.
    pub songs: u32,
    pub duration_ms: u64,
    /// The Spotify tab, rather than a playlist.
    pub spotify: bool,
    /// A tab on Spotify's: how it stands. None for any other.
    pub sync: Option<TabSync>,
    /// On Spotify, its playlist made there: not still being put there.
    pub made: bool,
    /// Someone else's playlist: its songs and name can't be changed here.
    pub read_only: bool,
    /// On all the account's devices: None if not.
    pub everywhere: Option<Everywhere>,
    /// Its songs not from Spotify: while there are any, it can't be put
    /// on Spotify.
    pub not_from_spotify: u32,
    /// Its Spotify playlist's URI, once made there: what sharing it shares.
    pub link: Option<String>,
}

/// A tab on all the account's devices: whether that's done yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Everywhere {
    /// What opens it on the other devices is still being made.
    Making,
    On,
}

/// How a tab on Spotify stands, for its tab's mark.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum TabSync {
    /// The same as on the other devices.
    UpToDate,
    /// Changes wait to be sent: offline, or being sent.
    Waiting,
    /// Spotify refused a change, for this reason.
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Tabs {
    pub tabs: Vec<Tab>,
    /// The playlist shown.
    pub viewed: u64,
    /// The playlist UNDO can put back as it was before its last sort or
    /// shuffle (UndoReorder).
    pub reorder_undone: Option<u64>,
}

pub(crate) fn tabs(state: &State) -> Tabs {
    Tabs {
        tabs: state
            .tabs()
            .into_iter()
            .filter_map(|id| match (id, &state.spotify) {
                (PlaylistId::SPOTIFY, Some(queue)) => Some(Tab {
                    id: id.0,
                    name: "Spotify".into(),
                    songs: count(queue.len()),
                    duration_ms: to_come(queue)
                        .map(|track| u64::from(track.duration_ms))
                        .sum(),
                    spotify: true,
                    sync: None,
                    made: false,
                    read_only: false,
                    everywhere: None,
                    not_from_spotify: 0,
                    link: None,
                }),
                _ => state.library.get(id).map(|list| Tab {
                    id: id.0,
                    name: list.name.clone(),
                    songs: count(list.len()),
                    duration_ms: duration(list),
                    spotify: false,
                    sync: list.on_spotify().then(|| match state.sync.get(&id) {
                        Some(SyncStatus::Waiting) => TabSync::Waiting,
                        Some(SyncStatus::Failed(reason)) => TabSync::Failed {
                            reason: reason.clone(),
                        },
                        Some(SyncStatus::UpToDate) | None => TabSync::UpToDate,
                    }),
                    made: list.on_spotify_made(),
                    read_only: list.read_only(),
                    everywhere: list.everywhere().map(|made| {
                        if made {
                            Everywhere::On
                        } else {
                            Everywhere::Making
                        }
                    }),
                    not_from_spotify: count(
                        (list.entries().iter())
                            .filter(|entry| !entry.track.uri.is_spotify())
                            .count(),
                    ),
                    link: list.synced_uri().map(str::to_string),
                }),
            })
            .collect(),
        viewed: state.viewed.0,
        reorder_undone: state.reorder_undone().map(|id| id.0),
    }
}

/// The songs the Spotify tab has to come: the one playing, then the rest.
fn to_come(queue: &SpotifyQueue) -> impl Iterator<Item = &TrackRef> {
    queue.now.iter().chain(
        queue
            .parts
            .iter()
            .flat_map(|part| part.songs.iter().map(|queued| &queued.track)),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Played {
    /// Played before: shown, dimmed, but not played again.
    Before,
    Now,
    /// To come: it can be played from, and removed.
    Next,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum SpotifyRow {
    /// "Now playing", "Next in queue", "Next from: …".
    Heading { title: String },
    Song {
        /// What PlayEntry, Remove and the selection know it by.
        entry: u64,
        track: Track,
        played: Played,
        /// Loved on Last.fm.
        loved: bool,
    },
}

/// The Spotify tab: the account's queue, as Spotify's own apps show it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SpotifyView {
    /// Where the queue plays, and how: "Playing on Kitchen.".
    pub where_it_plays: String,
    /// Spotless has the queue: songs can be removed.
    pub held_here: bool,
    /// The device holding the queue, when another does: the tab only shows
    /// it until taken over.
    pub held_by: Option<String>,
    /// Songs can be added: Spotless has the queue, or no device has and
    /// Spotless takes it over for them.
    pub takes_songs: bool,
    /// Before, now, then each part under its heading.
    pub rows: Vec<SpotifyRow>,
    /// The song playing and the ones to come.
    pub to_come: u32,
}

pub(crate) fn spotify(state: &State) -> Option<SpotifyView> {
    let queue = state.spotify.as_ref()?;
    let mut rows = Vec::new();
    let mut index = 0;
    let mut song = |rows: &mut Vec<SpotifyRow>, track: &TrackRef, played| {
        rows.push(SpotifyRow::Song {
            entry: SpotifyQueue::row_id(index).0,
            track: track.into(),
            played,
            loved: state.loved.track(track),
        });
        index += 1;
    };
    for track in &queue.before {
        song(&mut rows, track, Played::Before);
    }
    if let Some(now) = &queue.now {
        rows.push(SpotifyRow::Heading {
            title: "Now playing".into(),
        });
        song(&mut rows, now, Played::Now);
    }
    for part in &queue.parts {
        rows.push(SpotifyRow::Heading {
            title: part.title.clone(),
        });
        for queued in &part.songs {
            song(&mut rows, &queued.track, Played::Next);
        }
    }
    Some(SpotifyView {
        where_it_plays: queue.where_it_plays(),
        held_here: queue.held_here(),
        held_by: queue.device.clone().filter(|_| queue.held_elsewhere()),
        takes_songs: queue.takes_songs(),
        rows,
        to_come: count(queue.len()),
    })
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Song {
    pub entry: u64,
    /// Its place in the playlist, from 1: a find shows only some.
    pub number: u32,
    pub track: Track,
    /// The number of its Q mark: it plays next, in that order.
    pub mark: Option<u32>,
    /// It starts a run of songs from one source, or one group of the last
    /// sort, under this header.
    pub header: Option<Header>,
    /// It's in a header's run, so it sits in a little.
    pub under: bool,
    /// It follows a header's run without starting one: an empty header
    /// ends that run above it.
    pub ends_run: bool,
    /// Its album, shown beside it where no header says it.
    pub album: Option<String>,
    /// Loved on Last.fm.
    pub loved: bool,
    /// A Spotify song while no one is signed in to Spotify: it doesn't
    /// play, so it's drawn dim.
    pub asleep: bool,
}

/// No one is signed in to Spotify (connecting is still signed in): its
/// songs don't play.
fn signed_out(state: &State) -> bool {
    matches!(
        state.session,
        SessionState::SignedOut
            | SessionState::SigningIn
            | SessionState::Failed(_)
            | SessionState::Outdated
    )
}

/// A header over a run of songs.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Header {
    /// How many songs it's over (of those a find shows).
    pub songs: u32,
    /// The album's or the source's name.
    pub name: String,
    /// What it is, or whose: an album's artist, "Spotify playlist".
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PlaylistView {
    pub id: u64,
    pub name: String,
    /// Its songs, or those a find has (`playlist_found`).
    pub songs: Vec<Song>,
    /// How many songs it has, found or not.
    pub total: u32,
    /// The song the pointer is on: the one playing, or the one Play starts.
    pub cursor: Option<u64>,
    pub duration_ms: u64,
    /// What's left to play from the song the pointer is on, once some has
    /// played.
    pub left_ms: Option<u64>,
    /// Its headers are on (SetHeaders).
    pub headers_on: bool,
}

/// How SORT reorders a playlist, once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SortOrder {
    /// By artist, each artist's albums by date, each album's songs in order.
    ArtistAlbums,
    /// By artist, each artist's songs shuffled.
    ArtistShuffled,
    Shuffled,
    Reversed,
}

impl From<SortOrder> for Order {
    fn from(order: SortOrder) -> Self {
        match order {
            SortOrder::ArtistAlbums => Self::ArtistAlbums,
            SortOrder::ArtistShuffled => Self::ArtistShuffled,
            SortOrder::Shuffled => Self::Shuffled,
            SortOrder::Reversed => Self::Reversed,
        }
    }
}

/// The playlist, all its songs or, with a `find` that has words, those
/// with every word in their name, artists' or album's. A run's header is
/// over the songs of it shown, and ends before the next run shown.
pub(crate) fn playlist(state: &State, id: PlaylistId, find: Option<&str>) -> Option<PlaylistView> {
    let list = state.library.get(id)?;
    let find = find.map(Find::new).filter(|find| !find.is_empty());
    let entries = list.entries();
    let mut songs = Vec::with_capacity(entries.len());
    // The run shown last had a header: a plain one after it ends it.
    let mut after_header = false;
    let signed_out = signed_out(state);
    for run in list.song_runs() {
        let shown: Vec<usize> = (run.start..run.start + run.len)
            .filter(|&index| {
                find.as_ref()
                    .is_none_or(|find| find.track(&entries[index].track))
            })
            .collect();
        let Some(&first) = shown.first() else {
            continue;
        };
        let header = run.header.then(|| {
            let (name, detail) = list.song_heading(run);
            Header {
                songs: count(shown.len()),
                name,
                detail,
            }
        });
        let ends_run = !run.header && after_header;
        after_header = run.header;
        for index in shown {
            let entry = &entries[index];
            songs.push(Song {
                entry: entry.id.0,
                number: count(index + 1),
                track: (&entry.track).into(),
                mark: list.mark_number(entry.id).map(count),
                header: header.clone().filter(|_| index == first),
                under: run.header,
                ends_run: ends_run && index == first,
                album: list.album_beside(index, run.header),
                loved: state.loved.track(&entry.track),
                asleep: signed_out && entry.track.uri.is_spotify(),
            });
        }
    }
    Some(PlaylistView {
        id: list.id.0,
        name: list.name.clone(),
        songs,
        total: count(entries.len()),
        cursor: list.cursor().map(|id| id.0),
        duration_ms: duration(list),
        left_ms: state.left_ms(id),
        headers_on: list.headers_on(),
    })
}

fn duration(list: &Playlist) -> u64 {
    list.entries()
        .iter()
        .map(|entry| u64::from(entry.track.duration_ms))
        .sum()
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReleaseGroup {
    Album,
    Single,
    Compilation,
    AppearsOn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReleaseTab {
    All,
    /// Albums and compilations.
    Albums,
    SinglesAndEps,
    AppearsOn,
}

impl From<ReleaseTab> for CoreTab {
    fn from(tab: ReleaseTab) -> Self {
        match tab {
            ReleaseTab::All => Self::All,
            ReleaseTab::Albums => Self::Albums,
            ReleaseTab::SinglesAndEps => Self::SinglesAndEps,
            ReleaseTab::AppearsOn => Self::AppearsOn,
        }
    }
}

impl From<CoreTab> for ReleaseTab {
    fn from(tab: CoreTab) -> Self {
        match tab {
            CoreTab::All => Self::All,
            CoreTab::Albums => Self::Albums,
            CoreTab::SinglesAndEps => Self::SinglesAndEps,
            CoreTab::AppearsOn => Self::AppearsOn,
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Release {
    pub uri: String,
    pub title: String,
    /// Its artists, as one line.
    pub artists: String,
    pub year: i32,
    pub group: ReleaseGroup,
    /// Spotify's word for it: ALBUM, SINGLE, EP, COMPILATION.
    pub kind: String,
    pub songs: u32,
    pub cover_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum AlbumSongs {
    NotRead,
    Loading,
    Ready {
        tracks: Vec<Track>,
        /// Each song's number on the album: with a find, only some show.
        numbers: Vec<u32>,
    },
    Failed {
        message: String,
    },
}

/// A release, with its songs when they are shown.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ReleaseRow {
    pub release: Release,
    pub expanded: bool,
    pub songs: AlbumSongs,
}

fn album_songs(state: &State, uri: &str) -> AlbumSongs {
    match state.browse.albums.get(uri) {
        None => AlbumSongs::NotRead,
        Some(Loadable::Loading) => AlbumSongs::Loading,
        Some(Loadable::Ready(list)) => AlbumSongs::Ready {
            tracks: tracks(&added_from(state, uri, list)),
            numbers: (1..=list.len()).map(count).collect(),
        },
        Some(Loadable::Failed(message)) => AlbumSongs::Failed {
            message: message.clone(),
        },
    }
}

/// An album's or a Spotify playlist's songs, as added from it, as the
/// core does for a whole one added.
fn added_from(state: &State, uri: &str, tracks: &[TrackRef]) -> Vec<TrackRef> {
    let name = match state.browse.any_playlist(uri) {
        Some(playlist) => playlist.name.clone(),
        None => match tracks.first() {
            Some(track) if track.album.uri == uri => track.album.name.clone(),
            _ => return tracks.to_vec(),
        },
    };
    let source = CoreSource {
        uri: uri.to_string(),
        name,
    };
    from_source(tracks.to_vec(), &source)
}

fn release_row(state: &State, release: &catalog::Release) -> ReleaseRow {
    let browse = &state.browse;
    ReleaseRow {
        release: Release {
            uri: release.uri.clone(),
            title: release.title.clone(),
            artists: release.artists.clone(),
            year: release.year,
            group: match release.group {
                CoreGroup::Album => ReleaseGroup::Album,
                CoreGroup::Single => ReleaseGroup::Single,
                CoreGroup::Compilation => ReleaseGroup::Compilation,
                CoreGroup::AppearsOn => ReleaseGroup::AppearsOn,
            },
            kind: release.kind.clone(),
            songs: count(release.tracks),
            cover_url: release.cover.clone(),
        },
        expanded: browse.expanded.contains(&release.uri),
        songs: album_songs(state, &release.uri),
    }
}

/// A release as the find shows it: only with the find in its title or
/// its songs' names, and then open, with those songs only.
fn found_row(state: &State, release: &catalog::Release, find: &Find) -> Option<ReleaseRow> {
    let mut row = release_row(state, release);
    let found: Vec<usize> = (state.browse.found_in(release, find)?.into_iter())
        .map(|(i, _)| i)
        .collect();
    if found.is_empty() {
        return Some(row);
    }
    if let AlbumSongs::Ready { tracks, numbers } = &mut row.songs {
        *tracks = found.iter().map(|&i| tracks[i].clone()).collect();
        *numbers = found.iter().map(|&i| numbers[i]).collect();
    }
    row.expanded = true;
    Some(row)
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum SearchPage {
    Loading,
    Ready {
        artists: Vec<Artist>,
        albums: Vec<ReleaseRow>,
        songs: Vec<Track>,
        /// Spotify has more songs: MoreSongs reads the next ones.
        more_songs: bool,
        /// The next songs are being read.
        reading_songs: bool,
    },
    Failed {
        message: String,
    },
}

/// How many releases each tab holds.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct TabCounts {
    pub all: u32,
    pub albums: u32,
    pub singles_and_eps: u32,
    pub appears_on: u32,
}

/// Artists like the page's, from ListenBrainz.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum SimilarArtists {
    /// Not asked for yet (SIMILAR not opened).
    NotRead,
    Loading,
    Ready {
        names: Vec<String>,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum ArtistPage {
    Loading,
    Ready {
        artist: Artist,
        counts: TabCounts,
        /// The tab's releases, in the order chosen; with a find, those
        /// with it.
        releases: Vec<ReleaseRow>,
        /// With a find, the tab's releases whose songs are still being
        /// read for it.
        unread: u32,
        /// Spotify's pick of its most played songs, and each one's rank
        /// among them: with a find, only some show.
        popular: Vec<Track>,
        popular_ranks: Vec<u32>,
        /// What ADD ALL adds: what the page shows.
        add_all: AddAll,
        similar: SimilarArtists,
    },
    Failed {
        message: String,
    },
}

/// What ADD ALL (`Action::AddAll`) adds on an artist's page.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum AddAll {
    /// Nothing shown to add, or similar artists shown.
    Nothing,
    /// The tab's releases, in the order shown.
    Releases { count: u32 },
    /// The popular songs, or what a find found.
    Songs { count: u32 },
    /// A release found by its title is still being read.
    Reading,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum BrowsePage {
    /// Searches made and artists opened lately, newest first.
    Home {
        searches: Vec<String>,
        recent: Vec<Artist>,
    },
    Search {
        query: String,
        page: SearchPage,
    },
    Artist {
        uri: String,
        page: ArtistPage,
    },
    /// Someone's Spotify playlist, opened from a Spotify Code or link.
    Playlist {
        uri: String,
        name: String,
        /// Who made it, unless it's the account's own.
        owner: Option<String>,
        /// Whether it's open as a tab: SHOW TAB in place of OPEN AS TAB.
        open: bool,
        /// How many songs it has, all of them.
        songs: u32,
        /// Its songs, those a find found only.
        list: AlbumSongs,
    },
    /// A public MEGA folder, opened from its link.
    Mega {
        link: String,
        page: MegaPage,
    },
}

/// A MEGA folder's page: the playlists of its M3Us to choose from, or the
/// one shown with its songs.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum MegaPage {
    Reading,
    Failed {
        message: String,
    },
    /// A folder with several M3Us; `OpenFolderPlaylist` opens one by its
    /// place here.
    Playlists {
        folder: String,
        playlists: Vec<FolderPlaylist>,
    },
    Songs {
        name: String,
        /// All its songs, and how many of them the folder lacks.
        songs: u32,
        missing: u32,
        /// Its songs, those a find found only.
        list: Vec<FolderSong>,
        /// The songs shown that can be added, each from this playlist: what
        /// ADD ALL and NEW PLAYLIST take.
        addable: Vec<Track>,
    },
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FolderPlaylist {
    pub name: String,
    pub songs: u32,
}

/// A song of a folder's playlist; one its M3U names but the folder lacks
/// shows dim, with nothing to play or add.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FolderSong {
    pub track: Track,
    pub number: u32,
    pub found: bool,
}

/// The Spotify Code the page shown was opened from, drawn on it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct OpenedCode {
    /// Its 23 bars' heights, 0 to 7.
    pub bars: Vec<u8>,
    /// What it points to, to share.
    pub uri: String,
    /// The album or song it points to, on its artist's page.
    pub title: Option<String>,
}

/// Browse's tabs: the catalogue, searched, the account's own Spotify
/// playlists, and the songs loved on ListenBrainz.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum BrowseTab {
    Search,
    Spotify,
    Loved,
}

impl From<BrowseTab> for core_browse::BrowseTab {
    fn from(tab: BrowseTab) -> Self {
        match tab {
            BrowseTab::Search => Self::Search,
            BrowseTab::Spotify => Self::Spotify,
            BrowseTab::Loved => Self::Loved,
        }
    }
}

/// A song loved on ListenBrainz, as LOVED lists it: the core knows the
/// rest, to find it on Spotify and unlove it by.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LovedSong {
    pub artist: String,
    pub title: String,
    /// When it was loved, in Unix seconds (0: not known).
    pub date: u64,
}

impl From<&CoreLovedSong> for LovedSong {
    fn from(song: &CoreLovedSong) -> Self {
        Self {
            artist: song.artist.clone(),
            title: song.title.clone(),
            date: song.date,
        }
    }
}

impl From<LovedSong> for CoreLovedSong {
    fn from(song: LovedSong) -> Self {
        Self {
            artist: song.artist,
            title: song.title,
            date: song.date,
            mbid: None,
            spotify_ids: Vec::new(),
            loves: Vec::new(),
        }
    }
}

/// LOVED: the songs loved on ListenBrainz, by artist and then title.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LovedSongs {
    /// The ListenBrainz account; None while it isn't connected, and LOVED
    /// says how to connect it.
    pub user: Option<String>,
    pub songs: Vec<LovedSong>,
}

fn listenbrainz_connected(state: &State) -> bool {
    matches!(
        state.listenbrainz.status,
        ListenBrainzStatus::Connected { .. }
    )
}

/// LOVED, while it's there: search is set up to find its songs on Spotify.
fn loved_songs(state: &State) -> Option<LovedSongs> {
    let user = match &state.listenbrainz.status {
        ListenBrainzStatus::Connected { user } => Some(user.clone()),
        _ => None,
    };
    (state.search != CoreSearchState::NoApp).then(|| LovedSongs {
        user,
        songs: state.loved.songs().iter().map(Into::into).collect(),
    })
}

/// A song to love or unlove: where it is, and who and what it is.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Lovable {
    pub uri: String,
    /// The first credited.
    pub artist: String,
    pub title: String,
    /// The album's name, or empty.
    pub album: String,
}

impl From<Lovable> for spotless_core::listenbrainz::Lovable {
    fn from(song: Lovable) -> Self {
        Self {
            uri: song.uri.into(),
            artist: song.artist,
            title: song.title,
            album: song.album,
        }
    }
}

/// One of the account's Spotify playlists, or Liked Songs.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SpotifyPlaylist {
    pub uri: String,
    pub name: String,
    pub songs: u32,
    /// Who made it, when someone else did: the account follows it.
    pub owner: Option<String>,
    /// Liked Songs, which can't be deleted.
    pub liked: bool,
    /// Only the account, and those it's shared with, see it.
    pub private: bool,
    /// Open as a tab here.
    pub open: bool,
}

/// Where songs copied to Spotify go.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum SpotifyTarget {
    /// A new playlist by this name, private or public.
    New { name: String, private: bool },
    /// One of the account's own playlists.
    Playlist { uri: String, name: String },
}

impl From<SpotifyTarget> for catalog::SpotifyTarget {
    fn from(target: SpotifyTarget) -> Self {
        match target {
            SpotifyTarget::New { name, private } => Self::New { name, private },
            SpotifyTarget::Playlist { uri, name } => Self::Playlist { uri, name },
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum SpotifyPlaylists {
    Loading,
    /// Liked Songs and the account's own first, then those it follows.
    Ready {
        playlists: Vec<SpotifyPlaylist>,
    },
    Failed {
        message: String,
    },
}

/// YOUR SPOTIFY: the account's playlists, and the one open.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct YourSpotify {
    pub playlists: SpotifyPlaylists,
    /// The playlist whose songs show, by URI.
    pub open: Option<String>,
    /// Its songs; RemoveFromSpotify knows them by their index here.
    pub songs: AlbumSongs,
    /// What UNDO puts back: what was said once it was taken out.
    pub undo: Option<String>,
}

fn your_spotify(state: &State) -> YourSpotify {
    let browse = &state.browse;
    let playlists = match &browse.spotify_playlists {
        None | Some(Loadable::Loading) => SpotifyPlaylists::Loading,
        Some(Loadable::Ready(playlists)) => {
            let view = |p: &catalog::SpotifyPlaylist| SpotifyPlaylist {
                uri: p.uri.clone(),
                name: p.name.clone(),
                songs: count(p.tracks),
                owner: p.owner.clone(),
                liked: p.uri == spotless_core::spotify::LIKED_SONGS,
                private: p.private,
                open: state.library.synced(&p.uri).is_some(),
            };
            // As the desktop lists them: the account's own, then followed.
            let (mine, followed): (Vec<_>, Vec<_>) =
                playlists.iter().partition(|p| p.owner.is_none());
            SpotifyPlaylists::Ready {
                playlists: mine.into_iter().chain(followed).map(view).collect(),
            }
        }
        Some(Loadable::Failed(message)) => SpotifyPlaylists::Failed {
            message: message.clone(),
        },
    };
    YourSpotify {
        playlists,
        open: browse.spotify_open.clone(),
        songs: browse
            .spotify_open
            .as_deref()
            .map_or(AlbumSongs::NotRead, |uri| album_songs(state, uri)),
        undo: browse.undo.as_ref().map(|undo| undo.notice().to_string()),
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct BrowseView {
    pub open: bool,
    /// The tab shown.
    pub shown: BrowseTab,
    pub page: BrowsePage,
    pub can_go_back: bool,
    /// The playlist ADD adds to.
    pub target: u64,
    pub tab: ReleaseTab,
    /// The artist page shows similar artists instead of the tab.
    pub similar: bool,
    /// The artist page shows its popular songs instead of the releases.
    pub popular: bool,
    /// The similar artist being looked for on Spotify, by name.
    pub finding: Option<String>,
    pub newest_first: bool,
    pub covers: bool,
    pub search: SearchState,
    pub your_spotify: YourSpotify,
    /// The page's find is open, with this typed in it.
    pub find: Option<String>,
    /// LAST.FM, while it's there.
    pub loved: Option<LovedSongs>,
    /// The Spotify Code the page shown was opened from.
    pub code: Option<OpenedCode>,
    /// The album or song a code or link opened, to scroll to on its
    /// artist's page; `Action::Revealed` once it has been.
    pub reveal: Option<String>,
}

pub(crate) fn browse(state: &State) -> BrowseView {
    let browse = &state.browse;
    let find = browse.finder();
    let loved = loved_songs(state);
    let page = match browse.page() {
        Page::Home => BrowsePage::Home {
            searches: browse.recent_searches.clone(),
            recent: browse.recent.iter().map(Into::into).collect(),
        },
        Page::Search(query) => BrowsePage::Search {
            query: query.clone(),
            page: match browse.searches.get(query) {
                None | Some(Loadable::Loading) => SearchPage::Loading,
                Some(Loadable::Ready(results)) => SearchPage::Ready {
                    artists: (results.shown_artists().iter())
                        .filter(|artist| find.as_ref().is_none_or(|f| f.matches(&[&artist.name])))
                        .map(Into::into)
                        .collect(),
                    albums: (results.albums.iter())
                        .filter(|release| {
                            (find.as_ref())
                                .is_none_or(|f| f.matches(&[&release.title, &release.artists]))
                        })
                        .map(|release| release_row(state, release))
                        .collect(),
                    songs: tracks(
                        &(results.songs.iter())
                            .filter(|track| find.as_ref().is_none_or(|f| f.track(track)))
                            .cloned()
                            .collect::<Vec<_>>(),
                    ),
                    more_songs: results.more_songs,
                    reading_songs: results.reading_songs,
                },
                Some(Loadable::Failed(message)) => SearchPage::Failed {
                    message: message.clone(),
                },
            },
        },
        Page::Artist(uri) => BrowsePage::Artist {
            uri: uri.clone(),
            page: match browse.artists.get(uri) {
                None | Some(Loadable::Loading) => ArtistPage::Loading,
                Some(Loadable::Ready(discography)) => {
                    let releases = &discography.releases;
                    let on = |tab: CoreTab| {
                        count(releases.iter().filter(|r| tab.includes(r.group)).count())
                    };
                    let of_tab =
                        || (releases.iter()).filter(|release| browse.tab.includes(release.group));
                    let in_order = browse.releases_shown().into_iter();
                    let shown: Vec<ReleaseRow> = match &find {
                        Some(find) => in_order
                            .filter_map(|release| found_row(state, release, find))
                            .collect(),
                        None => in_order
                            .map(|release| release_row(state, release))
                            .collect(),
                    };
                    let unread = match &find {
                        Some(_) => of_tab()
                            .filter(|release| {
                                matches!(
                                    browse.albums.get(&release.uri),
                                    None | Some(Loadable::Loading)
                                )
                            })
                            .count(),
                        None => 0,
                    };
                    let popular: Vec<(usize, &TrackRef)> = (discography.popular.iter())
                        .enumerate()
                        .filter(|(_, track)| find.as_ref().is_none_or(|f| f.track(track)))
                        .collect();
                    ArtistPage::Ready {
                        artist: (&discography.artist).into(),
                        popular: tracks(
                            &popular
                                .iter()
                                .map(|(_, t)| (*t).clone())
                                .collect::<Vec<_>>(),
                        ),
                        popular_ranks: popular.iter().map(|(i, _)| count(i + 1)).collect(),
                        add_all: match browse.add_all() {
                            None => AddAll::Nothing,
                            Some(core_browse::AddAll::Reading) => AddAll::Reading,
                            Some(core_browse::AddAll::Releases(releases)) => AddAll::Releases {
                                count: count(releases.len()),
                            },
                            Some(core_browse::AddAll::Songs(songs)) => AddAll::Songs {
                                count: count(songs.len()),
                            },
                        },
                        counts: TabCounts {
                            all: on(CoreTab::All),
                            albums: on(CoreTab::Albums),
                            singles_and_eps: on(CoreTab::SinglesAndEps),
                            appears_on: on(CoreTab::AppearsOn),
                        },
                        releases: shown,
                        unread: count(unread),
                        similar: match browse.similar_artists.get(uri) {
                            None => SimilarArtists::NotRead,
                            Some(Loadable::Loading) => SimilarArtists::Loading,
                            Some(Loadable::Ready(names)) => SimilarArtists::Ready {
                                names: names.clone(),
                            },
                            Some(Loadable::Failed(message)) => SimilarArtists::Failed {
                                message: message.clone(),
                            },
                        },
                    }
                }
                Some(Loadable::Failed(message)) => ArtistPage::Failed {
                    message: message.clone(),
                },
            },
        },
        Page::Playlist(uri) => {
            let playlist = browse.any_playlist(uri);
            BrowsePage::Playlist {
                uri: uri.clone(),
                name: playlist.map_or_else(String::new, |p| p.name.clone()),
                owner: playlist.and_then(|p| p.owner.clone()),
                open: state.library.synced(uri).is_some(),
                songs: playlist.map_or(0, |p| count(p.tracks)),
                list: match browse.albums.get(uri) {
                    Some(Loadable::Ready(list)) => {
                        let added = added_from(state, uri, list);
                        let shown: Vec<(usize, &TrackRef)> = (added.iter().enumerate())
                            .filter(|(_, track)| find.as_ref().is_none_or(|f| f.track(track)))
                            .collect();
                        AlbumSongs::Ready {
                            tracks: shown.iter().map(|(_, track)| (*track).into()).collect(),
                            numbers: shown.iter().map(|(i, _)| count(i + 1)).collect(),
                        }
                    }
                    _ => album_songs(state, uri),
                },
            }
        }
        Page::Mega { link, .. } => BrowsePage::Mega {
            link: link.clone(),
            page: match browse.megas.get(link) {
                None | Some(Loadable::Loading) => MegaPage::Reading,
                Some(Loadable::Failed(message)) => MegaPage::Failed {
                    message: message.clone(),
                },
                Some(Loadable::Ready(folder)) => match browse.folder_playlist() {
                    Some(playlist) => {
                        let from = CoreSource {
                            uri: playlist.uri.clone(),
                            name: playlist.name.clone(),
                        };
                        // Each song with its source, as it's added.
                        let rows: Vec<(usize, Track, bool)> = (playlist.songs.iter())
                            .enumerate()
                            .filter(|(_, song)| find.as_ref().is_none_or(|f| f.track(&song.track)))
                            .map(|(i, song)| {
                                let mut track = song.track.clone();
                                if song.found {
                                    track.source = Some(from.clone());
                                }
                                (i, (&track).into(), song.found)
                            })
                            .collect();
                        MegaPage::Songs {
                            name: playlist.name.clone(),
                            songs: count(playlist.songs.len()),
                            missing: count(playlist.songs.iter().filter(|s| !s.found).count()),
                            addable: (rows.iter())
                                .filter(|(_, _, found)| *found)
                                .map(|(_, track, _)| track.clone())
                                .collect(),
                            list: (rows.into_iter())
                                .map(|(i, track, found)| FolderSong {
                                    track,
                                    number: count(i + 1),
                                    found,
                                })
                                .collect(),
                        }
                    }
                    None => MegaPage::Playlists {
                        folder: folder.name.clone(),
                        playlists: (folder.playlists.iter())
                            .map(|playlist| FolderPlaylist {
                                name: playlist.name.clone(),
                                songs: count(playlist.songs.len()),
                            })
                            .collect(),
                    },
                },
            },
        },
    };
    BrowseView {
        open: browse.open,
        shown: match browse.shown {
            core_browse::BrowseTab::Search => BrowseTab::Search,
            core_browse::BrowseTab::Spotify => BrowseTab::Spotify,
            // SEARCH in its place while it isn't there.
            core_browse::BrowseTab::Loved if loved.is_some() => BrowseTab::Loved,
            core_browse::BrowseTab::Loved => BrowseTab::Search,
        },
        page,
        can_go_back: browse.can_go_back(),
        target: browse.target.0,
        tab: browse.tab.into(),
        similar: browse.similar,
        popular: browse.popular_shown(),
        finding: browse.finding.as_ref().map(|(name, _)| name.clone()),
        newest_first: browse.newest_first,
        covers: browse.show_covers,
        search: search_state(&state.search),
        your_spotify: your_spotify(state),
        find: browse.find.clone(),
        loved,
        code: browse.code_here().map(|code| OpenedCode {
            bars: code.bars.to_vec(),
            uri: code.uri.clone(),
            title: browse.code_title().map(String::from),
        }),
        reveal: browse.reveal.clone(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SearchState {
    /// No personal app is set up.
    NoApp,
    SignedOut,
    SigningIn,
    Ready,
}

fn search_state(search: &CoreSearchState) -> SearchState {
    match search {
        CoreSearchState::NoApp => SearchState::NoApp,
        CoreSearchState::SignedOut => SearchState::SignedOut,
        CoreSearchState::SigningIn => SearchState::SigningIn,
        CoreSearchState::Ready => SearchState::Ready,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Store {
    Audio,
    Covers,
}

impl From<Store> for spotless_core::settings::Store {
    fn from(store: Store) -> Self {
        match store {
            Store::Audio => Self::Audio,
            Store::Covers => Self::Covers,
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum LastFm {
    Off,
    /// Waiting for the browser approval.
    SigningIn,
    Connected {
        user: String,
    },
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum ListenBrainz {
    Off,
    /// Asking ListenBrainz whose the token is.
    Checking,
    Connected {
        user: String,
    },
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SettingsView {
    pub search: SearchState,
    /// Search's personal app (empty: none).
    pub search_app: String,
    pub levelling: bool,
    pub equaliser: Equaliser,
    /// The equaliser is shown above the display (EQ).
    pub equaliser_shown: bool,
    pub audio_cache: bool,
    pub audio_cache_mb: u64,
    /// The sizes to choose from, in MB.
    pub audio_cache_sizes: Vec<u64>,
    /// Bytes on disk, once measured (MeasureStorage).
    pub audio_bytes: Option<u64>,
    pub cover_bytes: Option<u64>,
    pub lastfm: LastFm,
    /// The Last.fm API account, as last saved (empty: none).
    pub lastfm_key: String,
    pub lastfm_secret: String,
    pub listenbrainz: ListenBrainz,
    /// The ListenBrainz user token, as last saved (empty: none).
    pub listenbrainz_token: String,
    /// The colour of the lists and the display, by its key.
    pub phosphor: String,
    /// The Spotify tab can be used (Settings).
    pub spotify_tab_enabled: bool,
    /// The Spotify tab is offered in Settings at all.
    pub spotify_tab_offered: bool,
    /// It can, but was closed: + offers it again.
    pub spotify_tab_closed: bool,
    /// The time shows what's left of the song instead of what has played.
    pub time_left: bool,
}

/// The equaliser: on or off, the preamp and the ten bands in dB, from
/// -12 to +12, at Winamp's frequencies (60 Hz to 16 kHz).
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Equaliser {
    pub on: bool,
    pub preamp: f32,
    pub bands: Vec<f32>,
}

impl From<playback::Equaliser> for Equaliser {
    fn from(equaliser: playback::Equaliser) -> Self {
        Self {
            on: equaliser.on,
            preamp: equaliser.preamp,
            bands: equaliser.bands.to_vec(),
        }
    }
}

impl From<Equaliser> for playback::Equaliser {
    /// Bands missing are flat; any over ten are dropped.
    fn from(equaliser: Equaliser) -> Self {
        let mut bands = [0.0; 10];
        for (band, db) in bands.iter_mut().zip(equaliser.bands) {
            *band = db;
        }
        Self {
            on: equaliser.on,
            preamp: equaliser.preamp,
            bands,
        }
    }
}

/// Winamp's presets: a name and the ten bands it sets.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct EqualiserPreset {
    pub name: String,
    pub bands: Vec<f32>,
}

/// Winamp's presets, in the order the menu lists them.
#[uniffi::export]
pub fn equaliser_presets() -> Vec<EqualiserPreset> {
    playback::PRESETS
        .iter()
        .map(|(name, bands)| EqualiserPreset {
            name: (*name).into(),
            bands: bands.to_vec(),
        })
        .collect()
}

/// A colour the lists and the display can take, with its shades as
/// 0xRRGGBB.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PhosphorView {
    pub key: String,
    pub name: String,
    /// Where the colour comes from (empty: nowhere in particular).
    pub origin: String,
    pub text: u32,
    pub dim: u32,
    pub lit: u32,
    pub current: u32,
    pub selected: u32,
}

/// Every colour, in the order Settings lists them.
#[uniffi::export]
pub fn phosphors() -> Vec<PhosphorView> {
    let rgb = |[r, g, b]: [u8; 3]| u32::from_be_bytes([0, r, g, b]);
    Phosphor::ALL
        .into_iter()
        .map(|phosphor| {
            let shades = phosphor.shades();
            PhosphorView {
                key: phosphor.key().into(),
                name: phosphor.name().into(),
                origin: phosphor.origin().unwrap_or_default().into(),
                text: rgb(shades.text),
                dim: rgb(shades.dim),
                lit: rgb(shades.lit),
                current: rgb(shades.current),
                selected: rgb(shades.selected),
            }
        })
        .collect()
}

pub(crate) fn settings(state: &State) -> SettingsView {
    let settings = &state.settings;
    SettingsView {
        search: search_state(&state.search),
        search_app: settings.web_client_id().unwrap_or_default(),
        levelling: settings.levelling,
        equaliser: settings.equaliser.into(),
        equaliser_shown: settings.equaliser_shown,
        audio_cache: settings.audio_cache,
        audio_cache_mb: settings.audio_cache_mb,
        audio_cache_sizes: AUDIO_CACHE_SIZES.to_vec(),
        audio_bytes: state.storage.map(|s| s.audio),
        cover_bytes: state.storage.map(|s| s.covers),
        lastfm: match &state.lastfm.status {
            LastFmStatus::Off => LastFm::Off,
            LastFmStatus::SigningIn => LastFm::SigningIn,
            LastFmStatus::Connected { user } => LastFm::Connected { user: user.clone() },
        },
        lastfm_key: state.lastfm.api_key.clone(),
        lastfm_secret: state.lastfm.secret.clone(),
        listenbrainz: match &state.listenbrainz.status {
            ListenBrainzStatus::Off => ListenBrainz::Off,
            ListenBrainzStatus::Checking => ListenBrainz::Checking,
            ListenBrainzStatus::Connected { user } => {
                ListenBrainz::Connected { user: user.clone() }
            }
        },
        listenbrainz_token: state.listenbrainz.token.clone(),
        phosphor: settings.phosphor.key().into(),
        spotify_tab_enabled: settings.spotify_tab_enabled,
        spotify_tab_offered: spotless_core::settings::SPOTIFY_TAB,
        spotify_tab_closed: settings.spotify_tab_enabled && !settings.spotify_tab,
        time_left: settings.time_left,
    }
}
