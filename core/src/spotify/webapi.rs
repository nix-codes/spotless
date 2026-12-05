//! Search through the Web API with the user's personal Spotify app.
//!
//! The playback session can't search, as `examples/catalog_probe.rs` found:
//! Spotify refuses the session's keymaster token (403), always rate-limits
//! its Login5 token on the Web API (429: the desktop client ID's quota is
//! shared by every librespot app), and rejects the session's own
//! `searchview` endpoint (400). So search signs in separately with the
//! personal app's client ID (`web_client_id` in settings.json). The browser
//! approval happens once; the refresh token it gives is kept in a private
//! file and renewed as Spotify rotates it.
//! Spotless never shares it with spotifast, since a rotation would sign the
//! other app out.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use librespot_oauth::{OAuthClient, OAuthClientBuilder, OAuthToken};
use serde_json::Value;

use crate::browser::{self, Browser};
use crate::listenbrainz::loved::{name_key, title_key};
use crate::model::catalog::{Release, ReleaseGroup, SearchResults};
use crate::model::{AlbumPlace, AlbumRef, ArtistRef, TrackRef};
use crate::store::save_private;

/// The redirect a personal app registers (spotifast uses the same one, so
/// only one of them can sign in at a time).
pub const REDIRECT_URI: &str = "http://127.0.0.1:8989/login";
/// Search needs no scope; one is asked for because the sign-in needs some.
const SCOPES: &[&str] = &["user-read-private"];

/// The artists a search shows before MORE ARTISTS shows the rest it read.
pub const ARTISTS_FIRST: usize = 5;
const RESULT_LIMIT: &str = "10";
/// Songs looked through for one by name.
const SONG_LIMIT: &str = "20";

pub struct WebApi {
    client_id: String,
    /// Where the refresh token is kept.
    path: PathBuf,
    refresh_token: Option<String>,
    /// The access token and when it expires, on the wall clock: the
    /// monotonic one stops while a phone sleeps, and a token kept by it
    /// would look fresh hours after Spotify stopped taking it.
    access: Option<(String, SystemTime)>,
    http: reqwest::Client,
}

