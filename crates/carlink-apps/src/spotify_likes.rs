//! Which songs are liked, for everything that shows it or changes it.
//!
//! The same recording can be in the library as another release: the single, the album, a
//! remaster. Spotify's own apps show the tick then too. So a song counts as liked when it,
//! another release named in its record, or a song with the same ISRC is in the library.
//! The ISRCs of the liked songs are asked for once, a few at a time, and kept on the disk.
//!
//! What is not known is said to be not known, never to be "not liked".

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use carlink_core::fsutil;
use serde::{Deserialize, Serialize};

use crate::spotify_pages::{Kept, SavedItems, TrackRecord, songs};

/// Records of songs that play or come next, in memory.
const RECORDS: usize = 64;
const RECORDS_FOR: Duration = Duration::from_secs(12 * 60 * 60);

/// The largest file that is read.
const MAX_FILE: usize = 4 * 1024 * 1024;

/// When Spotify had no record of a song this often, that is remembered.
const TRIES: u8 = 2;
/// For this long. Songs that Spotify took off its lists would be asked for at every start.
const NONE_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// While the recordings are first learned, the file is written after this many, and later
/// when half of them are new: a large library is not written again and again.
const WRITE_AFTER: usize = 250;
/// Otherwise not more often than this: each write wears the SD card.
const WRITE_EVERY: Duration = Duration::from_secs(10 * 60);

/// How a like was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// The song itself is in the library.
    Direct,
    /// Another release that Spotify names in the record of the song.
    OtherRelease,
    /// A song with the same ISRC.
    SameRecording,
}

/// What is known about a song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It is in the library.
    Liked(How),
    /// Nothing of it is in the library.
    NotLiked,
    /// Not known (yet).
    Unknown,
}

impl Verdict {
    /// For the screen; `None` when it is not known.
    pub fn liked(self) -> Option<bool> {
        match self {
            Self::Liked(_) => Some(true),
            Self::NotLiked => Some(false),
            Self::Unknown => None,
        }
    }

    /// For the log.
    pub fn in_words(self) -> &'static str {
        match self {
            Self::Liked(How::Direct) => "direct",
            Self::Liked(How::OtherRelease) => "other release",
            Self::Liked(How::SameRecording) => "same recording",
            Self::NotLiked => "not found",
            Self::Unknown => "not known",
        }
    }
}

/// What the file holds.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    /// Tells accounts apart, without their name.
    account: String,
    /// The ISRC of each liked song; empty for a song without one.
    songs: HashMap<String, String>,
    /// Liked songs that Spotify has no record of, and when it said so (Unix seconds).
    #[serde(default)]
    none: HashMap<String, u64>,
}

struct State {
    account: String,
    /// The liked songs, once they were read.
    saved: Option<HashSet<String>>,
    /// There are no more than these.
    whole: bool,
    /// Counts the changes: a library that was asked for before one of them is too old.
    changes: u64,
    recordings: HashMap<String, String>,
    /// Liked songs that Spotify has no record of.
    none: HashMap<String, u64>,
    /// How often a song was asked for in vain.
    tries: HashMap<String, u8>,
    records: Kept<TrackRecord>,
    /// Where the library does not tell: what Spotify said about a song.
    told: Kept<bool>,
    /// Changes that are on their way to Spotify, each with its number.
    wishes: HashMap<String, (bool, u64)>,
    /// Recordings learned since the file was written, and when that was.
    unwritten: usize,
    written: Option<Instant>,
    /// Songs were still missing when it was last looked whether to write.
    learning: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            account: String::new(),
            saved: None,
            whole: false,
            changes: 0,
            recordings: HashMap::new(),
            none: HashMap::new(),
            tries: HashMap::new(),
            records: Kept::new(RECORDS, RECORDS_FOR),
            told: Kept::new(RECORDS, RECORDS_FOR),
            wishes: HashMap::new(),
            unwritten: 0,
            written: None,
            learning: false,
        }
    }
}

impl State {
    /// Liked songs whose recording is not known and can still be asked for.
    fn missing(&self) -> impl Iterator<Item = &String> {
        self.saved
            .iter()
            .flatten()
            .filter(|uri| !self.recordings.contains_key(*uri) && !self.none.contains_key(*uri))
    }

