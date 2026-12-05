//! ListenBrainz's API: checking the user's token, and sending what plays.
//!
//! Every call carries the user token from their ListenBrainz settings
//! page; there is no app key or secret.

use std::time::Duration;

use serde_json::{Value, json};

use crate::scrobbling::Failure;
use crate::scrobbling::listen::{Scrobble, Song};

const API_URL: &str = "https://api.listenbrainz.org/1";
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
    fn statuses_say_what_to_do() {
        assert!(failure(200, String::new()).is_none());
        assert!(matches!(failure(401, String::new()), Some(Failure::SignedOut(_))));
        assert!(matches!(failure(429, String::new()), Some(Failure::Later(_))));
        assert!(matches!(failure(503, String::new()), Some(Failure::Later(_))));
        assert!(matches!(failure(400, String::new()), Some(Failure::Refused(_))));
    }
}