impl WebApi {
    pub fn new(client_id: String, path: PathBuf) -> Self {
        let refresh_token = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|saved| saved["refresh_token"].as_str().map(String::from))
            .filter(|token| !token.is_empty());
        Self {
            client_id,
            path,
            refresh_token,
            access: None,
            http: reqwest::Client::new(),
        }
    }

    /// Search has been approved once.
    pub fn signed_in(&self) -> bool {
        self.refresh_token.is_some()
    }

    /// The approval page, to run without holding the client: it waits
    /// for as long as the user takes. Hand its token to [`Self::keep`].
    pub fn approval(&self, browser: &Browser) -> Result<OAuthClient> {
        let browser = Arc::clone(browser);
        self.builder()
            .with_url_handler(move |url| browser(url))
            .build()
            .map_err(|e| anyhow!("{e}"))
    }

    pub fn sign_out(&mut self) {
        self.refresh_token = None;
        self.access = None;
        let _ = std::fs::remove_file(&self.path);
    }

    pub async fn search(&mut self, query: &str) -> Result<SearchResults> {
        let body = self
            .search_for(&[
                ("q", query),
                ("type", "artist,album,track"),
                ("limit", RESULT_LIMIT),
            ])
            .await?;
        Ok(parse_search(&body))
    }

    /// The search's songs from `offset` on, a page of them, and whether
    /// Spotify has more after those.
    pub async fn search_songs(&mut self, query: &str, offset: usize) -> Result<SearchPage<TrackRef>> {
        let body = self.search_page(query, "track", offset).await?;
        Ok(songs_page(&body))
    }

    /// The search's artists from `offset` on, a page of them, and whether
    /// Spotify has more after those.
    pub async fn search_artists(
        &mut self,
        query: &str,
        offset: usize,
    ) -> Result<SearchPage<ArtistRef>> {
        let body = self.search_page(query, "artist", offset).await?;
        Ok(artists_page(&body))
    }

    async fn search_page(&mut self, query: &str, kind: &str, offset: usize) -> Result<Value> {
        let offset = offset.to_string();
        self.search_for(&[
            ("q", query),
            ("type", kind),
            ("limit", RESULT_LIMIT),
            ("offset", &offset),
        ])
        .await
    }

    /// The artist Spotify knows by this name (one Last.fm named), if any.
    pub async fn find_artist(&mut self, name: &str) -> Result<Option<ArtistRef>> {
        let body = self
            .search_for(&[("q", name), ("type", "artist"), ("limit", RESULT_LIMIT)])
            .await?;
        Ok(named_artist(&body, name))
    }

    /// The song by `artist` (its first artist) called `title` on Spotify,
    /// matched as loved songs are (`name_key`, `title_key`), if any.
    pub async fn find_song(&mut self, artist: &str, title: &str) -> Result<Option<TrackRef>> {
        // Quotes would end the fields early.
        let (bare_artist, bare_title) = (artist.replace('"', ""), title.replace('"', ""));
        let fielded = format!("track:\"{bare_title}\" artist:\"{bare_artist}\"");
        // The fields can miss a name Spotify spells otherwise; plain words
        // find more.
        for query in [fielded, format!("{bare_artist} {bare_title}")] {
            let body = self
                .search_for(&[("q", &query), ("type", "track"), ("limit", SONG_LIMIT)])
                .await?;
            if let Some(track) = named_song(&body, artist, title) {
                return Ok(Some(track));
            }
        }
        Ok(None)
    }

    async fn search_for(&mut self, query: &[(&str, &str)]) -> Result<Value> {
        // A token Spotify no longer takes is renewed and the search sent
        // once more.
        let mut renewed = false;
        loop {
            let token = self.access_token().await?;
            let response = self
                .http
                .get("https://api.spotify.com/v1/search")
                .query(query)
                .bearer_auth(token)
                .send()
                .await
                .context("Spotify can't be reached")?;
            let status = response.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                let wait = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok());
                bail!(match wait {
                    Some(seconds) => format!("Spotify is busy. Try again in {seconds} s."),
                    None => "Spotify is busy. Try again shortly.".into(),
                });
            }
            if status == reqwest::StatusCode::UNAUTHORIZED {
                self.access = None;
                if !renewed {
                    renewed = true;
                    continue;
                }
            }
            let body: Value = response.json().await.unwrap_or_default();
            if !status.is_success() {
                let message = body["error"]["message"].as_str().unwrap_or("no message");
                bail!("search failed: HTTP {status}: {message}");
            }
            return Ok(body);
        }
    }

    async fn access_token(&mut self) -> Result<String> {
        if let Some((token, expires)) = &self.access
            && *expires > SystemTime::now() + Duration::from_secs(60)
        {
            return Ok(token.clone());
        }
        let Some(refresh_token) = self.refresh_token.clone() else {
            bail!("search isn't connected");
        };
        match self
            .builder()
            .build()
            .map_err(|e| anyhow!("{e}"))?
            .refresh_token_async(&refresh_token)
            .await
        {
            Ok(token) => {
                self.keep(token)?;
                Ok(self
                    .access
                    .as_ref()
                    .map(|(t, _)| t.clone())
                    .unwrap_or_default())
            }
            Err(error) => {
                log::warn!("search token refresh failed: {error}");
                // A revoked, rotated-away or missing token: approve again
                // on the next search.
                let message = error.to_string();
                if message.contains("invalid_grant") || message.contains("invalid_request") {
                    self.sign_out();
                }
                bail!("search sign-in expired: {error}")
            }
        }
    }

    fn builder(&self) -> OAuthClientBuilder {
        OAuthClientBuilder::new(&self.client_id, REDIRECT_URI, SCOPES.to_vec())
            .with_custom_message(&browser::oauth_message("Spotless search is connected."))
    }

    pub fn keep(&mut self, token: OAuthToken) -> Result<()> {
        let left = token.expires_at.saturating_duration_since(Instant::now());
        self.access = Some((token.access_token, SystemTime::now() + left));
        // A refresh may not rotate the refresh token: Spotify then sends
        // none, which librespot reports as empty. The old one stays valid.
        if token.refresh_token.is_empty() {
            return Ok(());
        }
        if self.refresh_token.as_deref() != Some(token.refresh_token.as_str()) {
            self.refresh_token = Some(token.refresh_token.clone());
            save_private(
                &self.path,
                &serde_json::to_vec(&serde_json::json!({ "refresh_token": token.refresh_token }))?,
            )?;
        }
        Ok(())
    }
}

