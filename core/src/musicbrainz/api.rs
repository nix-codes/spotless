//! MusicBrainz's API: the recordings an ISRC is, and the artists a name
//! is.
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
/// Artists a name search gives at most.
const SEARCH_LIMIT: &str = "25";

/// A MusicBrainz recording, by its MBID, with its artists as credited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    pub id: String,
    pub artists: Vec<Artist>,
}

/// A MusicBrainz artist: its MBID and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artist {
    pub id: String,
    pub name: String,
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
    let body = get(
        http,
        &format!("{API_URL}/isrc/{isrc}"),
        &[("inc", "artist-credits")],
    )
    .await?;
    Ok(body.as_ref().map(recordings).unwrap_or_default())
}

/// The artists MusicBrainz finds for a name, best first: the name's
/// own and others like it.
pub async fn artists_named(http: &reqwest::Client, name: &str) -> Result<Vec<Artist>, Later> {
    let query = format!("artist:\"{}\"", quoted(name));
    let body = get(
        http,
        &format!("{API_URL}/artist"),
        &[("query", &query), ("limit", SEARCH_LIMIT)],
    )
    .await?;
    Ok(body.as_ref().map(artists).unwrap_or_default())
}

/// Asks MusicBrainz, in JSON: None if it knows nothing by that (or the
/// request isn't valid by its rules).
async fn get(
    http: &reqwest::Client,
    url: &str,
    query: &[(&str, &str)],
) -> Result<Option<Value>, Later> {
    let response = http
        .get(url)
        .query(query)
        .query(&[("fmt", "json")])
        .header("User-Agent", USER_AGENT)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|error| Later::because(format!("MusicBrainz can't be reached: {error}")))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::BAD_REQUEST {
        return Ok(None);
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
    response
        .json()
        .await
        .map(Some)
        .map_err(|error| Later::because(format!("MusicBrainz's answer can't be read: {error}")))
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
                .filter_map(|credit| artist(&credit["artist"]))
                .collect();
            Some(Recording { id, artists })
        })
        .collect()
}

/// The artists in an answer to a search.
fn artists(body: &Value) -> Vec<Artist> {
    body["artists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(artist)
        .collect()
}

fn artist(artist: &Value) -> Option<Artist> {
    Some(Artist {
        id: artist["id"].as_str()?.to_owned(),
        name: artist["name"].as_str().unwrap_or_default().to_owned(),
    })
}

/// Text to put between quotes in a search: its quotes and backslashes
/// escaped.
fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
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

    fn artist(id: &str, name: &str) -> Artist {
        Artist {
            id: id.into(),
            name: name.into(),
        }
    }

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
                        { "artist": { "id": "a", "name": "A" }, "joinphrase": " & " },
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
                    artists: vec![artist("a74b1b7f-71a5-4011-9441-d0b5e4122711", "Radiohead")],
                },
                Recording {
                    id: "1f9f17c7-6085-4d52-9bd0-13a94cc449bc".into(),
                    artists: vec![artist("a", "A"), artist("b", "")],
                },
            ]
        );
        assert!(recordings(&serde_json::json!({ "error": "Not Found" })).is_empty());
    }

    #[test]
    fn a_search_gives_each_artist_found() {
        let body = serde_json::json!({
            "count": 2,
            "artists": [
                { "id": "1", "name": "Los Planetas", "score": 100 },
                { "name": "No ID" },
                { "id": "2", "name": "Planetas", "score": 80 }
            ]
        });
        assert_eq!(
            artists(&body),
            [artist("1", "Los Planetas"), artist("2", "Planetas")]
        );
        assert!(artists(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn names_are_quoted_for_a_search() {
        assert_eq!(quoted(r#"The "Band" \ Co"#), r#"The \"Band\" \\ Co"#);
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
