//! Playlists on Spotify: a tab kept the same as a Spotify playlist.
//!
//! Its songs are the Spotify playlist's, each known by the ID Spotify
//! gives it there ([`ItemId`]). On all the account's devices, where it's
//! up to (its song, the time in it and whether it plays; Q marks stay on
//! each device) is written in its metadata playlist's description
//! ([`Position`]), as Spotify keeps no data of Spotless's own. One device
//! plays it at a time: the one where play was pressed last holds it, and
//! writes where it is ([`Link::note`]); the others follow ([`Link::take`]).
//! Edits, here and on the other devices, meet in [`merge`]: what
//! Spotify has now, with this device's changes since the songs were last
//! the same ([`Link::base`]) made again on it, each by song ID, so it
//! makes no odds whether they were made online or off.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::playlist::EntryId;

/// A song's ID in a Spotify playlist, in hex. A song there twice has two.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ItemId(pub String);

impl ItemId {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }

    fn valid(text: &str) -> bool {
        !text.is_empty()
            && text.len().is_multiple_of(2)
            && text.chars().all(|c| c.is_ascii_hexdigit())
    }
}

/// What ties a playlist to its Spotify playlist.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// The Spotify playlist's URI; empty while it's being put there.
    pub uri: String,
    /// Its name when the songs were last the same here and there: a name
    /// changed since is this device's to send, else Spotify's to take.
    #[serde(default)]
    pub name: String,
    /// Its revision when the songs were last the same here and there, in
    /// hex.
    #[serde(default)]
    pub revision: String,
    /// Its songs then, in order: what this device's changes since are
    /// told from.
    #[serde(default)]
    pub base: Vec<ItemId>,
    /// The position last written or read, so that an unchanged one isn't
    /// written again and an older one doesn't win.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
    /// Where this device has got to since, not on Spotify yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Position>,
    /// Play was pressed on this device last, as far as it knows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// The account that opened it: only that account's word that it was
    /// deleted takes it away, and only it puts it on all its devices.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    /// Someone else's playlist the account follows, opened as a tab: it
    /// takes Spotify's changes and sends none, being read-only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub followed: bool,
    /// On all the account's devices: its metadata
    /// playlist in the [spotless-sync] folder, by URI, whose description
    /// holds the position. Empty while it's being made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<String>,
    /// Opened by itself, as another device put it on all the account's
    /// devices: it closes as it's taken off them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_folder: bool,
}

impl Link {
    /// A link to playlist `uri`, opened as a tab by `account`.
    pub fn opened(uri: String, name: String, account: String) -> Self {
        Self {
            uri,
            name,
            account,
            ..Self::default()
        }
    }

    /// Its position is kept on Spotify, in its metadata playlist's
    /// description: it's on all devices.
    pub fn keeps_position(&self) -> bool {
        self.meta_uri().is_some()
    }

    /// A synced playlist's link, as a Spotless before playlists on Spotify
    /// saved it (its playlist in the Spotless folder, its position in its
    /// description), moved to the link of a playlist on Spotify on all
    /// devices: its metadata playlist is made once signed in. Nothing on
    /// Spotify is moved or removed; its description is no longer written.
    pub fn moved(self) -> Self {
        Self {
            meta: Some(String::new()),
            // Written again, in the metadata playlist.
            position: None,
            pending: None,
            held: false,
            followed: false,
            by_folder: false,
            ..self
        }
    }

    /// Its metadata playlist's URI, once made.
    pub fn meta_uri(&self) -> Option<&str> {
        self.meta.as_deref().filter(|uri| !uri.is_empty())
    }