fn parse_search(body: &Value) -> SearchResults {
    let items = |key: &str| body[key]["items"].as_array().cloned().unwrap_or_default();
    let songs = songs_page(body);
    let artists = artists_page(body);
    SearchResults {
        artists_shown: artists.items.len().min(ARTISTS_FIRST),
        artists: artists.items,
        more_artists: artists.more,
        artists_read: artists.read,
        reading_artists: false,
        albums: items("albums").iter().filter_map(release).collect(),
        songs: songs.items,
        more_songs: songs.more,
        songs_read: songs.read,
        reading_songs: false,
    }
}

/// A page of a search's songs or artists.
#[derive(Debug, PartialEq)]
pub struct SearchPage<T> {
    pub items: Vec<T>,
    /// The items Spotify sent, those that aren't ones to keep too.
    pub read: usize,
    /// Spotify has a page after this one.
    pub more: bool,
}

fn songs_page(body: &Value) -> SearchPage<TrackRef> {
    page(&body["tracks"], track_ref)
}

fn artists_page(body: &Value) -> SearchPage<ArtistRef> {
    page(&body["artists"], artist_ref)
}

fn page<T>(found: &Value, parse: fn(&Value) -> Option<T>) -> SearchPage<T> {
    let items = found["items"].as_array().map_or(&[][..], Vec::as_slice);
    SearchPage {
        items: items.iter().filter_map(parse).collect(),
        read: items.len(),
        more: found["next"].is_string() && !items.is_empty(),
    }
}

/// The first artist in the results whose name is `name`, give or take
/// case, accents, punctuation and a leading "The".
fn named_artist(body: &Value, name: &str) -> Option<ArtistRef> {
    let wanted = plain_name(name);
    body["artists"]["items"]
        .as_array()?
        .iter()
        .filter_map(artist_ref)
        .find(|artist| plain_name(&artist.name) == wanted)
}

/// The first song in the results by `artist` first and called `title`, as
/// loved songs are matched.
fn named_song(body: &Value, artist: &str, title: &str) -> Option<TrackRef> {
    let (artist, title) = (name_key(artist), title_key(title));
    body["tracks"]["items"]
        .as_array()?
        .iter()
        .filter_map(track_ref)
        .find(|track| {
            track
                .artists
                .first()
                .is_some_and(|first| name_key(&first.name) == artist)
                && title_key(&track.title) == title
        })
}

/// A name in lowercase letters and digits, "&" read as "and".
fn plain_name(name: &str) -> String {
    let name = name.to_lowercase().replace('&', " and ");
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.chars().map(unaccented).collect())
        .collect();
    let words = match words.split_first() {
        Some((first, rest)) if first == "the" && !rest.is_empty() => rest,
        _ => &words[..],
    };
    words.concat()
}

fn unaccented(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}

fn artist_ref(item: &Value) -> Option<ArtistRef> {
    Some(ArtistRef {
        uri: item["uri"].as_str()?.into(),
        name: item["name"].as_str()?.into(),
        image: cover_url(item),
    })
}

fn artist_names(item: &Value) -> String {
    item["artists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["name"].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn release(item: &Value) -> Option<Release> {
    let tracks = item["total_tracks"].as_u64().unwrap_or(0) as usize;
    let album_type = item["album_type"].as_str().unwrap_or("album");
    Some(Release {
        uri: item["uri"].as_str()?.into(),
        title: item["name"].as_str()?.into(),
        artists: artist_names(item),
        year: item["release_date"]
            .as_str()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse().ok())
            .unwrap_or(0),
        group: match album_type {
            "single" => ReleaseGroup::Single,
            "compilation" => ReleaseGroup::Compilation,
            _ => ReleaseGroup::Album,
        },
        kind: Release::kind_label(album_type, tracks),
        tracks,
        cover: cover_url(item),
    })
}

/// The image nearest 300 px wide.
fn cover_url(item: &Value) -> Option<String> {
    item["images"]
        .as_array()?
        .iter()
        .filter_map(|image| Some((image["width"].as_i64().unwrap_or(0), image["url"].as_str()?)))
        .min_by_key(|(width, _)| (width - 300).abs())
        .map(|(_, url)| url.to_string())
}

