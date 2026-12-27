//! What the Pi itself remembers: the last searches, and where each episode was left.
//!
//! Both are small files of the owner, written seldom and in one piece. They are never logged
//! and go nowhere.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use carlink_core::apps::{MusicItem, MusicKind, MusicPage, NowPlaying};
use carlink_core::fsutil;
use carlink_core::music::MusicSearches;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::spotify::parse_spotify_uri;

/// The largest file that is read.
const MAX_FILE: usize = 256 * 1024;
/// The longest search that is kept, letters.
const MAX_WORDS: usize = 100;
/// Somebody who goes on typing within this time means one search and not several.
const TYPING: Duration = Duration::from_secs(8);

/// Episodes whose place is kept.
const MAX_PLACES: usize = 60;
/// The place of the episode that plays is written this often.
const WRITE_EVERY: Duration = Duration::from_secs(2 * 60);
/// A place before this is the beginning.
const BEGUN_MS: u64 = 15_000;
/// This much from the end, the episode counts as heard.
const END_MS: u64 = 45_000;
/// It goes on this much before the place it was left.
const BACK_MS: u64 = 3_000;

fn read<T: for<'a> Deserialize<'a> + Default>(file: &Path) -> T {
    let bytes = fsutil::read_optional(file).ok().flatten();
    let bytes = bytes.filter(|bytes| bytes.len() <= MAX_FILE);
    let found = bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok());
    found.unwrap_or_default()
}

/// Writes a file beside everything else.
async fn write<T: Serialize>(file: &Path, value: &T) -> bool {
    let (file, bytes) = (
        file.to_path_buf(),
        serde_json::to_vec(value).unwrap_or_default(),
    );
    let written =
        tokio::task::spawn_blocking(move || fsutil::write_atomic_private(&file, &bytes).is_ok());
    let written = written.await.unwrap_or(false);
    if !written {
        tracing::debug!("a note of the music player could not be stored");
    }
    written
}

/// The last searches from the screen.
pub(super) struct Searches {
    file: PathBuf,
    state: Mutex<(MusicSearches, Option<Instant>)>,
    /// One writes after the other, so that nothing that was forgotten comes back.
    writing: tokio::sync::Mutex<()>,
}