    /// Takes note of where this device is now, when it was at `seen`
    /// before (None: not looked at yet), and of what there is to write, if
    /// anything, in `pending`. Answers whether that changed.
    ///
    /// Pressing play always takes the playlist over. From then on this
    /// device writes its song, and its pause or stop. One that doesn't
    /// hold it writes only a song chosen while nothing plays. What another
    /// device wrote is never by itself a reason to write.
    pub fn note(&mut self, seen: Option<&Here>, here: &Here, now: u64) -> bool {
        let plays = here.doing == Doing::Playing;
        let played = seen.is_some_and(|seen| seen.doing == Doing::Playing);
        let last = self.pending.as_ref().or(self.position.as_ref());
        let mut resume_s = here.resume_s;
        let since = match last {
            Some(_) if seen.is_some_and(|seen| seen.same(here)) => return false,
            // Goes on, at another song: from its start, whatever the player
            // still says of the one before.
            Some(last) if plays && played && self.held => {
                resume_s = 0;
                last.turn.map_or(now, |turn| turn.since)
            }
            // Play was pressed: later than any time known, whatever this
            // device's clock says.
            _ if plays => {
                self.held = true;
                let known = last.and_then(|last| last.turn).map_or(0, |turn| turn.since);
                now.max(known.saturating_add(1))
            }
            // As the app starts: nothing was done here.
            Some(_) if seen.is_none() => return false,
            Some(last) if !self.held && (last.plays() || last.song == here.song) => return false,
            last => last.and_then(|last| last.turn).map_or(0, |turn| turn.since),
        };
        let saved_at = last.map_or(0, |last| last.saved_at.saturating_add(1));
        let position = Position {
            song: here.song.clone(),
            resume_s,
            saved_at: now.max(saved_at),
            marks: Vec::new(),
            turn: Some(Turn {
                doing: here.doing,
                since,
            }),
        };
        // Back at what Spotify has, as after skipping on and back.
        let known = self.position.as_ref().is_some_and(|known| {
            plays && self.held && known.song == position.song && known.turn == position.turn
        });
        self.pending = (!known).then_some(position);
        true
    }

    /// Takes in the position Spotify has. Answers whether it's another
    /// device's, later than this one's: the playlist then follows it.
    /// `sent`: the one this device sent last. `sounding`: it plays here.
    pub fn take(&mut self, theirs: &Position, sent: Option<&Position>, sounding: bool) -> bool {
        if sent == Some(theirs) {
            self.position = Some(theirs.clone());
            if self.pending.as_ref() == sent {
                self.pending = None;
            }
            return false;
        }
        let mine = self.pending.as_ref().or(self.position.as_ref());
        if mine.is_some_and(|mine| mine == theirs || mine.newer_than(theirs)) {
            return false;
        }
        self.position = Some(theirs.clone());
        self.pending = None;
        // A Spotless before turns doesn't know of them: what plays here
        // plays on.
        self.held &= theirs.turn.is_none() && sounding;
        true
    }

    /// As the app starts: if it ended while this device played, without a
    /// word, it's paused at `here`. It's as old as what it was, so that a
    /// device that played since keeps the playlist.
    pub fn interrupted(&mut self, here: &Here) {
        let last = self.pending.as_ref().or(self.position.as_ref());
        let Some(last) = last.filter(|last| self.held && last.plays()) else {
            return;
        };
        self.pending = Some(Position {
            song: here.song.clone(),
            resume_s: here.resume_s,
            saved_at: last.saved_at.saturating_add(1),
            marks: Vec::new(),
            turn: last.turn.map(|turn| Turn {
                doing: here.doing,
                ..turn
            }),
        });
    }
}

/// What a device does with a playlist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Doing {
    Playing,
    Paused,
    Stopped,
}

impl Doing {
    const ALL: [(Self, &str); 3] = [
        (Self::Playing, "playing"),
        (Self::Paused, "paused"),
        (Self::Stopped, "stopped"),
    ];
}

/// The turn of the device that holds a playlist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub doing: Doing,
    /// When play was pressed there, in seconds since [`EPOCH`]: the later
    /// of two turns wins.
    pub since: u64,
}

impl Turn {
    /// `playing:since`, with `since` in base 36.
    fn encode(self) -> String {
        let word = Doing::ALL
            .iter()
            .find(|(doing, _)| *doing == self.doing)
            .map_or("", |(_, word)| word);
        format!("{word}:{}", base36(self.since))
    }

    fn decode(text: &str) -> Option<Self> {
        let (word, since) = text.split_once(':')?;
        let (doing, _) = Doing::ALL.into_iter().find(|(_, known)| *known == word)?;
        let since = u64::from_str_radix(since, 36).ok()?;
        Some(Self { doing, since })
    }
}

/// Where a playlist is on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Here {
    pub song: Option<ItemId>,
    pub doing: Doing,
    pub resume_s: u32,
}

impl Here {
    /// The time within the song is none of it: moving within a song writes
    /// nothing.
    fn same(&self, other: &Self) -> bool {
        self.song == other.song && self.doing == other.doing
    }
}