fn track_ref(item: &Value) -> Option<TrackRef> {
    Some(TrackRef {
        uri: item["uri"].as_str()?.into(),
        title: item["name"].as_str()?.into(),
        artists: item["artists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(artist_ref)
            .collect(),
        album: AlbumRef {
            uri: item["album"]["uri"].as_str().unwrap_or_default().into(),
            name: item["album"]["name"].as_str().unwrap_or_default().into(),
        },
        duration_ms: item["duration_ms"].as_u64().unwrap_or(0) as u32,
        source: None,
        in_album: Some(AlbumPlace {
            date: item["album"]["release_date"].as_str().map(full_date),
            disc: item["disc_number"].as_u64().unwrap_or(0) as u32,
            number: item["track_number"].as_u64().unwrap_or(0) as u32,
        }),
    })
}

/// A release date as the catalog gives it, whatever Spotify knows of it:
/// "1995" and "1995-11" fill in the first of the year and month.
fn full_date(date: &str) -> String {
    match date.len() {
        4 => format!("{date}-01-01"),
        7 => format!("{date}-01"),
        _ => date.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_songs_place_in_its_album_fills_in_what_spotify_doesnt_know_of_the_date() {
        let song = |date: &str| {
            track_ref(&serde_json::json!({
                "uri": "spotify:track:1", "name": "One", "disc_number": 2, "track_number": 7,
                "album": {"uri": "spotify:album:1", "name": "A", "release_date": date},
            }))
            .and_then(|track| track.in_album)
            .unwrap()
        };
        assert_eq!(song("1995").date.as_deref(), Some("1995-01-01"));
        assert_eq!(song("1995-11").date.as_deref(), Some("1995-11-01"));
        assert_eq!(song("1995-11-20").date.as_deref(), Some("1995-11-20"));
        assert_eq!((song("1995").disc, song("1995").number), (2, 7));
    }

    fn token(refresh: &str) -> OAuthToken {
        OAuthToken {
            access_token: "access".into(),
            refresh_token: refresh.into(),
            expires_at: Instant::now() + Duration::from_secs(3600),
            token_type: "Bearer".into(),
            scopes: vec![],
        }
    }

    #[test]
    fn a_refresh_without_a_new_refresh_token_keeps_the_old_one() {
        let dir = std::env::temp_dir().join(format!("spotless-webapi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("search-credentials.json");
        let mut web = WebApi::new("id".into(), path.clone());
        web.keep(token("first")).unwrap();
        web.keep(token("")).unwrap();
        let again = WebApi::new("id".into(), path.clone());
        assert_eq!(again.refresh_token.as_deref(), Some("first"));
        web.keep(token("second")).unwrap();
        assert_eq!(
            WebApi::new("id".into(), path.clone())
                .refresh_token
                .as_deref(),
            Some("second")
        );
        // A file saved empty by the old bug counts as not approved.
        std::fs::write(&path, br#"{"refresh_token":""}"#).unwrap();
        assert!(!WebApi::new("id".into(), path).signed_in());
    }

    #[test]
    fn a_kept_token_expires_by_the_wall_clock() {
        let path = std::env::temp_dir().join(format!("spotless-webapi-wall-{}", std::process::id()));
        let mut web = WebApi::new("id".into(), path.clone());
        web.keep(token("")).unwrap();
        let (_, expires) = web.access.clone().unwrap();
        let left = expires.duration_since(SystemTime::now()).unwrap();
        assert!(left > Duration::from_secs(3590) && left <= Duration::from_secs(3600));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn an_artist_is_found_by_its_name_alone() {
        let body = serde_json::json!({"artists": {"items": [
            {"uri": "spotify:artist:tribute", "name": "Sigur Rós Tribute Band"},
            {"uri": "spotify:artist:sr", "name": "Sigur Rós"}
        ]}});
        let found = named_artist(&body, "sigur ros").unwrap();
        assert_eq!(found.uri, "spotify:artist:sr");
        assert!(named_artist(&body, "Sigur").is_none());
        assert_eq!(plain_name("The Beatles"), plain_name("Beatles"));
        assert_eq!(
            plain_name("Simon & Garfunkel"),
            plain_name("Simon and Garfunkel")
        );
        assert_eq!(plain_name("AC/DC"), plain_name("ACDC"));
        assert_eq!(plain_name("The"), "the");
    }

    #[test]
    fn a_song_is_found_by_its_first_artist_and_title_only() {
        let song = |uri: &str, name: &str, artists: &[&str]| {
            let artists: Vec<_> = artists
                .iter()
                .map(|a| serde_json::json!({"uri": "spotify:artist:x", "name": a}))
                .collect();
            serde_json::json!({"uri": uri, "name": name, "artists": artists})
        };
        let body = serde_json::json!({"tracks": {"items": [
            song("spotify:track:live", "Creep - Live", &["Radiohead"]),
            song("spotify:track:cover", "Creep", &["Someone Else", "Radiohead"]),
            song("spotify:track:yes", "CREEP", &["Radiohead", "Someone Else"]),
        ]}});
        let found = |artist, title| named_song(&body, artist, title).map(|t| t.uri.to_string());
        assert_eq!(
            found("Radiohead", "Creep").as_deref(),
            Some("spotify:track:yes")
        );
        assert_eq!(
            found("Radiohead", "Creep (Live)").as_deref(),
            Some("spotify:track:live")
        );
        assert_eq!(found("Radiohead", "Creep - Acoustic"), None);
        assert_eq!(
            found("Someone Else", "Creep").as_deref(),
            Some("spotify:track:cover")
        );
    }

    #[test]
    fn search_results_parse_into_three_sections() {
        let body = serde_json::json!({
            "artists": {"items": [{
                "uri": "spotify:artist:a", "name": "Boards of Canada",
                "images": [{"url": "https://i.scdn.co/image/boc", "width": 320}]
            }]},
            "albums": {"items": [{
                "uri": "spotify:album:b", "name": "Twoism", "album_type": "single",
                "total_tracks": 8, "release_date": "1995-11-01",
                "images": [
                    {"url": "https://i.scdn.co/image/big", "width": 640},
                    {"url": "https://i.scdn.co/image/mid", "width": 300},
                    {"url": "https://i.scdn.co/image/small", "width": 64}
                ],
                "artists": [{"uri": "spotify:artist:a", "name": "Boards of Canada"}]
            }]},
            "tracks": {"items": [{
                "uri": "spotify:track:c", "name": "Roygbiv", "duration_ms": 151000,
                "album": {"uri": "spotify:album:d", "name": "Music Has the Right to Children"},
                "artists": [{"uri": "spotify:artist:a", "name": "Boards of Canada"}]
            }, {"name": "no uri"}]}
        });
        let results = parse_search(&body);
        assert_eq!(results.artists[0].name, "Boards of Canada");
        assert_eq!(
            results.artists[0].image.as_deref(),
            Some("https://i.scdn.co/image/boc")
        );
        let album = &results.albums[0];
        assert_eq!((album.year, album.kind.as_str()), (1995, "EP"));
        assert_eq!(album.group, ReleaseGroup::Single);
        assert_eq!(album.cover.as_deref(), Some("https://i.scdn.co/image/mid"));
        assert_eq!(results.songs.len(), 1);
        assert_eq!(
            results.songs[0].album.name,
            "Music Has the Right to Children"
        );
        assert_eq!((results.songs_read, results.more_songs), (2, false));
    }

    #[test]
    fn a_search_shows_its_first_artists_and_keeps_the_rest() {
        let artist = |i: usize| serde_json::json!({"uri": format!("spotify:artist:{i}"), "name": i.to_string()});
        let mut items: Vec<_> = (0..9).map(artist).collect();
        items.push(serde_json::json!({"name": "no uri"}));
        let next = "https://api.spotify.com/v1/search?offset=10";
        let results = parse_search(&serde_json::json!({"artists": {"items": items, "next": next}}));
        assert_eq!(results.artists.len(), 9);
        assert_eq!(results.shown_artists().len(), ARTISTS_FIRST);
        assert_eq!((results.artists_read, results.more_artists), (10, true));
        assert!(results.has_more_artists());
    }

    #[test]
    fn a_page_of_songs_says_whether_spotify_has_more() {
        let song = serde_json::json!({
            "uri": "spotify:track:c", "name": "Roygbiv", "duration_ms": 151000,
            "album": {"uri": "spotify:album:d", "name": "Music Has the Right to Children"},
            "artists": [{"uri": "spotify:artist:a", "name": "Boards of Canada"}]
        });
        let next = "https://api.spotify.com/v1/search?offset=20";
        let page = songs_page(&serde_json::json!({
            "tracks": {"items": [song, {"name": "no uri"}], "next": next}
        }));
        assert_eq!((page.items.len(), page.read, page.more), (1, 2, true));
        let last = songs_page(&serde_json::json!({"tracks": {"items": [song], "next": null}}));
        assert!(!last.more);
        // An empty page ends it, whatever Spotify says comes next.
        let empty = songs_page(&serde_json::json!({"tracks": {"items": [], "next": next}}));
        assert!(!empty.more);
    }
}