    /// The songs of the library that are this one, the surest first.
    fn matches(&mut self, uri: &str) -> Vec<(How, String)> {
        let record = self.records.get(uri).cloned();
        let Some(saved) = &self.saved else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut add = |how, song: &String| {
            if saved.contains(song) && !found.iter().any(|(_, known)| known == song) {
                found.push((how, song.clone()));
            }
        };
        add(How::Direct, &uri.to_string());
        if let Some(record) = record {
            for other in &record.alternatives {
                add(How::OtherRelease, other);
            }
            if let Some(isrc) = &record.isrc {
                let same = self.recordings.iter().filter(|(_, other)| *other == isrc);
                same.for_each(|(song, _)| add(How::SameRecording, song));
            }
        }
        found
    }

    fn verdict(&mut self, uri: &str) -> Verdict {
        if let Some((how, _)) = self.matches(uri).first() {
            return Verdict::Liked(*how);
        }
        let record = self.records.get(uri).map(|record| record.isrc.is_some());
        match record.filter(|_| self.saved.is_some() && self.whole) {
            None => match self.told.get(uri) {
                Some(true) => Verdict::Liked(How::Direct),
                Some(false) => Verdict::NotLiked,
                None => Verdict::Unknown,
            },
            // One of the songs not asked for yet may be the same recording.
            Some(true) if self.missing().next().is_some() => Verdict::Unknown,
            Some(_) => Verdict::NotLiked,
        }
    }

    fn remember(&mut self, uri: &str, isrc: Option<&str>) {
        let isrc = isrc.unwrap_or_default();
        if self.recordings.get(uri).map(String::as_str) != Some(isrc) {
            self.recordings.insert(uri.into(), isrc.into());
            self.none.remove(uri);
            self.unwritten += 1;
        }
    }
}

/// A song of a page, with what is known of its releases.
#[derive(Debug, Clone, Copy)]
pub struct Release<'a> {
    /// The song.
    pub uri: &'a str,
    /// Other releases of it.
    pub others: &'a [String],
    /// The number of the recording.
    pub isrc: Option<&'a str>,
    /// There is a record of it: the others are really all.
    pub known: bool,
}

/// A change on its way. Until it is dropped, the song shows what is wished.
#[derive(Debug)]
pub struct Wish<'a> {
    likes: &'a Likes,
    uri: String,
    number: u64,
}

impl Wish<'_> {
    /// A later tap wants something else for the same song.
    pub fn is_over(&self) -> bool {
        let state = self.likes.lock();
        state.wishes.get(&self.uri).map(|wish| wish.1) != Some(self.number)
    }
}

impl Drop for Wish<'_> {
    fn drop(&mut self) {
        // In one go: a new tap may come at any time.
        let mut state = self.likes.lock();
        if state.wishes.get(&self.uri).map(|wish| wish.1) == Some(self.number) {
            state.wishes.remove(&self.uri);
        }
    }
}

/// The likes of the account. Asks nobody itself.
#[derive(Default)]
pub struct Likes {
    state: Mutex<State>,
    file: Option<PathBuf>,
    wishes: AtomicU64,
}

impl std::fmt::Debug for Likes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // What somebody likes stays out of the log.
        f.debug_struct("Likes").finish_non_exhaustive()
    }
}

fn unix_s() -> u64 {
    carlink_core::time::unix_ms() / 1000
}

/// Reads what the last drives learned. A file that is damaged or of another account counts
/// as none: everything in it can be asked for again.
fn read(file: &Path, account: &str) -> Stored {
    let bytes = fsutil::read_optional(file).ok().flatten();
    let stored = bytes
        .filter(|bytes| bytes.len() <= MAX_FILE)
        .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok());
    let mut stored = stored
        .filter(|stored| stored.account == account)
        .unwrap_or_default();
    // The clock may have been wrong on one of the days.
    let now = unix_s();
    stored
        .none
        .retain(|_, at| now.abs_diff(*at) < NONE_FOR.as_secs());
    stored
}

/// The account in the file: nobody can read its name there.
fn mark(account: &str) -> String {
    let mut mark = crate::encode::sha256_hex(format!("carlink-likes:{account}").as_bytes());
    mark.truncate(32);
    mark
}