/// Where a playlist on all devices is up to, as its metadata playlist's
/// description holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    /// The cursor's song; None for an empty playlist.
    pub song: Option<ItemId>,
    /// Where in the song it was as it was saved, in seconds; 0 stopped.
    pub resume_s: u32,
    /// When it was saved, in seconds since [`EPOCH`]: the newer of two
    /// wins.
    pub saved_at: u64,
    /// Q marks, in the order they play: always none now, as they stay on
    /// each device; the field stays for the format.
    pub marks: Vec<ItemId>,
    /// Whose turn it is. None: written by a Spotless before turns,
    /// which knows the song alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<Turn>,
}

/// 2026-01-01 00:00 UTC, in Unix seconds: when saved times count from.
pub const EPOCH: u64 = 1_767_225_600;

/// What a metadata playlist's description says to people.
pub const META_NOTE: &str =
    "Kept by Spotless to open this playlist on your devices. Leave it be.";

/// What the description starts with: its format, and its version.
const VERSION: &str = "s1";

impl Position {
    /// The description: `s1:song:resume:saved:mark,mark`, where `saved` is
    /// in base 36. Only letters, digits, `:` and `,`, which Spotify keeps
    /// as they are; about 40 characters and 17 a Q mark, of the 512 a
    /// description takes.
    pub fn encode(&self) -> String {
        let song = self.song.as_ref().map_or("", |song| song.0.as_str());
        let marks: Vec<&str> = self.marks.iter().map(|mark| mark.0.as_str()).collect();
        format!(
            "{VERSION}:{song}:{}:{}:{}",
            self.resume_s,
            base36(self.saved_at),
            marks.join(",")
        )
    }

    /// A description written by [`Position::encode`]; None for any other.
    pub fn decode(text: &str) -> Option<Self> {
        let mut fields = text.trim().split(':');
        if fields.next()? != VERSION {
            return None;
        }
        let song = fields.next()?;
        let resume_s = fields.next()?.parse().ok()?;
        let saved_at = u64::from_str_radix(fields.next()?, 36).ok()?;
        let marks = fields.next()?;
        if fields.next().is_some() {
            return None;
        }
        let song = match song {
            "" => None,
            song if ItemId::valid(song) => Some(ItemId(song.into())),
            _ => return None,
        };
        let marks = match marks {
            "" => Vec::new(),
            marks => marks
                .split(',')
                .map(|mark| ItemId::valid(mark).then(|| ItemId(mark.into())))
                .collect::<Option<_>>()?,
        };
        Some(Self {
            song,
            resume_s,
            saved_at,
            marks,
            turn: None,
        })
    }

    /// A metadata playlist's description: a line for people, then the
    /// turn, then the position. A Spotless before turns reads the last
    /// word alone.
    pub fn describe(&self) -> String {
        match self.turn {
            Some(turn) => format!("{META_NOTE} {} {}", turn.encode(), self.encode()),
            None => format!("{META_NOTE} {}", self.encode()),
        }
    }

    /// The position in a metadata playlist's description.
    pub fn from_description(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace().rev();
        let position = Self::decode(words.next()?)?;
        Some(Self {
            turn: words.next().and_then(Turn::decode),
            ..position
        })
    }

    /// Whether it wins over `other`: play was pressed later, or it was
    /// saved later in the same turn.
    pub fn newer_than(&self, other: &Self) -> bool {
        match (self.turn, other.turn) {
            (Some(mine), Some(theirs)) if mine.since != theirs.since => mine.since > theirs.since,
            _ => self.saved_at > other.saved_at,
        }
    }

    /// Whether the device that wrote it was playing.
    pub fn plays(&self) -> bool {
        self.turn.is_some_and(|turn| turn.doing == Doing::Playing)
    }

    /// Where in the song it is at `now`, in ms, the song being
    /// `duration_ms` long: counted on while it plays, and 0 past its end.
    pub fn place_ms(&self, now: u64, duration_ms: u32) -> u32 {
        let Some(turn) = self.turn else { return 0 };
        let on = match turn.doing {
            Doing::Playing => now.saturating_sub(self.saved_at),
            Doing::Paused => 0,
            Doing::Stopped => return 0,
        };
        let place = u64::from(self.resume_s).saturating_add(on).saturating_mul(1_000);
        match u32::try_from(place) {
            // At 0 a song shows stopped.
            Ok(place) if duration_ms == 0 || place < duration_ms => place.max(1),
            _ => 0,
        }
    }
}

