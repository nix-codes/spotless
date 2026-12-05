//! Which songs to look up on MusicBrainz, in what order and when: the
//! rules, with no network or clock. The task (`task.rs`) carries them out.
//!
//! The songs wanted come in order, the song playing first and then the
//! playlist on screen; each new list replaces the last. A song is asked
//! about by its ISRC, read from Spotify first; songs with the same ISRC
//! are asked about once. MusicBrainz takes one request a second; when it
//! is busy, the next waits as long as it says, and otherwise, or when it
//! can't be reached, longer each time.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::api::{Later, Recording};
use super::cache::Entry;
use crate::model::SongUri;

/// Between two requests: MusicBrainz allows one a second, and a little
/// more leaves a margin.
pub const GAP: Duration = Duration::from_millis(1100);
/// The longest wait after requests that failed.
const MOST: Duration = Duration::from_secs(5 * 60);

/// What to do next.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Nothing to ask.
    Idle,
    /// Ask about this ISRC once this is past.
    Ask(String, Instant),
}

#[derive(Default)]
pub struct Lookups {
    /// The songs left to look up, in order.
    pending: Vec<SongUri>,
    /// Songs' ISRCs as Spotify gave them: None for a song without.
    isrcs: HashMap<SongUri, Option<String>>,
    /// No request before this.
    not_before: Option<Instant>,
    /// Requests that failed in a row.
    failures: u32,
}

impl Lookups {
    /// Looks these songs up next, in order, instead of those before.
    pub fn want(&mut self, songs: impl IntoIterator<Item = SongUri>) {
        let mut seen = std::collections::HashSet::new();
        self.pending = songs
            .into_iter()
            .filter(|song| seen.insert(song.clone()))
            .collect();
    }

    /// The songs left whose ISRC isn't read yet, to read from Spotify.
    pub fn without_isrc(&self) -> Vec<SongUri> {
        self.pending
            .iter()
            .filter(|song| !self.isrcs.contains_key(*song))
            .cloned()
            .collect()
    }

    /// Spotify's answer for the `asked` songs: each song it told of, with
    /// its ISRC or None. Those it gave no ISRC are not found, and returned
    /// to be kept so; those it didn't tell of are dropped for now.
    pub fn isrcs_read(
        &mut self,
        asked: &[SongUri],
        read: HashMap<SongUri, Option<String>>,
    ) -> Vec<SongUri> {
        let untold: Vec<&SongUri> = asked.iter().filter(|s| !read.contains_key(*s)).collect();
        self.pending.retain(|song| !untold.contains(&song));
        let without: Vec<SongUri> = read
            .iter()
            .filter(|(_, isrc)| isrc.is_none())
            .map(|(song, _)| song.clone())
            .collect();
        self.pending.retain(|song| !without.contains(song));
        self.isrcs.extend(read);
        without
    }

    /// The next ISRC to ask about and when, or nothing.
    pub fn next(&self, now: Instant) -> Next {
        let isrc = self
            .pending
            .iter()
            .find_map(|song| self.isrcs.get(song).cloned().flatten());
        match isrc {
            Some(isrc) => Next::Ask(isrc, self.not_before.map_or(now, |at| at.max(now))),
            None => Next::Idle,
        }
    }

