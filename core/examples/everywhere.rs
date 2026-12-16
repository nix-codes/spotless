//! Do playlists put on all devices open on the others, at the same song?
//! Two Spotless controllers on one account, each on a folder of its own,
//! in this process: device A puts a new local tab "spotless-probe" on
//! Spotify (it must show in YOUR SPOTIFY, with the tab's songs) and puts
//! it on all devices; its metadata
//! playlist must be in [spotless-sync], named by the playlist's ID, not in
//! YOUR SPOTIFY. A goes to the second song; device B, started then, must
//! open the tab by itself at that song. A takes it off all devices: the
//! metadata goes, and B's tab closes. A puts it on again (B opens it
//! again), then removes the playlist from Spotify: the metadata goes too,
//! and B's tab stays, local.
//! Each step's time is printed. Nothing plays. `clean` takes any
//! "spotless-probe" playlist a run cut short left off all devices and
//! deletes it.
//!
//!   SPOTLESS_AUDIO_DEVICE=nope cargo run -p spotless-core --features probes --example everywhere
//!   SPOTLESS_AUDIO_DEVICE=nope cargo run -p spotless-core --features probes --example everywhere -- clean
//!
//! Sign in through the app first: this reuses its saved credential.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use librespot_core::cache::Cache;
use librespot_core::{Session, SessionConfig};
use spotless_core::action::{PlaybackAction, PlaylistsAction, SpotifyListsAction, SyncAction};
use spotless_core::browse::Loadable;
use spotless_core::model::{AlbumRef, PlaylistId, TrackRef};
use spotless_core::session::SessionState;
use spotless_core::spotify::{everywhere, synced};
use spotless_core::{Controller, Paths, SyncStatus};

const NAME: &str = "spotless-probe";

const URIS: [&str; 2] = [
    "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
    "spotify:track:3n3Ppam7vgaVa1iaRUc9Lp",
];

fn track(n: usize) -> TrackRef {
    TrackRef {
        uri: URIS[n].into(),
        title: format!("Song {n}"),
        artists: vec![],
        album: AlbumRef {
            uri: String::new(),
            name: String::new(),
        },
        duration_ms: 200_000,
        source: None,
        in_album: None,
    }
}

/// A session of the probe's own, to look at Spotify directly.
struct Look {
    runtime: tokio::runtime::Runtime,
    session: Session,
}

impl Look {
    fn new() -> Result<Self> {
        let runtime = tokio::runtime::Runtime::new()?;
        let session = runtime.block_on(async {
            let paths = Paths::new()?;
            let cache = Cache::new(Some(paths.config.as_path()), None, None, None)?;
            let Some(credentials) = cache.credentials() else {
                bail!("not signed in: start Spotless and sign in first");
            };
            let session = Session::new(SessionConfig::default(), Some(cache));
            session.connect(credentials, true).await?;
            Ok(session)
        })?;
        Ok(Self { runtime, session })
    }

    /// The Spotless folder's playlists: a device has seen them, so never
    /// opens them.
    fn spotless_folder(&self) -> Result<Vec<String>> {
        let folder = self.runtime.block_on(synced::folder(&self.session))?;
        Ok(folder
            .unwrap_or_default()
            .into_iter()
            .map(|(uri, _)| uri)
            .collect())
    }

    /// [spotless-sync]'s metadata playlists, with their real ones.
    fn metas(&self) -> Result<Vec<(String, String)>> {
        let read = everywhere::read_folder(&self.session, &[]);
        Ok(self.runtime.block_on(read)?.lists)
    }

    fn meta_of(&self, real: &str) -> Result<Option<String>> {
        Ok(self
            .metas()?
            .into_iter()
            .find(|(_, of)| of == real)
            .map(|(meta, _)| meta))
    }

    fn description(&self, uri: &str) -> Result<String> {
        let read = synced::read(&self.session, uri);
        Ok(self.runtime.block_on(read)?.description)
    }

    /// The ID playlist `real` gives song `uri`, in hex.
    fn item_of(&self, real: &str, uri: &str) -> Result<String> {
        let read = synced::read(&self.session, real);
        let songs = self.runtime.block_on(read)?.songs;
        let found = songs.into_iter().find(|(_, song)| song == uri);
        Ok(found.context("not in the playlist")?.0.0)
    }

    /// Playlist `real`'s songs, by URI.
    fn songs(&self, real: &str) -> Result<Vec<String>> {
        let read = synced::read(&self.session, real);
        let songs = self.runtime.block_on(read)?.songs;
        Ok(songs.into_iter().map(|(_, uri)| uri).collect())
    }

    fn untick(&self, real: &str) -> Result<()> {
        self.runtime
            .block_on(everywhere::untick(&self.session, real))
    }
}

