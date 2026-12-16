//! Do the account's own playlists open as tabs kept the same as them? One
//! Spotless controller, on a folder of its own: it makes a new
//! "spotless-probe" playlist on Spotify (as Export to Spotify does), finds
//! it in YOUR SPOTIFY, opens it as a tab, adds a song and renames the tab,
//! and reads Spotify again to see both there. Then Remove from Spotify:
//! the tab stays, local, with its songs; UNDO puts the playlist back and
//! ties the tab to it again. Last, it removes it again for good. Each
//! step's time is printed. Nothing plays. `clean` only deletes any
//! "spotless-probe" playlist a run cut short left.
//!
//!   SPOTLESS_AUDIO_DEVICE=nope cargo run -p spotless-core --features probes --example opened_tabs
//!   SPOTLESS_AUDIO_DEVICE=nope cargo run -p spotless-core --features probes --example opened_tabs -- clean
//!
//! Sign in through the app first: this reuses its saved credential.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use spotless_core::action::{PlaylistsAction, SpotifyListsAction, SyncAction};
use spotless_core::browse::Loadable;
use spotless_core::model::catalog::SpotifyTarget;
use spotless_core::model::{AlbumRef, PlaylistId, TrackRef};
use spotless_core::session::SessionState;
use spotless_core::{Controller, Paths, SyncStatus};

const NAME: &str = "spotless-probe";
const RENAMED: &str = "spotless-probe renamed";

const URIS: [&str; 3] = [
    "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
    "spotify:track:3n3Ppam7vgaVa1iaRUc9Lp",
    "spotify:track:7qiZfU4dY1lWllzX7mPBI3",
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

/// The metadata playlists in the account's [spotless-sync] folder: the
/// device has seen them, so never opens the account's playlists on all
/// devices.
fn yours() -> Result<Vec<String>> {
    use librespot_core::cache::Cache;
    use librespot_core::{Session, SessionConfig};
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        let paths = Paths::new()?;
        let cache = Cache::new(Some(paths.config.as_path()), None, None, None)?;
        let Some(credentials) = cache.credentials() else {
            bail!("not signed in: start Spotless and sign in first");
        };
        let session = Session::new(SessionConfig::default(), Some(cache));
        session.connect(credentials, true).await?;
        let folder = spotless_core::spotify::everywhere::read_folder(&session, &[]).await?;
        Ok(folder.lists.into_iter().map(|(meta, _)| meta).collect())
    })
}