fn base36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// A place in a merged list: a song Spotify has, or one added here and
/// not sent yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    Item(ItemId),
    New(EntryId),
}

/// The list as it should be: Spotify's songs now (`remote`), with this
/// device's changes since `base` made on it. `local` is this device's list:
/// each entry with its song ID, or None if not sent yet.
///
/// - A song removed here is removed, if still there.
/// - A song moved here goes after the song before it here, if both are
///   still there.
/// - A song added here goes after the song before it here, or at the end
///   if that one is gone.
///
/// Songs added on the other devices stay where they put them.
pub fn merge(base: &[ItemId], local: &[(EntryId, Option<ItemId>)], remote: &[ItemId]) -> Vec<Slot> {
    let here: HashSet<&ItemId> = local.iter().filter_map(|(_, item)| item.as_ref()).collect();
    let removed: HashSet<&ItemId> = base.iter().filter(|item| !here.contains(item)).collect();
    let mut merged: Vec<Slot> = remote
        .iter()
        .filter(|item| !removed.contains(item))
        .cloned()
        .map(Slot::Item)
        .collect();
    let at = |merged: &[Slot], slot: &Slot| merged.iter().position(|s| s == slot);

    // Moves: the songs out of their order of then, fewest first.
    let then: HashMap<&ItemId, usize> = base.iter().enumerate().map(|(i, it)| (it, i)).collect();
    let known: Vec<(usize, &ItemId)> = local
        .iter()
        .enumerate()
        .filter_map(|(i, (_, item))| {
            item.as_ref()
                .filter(|it| then.contains_key(it))
                .map(|it| (i, it))
        })
        .collect();
    let order: Vec<usize> = known.iter().map(|(_, item)| then[item]).collect();
    let stay: HashSet<usize> = longest_increasing(&order)
        .into_iter()
        .map(|k| known[k].0)
        .collect();
    for &(i, item) in &known {
        let slot = Slot::Item(item.clone());
        if stay.contains(&i) || at(&merged, &slot).is_none() {
            continue;
        }
        let Some(from) = at(&merged, &slot) else {
            continue;
        };
        merged.remove(from);
        // After the nearest song before it here that's still there.
        let anchor = local[..i]
            .iter()
            .rev()
            .filter_map(|(_, item)| item.clone())
            .find_map(|item| at(&merged, &Slot::Item(item)));
        merged.insert(anchor.map_or(0, |a| a + 1), slot);
    }

    // Songs added here.
    for (i, (id, item)) in local.iter().enumerate() {
        if item.is_some() {
            continue;
        }
        let to = match i.checked_sub(1).map(|before| &local[before]) {
            None => 0,
            Some((before, None)) => {
                at(&merged, &Slot::New(*before)).map_or(merged.len(), |a| a + 1)
            }
            Some((_, Some(item))) => {
                at(&merged, &Slot::Item(item.clone())).map_or(merged.len(), |a| a + 1)
            }
        };
        merged.insert(to, Slot::New(*id));
    }
    merged
}

/// The indices of a longest strictly increasing subsequence of `values`.
fn longest_increasing(values: &[usize]) -> Vec<usize> {
    // tails[k]: the index ending the best run of length k + 1.
    let mut tails: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = vec![None; values.len()];
    for (i, &value) in values.iter().enumerate() {
        let k = tails.partition_point(|&t| values[t] < value);
        before[i] = k.checked_sub(1).map(|k| tails[k]);
        if k == tails.len() {
            tails.push(i);
        } else {
            tails[k] = i;
        }
    }
    let mut run = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied();
    while let Some(i) = at {
        run.push(i);
        at = before[i];
    }
    run.reverse();
    run
}

/// One change to a Spotify playlist, by index in the list as it is when
/// the change is made, the ones before it made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Removes `len` songs from `at`.
    Remove { at: usize, len: usize },
    /// Takes the song at `from` out and puts it back at `to`, counted
    /// after it's taken out.
    Move { from: usize, to: usize },
    /// Inserts these songs, added here, before the song at `at`.
    Add { at: usize, songs: Vec<EntryId> },
}

