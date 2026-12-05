//! ListenBrainz's API: checking the user's token, sending what plays, and
//! reading the songs loved.
//!
//! Every call carries the user token from their ListenBrainz settings
//! page; there is no app key or secret.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};

use super::loved::LovedSong;
use crate::scrobbling::Failure;
use crate::scrobbling::listen::{Scrobble, Song};

const API_URL: &str = "https://api.listenbrainz.org/1";
/// ListenBrainz's experimental endpoints, Spotify IDs among them.
const LABS_URL: &str = "https://labs.api.listenbrainz.org";
/// Recordings asked about at once for their Spotify IDs; tested with 500.
pub const SPOTIFY_BATCH: usize = 200;
/// Listens sent in one call; ListenBrainz takes up to 1000.
pub const BATCH: usize = 100;
const TIMEOUT: Duration = Duration::from_secs(20);

/// A user token: a UUID, 36 characters with its dashes.
pub fn is_token(text: &str) -> bool {
    text.len() == 36
        && text.chars().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// The user the token belongs to.
pub async fn validate(http: &reqwest::Client, token: &str) -> Result<String, Failure> {
    let body = answer(
        http.get(format!("{API_URL}/validate-token"))
            .header("Authorization", format!("Token {token}")),
    )
    .await?;
    match body["user_name"].as_str() {
        Some(user) if body["valid"].as_bool() == Some(true) => Ok(user.to_owned()),
        _ => Err(Failure::SignedOut(
            "ListenBrainz doesn't know that token.".into(),
        )),
    }
}

/// Tells ListenBrainz what is playing now.
pub async fn now_playing(http: &reqwest::Client, token: &str, song: &Song) -> Result<(), Failure> {
    let payload = json!({
        "listen_type": "playing_now",
        "payload": [{ "track_metadata": metadata(song) }],
    });
    submit(http, token, &payload).await
}

/// Sends up to [`BATCH`] listens.
pub async fn listens(
    http: &reqwest::Client,
    token: &str,
    listens: &[Scrobble],
) -> Result<(), Failure> {
    submit(http, token, &listens_payload(listens)).await
}

/// One listen goes as `single`, more as `import`, as ListenBrainz asks.
fn listens_payload(listens: &[Scrobble]) -> Value {
    let listens = &listens[..listens.len().min(BATCH)];
    let kind = if listens.len() == 1 { "single" } else { "import" };
    let payload: Vec<Value> = listens
        .iter()
        .map(|listen| {
            json!({
                "listened_at": listen.timestamp,
                "track_metadata": metadata(&listen.song),
            })
        })
        .collect();
    json!({ "listen_type": kind, "payload": payload })
}

/// The song as ListenBrainz takes it: what Last.fm gets, and the Spotify
/// song it is, so ListenBrainz links it to the right recording.
fn metadata(song: &Song) -> Value {
    let mut info = json!({
        "duration_ms": u64::from(song.duration_s) * 1000,
        "submission_client": "Spotless",
        "submission_client_version": env!("CARGO_PKG_VERSION"),
    });
    if let Some(id) = &song.spotify_id {
        let url = format!("https://open.spotify.com/track/{id}");
        info["music_service"] = "spotify.com".into();
        info["origin_url"] = url.clone().into();
        info["spotify_id"] = url.into();
    }
    let mut metadata = json!({
        "artist_name": song.artist,
        "track_name": song.title,
        "additional_info": info,
    });
    if !song.album.is_empty() {
        metadata["release_name"] = song.album.clone().into();
    }
    metadata
}

/// Up to `count` of the songs `user` loved, newest first, from the
/// `offset`th; and how many they are in all.
pub async fn loved_page(
    http: &reqwest::Client,
    token: &str,
    user: &str,
    offset: usize,
    count: usize,
) -> Result<(Vec<LovedSong>, usize), Failure> {
    let mut url = reqwest::Url::parse(API_URL).expect("a URL");
    url.path_segments_mut()
        .expect("a base")
        .extend(["feedback", "user", user, "get-feedback"]);
    let body = answer(
        http.get(url)
            .header("Authorization", format!("Token {token}"))
            .query(&[
                ("score", "1".to_string()),
                ("metadata", "true".into()),
                ("offset", offset.to_string()),
                ("count", count.to_string()),
            ]),
    )
    .await?;
    Ok(loved_songs(&body))
}

/// The songs in a `get-feedback` answer, and how many there are in all.
/// One ListenBrainz has no names for is left out.
fn loved_songs(body: &Value) -> (Vec<LovedSong>, usize) {
    let songs = body["feedback"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|love| {
            let metadata = &love["track_metadata"];
            let named = |value: &Value| {
                value
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(String::from)
            };
            // The first credited artist, as Spotless sends; the whole
            // credit ("A feat. B") if MusicBrainz doesn't say.
            let artist = named(&metadata["mbid_mapping"]["artists"][0]["artist_credit_name"])
                .or_else(|| named(&metadata["artist_name"]))?;
            Some(LovedSong {
                artist,
                title: named(&metadata["track_name"])?,
                date: love["created"].as_u64().unwrap_or(0),
                mbid: named(&love["recording_mbid"]),
                spotify_ids: Vec::new(),
            })
        })
        .collect();
    let total = body["total_count"]
        .as_u64()
        .and_then(|total| usize::try_from(total).ok())
        .unwrap_or(0);
    (songs, total)
}

/// The Spotify songs each of up to [`SPOTIFY_BATCH`] recordings is, by
/// its MBID: none for one ListenBrainz doesn't link to Spotify.
pub async fn spotify_ids(
    http: &reqwest::Client,
    mbids: &[String],
) -> Result<HashMap<String, Vec<String>>, Failure> {
    let mbids = &mbids[..mbids.len().min(SPOTIFY_BATCH)];
    let asked: Vec<Value> = mbids
        .iter()
        .map(|mbid| json!({ "recording_mbid": mbid }))
        .collect();
    let body = answer(
        http.post(format!("{LABS_URL}/spotify-id-from-mbid/json"))
            .json(&asked),
    )
    .await?;
    let mut ids: HashMap<String, Vec<String>> =
        mbids.iter().map(|mbid| (mbid.clone(), Vec::new())).collect();
    for (mbid, found) in spotify_answer(&body) {
        if let Some(kept) = ids.get_mut(&mbid) {
            kept.extend(found);
        }
    }
    Ok(ids)
}

/// The Spotify IDs in a `spotify-id-from-mbid` answer, by MBID.
fn spotify_answer(body: &Value) -> Vec<(String, Vec<String>)> {
    body.as_array()
        .into_iter()
        .flatten()
        .filter_map(|recording| {
            let mbid = recording["recording_mbid"].as_str()?.to_owned();
            let ids = recording["spotify_track_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
            Some((mbid, ids))
        })
        .collect()
}

async fn submit(http: &reqwest::Client, token: &str, payload: &Value) -> Result<(), Failure> {
    answer(
        http.post(format!("{API_URL}/submit-listens"))
            .header("Authorization", format!("Token {token}"))
            .json(payload),
    )
    .await
    .map(drop)
}

/// Sends a request and reads ListenBrainz's answer, or its error.
async fn answer(request: reqwest::RequestBuilder) -> Result<Value, Failure> {
    let response = request
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| Failure::Later(format!("ListenBrainz can't be reached: {e}")))?;
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap_or_default();
    let message = body["error"].as_str().unwrap_or("no message").to_owned();
    match failure(status, message) {
        Some(failure) => Err(failure),
        None => Ok(body),
    }
}

/// ListenBrainz's HTTP statuses, sorted by what to do about them.
fn failure(status: u16, message: String) -> Option<Failure> {
    match status {
        200..=299 => None,
        401 => Some(Failure::SignedOut(
            "ListenBrainz doesn't take that token any more.".into(),
        )),
        // Too many requests, or ListenBrainz is down.
        429 | 500.. => Some(Failure::Later(format!(
            "ListenBrainz is busy (HTTP {status})"
        ))),
        _ => Some(Failure::Refused(format!(
            "ListenBrainz error {status}: {message}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(spotify_id: Option<&str>, album: &str) -> Song {
        Song {
            artist: "Boards of Canada".into(),
            title: "Roygbiv".into(),
            album: album.into(),
            duration_s: 151,
            spotify_id: spotify_id.map(String::from),
        }
    }

    #[test]
    fn tokens_are_uuids() {
        assert!(is_token("0d2b7a84-0f4c-4a5e-9b7d-3c2a1f0e9d8c"));
        assert!(!is_token("0d2b7a84-0f4c-4a5e-9b7d-3c2a1f0e9d8"));
        assert!(!is_token("0d2b7a84x0f4c-4a5e-9b7d-3c2a1f0e9d8c"));
        assert!(!is_token("0d2b7a84-0f4c-4a5e-9b7d-3c2a1f0e9d8g"));
        assert!(!is_token(""));
    }

    #[test]
    fn a_spotify_song_says_which_it_is() {
        let metadata = metadata(&song(Some("5Ijb"), "Music Has the Right to Children"));
        assert_eq!(metadata["artist_name"], "Boards of Canada");
        assert_eq!(metadata["track_name"], "Roygbiv");
        assert_eq!(metadata["release_name"], "Music Has the Right to Children");
        let info = &metadata["additional_info"];
        assert_eq!(info["duration_ms"], 151_000);
        assert_eq!(info["submission_client"], "Spotless");
        assert_eq!(info["music_service"], "spotify.com");
        assert_eq!(info["spotify_id"], "https://open.spotify.com/track/5Ijb");
    }

    #[test]
    fn a_song_from_elsewhere_goes_by_its_names() {
        let metadata = metadata(&song(None, ""));
        assert!(metadata.get("release_name").is_none());
        assert!(metadata["additional_info"].get("music_service").is_none());
        assert!(metadata["additional_info"].get("spotify_id").is_none());
    }

    #[test]
    fn one_listen_is_single_and_more_are_an_import() {
        let listen = |timestamp| Scrobble {
            song: song(None, ""),
            timestamp,
        };
        let one = listens_payload(&[listen(10)]);
        assert_eq!(one["listen_type"], "single");
        assert_eq!(one["payload"][0]["listened_at"], 10);
        let many: Vec<Scrobble> = (0..BATCH as u64 + 5).map(listen).collect();
        let more = listens_payload(&many);
        assert_eq!(more["listen_type"], "import");
        assert_eq!(more["payload"].as_array().unwrap().len(), BATCH);
    }

    #[test]
    fn loves_come_with_their_first_artist_and_recording() {
        let body = json!({
            "total_count": 1280,
            "feedback": [
                {"created": 10, "recording_mbid": null, "track_metadata": {
                    "artist_name": "Romanes", "track_name": "Fantasmas"}},
                {"created": 20, "recording_mbid": "m1", "track_metadata": {
                    "artist_name": "ShockOne feat. Reija Lee", "track_name": "Home",
                    "mbid_mapping": {"artists": [
                        {"artist_credit_name": "ShockOne", "join_phrase": " feat. "},
                        {"artist_credit_name": "Reija Lee", "join_phrase": ""}]}}},
                {"created": 30, "recording_mbid": "m2", "track_metadata": null},
                {"created": 40, "track_metadata": {"artist_name": " ", "track_name": "X"}}
            ]
        });
        let (songs, total) = loved_songs(&body);
        assert_eq!(total, 1280);
        let found: Vec<_> = songs
            .iter()
            .map(|s| (s.artist.as_str(), s.title.as_str(), s.date, s.mbid.as_deref()))
            .collect();
        assert_eq!(
            found,
            [
                ("Romanes", "Fantasmas", 10, None),
                ("ShockOne", "Home", 20, Some("m1")),
            ]
        );
        assert_eq!(loved_songs(&json!({})), (Vec::new(), 0));
    }

    #[test]
    fn spotify_ids_come_by_recording() {
        let body = json!([
            {"recording_mbid": "a", "spotify_track_ids": ["1", "2"]},
            {"recording_mbid": "b", "spotify_track_ids": []},
            {"spotify_track_ids": ["3"]}
        ]);
        assert_eq!(
            spotify_answer(&body),
            [
                ("a".to_string(), vec!["1".to_string(), "2".into()]),
                ("b".into(), Vec::new()),
            ]
        );
    }

    #[test]
    fn statuses_say_what_to_do() {
        assert!(failure(200, String::new()).is_none());
        assert!(matches!(failure(401, String::new()), Some(Failure::SignedOut(_))));
        assert!(matches!(failure(429, String::new()), Some(Failure::Later(_))));
        assert!(matches!(failure(503, String::new()), Some(Failure::Later(_))));
        assert!(matches!(failure(400, String::new()), Some(Failure::Refused(_))));
    }
}