fn device(root: &Path, yours: &[String]) -> Result<Controller> {
    let config = root.join("config");
    std::fs::create_dir_all(&config)?;
    let real = Paths::new()?;
    std::fs::copy(real.credentials(), config.join("credentials.json"))?;
    let mut library = spotless_core::model::Library::new();
    library.everywhere_seen = yours.to_vec();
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

/// Runs the controller until `done` holds, or fails after `most` seconds.
fn until(
    c: &mut Controller,
    what: &str,
    most: u64,
    done: impl Fn(&Controller) -> bool,
) -> Result<()> {
    let began = Instant::now();
    while !done(c) {
        if began.elapsed() > Duration::from_secs(most) {
            bail!(
                "timed out: {what} (error: {:?}, notice: {:?})",
                c.state().error,
                c.state().notice
            );
        }
        c.receive();
        c.tick();
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{:5.1}s  {what}", began.elapsed().as_secs_f32());
    Ok(())
}

/// The account's playlist by this name, as YOUR SPOTIFY last read it.
fn listed(c: &Controller, name: &str) -> Option<String> {
    match &c.state().browse.spotify_playlists {
        Some(Loadable::Ready(lists)) => lists
            .iter()
            .find(|p| p.name == name && p.owner.is_none())
            .map(|p| p.uri.clone()),
        _ => None,
    }
}

fn read_list(c: &mut Controller) {
    c.apply(SpotifyListsAction::ReadSpotifyPlaylists);
}

/// Its songs on Spotify, read afresh, by URI.
fn on_spotify(c: &mut Controller, uri: &str) -> Result<Vec<String>> {
    c.apply(SpotifyListsAction::OpenSpotifyPlaylist(uri.to_string()));
    let mut songs = None;
    let began = Instant::now();
    while songs.is_none() {
        if began.elapsed() > Duration::from_secs(20) {
            bail!("timed out reading its songs");
        }
        c.receive();
        c.tick();
        if let Some(Loadable::Ready(tracks)) = c.state().browse.albums.get(uri) {
            songs = Some(tracks.iter().map(|t| t.uri.to_string()).collect());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(songs.unwrap_or_default())
}

fn up_to_date(c: &Controller, id: PlaylistId) -> bool {
    c.state().sync.get(&id) == Some(&SyncStatus::UpToDate)
}

fn on_spotify_tab(c: &Controller, id: PlaylistId) -> bool {
    c.state().library.get(id).is_some_and(|l| l.on_spotify())
}

fn uris(c: &Controller, id: PlaylistId) -> Vec<String> {
    c.state()
        .library
        .get(id)
        .map(|l| {
            l.entries()
                .iter()
                .map(|e| e.track.uri.to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let root = std::env::temp_dir().join(format!("spotless-opened-{}", std::process::id()));
    let yours = yours()?;
    let mut c = device(&root, &yours)?;
    until(&mut c, "signed in", 30, |c| {
        matches!(c.state().session, SessionState::Ready { .. })
    })?;
    read_list(&mut c);
    until(&mut c, "YOUR SPOTIFY read", 30, |c| {
        matches!(c.state().browse.spotify_playlists, Some(Loadable::Ready(_)))
    })?;
    if std::env::args().nth(1).as_deref() == Some("clean") {
        for name in [NAME, RENAMED] {
            while let Some(uri) = listed(&c, name) {
                c.apply(SpotifyListsAction::UnlistSpotifyPlaylist(uri.clone()));
                until(&mut c, &format!("deleted “{name}”"), 30, |c| {
                    c.state().notice.as_deref() == Some(&format!("Deleted “{name}” on Spotify."))
                })?;
                read_list(&mut c);
                until(&mut c, "YOUR SPOTIFY read again", 30, |c| {
                    matches!(c.state().browse.spotify_playlists, Some(Loadable::Ready(_)))
                        && listed(c, name).as_ref() != Some(&uri)
                })?;
            }
        }
        std::fs::remove_dir_all(&root).ok();
        return Ok(());
    }
    if listed(&c, NAME).is_some() || listed(&c, RENAMED).is_some() {
        bail!("a “{NAME}” playlist is there already: delete it first");
    }

    c.apply(SpotifyListsAction::CopyToSpotify(
        SpotifyTarget::New {
            name: NAME.into(),
            private: true,
        },
        vec![track(0), track(1)],
    ));
    until(&mut c, "made on Spotify and listed", 30, |c| {
        listed(c, NAME).is_some()
    })?;
    let uri = listed(&c, NAME).context("listed")?;

    c.apply(SyncAction::OpenAsTab(uri.clone(), NAME.into()));
    let id = c.state().viewed;
    until(&mut c, "opened as a tab, its songs in", 30, |c| {
        up_to_date(c, id) && uris(c, id) == URIS[..2]
    })?;
    if !on_spotify_tab(&c, id) {
        bail!("the tab isn't on Spotify");
    }

    c.apply(PlaylistsAction::CopyTo(id, vec![track(2)]));
    c.apply(PlaylistsAction::RenamePlaylist(id, RENAMED.into()));
    c.save();
    until(&mut c, "song and name sent", 30, |c| {
        up_to_date(c, id) && uris(c, id).len() == 3
    })?;
    if on_spotify(&mut c, &uri)? != URIS {
        bail!("Spotify doesn't have the added song");
    }
    read_list(&mut c);
    until(&mut c, "renamed on Spotify", 30, |c| {
        listed(c, RENAMED).is_some()
    })?;

    c.apply(SyncAction::RemoveFromSpotify(id));
    until(&mut c, "removed from Spotify, the tab local", 30, |c| {
        !on_spotify_tab(c, id) && c.state().library.get(id).is_some()
    })?;
    if uris(&c, id) != URIS {
        bail!("the tab lost songs");
    }
    println!("        notice: {:?}", c.state().notice);
    read_list(&mut c);
    until(&mut c, "gone from YOUR SPOTIFY", 30, |c| {
        listed(c, RENAMED).is_none()
    })?;

    c.apply(SpotifyListsAction::UndoSpotifyRemoval);
    until(
        &mut c,
        "UNDO: back on Spotify, the tab tied again",
        30,
        |c| on_spotify_tab(c, id) && up_to_date(c, id),
    )?;
    if uris(&c, id) != URIS {
        bail!("the tab changed after UNDO");
    }

    c.apply(SyncAction::RemoveFromSpotify(id));
    until(&mut c, "removed for good", 30, |c| !on_spotify_tab(c, id))?;
    // Spotify's list may lag a change just made: read until it doesn't.
    let began = Instant::now();
    loop {
        read_list(&mut c);
        // Its answer taken in.
        let read = Instant::now();
        while read.elapsed() < Duration::from_secs(3) {
            c.receive();
            c.tick();
            std::thread::sleep(Duration::from_millis(50));
        }
        if listed(&c, RENAMED).is_none() && listed(&c, NAME).is_none() {
            break;
        }
        if began.elapsed() > Duration::from_secs(60) {
            bail!("still in YOUR SPOTIFY after a minute");
        }
    }
    println!(
        "{:5.1}s  gone from YOUR SPOTIFY",
        began.elapsed().as_secs_f32()
    );
    std::fs::remove_dir_all(&root).ok();
    println!("all good");
    Ok(())
}
