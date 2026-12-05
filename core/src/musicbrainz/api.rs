//! MusicBrainz's API: the recordings an ISRC is.
//!
//! MusicBrainz asks each client to say who it is in its User-Agent, and to
//! send one request a second at most; it answers 503 when it's busy.

use std::time::Duration;

use serde_json::Value;

const API_URL: &str = "https://musicbrainz.org/ws/2";
const USER_AGENT: &str = concat!(
    "Spotless/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/nix-codes/spotless )"
);
const TIMEOUT: Duration = Duration::from_secs(20);

/// A MusicBrainz recording, by its MBID, with its artists' MBIDs as
/// credited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    pub id: String,
    pub artists: Vec<String>,
}

/// MusicBrainz couldn't answer now: ask again later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Later {
    pub why: String,
    /// How long MusicBrainz said to wait, if it did.
    pub wait: Option<Duration>,
}

impl Later {
    fn because(why: String) -> Self {
        Self { why, wait: None }
    }
}

/// The recordings with this ISRC: none if MusicBrainz doesn't know it.
pub async fn by_isrc(http: &reqwest::Client, isrc: &str) -> Result<Vec<Recording>, Later> {
    let response = http
        .get(format!("{API_URL}/isrc/{isrc}"))
        .query(&[("inc", "artist-credits"), ("fmt", "json")])
        .header("User-Agent", USER_AGENT)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|error| Later::because(format!("MusicBrainz can't be reached: {error}")))?;
    let status = response.status();
    // Not known, or not an ISRC by MusicBrainz's rules.
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::BAD_REQUEST {
        return Ok(Vec::new());
    }
    if !status.is_success() {
        // Busy, it says how long to wait in seconds.
        let wait = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse().ok())
            .map(Duration::from_secs);
        return Err(Later {
            why: format!("MusicBrainz answered {status}"),
            wait,
        });
    }
    let body: Value = response
        .json()
        .await
        .map_err(|error| Later::because(format!("MusicBrainz's answer can't be read: {error}")))?;
    Ok(recordings(&body))
}

/// The recordings in an answer about an ISRC.
fn recordings(body: &Value) -> Vec<Recording> {
    let Some(recordings) = body["recordings"].as_array() else {
        return Vec::new();
    };
    recordings
        .iter()
        .filter_map(|recording| {
            let id = recording["id"].as_str()?.to_owned();
            let artists = recording["artist-credit"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|credit| credit["artist"]["id"].as_str().map(str::to_owned))
                .collect();
            Some(Recording { id, artists })
        })
        .collect()
}

/// An ISRC as MusicBrainz takes it: 12 letters and digits, uppercase.
/// Spotify sometimes gives one lowercase or with dashes.
pub fn isrc(text: &str) -> Option<String> {
    let isrc: String = text
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (isrc.len() == 12 && isrc.chars().all(|c| c.is_ascii_alphanumeric())).then_some(isrc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_gives_each_recording_with_its_artists() {
        // Shortened from MusicBrainz's answer for Creep, GBAYE9200070.
        let body = serde_json::json!({
            "isrc": "GBAYE9200070",
            "recordings": [
                {
                    "id": "70595637-9310-45f2-a266-58f8de4874a7",
                    "title": "Creep",
                    "artist-credit": [{
                        "name": "Radiohead",
                        "joinphrase": "",
                        "artist": { "id": "a74b1b7f-71a5-4011-9441-d0b5e4122711", "name": "Radiohead" }
                    }]
                },
                {
                    "id": "1f9f17c7-6085-4d52-9bd0-13a94cc449bc",
                    "title": "Creep",
                    "artist-credit": [
                        { "artist": { "id": "a" }, "joinphrase": " & " },
                        { "artist": { "id": "b" } }
                    ]
                },
                { "title": "No ID" }
            ]
        });
        assert_eq!(
            recordings(&body),
            [
                Recording {
                    id: "70595637-9310-45f2-a266-58f8de4874a7".into(),
                    artists: vec!["a74b1b7f-71a5-4011-9441-d0b5e4122711".into()],
                },
                Recording {
                    id: "1f9f17c7-6085-4d52-9bd0-13a94cc449bc".into(),
                    artists: vec!["a".into(), "b".into()],
                },
            ]
        );
        assert!(recordings(&serde_json::json!({ "error": "Not Found" })).is_empty());
    }

    #[test]
    fn isrcs_are_tidied_or_refused() {
        assert_eq!(isrc("gbaye9200070").as_deref(), Some("GBAYE9200070"));
        assert_eq!(isrc("GB-AYE-92-00070").as_deref(), Some("GBAYE9200070"));
        assert_eq!(isrc("GBAYE920007"), None);
        assert_eq!(isrc("GBAYE92000/0"), None);
        assert_eq!(isrc(""), None);
    }
}