impl Searches {
    pub(super) fn new(file: PathBuf) -> Self {
        let mut found: MusicSearches = read(&file);
        found.items.truncate(MusicSearches::MAX);
        Self {
            file,
            state: Mutex::new((found, None)),
            writing: tokio::sync::Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, (MusicSearches, Option<Instant>)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn store(&self) -> bool {
        let _turn = self.writing.lock().await;
        write(&self.file, &self.all()).await
    }

    pub(super) fn all(&self) -> MusicSearches {
        self.lock().0.clone()
    }

    /// Puts words on top; the new list when it is another one.
    pub(super) async fn note(&self, words: &str) -> Option<MusicSearches> {
        let words: Vec<&str> = words.split_whitespace().collect();
        let words = words.join(" ");
        if words.is_empty() || words.chars().count() > MAX_WORDS {
            return None;
        }
        let now = {
            let mut state = self.lock();
            let (searches, last) = &mut *state;
            let before = searches.clone();
            let small = words.to_lowercase();
            let typing = last.is_some_and(|at| at.elapsed() < TYPING);
            if let Some(first) = searches.items.first().filter(|_| typing)
                && small.starts_with(&first.to_lowercase())
            {
                searches.items.remove(0);
            }
            searches.items.retain(|old| old.to_lowercase() != small);
            searches.items.insert(0, words);
            searches.items.truncate(MusicSearches::MAX);
            *last = Some(Instant::now());
            (*searches != before).then(|| searches.clone())
        }?;
        self.store().await;
        Some(now)
    }

    /// Forgets one search, or all of them. The second value says whether the file knows.
    pub(super) async fn forget(&self, words: Option<&str>) -> (MusicSearches, bool) {
        let now = {
            let mut state = self.lock();
            match words {
                Some(words) => state.0.items.retain(|old| old != words),
                None => state.0.items.clear(),
            }
            state.0.clone()
        };
        (now, self.store().await)
    }
}

/// Where an episode was left.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Place {
    uri: String,
    position_ms: u64,
    finished: bool,
}

#[derive(Default)]
struct Heard {
    /// The one heard last comes first.
    places: Vec<Place>,
    playing: bool,
    written: Option<Instant>,
    unwritten: bool,
}

/// Where the episodes were left that were heard here.
pub(super) struct Places {
    file: PathBuf,
    state: Mutex<Heard>,
}

impl Places {
    pub(super) fn new(file: PathBuf) -> Self {
        let places = read(&file);
        Self {
            file,
            state: Mutex::new(Heard {
                places,
                ..Heard::default()
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Heard> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What plays now. Notes the place and writes it when it is time for that.
    pub(super) async fn heard(&self, now: Option<&NowPlaying>) {
        if let Some(places) = self.take(now)
            && !write(&self.file, &places).await
        {
            self.lock().unwritten = true;
        }
    }

    /// The places, when they have to be written.
    fn take(&self, now: Option<&NowPlaying>) -> Option<Vec<Place>> {
        let mut state = self.lock();
        let episode = now.and_then(|now| {
            let uri = now.uri.as_deref()?;
            let is_episode = matches!(parse_spotify_uri(uri), Some((MusicKind::Episode, _)));
            is_episode.then_some((uri, now.position_ms?, now))
        });
        let playing = episode.is_some_and(|(.., now)| now.playing);
        // It stopped, or something else plays.
        let mut over = std::mem::replace(&mut state.playing, playing) && !playing;
        if let Some((uri, at, now)) = episode.filter(|(_, at, _)| *at >= BEGUN_MS) {
            let end = now.duration_ms.unwrap_or(u64::MAX);
            let place = Place {
                uri: uri.into(),
                position_ms: at,
                finished: at.saturating_add(END_MS) >= end,
            };
            if state.places.first() != Some(&place) {
                let first = state.places.first();
                over |= first.is_none_or(|first| first.uri != uri);
                state.places.retain(|old| old.uri != uri);
                state.places.insert(0, place);
                state.places.truncate(MAX_PLACES);
                state.unwritten = true;
            }
        }
        let rested = state.written.is_none_or(|at| at.elapsed() >= WRITE_EVERY);
        if !state.unwritten || !(over || rested) {
            return None;
        }
        (state.unwritten, state.written) = (false, Some(Instant::now()));
        Some(state.places.clone())
    }

    /// Where an episode goes on, ms. `None` when it was not begun, or was heard to its end.
    pub(super) fn of(&self, uri: &str) -> Option<u64> {
        let state = self.lock();
        let place = state.places.iter().find(|place| place.uri == uri);
        let place = place.filter(|place| !place.finished)?;
        Some(place.position_ms.saturating_sub(BACK_MS))
    }

    /// The episode of these that was heard last and is not over.
    pub(super) fn last_of(&self, episodes: &[String]) -> Option<String> {
        let state = self.lock();
        let mut open = state.places.iter().filter(|place| !place.finished);
        let found = open.find(|place| episodes.contains(&place.uri));
        found.map(|place| place.uri.clone())
    }

    /// Puts the places on the episodes of a page.
    pub(super) fn sign(&self, page: &mut MusicPage) {
        let state = self.lock();
        let items = page.sections.iter_mut().flat_map(|s| &mut s.items);
        let episodes = |item: &&mut MusicItem| item.kind == MusicKind::Episode;
        for item in items.filter(episodes) {
            if let Some(place) = state.places.iter().find(|place| place.uri == item.uri) {
                item.finished = place.finished;
                item.heard_ms = (!place.finished).then_some(place.position_ms);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn searches_are_kept_without_doubles_and_can_be_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("spotify").join("searches.json");
        let searches = Searches::new(file.clone());
        for words in ["  road   songs ", "tom", "tom p", "Tom Petty", "ROAD songs"] {
            assert!(searches.note(words).await.is_some(), "{words}");
        }
        // What was typed on the way to a search is none, and the last spelling stays.
        assert_eq!(searches.all().items, ["ROAD songs", "Tom Petty"]);
        assert!(searches.note("ROAD songs").await.is_none(), "no news");
        assert!(searches.note(" ").await.is_none());
        assert!(searches.note(&"x".repeat(101)).await.is_none());
        for n in 0..12 {
            searches.note(&format!("{n} words")).await;
        }
        assert_eq!(searches.all().items.len(), MusicSearches::MAX);
        // They are there after the power was cut.
        let again = Searches::new(file.clone());
        assert_eq!(again.all(), searches.all());
        let (left, written) = again.forget(Some("11 words")).await;
        assert!(written && left.items.len() == 9 && left.items[0] == "10 words");
        assert!(again.forget(None).await.0.items.is_empty());
        assert!(Searches::new(file.clone()).all().items.is_empty());
        std::fs::write(&file, "damaged").unwrap();
        assert!(Searches::new(file).all().items.is_empty());
    }

    #[tokio::test]
    async fn an_episode_goes_on_where_it_was_left() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("places.json");
        let places = Places::new(file.clone());
        let episode = |n: u32| format!("spotify:episode:{n:0>22}");
        let at = |n: u32, position_ms, playing| NowPlaying {
            uri: Some(episode(n)),
            position_ms: Some(position_ms),
            duration_ms: Some(1_800_000),
            playing,
            ..NowPlaying::default()
        };
        places.heard(Some(&at(1, 5_000, true))).await;
        assert!(places.of(&episode(1)).is_none(), "just begun");
        assert!(!file.exists());
        places.heard(Some(&at(1, 60_000, true))).await;
        assert_eq!(places.of(&episode(1)), Some(57_000));
        assert_eq!(Places::new(file.clone()).of(&episode(1)), Some(57_000));
        // Seldom while it plays, at once when it stops.
        places.heard(Some(&at(1, 70_000, true))).await;
        assert_eq!(Places::new(file.clone()).of(&episode(1)), Some(57_000));
        places.heard(Some(&at(1, 80_000, false))).await;
        assert_eq!(Places::new(file.clone()).of(&episode(1)), Some(77_000));
        places.heard(Some(&at(2, 1_790_000, true))).await;
        places.heard(None).await;
        let song = NowPlaying {
            uri: Some(format!("spotify:track:{:0>22}", 1)),
            ..at(1, 90_000, true)
        };
        places.heard(Some(&song)).await;

        let places = Places::new(file);
        assert!(places.of(&episode(2)).is_none(), "heard to its end");
        let all = [episode(3), episode(2), episode(1)];
        assert_eq!(places.last_of(&all), Some(episode(1)));
        assert_eq!(places.last_of(&all[..2]), None);
        let item = |n| MusicItem {
            kind: MusicKind::Episode,
            uri: episode(n),
            ..MusicItem::default()
        };
        let mut page = MusicPage::default();
        page.sections.push(carlink_core::apps::MusicSection {
            items: vec![item(1), item(2), item(3)],
            ..Default::default()
        });
        places.sign(&mut page);
        let told = page.sections[0].items.iter();
        let told: Vec<_> = told.map(|i| (i.heard_ms, i.finished)).collect();
        assert_eq!(told, [(Some(80_000), false), (None, true), (None, false)]);
    }
}