impl Likes {
    /// Keeps the recordings of the liked songs in this file.
    pub fn new(file: PathBuf) -> Self {
        Self {
            file: Some(file),
            ..Self::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whose likes these are. Another account starts with nothing. Reads the file then.
    pub async fn of(&self, account: &str) {
        if self.lock().account == account {
            return;
        }
        let known = match self.file.clone() {
            Some(file) => {
                let mark = mark(account);
                tokio::task::spawn_blocking(move || read(&file, &mark))
                    .await
                    .unwrap_or_default()
            }
            None => Stored::default(),
        };
        let mut state = self.lock();
        if state.account != account {
            // A tap can come before anybody asked whose likes these are.
            let first = state.account.is_empty();
            let wishes = std::mem::take(&mut state.wishes);
            *state = State {
                account: account.into(),
                recordings: known.songs,
                none: known.none,
                // Not from the start: what is on its way for the last account is too old.
                changes: state.changes + 1,
                wishes: if first { wishes } else { HashMap::new() },
                ..State::default()
            };
        }
    }

    /// To be read before the library is asked for, see [`Self::library`].
    pub fn changes(&self) -> u64 {
        self.lock().changes
    }

    /// The library as Spotify has it now: `true` when it is another one than before. `None`
    /// when something changed since `asked`: then it may be older than that change, and has
    /// to be asked for again.
    pub fn library(&self, items: &SavedItems, asked: u64) -> Option<bool> {
        let saved: HashSet<String> = songs(&items.uris).into_iter().collect();
        let mut state = self.lock();
        if state.changes != asked {
            return None;
        }
        let before = state.saved.replace(saved);
        state.whole = items.whole;
        state.told = Kept::new(RECORDS, RECORDS_FOR);
        Some(before.is_some() && before != state.saved)
    }

    /// The record of a song that plays or comes next.
    pub fn learn(&self, track: &TrackRecord) {
        self.lock().records.put(&track.uri, track.clone());
    }

    /// The record of a song, when it is still known.
    pub fn record(&self, uri: &str) -> Option<TrackRecord> {
        self.lock().records.get(uri).cloned()
    }

    /// Liked songs to ask for next.
    pub fn missing(&self, most: usize) -> Vec<String> {
        let state = self.lock();
        state.missing().take(most).cloned().collect()
    }

    /// The answer for some of the [`Self::missing`] songs. When it is `sure`, Spotify has no
    /// record of those that are not in it; otherwise nothing is known about them.
    pub fn found(&self, asked: &[String], tracks: &[TrackRecord], sure: bool) {
        let mut state = self.lock();
        for track in tracks {
            state.remember(&track.uri, track.isrc.as_deref());
        }
        for uri in asked.iter().filter(|_| sure) {
            if state.recordings.contains_key(uri) {
                continue;
            }
            let tries = state.tries.entry(uri.clone()).or_default();
            *tries += 1;
            if *tries >= TRIES {
                state.tries.remove(uri);
                state.none.insert(uri.clone(), unix_s());
                state.unwritten += 1;
            }
        }
    }

    /// Spotify took a change, or told about this one song.
    pub fn told(&self, uri: &str, liked: bool) {
        let mut state = self.lock();
        state.changes += 1;
        state.told.put(uri, liked);
        let isrc = state.records.get(uri).map(|record| record.isrc.clone());
        match &mut state.saved {
            Some(saved) if liked => {
                saved.insert(uri.into());
                if let Some(isrc) = isrc {
                    state.remember(uri, isrc.as_deref());
                }
            }
            Some(saved) => {
                saved.remove(uri);
            }
            None => {}
        }
    }

    /// Whether the song is liked, as far as is known.
    pub fn verdict(&self, uri: &str) -> Verdict {
        self.lock().verdict(uri)
    }

    /// The songs of the library that are this one.
    pub fn matches(&self, uri: &str) -> Vec<String> {
        let found = self.lock().matches(uri);
        found.into_iter().map(|(_, song)| song).collect()
    }

    /// What the screen shows: what was just tapped, else what is known.
    pub fn shown(&self, uri: &str) -> Option<bool> {
        let mut state = self.lock();
        match state.wishes.get(uri) {
            Some((liked, _)) => Some(*liked),
            None => state.verdict(uri).liked(),
        }
    }

    /// The same for the songs of a page.
    pub fn shown_all(&self, songs: &[Release<'_>]) -> Vec<Option<bool>> {
        let state = self.lock();
        let recordings: HashSet<&str> = {
            let known = state.recordings.iter();
            let liked = known.filter(|(uri, isrc)| {
                let saved = state.saved.as_ref();
                !isrc.is_empty() && saved.is_some_and(|saved| saved.contains(*uri))
            });
            liked.map(|(_, isrc)| isrc.as_str()).collect()
        };
        let whole = state.saved.is_some() && state.whole;
        let learning = state.missing().next().is_some();
        let one = |song: &Release<'_>| {
            if let Some((liked, _)) = state.wishes.get(song.uri) {
                return Some(*liked);
            }
            let saved = state.saved.as_ref();
            let there = |uri: &str| saved.is_some_and(|saved| saved.contains(uri));
            if there(song.uri)
                || song.others.iter().any(|other| there(other))
                || song.isrc.is_some_and(|isrc| recordings.contains(isrc))
            {
                return Some(true);
            }
            // One of the songs not asked for yet may be the same recording.
            let sure = whole && song.known && !(song.isrc.is_some() && learning);
            sure.then_some(false)
        };
        songs.iter().map(one).collect()
    }

    /// Nothing was read of the library of this account.
    pub fn is_empty(&self) -> bool {
        self.lock().saved.is_none()
    }

    /// The owner wants a song liked, or not any more.
    pub fn wish(&self, uri: &str, liked: bool) -> Wish<'_> {
        let number = self.wishes.fetch_add(1, Ordering::Relaxed);
        self.lock().wishes.insert(uri.into(), (liked, number));
        Wish {
            likes: self,
            uri: uri.into(),
            number,
        }
    }

    /// Writes what was learned when it is time for that. All of it can be asked for again,
    /// so a power cut costs nothing but a few requests.
    pub async fn write(&self) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let stored = {
            let mut state = self.lock();
            let learning = state.missing().next().is_some();
            let rested = state.written.is_none_or(|at| at.elapsed() >= WRITE_EVERY);
            // The last ones of many are written at once: the drive may end soon.
            let ended = std::mem::replace(&mut state.learning, learning) && !learning;
            let many = WRITE_AFTER.max(state.recordings.len() / 2);
            let due =
                state.unwritten >= many || (state.unwritten > 0 && !learning && (rested || ended));
            let State {
                saved: Some(saved),
                recordings,
                none,
                ..
            } = &mut *state
            else {
                return;
            };
            if !due {
                return;
            }
            // What is not liked any more would only take room.
            recordings.retain(|uri, _| saved.contains(uri));
            none.retain(|uri, _| saved.contains(uri));
            let stored = Stored {
                account: mark(&state.account),
                songs: state.recordings.clone(),
                none: state.none.clone(),
            };
            (state.unwritten, state.written) = (0, Some(Instant::now()));
            stored
        };
        // Not under the lock: a song that starts waits for that.
        let written = tokio::task::spawn_blocking(move || {
            let bytes = serde_json::to_vec(&stored).unwrap_or_default();
            fsutil::write_atomic_private(&file, &bytes).is_ok()
        });
        if !matches!(written.await, Ok(true)) {
            tracing::debug!("the recordings of the liked songs could not be stored");
            // Tried again when it is time.
            self.lock().unwritten += 1;
        }
    }