/// The changes that turn Spotify's list (`remote`) into `merged`, in the
/// order to send them.
pub fn changes(remote: &[ItemId], merged: &[Slot]) -> Vec<Change> {
    let wanted: Vec<&ItemId> = merged
        .iter()
        .filter_map(|slot| match slot {
            Slot::Item(item) => Some(item),
            Slot::New(_) => None,
        })
        .collect();
    let kept: HashSet<&ItemId> = wanted.iter().copied().collect();
    let mut changes = Vec::new();

    // Removals, from the end, a run of neighbours at a time.
    let mut now: Vec<&ItemId> = remote.iter().collect();
    let mut i = now.len();
    while i > 0 {
        i -= 1;
        if kept.contains(now[i]) {
            continue;
        }
        let end = i + 1;
        while i > 0 && !kept.contains(now[i - 1]) {
            i -= 1;
        }
        changes.push(Change::Remove {
            at: i,
            len: end - i,
        });
        now.drain(i..end);
    }

    // Moves, each song put in its place in turn.
    for (to, item) in wanted.iter().enumerate() {
        if now[to] == *item {
            continue;
        }
        let Some(from) = now.iter().position(|it| it == item) else {
            continue;
        };
        let moved = now.remove(from);
        now.insert(to, moved);
        changes.push(Change::Move { from, to });
    }

    // Additions, a run of neighbours at a time, in order.
    let mut i = 0;
    while i < merged.len() {
        if let Slot::Item(_) = merged[i] {
            i += 1;
            continue;
        }
        let at = i;
        let mut songs = Vec::new();
        while let Some(Slot::New(id)) = merged.get(i) {
            songs.push(*id);
            i += 1;
        }
        changes.push(Change::Add { at, songs });
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(n: u32) -> ItemId {
        ItemId(format!("{n:016x}"))
    }

    fn items(ns: &[u32]) -> Vec<ItemId> {
        ns.iter().copied().map(item).collect()
    }

    /// Local entries: a number is a song sent (its item and entry IDs
    /// alike), a negative one a song added here.
    fn local(ns: &[i64]) -> Vec<(EntryId, Option<ItemId>)> {
        ns.iter()
            .map(|&n| {
                if n < 0 {
                    (EntryId(n.unsigned_abs() + 1000), None)
                } else {
                    (EntryId(n as u64), Some(item(n as u32)))
                }
            })
            .collect()
    }

    /// A merged list in the same notation.
    fn shown(merged: &[Slot]) -> Vec<i64> {
        merged
            .iter()
            .map(|slot| match slot {
                Slot::Item(item) => i64::from_str_radix(&item.0, 16).unwrap(),
                Slot::New(id) => -((id.0 - 1000) as i64),
            })
            .collect()
    }

    /// Makes the changes on `remote`, as Spotify would.
    fn apply(remote: &[ItemId], changes: &[Change]) -> Vec<i64> {
        let mut list: Vec<i64> = shown(&remote.iter().cloned().map(Slot::Item).collect::<Vec<_>>());
        for change in changes {
            match change {
                Change::Remove { at, len } => {
                    list.drain(*at..at + len);
                }
                Change::Move { from, to } => {
                    let song = list.remove(*from);
                    list.insert(*to, song);
                }
                Change::Add { at, songs } => {
                    let new = songs.iter().map(|id| -((id.0 - 1000) as i64));
                    list.splice(*at..*at, new);
                }
            }
        }
        list
    }

    /// Merges, checks the changes make Spotify's list the merged one,
    /// and answers it.
    fn sync(base: &[u32], here: &[i64], there: &[u32]) -> Vec<i64> {
        let remote = items(there);
        let merged = merge(&items(base), &local(here), &remote);
        assert_eq!(apply(&remote, &changes(&remote, &merged)), shown(&merged));
        shown(&merged)
    }

    #[test]
    fn a_position_round_trips_in_few_plain_characters() {
        let position = Position {
            song: Some(ItemId("d671005843c68fbb".into())),
            resume_s: 61,
            saved_at: 25_659_385,
            marks: vec![
                ItemId("a1b2c3d4e5f60718".into()),
                ItemId("0f1e2d3c4b5a6978".into()),
            ],
            turn: None,
        };
        let text = position.encode();
        assert_eq!(
            text,
            "s1:d671005843c68fbb:61:f9ywp:a1b2c3d4e5f60718,0f1e2d3c4b5a6978"
        );
        assert!(
            text.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == ':' || c == ',')
        );
        assert_eq!(Position::decode(&text), Some(position));
        let empty = Position::default();
        assert_eq!(empty.encode(), "s1::0:0:");
        assert_eq!(Position::decode(&empty.encode()), Some(empty));
    }

    #[test]
    fn a_description_not_spotlesss_is_no_position() {
        for text in [
            "",
            "My favourite songs",
            "s2:d671005843c68fbb:61:fa0ap:",
            "s1:d671005843c68fbb:61:fa0ap",
            "s1:d671005843c68fbb:61:fa0ap::",
            "s1:not-hex:61:fa0ap:",
            "s1:d671005843c68fbb:soon:fa0ap:",
            "s1:d671005843c68fbb:61:fa0ap:a1,",
        ] {
            assert_eq!(Position::decode(text), None, "{text:?}");
        }
    }

    fn here(n: u32, doing: Doing, resume_s: u32) -> Here {
        Here {
            song: items(&[n]).pop(),
            doing,
            resume_s,
        }
    }

    /// A position another device saved.
    fn saved(n: u32, doing: Doing, since: u64, saved_at: u64) -> Position {
        Position {
            song: items(&[n]).pop(),
            resume_s: 10,
            saved_at,
            marks: Vec::new(),
            turn: Some(Turn { doing, since }),
        }
    }

    /// Spotify took what `link` had to write.
    fn write(link: &mut Link) -> Position {
        let sent = link.pending.clone().expect("something to write");
        assert!(!link.take(&sent, Some(&sent), true));
        assert_eq!(link.pending, None);
        sent
    }

    use Doing::{Paused, Playing, Stopped};

    #[test]
    fn a_description_tells_whose_turn_it_is_and_older_spotlesses_read_the_rest() {
        let position = saved(3, Playing, 900, 1_000);
        let text = position.describe();
        assert_eq!(Position::from_description(&text), Some(position.clone()));
        let last = text.split_whitespace().last().unwrap();
        let older = Position { turn: None, ..position };
        assert_eq!(Position::decode(last), Some(older.clone()));
        assert_eq!(Position::from_description(&older.describe()), Some(older));
        assert!(text.len() < 200, "a description takes 512");
    }

    #[test]
    fn play_pressed_later_wins_over_a_position_saved_later() {
        let first = saved(1, Playing, 100, 500);
        let second = saved(2, Playing, 200, 200);
        assert!(second.newer_than(&first) && !first.newer_than(&second));
        // The same turn: the one saved later.
        assert!(saved(1, Paused, 100, 501).newer_than(&first));
        // One from before turns: the one saved later.
        let old = Position { turn: None, ..saved(3, Playing, 0, 300) };
        assert!(old.newer_than(&second) && first.newer_than(&old));
    }

    #[test]
    fn a_song_playing_elsewhere_is_counted_on_to_its_end() {
        let plays = saved(1, Playing, 100, 100);
        assert_eq!(plays.place_ms(130, 200_000), 40_000);
        assert_eq!(plays.place_ms(90, 200_000), 10_000, "a clock behind");
        assert_eq!(plays.place_ms(400, 200_000), 0, "past its end");
        assert_eq!(plays.place_ms(u64::MAX, 0), 0);
        assert_eq!(saved(1, Paused, 100, 100).place_ms(130, 200_000), 10_000);
        assert_eq!(saved(1, Stopped, 100, 100).place_ms(130, 200_000), 0);
    }

    #[test]
    fn a_turn_is_written_as_it_starts_moves_on_and_pauses() {
        let mut link = Link::default();
        let (first, second) = (here(1, Playing, 0), here(2, Playing, 199));
        let idle = here(1, Stopped, 0);
        link.position = Some(saved(1, Stopped, 5, 5));
        assert!(link.note(Some(&idle), &first, 100));
        assert!(link.held);
        assert_eq!(write(&mut link).turn, Some(Turn { doing: Playing, since: 100 }));
        // Moving within the song writes nothing.
        assert!(!link.note(Some(&first), &here(1, Playing, 150), 150));
        // The next song: the same turn, from its start.
        assert!(link.note(Some(&first), &second, 300));
        let sent = write(&mut link);
        assert_eq!((sent.resume_s, sent.saved_at), (0, 300));
        assert_eq!(sent.turn, Some(Turn { doing: Playing, since: 100 }));
        assert!(link.note(Some(&second), &here(2, Paused, 42), 342));
        let sent = write(&mut link);
        assert_eq!((sent.resume_s, sent.turn), (42, Some(Turn { doing: Paused, since: 100 })));
        // Play again is another turn.
        assert!(link.note(Some(&here(2, Paused, 42)), &here(2, Playing, 42), 400));
        assert_eq!(write(&mut link).turn, Some(Turn { doing: Playing, since: 400 }));
    }

    #[test]
    fn skipping_on_and_back_writes_nothing() {
        let mut link = Link::default();
        let (first, second) = (here(1, Playing, 0), here(2, Playing, 0));
        link.note(None, &first, 100);
        write(&mut link);
        link.note(Some(&first), &second, 101);
        assert!(link.pending.is_some());
        link.note(Some(&second), &first, 102);
        assert_eq!(link.pending, None);
    }

    #[test]
    fn taken_over_a_device_writes_nothing_until_play_is_pressed() {
        let mut link = Link::default();
        link.note(None, &here(1, Playing, 0), 100);
        write(&mut link);
        assert!(link.take(&saved(5, Playing, 120, 120), None, true));
        assert!(!link.held);
        // Paused there, then songs chosen here while the other one plays.
        assert!(!link.note(Some(&here(1, Playing, 0)), &here(5, Paused, 10), 121));
        assert!(!link.note(Some(&here(5, Paused, 10)), &here(6, Stopped, 0), 122));
        assert_eq!(link.pending, None);
        // Play takes it back, though this device's clock is behind.
        assert!(link.note(Some(&here(6, Stopped, 0)), &here(6, Playing, 0), 90));
        assert!(link.pending.as_ref().unwrap().newer_than(&saved(5, Playing, 120, 130)));
    }

    #[test]
    fn a_song_chosen_while_nothing_plays_is_written() {
        let mut link = Link {
            position: Some(saved(1, Paused, 100, 110)),
            ..Link::default()
        };
        assert!(!link.note(Some(&here(1, Paused, 10)), &here(1, Stopped, 0), 120));
        assert!(link.note(Some(&here(1, Stopped, 0)), &here(2, Stopped, 0), 130));
        let chosen = write(&mut link);
        // It's no turn: play pressed meanwhile, unknown here, wins.
        assert!(saved(1, Playing, 125, 125).newer_than(&chosen));
        assert!(!link.held);
    }

    #[test]
    fn back_online_play_pressed_last_keeps_the_playlist() {
        // Played offline since 100, moved on at 500.
        let mut link = Link::default();
        link.note(None, &here(1, Playing, 0), 100);
        link.note(Some(&here(1, Playing, 0)), &here(2, Playing, 0), 500);
        let mut other = link.clone();
        assert!(!link.take(&saved(5, Playing, 90, 600), None, true));
        assert!(link.held && link.pending.is_some());
        assert!(other.take(&saved(5, Playing, 200, 200), None, true));
        assert!(!other.held && other.pending.is_none());
    }

    #[test]
    fn pressed_at_the_same_second_the_one_spotify_has_wins() {
        let mut link = Link::default();
        link.note(None, &here(1, Playing, 0), 100);
        let sent = link.pending.clone();
        assert!(link.take(&saved(5, Playing, 100, 100), sent.as_ref(), true));
    }

    #[test]
    fn an_older_spotless_never_makes_this_one_write_its_song_again() {
        let mut link = Link::default();
        let playing = here(1, Playing, 0);
        link.note(None, &playing, 100);
        write(&mut link);
        let old = Position { turn: None, ..saved(5, Playing, 0, 150) };
        assert!(link.take(&old, None, true));
        assert!(!link.note(Some(&playing), &playing, 160));
        assert_eq!(link.pending, None);
        // Its next song, and its pause, are.
        assert!(link.note(Some(&playing), &here(2, Playing, 0), 300));
        assert!(write(&mut link).newer_than(&old));
    }

    #[test]
    fn ended_without_a_word_it_starts_paused_unless_another_played_since() {
        let mut link = Link::default();
        link.note(None, &here(1, Playing, 0), 100);
        write(&mut link);
        link.interrupted(&here(2, Paused, 30));
        let pending = link.pending.clone().unwrap();
        assert_eq!((pending.song.as_ref(), pending.resume_s), (items(&[2]).first(), 30));
        assert!(pending.newer_than(link.position.as_ref().unwrap()));
        assert!(link.take(&saved(5, Playing, 101, 101), None, false));
        // Another's playing isn't this device's to end.
        link.interrupted(&here(5, Paused, 10));
        assert_eq!(link.pending, None);
    }

    #[test]
    fn item_ids_are_spotifys_bytes_in_hex() {
        let id = ItemId::from_bytes(&[0xd6, 0x71, 0x00, 0x58]);
        assert_eq!(id.0, "d6710058");
    }

    #[test]
    fn with_no_changes_anywhere_nothing_is_sent() {
        let remote = items(&[1, 2, 3]);
        let merged = merge(&remote, &local(&[1, 2, 3]), &remote);
        assert!(changes(&remote, &merged).is_empty());
    }

    #[test]
    fn changes_here_alone_are_made_there() {
        // Removed, added after a song, added first, moved.
        assert_eq!(sync(&[1, 2, 3], &[1, 3], &[1, 2, 3]), [1, 3]);
        assert_eq!(
            sync(&[1, 2, 3], &[1, -7, -8, 2, 3], &[1, 2, 3]),
            [1, -7, -8, 2, 3]
        );
        assert_eq!(sync(&[1, 2], &[-7, 1, 2], &[1, 2]), [-7, 1, 2]);
        assert_eq!(
            sync(&[1, 2, 3, 4], &[4, 1, 2, 3], &[1, 2, 3, 4]),
            [4, 1, 2, 3]
        );
        assert_eq!(
            sync(&[1, 2, 3, 4], &[2, 3, 4, 1], &[1, 2, 3, 4]),
            [2, 3, 4, 1]
        );
        assert_eq!(
            sync(&[1, 2, 3, 4], &[4, 3, 2, 1], &[1, 2, 3, 4]),
            [4, 3, 2, 1]
        );
    }

    #[test]
    fn changes_there_alone_are_taken_as_they_are() {
        assert_eq!(sync(&[1, 2, 3], &[1, 2, 3], &[3, 1, 9]), [3, 1, 9]);
    }

    #[test]
    fn changes_on_both_sides_meet() {
        // Removed here, a song added there.
        assert_eq!(sync(&[1, 2, 3], &[1, 3], &[1, 2, 3, 9]), [1, 3, 9]);
        // Removed on both: no harm.
        assert_eq!(sync(&[1, 2, 3], &[1, 3], &[1, 3]), [1, 3]);
        // Added here after a song removed there: at the end.
        assert_eq!(sync(&[1, 2, 3], &[1, 2, -7, 3], &[1, 3]), [1, 3, -7]);
        // Added here after one added here: they stay together.
        assert_eq!(sync(&[1, 2], &[1, -7, -8, 2], &[2, 1]), [2, 1, -7, -8]);
        // Moved here, removed there: stays removed.
        assert_eq!(sync(&[1, 2, 3], &[3, 1, 2], &[1, 2]), [1, 2]);
        // Moved here after a song removed there: after the one before it.
        assert_eq!(sync(&[1, 2, 3, 4], &[1, 2, 4, 3], &[1, 3, 4]), [1, 4, 3]);
        // Moved here, while songs were added there.
        assert_eq!(sync(&[1, 2, 3], &[3, 1, 2], &[1, 9, 2, 3]), [3, 1, 9, 2]);
    }

    #[test]
    fn a_song_twice_is_two_songs() {
        // 1 and 2 are the same track; only the one removed goes.
        assert_eq!(sync(&[1, 2, 3], &[2, 3], &[1, 2, 3]), [2, 3]);
    }

    #[test]
    fn the_longest_run_in_order_stays() {
        let values = [3, 0, 1, 4, 2];
        let run: Vec<usize> = longest_increasing(&values)
            .iter()
            .map(|&i| values[i])
            .collect();
        assert_eq!(run, [0, 1, 2]);
        assert!(longest_increasing(&[]).is_empty());
    }
}