fn device(root: &Path, yours: &[String]) -> Result<Controller> {
    let config = root.join("config");
    std::fs::create_dir_all(&config)?;
    let real = Paths::new()?;
    std::fs::copy(real.credentials(), config.join("credentials.json"))?;
    let mut library = spotless_core::model::Library::new();
    library.synced_seen = yours.to_vec();
    let mut file = serde_json::to_value(&library)?;
    file["version"] = 1.into();
    std::fs::write(config.join("playlists.json"), serde_json::to_vec(&file)?)?;
    std::fs::write(
        config.join("settings.json"),
        r#"{"spotify_tab_enabled": false}"#,
    )?;
    let paths = Paths::from_dirs(config, root.join("cache"))?;
    Ok(Controller::new(paths, || {}))
}

/// Runs the controllers until `done` holds, or fails after `most` seconds.
fn until(
    devices: &mut [&mut Controller],
    what: &str,
    most: u64,
    done: impl Fn(&[&mut Controller]) -> bool,
) -> Result<()> {
    let began = Instant::now();
    while !done(devices) {
        if began.elapsed() > Duration::from_secs(most) {
            let said: Vec<_> = (devices.iter())
                .map(|c| (c.state().error.clone(), c.state().notice.clone()))
                .collect();
            bail!("timed out: {what} (errors, notices: {said:?})");
        }
        for c in devices.iter_mut() {
            c.receive();
            c.tick();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{:5.1}s  {what}", began.elapsed().as_secs_f32());
    Ok(())
}

/// Waits for what only Spotify shows, asking it every 2 s.
fn until_spotify(what: &str, most: u64, done: impl Fn() -> Result<bool>) -> Result<()> {
    let began = Instant::now();
    while !done()? {
        if began.elapsed() > Duration::from_secs(most) {
            bail!("timed out: {what}");
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    println!("{:5.1}s  {what}", began.elapsed().as_secs_f32());
    Ok(())
}

/// The account's own playlists by this name, as YOUR SPOTIFY last read them.
fn listed(c: &Controller, name: &str) -> Vec<String> {
    match &c.state().browse.spotify_playlists {
        Some(Loadable::Ready(lists)) => lists
            .iter()
            .filter(|p| p.name == name && p.owner.is_none())
            .map(|p| p.uri.clone())
            .collect(),
        _ => Vec::new(),
    }
}

/// Reads YOUR SPOTIFY again, its answer taken in.
fn read_list(c: &mut Controller) -> Result<()> {
    c.apply(SpotifyListsAction::ReadSpotifyPlaylists);
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(3)
        || !matches!(c.state().browse.spotify_playlists, Some(Loadable::Ready(_)))
    {
        if began.elapsed() > Duration::from_secs(30) {
            bail!("YOUR SPOTIFY not read: {:?}", c.state().error);
        }
        c.receive();
        c.tick();
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn signed_in(c: &mut Controller) -> Result<()> {
    until(&mut [c], "signed in", 30, |d| {
        matches!(d[0].state().session, SessionState::Ready { .. })
    })
}

/// The tab of playlist `real`, if open.
fn tab(c: &Controller, real: &str) -> Option<PlaylistId> {
    (c.state().library.playlists().iter())
        .find(|l| l.synced_uri() == Some(real))
        .map(|l| l.id)
}

fn up_to_date(c: &Controller, id: PlaylistId) -> bool {
    c.state().sync.get(&id) == Some(&SyncStatus::UpToDate)
}

fn uris(c: &Controller, id: PlaylistId) -> Vec<String> {
    (c.state().library.get(id).into_iter())
        .flat_map(|l| l.entries().iter().map(|e| e.track.uri.to_string()))
        .collect()
}

/// The song the tab is at, by URI.
fn at(c: &Controller, id: PlaylistId) -> Option<String> {
    let list = c.state().library.get(id)?;
    Some(list.get(list.cursor()?)?.track.uri.to_string())
}

fn meta_here(c: &Controller, id: PlaylistId) -> Option<String> {
    c.state().library.get(id)?.meta_uri().map(String::from)
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let look = Look::new()?;
    let yours = look.spotless_folder()?;
    let root = std::env::temp_dir().join(format!("spotless-everywhere-{}", std::process::id()));
    let mut a = device(&root.join("a"), &yours)?;
    signed_in(&mut a)?;
    read_list(&mut a)?;
    if std::env::args().nth(1).as_deref() == Some("clean") {
        for uri in listed(&a, NAME) {
            look.untick(&uri)?;
            a.apply(SpotifyListsAction::UnlistSpotifyPlaylist(uri.clone()));
            until(&mut [&mut a], &format!("deleted {uri}"), 30, |d| {
                (d[0].state().notice.as_deref()).is_some_and(|notice| {
                    notice.starts_with(&format!("Deleted “{NAME}” on Spotify"))
                })
            })?;
        }
        std::fs::remove_dir_all(&root).ok();
        return Ok(());
    }
    if !listed(&a, NAME).is_empty() {
        bail!("a “{NAME}” playlist is there already: run with `clean` first");
    }

    // A: a local tab put on Spotify, then on all devices.
    a.apply(PlaylistsAction::NewPlaylistWith(vec![track(0), track(1)]));
    let id_a = a.state().viewed;
    a.apply(PlaylistsAction::RenamePlaylist(id_a, NAME.into()));
    a.apply(SyncAction::PutOnSpotify(id_a));
    until(
        &mut [&mut a],
        "A: put on Spotify, its songs sent",
        30,
        |d| {
            let made = d[0]
                .state()
                .library
                .get(id_a)
                .is_some_and(|l| l.on_spotify_made());
            made && up_to_date(d[0], id_a)
        },
    )?;
    println!("        A: {:?}", a.state().notice);
    // Spotify's list may lag a change just made: read until it doesn't.
    let began = Instant::now();
    while listed(&a, NAME).is_empty() {
        if began.elapsed() > Duration::from_secs(60) {
            bail!(
                "not in YOUR SPOTIFY after a minute: {:?} {:?}",
                a.state().error,
                a.state().notice
            );
        }
        read_list(&mut a)?;
    }
    let real = listed(&a, NAME).pop().context("listed")?;
    if tab(&a, &real) != Some(id_a) {
        bail!("the tab isn't tied to {real}");
    }
    let songs = look.songs(&real)?;
    if songs != URIS {
        bail!("its songs on Spotify are {songs:?}");
    }
    println!("        on Spotify with its 2 songs: {real}");
    a.apply(SyncAction::SetEverywhere(id_a, true));
    until(&mut [&mut a], "A: put on all devices", 30, |d| {
        meta_here(d[0], id_a).is_some()
    })?;
    let meta = meta_here(&a, id_a).context("its metadata playlist")?;
    // Spotify's list may lag a change just made.
    until_spotify("A: its metadata in [spotless-sync]", 30, || {
        Ok(look.meta_of(&real)?.as_ref() == Some(&meta))
    })?;
    let description = look.description(&meta)?;
    println!("        description: {description:?}");
    if !description.starts_with("Kept by Spotless") {
        bail!("the metadata playlist's description is wrong");
    }
    read_list(&mut a)?;
    let id = real.trim_start_matches("spotify:playlist:");
    if !listed(&a, id).is_empty() {
        bail!("the metadata playlist shows in YOUR SPOTIFY");
    }

    // A: at the second song; written to the metadata playlist.
    let second = a.state().library.get(id_a).context("tab")?.entries()[1].id;
    a.apply(PlaybackAction::PlayEntry(id_a, second));
    a.apply(PlaybackAction::Stop);
    a.save();
    until(&mut [&mut a], "A: at the second song", 10, |d| {
        at(d[0], id_a).as_deref() == Some(URIS[1])
    })?;
    let second_item = look.item_of(&real, URIS[1])?;
    until_spotify("A: the second song written as its position", 40, || {
        Ok(look.description(&meta)?.contains(&second_item))
    })?;
    println!("        description: {:?}", look.description(&meta)?);

    // B: opens it by itself, at that song.
    let mut b = device(&root.join("b"), &yours)?;
    signed_in(&mut b)?;
    until(&mut [&mut a, &mut b], "B: opened by itself", 60, |d| {
        tab(d[1], &real).is_some_and(|id| up_to_date(d[1], id) && uris(d[1], id) == URIS)
    })?;
    let id_b = tab(&b, &real).context("B's tab")?;
    let name_b = b.state().library.get(id_b).map(|l| l.name.clone());
    println!("        B's tab: {name_b:?}, at {:?}", at(&b, id_b));
    if name_b.as_deref() != Some(NAME) || at(&b, id_b).as_deref() != Some(URIS[1]) {
        bail!("B's tab isn't named or placed as A's");
    }

    // A: off all devices. B's tab closes.
    a.apply(SyncAction::SetEverywhere(id_a, false));
    until_spotify("A: its metadata playlist deleted", 30, || {
        Ok(look.meta_of(&real)?.is_none())
    })?;
    until(&mut [&mut a, &mut b], "B: its tab closed", 90, |d| {
        tab(d[1], &real).is_none()
    })?;
    println!("        B: {:?}", b.state().notice);
    if tab(&a, &real).is_none() {
        bail!("A's tab went too");
    }

    // A: on all devices again, B opens it again; then deleted.
    a.apply(SyncAction::SetEverywhere(id_a, true));
    until(
        &mut [&mut a, &mut b],
        "A: on all devices again, B opened it again",
        90,
        |d| meta_here(d[0], id_a).is_some() && tab(d[1], &real).is_some(),
    )?;
    let id_b = tab(&b, &real).context("B's tab again")?;
    a.apply(SyncAction::RemoveFromSpotify(id_a));
    until(
        &mut [&mut a, &mut b],
        "A: deleted on Spotify, the tab local",
        30,
        |d| tab(d[0], &real).is_none() && d[0].state().library.get(id_a).is_some(),
    )?;
    until_spotify("its metadata playlist deleted too", 30, || {
        Ok(look.meta_of(&real)?.is_none())
    })?;
    until(
        &mut [&mut a, &mut b],
        "B: its tab local, not closed",
        90,
        |d| tab(d[1], &real).is_none(),
    )?;
    if b.state().library.get(id_b).is_none() {
        bail!("B's tab closed rather than staying local");
    }
    println!("        B: {:?}", b.state().notice);
    std::fs::remove_dir_all(&root).ok();
    println!("all good");
    Ok(())
}