    /// How many songs are liked, and of how many of them the recording is known.
    pub fn counts(&self) -> (usize, usize) {
        let state = self.lock();
        let all = state.saved.as_ref().map_or(0, HashSet::len);
        let known = state.saved.iter().flatten();
        let known = known.filter(|uri| state.recordings.contains_key(*uri));
        (all, known.count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spotify_pages::fake::uri;

    fn record(name: &str, others: &[&str], isrc: Option<&str>) -> TrackRecord {
        TrackRecord {
            uri: uri("track", name),
            alternatives: others.iter().map(|o| uri("track", o)).collect(),
            isrc: isrc.map(String::from),
            ..TrackRecord::default()
        }
    }

    fn library(likes: &Likes, names: &[&str]) -> bool {
        let mut all: Vec<_> = names.iter().map(|n| uri("track", n)).collect();
        all.push(uri("album", "w"));
        let whole = true;
        let items = SavedItems { uris: all, whole };
        likes.library(&items, likes.changes()).unwrap()
    }

    #[test]
    fn a_like_is_found_directly_as_another_release_and_as_the_same_recording() {
        let likes = Likes::default();
        let of = |name: &str| likes.verdict(&uri("track", name));
        assert_eq!(of("a"), Verdict::Unknown);
        library(&likes, &["a", "b", "c"]);
        assert_eq!(of("a"), Verdict::Liked(How::Direct));
        // Nothing is said about a song before its record is there.
        assert_eq!(of("x"), Verdict::Unknown);
        likes.learn(&record("x", &["y", "b"], None));
        assert_eq!(of("x"), Verdict::Liked(How::OtherRelease));
        likes.learn(&record("s", &["y"], Some("ONE")));
        likes.learn(&record("n", &["y"], None));
        assert_eq!(of("n"), Verdict::NotLiked);
        // Nor before the recordings of all liked songs are.
        assert_eq!(of("s"), Verdict::Unknown);
        let asked = likes.missing(10);
        assert_eq!(asked.len(), 3);
        likes.found(
            &asked[..0],
            &[record("a", &[], None), record("b", &[], Some("TWO"))],
            true,
        );
        assert_eq!(of("s"), Verdict::Unknown);
        likes.found(&[], &[record("c", &[], Some("ONE"))], true);
        assert_eq!(of("s"), Verdict::Liked(How::SameRecording));
        assert_eq!(likes.matches(&uri("track", "s")), [uri("track", "c")]);
        assert_eq!(likes.counts(), (3, 3));
        // It is taken back on the phone.
        assert!(library(&likes, &["a", "b"]));
        assert!(!library(&likes, &["a", "b"]));
        assert_eq!(of("s"), Verdict::NotLiked);
    }

    #[test]
    fn a_song_without_an_answer_does_not_hold_up_the_truth_for_ever() {
        let likes = Likes::default();
        library(&likes, &["a"]);
        likes.learn(&record("s", &[], Some("ONE")));
        // Something was wrong with these answers: they do not count.
        for _ in 0..5 {
            likes.found(&likes.missing(10), &[], false);
        }
        for _ in 0..TRIES {
            assert_eq!(likes.verdict(&uri("track", "s")), Verdict::Unknown);
            likes.found(&likes.missing(10), &[], true);
        }
        assert_eq!(likes.verdict(&uri("track", "s")), Verdict::NotLiked);
    }

    #[test]
    fn a_wish_shows_at_once_and_ends_with_the_truth() {
        let likes = Likes::default();
        library(&likes, &[]);
        likes.learn(&record("a", &[], None));
        let a = uri("track", "a");
        let first = likes.wish(&a, true);
        assert_eq!(likes.shown(&a), Some(true));
        let second = likes.wish(&a, false);
        assert!(first.is_over() && !second.is_over());
        drop(first);
        assert_eq!(likes.shown(&a), Some(false));
        drop(second);
        let third = likes.wish(&a, true);
        likes.told(&a, true);
        drop(third);
        assert_eq!(likes.shown(&a), Some(true));
        assert_eq!(likes.verdict(&a), Verdict::Liked(How::Direct));
    }

    #[tokio::test]
    async fn a_tap_before_the_account_is_known_stays_on_the_screen() {
        let likes = Likes::default();
        let a = uri("track", "a");
        let wish = likes.wish(&a, true);
        likes.of("me").await;
        assert!(!wish.is_over());
        assert_eq!(likes.shown(&a), Some(true));
        // Another account has nothing to do with it.
        likes.of("you").await;
        assert_eq!(likes.shown(&a), None);
    }

    #[test]
    fn without_the_library_the_word_about_one_song_counts() {
        let likes = Likes::default();
        let a = uri("track", "a");
        likes.told(&a, true);
        assert_eq!(likes.shown(&a), Some(true));
        likes.told(&a, false);
        assert_eq!(likes.shown(&a), Some(false));
        assert_eq!(likes.shown(&uri("track", "b")), None);
        // The library knows better, once it is read.
        library(&likes, &["a"]);
        assert_eq!(likes.shown(&a), Some(true));
        likes.told(&a, false);
        assert_eq!(likes.shown(&a), Some(false));
    }

    #[test]
    fn a_library_from_before_a_change_is_too_old() {
        let likes = Likes::default();
        library(&likes, &["b"]);
        let a = uri("track", "a");
        let (asked, old) = (likes.changes(), [uri("track", "b")].to_vec());
        likes.told(&a, true);
        let whole = true;
        let old = SavedItems { uris: old, whole };
        assert_eq!(likes.library(&old, asked), None);
        assert_eq!(likes.shown(&a), Some(true));
        // Asked again, it counts.
        assert_eq!(likes.library(&old, likes.changes()), Some(true));
        assert_eq!(likes.verdict(&a), Verdict::Unknown);
    }

    #[test]
    fn a_library_that_is_cut_off_says_nothing_about_other_songs() {
        let likes = Likes::default();
        let (a, b) = (uri("track", "a"), uri("track", "b"));
        let (uris, whole) = (vec![a.clone()], false);
        likes.library(&SavedItems { uris, whole }, likes.changes());
        likes.learn(&record("b", &[], None));
        assert_eq!(likes.shown(&a), Some(true));
        assert_eq!(likes.shown(&b), None);
        likes.told(&b, false);
        assert_eq!(likes.shown(&b), Some(false));
    }

    #[tokio::test]
    async fn a_song_without_a_record_is_asked_for_again_only_after_weeks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("likes.json");
        let missing = async || {
            let likes = Likes::new(file.clone());
            likes.of("me").await;
            library(&likes, &["a", "lost"]);
            (likes.missing(10), likes)
        };
        let (asked, likes) = missing().await;
        assert_eq!(asked.len(), 2);
        for _ in 0..TRIES {
            likes.found(&likes.missing(10), &[record("a", &[], None)], true);
        }
        likes.write().await;
        assert!(missing().await.0.is_empty());
        let text = std::fs::read_to_string(&file).unwrap();
        let mut stored: Stored = serde_json::from_str(&text).unwrap();
        for at in stored.none.values_mut() {
            *at -= NONE_FOR.as_secs() + 1;
        }
        std::fs::write(&file, serde_json::to_vec(&stored).unwrap()).unwrap();
        assert_eq!(missing().await.0, [uri("track", "lost")]);
        // A file from before there were such songs.
        let mut old = serde_json::to_value(&stored).unwrap();
        old.as_object_mut().unwrap().remove("none");
        std::fs::write(&file, old.to_string()).unwrap();
        assert_eq!(missing().await.0, [uri("track", "lost")]);
    }

    #[tokio::test]
    async fn a_large_library_is_not_written_again_and_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("likes.json");
        let likes = Likes::new(file.clone());
        likes.of("me").await;
        let names: Vec<String> = (0..5000).map(|n| format!("n{n}")).collect();
        let all: Vec<&str> = names.iter().map(String::as_str).collect();
        library(&likes, &all);
        let (mut writes, mut bytes) = (0, 0);
        for some in all.chunks(50) {
            let records: Vec<_> = some.iter().map(|n| record(n, &[], Some("ONE"))).collect();
            likes.found(&[], &records, true);
            likes.write().await;
            if let Ok(about) = std::fs::metadata(&file) {
                (writes, bytes) = (writes + 1, bytes + about.len());
                std::fs::remove_file(&file).unwrap();
            }
        }
        assert!((3..=7).contains(&writes), "{writes}");
        assert!(bytes < 3 * 5000 * 60, "{bytes}");
    }