    /// MusicBrainz's answer about `isrc`, at `now` in Unix seconds and
    /// `at` on the clock: what each song with it is now known to be. When
    /// it can't answer, the songs are asked about again: after as long as
    /// it said (a request's gap at least), or else longer each time.
    pub fn answered(
        &mut self,
        isrc: &str,
        answer: Result<Vec<Recording>, Later>,
        at: Instant,
        now: u64,
    ) -> Vec<(SongUri, Entry)> {
        let recordings = match answer {
            Ok(recordings) => recordings,
            Err(later) => {
                self.failures += 1;
                let wait = match later.wait {
                    Some(said) => said.max(GAP),
                    None => GAP * 2u32.saturating_pow(self.failures.min(16)),
                };
                self.not_before = Some(at + wait.min(MOST));
                return Vec::new();
            }
        };
        self.failures = 0;
        self.not_before = Some(at + GAP);
        let entry = match <[Recording; 1]>::try_from(recordings) {
            Ok([recording]) => Entry::Found {
                recording: recording.id,
                artists: recording.artists,
            },
            Err(recordings) if recordings.is_empty() => Entry::NotFound { date: now },
            Err(_) => Entry::Unclear { date: now },
        };
        let (done, left): (Vec<SongUri>, Vec<SongUri>) =
            std::mem::take(&mut self.pending)
                .into_iter()
                .partition(|song| self.isrcs.get(song).is_some_and(|i| i.as_deref() == Some(isrc)));
        self.pending = left;
        done.into_iter().map(|song| (song, entry.clone())).collect()
    }