    #[tokio::test]
    async fn the_recordings_are_kept_for_the_same_account_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("likes.json");
        let likes = Likes::new(file.clone());
        likes.of("me").await;
        library(&likes, &["a", "b"]);
        likes.found(&[], &[record("a", &[], Some("ONE"))], true);
        likes.write().await;
        assert!(!file.exists(), "one more is on its way");
        likes.found(
            &[],
            &[record("b", &[], None), record("old", &[], None)],
            true,
        );
        likes.write().await;
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("\"me\"") && !text.contains(&uri("track", "old")));
        // One new like does not write the file again at once.
        library(&likes, &["a", "b", "c"]);
        likes.found(&[], &[record("c", &[], None)], true);
        likes.write().await;
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);

        let missing = async |account: &str| {
            let next = Likes::new(file.clone());
            next.of(account).await;
            library(&next, &["a", "b", "c"]);
            next.missing(10).len()
        };
        assert_eq!(missing("me").await, 1, "only the new one is asked for");
        assert_eq!(missing("you").await, 3);
        // The last ones of many do not wait.
        library(&likes, &["a", "b", "c", "d", "e"]);
        likes.found(&[], &[record("d", &[], None)], true);
        likes.write().await;
        likes.found(&[], &[record("e", &[], None)], true);
        likes.write().await;
        assert_eq!(missing("me").await, 0);
        // Cut off or full of zeros: as if there was none.
        std::fs::write(&file, &text[..text.len() / 2]).unwrap();
        assert_eq!(missing("me").await, 3);
    }
}