    /// Songs left to look up.
    pub fn left(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs<const N: usize>(ids: [&str; N]) -> [SongUri; N] {
        ids.map(SongUri::spotify)
    }

    fn recording(id: &str) -> Recording {
        Recording {
            id: id.into(),
            artists: vec![format!("{id}-artist")],
        }
    }

    fn busy(wait: Option<u64>) -> Result<Vec<Recording>, Later> {
        Err(Later {
            why: "503".into(),
            wait: wait.map(Duration::from_secs),
        })
    }

    fn isrcs(pairs: &[(&SongUri, Option<&str>)]) -> HashMap<SongUri, Option<String>> {
        pairs
            .iter()
            .map(|(song, isrc)| ((*song).clone(), isrc.map(str::to_owned)))
            .collect()
    }

    #[test]
    fn songs_are_asked_about_in_order_by_isrc_once_read() {
        let now = Instant::now();
        let mut lookups = Lookups::default();
        let [a, b, c] = songs(["a", "b", "c"]);
        lookups.want([b.clone(), a.clone(), b.clone(), c.clone()]);
        assert_eq!(lookups.left(), 3);
        assert_eq!(lookups.next(now), Next::Idle);
        assert_eq!(lookups.without_isrc(), [b.clone(), a.clone(), c.clone()]);
        // c isn't on Spotify now; a has no ISRC.
        let without = lookups.isrcs_read(
            &[b.clone(), a.clone(), c.clone()],
            isrcs(&[(&a, None), (&b, Some("B"))]),
        );
        assert_eq!(without, std::slice::from_ref(&a));
        assert!(lookups.without_isrc().is_empty());
        assert_eq!(lookups.next(now), Next::Ask("B".into(), now));
        let done = lookups.answered("B", Ok(vec![recording("rb")]), now, 7);
        assert_eq!(
            done,
            [(
                b,
                Entry::Found {
                    recording: "rb".into(),
                    artists: vec!["rb-artist".into()],
                }
            )]
        );
        assert_eq!(lookups.left(), 0);
        assert_eq!(lookups.next(now), Next::Idle);
    }

    #[test]
    fn one_recording_is_found_none_or_several_are_not() {
        let now = Instant::now();
        let mut lookups = Lookups::default();
        let [a, b, c] = songs(["a", "b", "c"]);
        lookups.want([a.clone(), b.clone(), c.clone()]);
        lookups.isrcs_read(
            &[a.clone(), b.clone(), c.clone()],
            isrcs(&[(&a, Some("A")), (&b, Some("B")), (&c, Some("C"))]),
        );
        assert_eq!(
            lookups.answered("A", Ok(vec![]), now, 7),
            [(a, Entry::NotFound { date: 7 })]
        );
        assert_eq!(
            lookups.answered("B", Ok(vec![recording("1"), recording("2")]), now, 7),
            [(b, Entry::Unclear { date: 7 })]
        );
        assert!(matches!(
            &lookups.answered("C", Ok(vec![recording("1")]), now, 7)[..],
            [(song, Entry::Found { .. })] if *song == c
        ));
    }

    #[test]
    fn songs_with_the_same_isrc_are_asked_about_once() {
        let now = Instant::now();
        let mut lookups = Lookups::default();
        let [a, b, c] = songs(["a", "b", "c"]);
        lookups.want([a.clone(), b.clone(), c.clone()]);
        lookups.isrcs_read(
            &[a.clone(), b.clone(), c.clone()],
            isrcs(&[(&a, Some("X")), (&b, Some("Y")), (&c, Some("X"))]),
        );
        let done: Vec<SongUri> = lookups
            .answered("X", Ok(vec![recording("r")]), now, 0)
            .into_iter()
            .map(|(song, _)| song)
            .collect();
        assert_eq!(done, [a, c]);
        assert_eq!(lookups.next(now + GAP), Next::Ask("Y".into(), now + GAP));
    }

    #[test]
    fn a_new_list_replaces_the_last_and_keeps_the_isrcs_read() {
        let now = Instant::now();
        let mut lookups = Lookups::default();
        let [a, b, c] = songs(["a", "b", "c"]);
        lookups.want([a.clone(), b.clone()]);
        lookups.isrcs_read(
            &[a.clone(), b.clone()],
            isrcs(&[(&a, Some("A")), (&b, Some("B"))]),
        );
        // Another song plays: it comes first, and the playlist after.
        lookups.want([c.clone(), b.clone()]);
        assert_eq!(lookups.without_isrc(), std::slice::from_ref(&c));
        assert_eq!(lookups.next(now), Next::Ask("B".into(), now));
        lookups.isrcs_read(std::slice::from_ref(&c), isrcs(&[(&c, Some("C"))]));
        assert_eq!(lookups.next(now), Next::Ask("C".into(), now));
        // Another playlist: a is wanted again, and not read again.
        lookups.want([a.clone()]);
        assert!(lookups.without_isrc().is_empty());
        assert_eq!(lookups.next(now), Next::Ask("A".into(), now));
    }

    #[test]
    fn requests_are_paced_and_wait_longer_after_failures() {
        let now = Instant::now();
        let mut lookups = Lookups::default();
        let [a, b] = songs(["a", "b"]);
        lookups.want([a.clone(), b.clone()]);
        lookups.isrcs_read(
            &[a.clone(), b.clone()],
            isrcs(&[(&a, Some("A")), (&b, Some("B"))]),
        );
        lookups.answered("A", Ok(vec![]), now, 0);
        assert_eq!(lookups.next(now), Next::Ask("B".into(), now + GAP));
        // Unreachable: B is asked about again, later each time.
        assert!(lookups.answered("B", busy(None), now, 0).is_empty());
        assert_eq!(lookups.next(now), Next::Ask("B".into(), now + GAP * 2));
        lookups.answered("B", busy(None), now, 0);
        assert_eq!(lookups.next(now), Next::Ask("B".into(), now + GAP * 4));
        for _ in 0..20 {
            lookups.answered("B", busy(None), now, 0);
        }
        assert_eq!(lookups.next(now), Next::Ask("B".into(), now + MOST));
        // Busy, saying how long to wait: as long as it says, a gap at least.
        lookups.answered("B", busy(Some(3)), now, 0);
        assert_eq!(
            lookups.next(now),
            Next::Ask("B".into(), now + Duration::from_secs(3))
        );
        lookups.answered("B", busy(Some(0)), now, 0);
        assert_eq!(lookups.next(now), Next::Ask("B".into(), now + GAP));
        lookups.answered("B", busy(Some(3600)), now, 0);
        assert_eq!(lookups.next(now), Next::Ask("B".into(), now + MOST));
        // Once it answers, one a second again.
        lookups.answered("B", Ok(vec![]), now, 0);
        lookups.want([a.clone()]);
        assert_eq!(lookups.next(now), Next::Ask("A".into(), now + GAP));
    }
}
