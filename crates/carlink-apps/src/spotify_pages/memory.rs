//! What was seen and heard: the pages for the way back, the last lists with all their songs,
//! the names of songs, and what was played last. In memory only.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use carlink_core::apps::{MusicItem, MusicKind, MusicPage, NowPlaying};
use carlink_core::music::{MusicOrigin, MusicSort, PageRequest};
use carlink_core::{ServiceError, ServiceResult};

use super::lists::{self, Known, Rows};
use super::{
    Catalog, Clock, Found, ListRecord, PAGE_TIME, RECENT, Reading, artist_page, has_page, is_list,
    library, plain_uri, section, start_page,
};
use crate::spotify::parse_spotify_uri;
use crate::spotify_likes::{Likes, Release};

/// How many pages are kept, and for how long. An old one is shown while it is asked for anew.
const KEPT_PAGES: usize = 16;
const KEPT_FOR: Duration = Duration::from_secs(12 * 60 * 60);
/// After this a page may be old: something may have changed on the phone.
const FRESH: Duration = Duration::from_secs(30);
/// So old the lines of a list may be while it is searched.
const LIST_AGE: Duration = Duration::from_secs(5 * 60);
/// Lists with the URIs of all their songs.
const KEPT_LISTS: usize = 3;
/// Songs whose names are known. A few megabytes at most. A list that is searched or put in
/// order may have more: all of its names stay.
const KEPT_NAMES: usize = 10_000;
/// Things played last.
const MAX_HEARD: usize = 50;

/// The values used last, each for a limited time.
pub(crate) struct Kept<V> {
    most: usize,
    age: Duration,
    /// The one used last is at the back.
    items: VecDeque<(String, Instant, V)>,
}

impl<V> Kept<V> {
    pub(crate) fn new(most: usize, age: Duration) -> Self {
        Self {
            most,
            age,
            items: VecDeque::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &str) -> Option<&V> {
        let age = self.age;
        self.items.retain(|(_, at, _)| at.elapsed() < age);
        let at = self.items.iter().position(|(k, ..)| k == key)?;
        let found = self.items.remove(at)?;
        self.items.push_back(found);
        self.items.back().map(|(.., v)| v)
    }

    /// Only when it was put in this short ago.
    fn young(&mut self, key: &str, age: Duration) -> Option<&V> {
        let (_, at, _) = self.items.iter().find(|(k, ..)| k == key)?;
        if at.elapsed() >= age {
            return None;
        }
        self.get(key)
    }

    pub(crate) fn put(&mut self, key: &str, value: V) {
        self.items.retain(|(k, ..)| k != key);
        if self.items.len() >= self.most {
            self.items.pop_front();
        }
        self.items
            .push_back((key.to_string(), Instant::now(), value));
    }

    fn drop_if(&mut self, gone: impl Fn(&str) -> bool) {
        self.items.retain(|(key, ..)| !gone(key));
    }

    fn values(&self) -> impl Iterator<Item = &V> {
        self.items.iter().map(|(.., v)| v)
    }

    fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.items.iter_mut().map(|(.., v)| v)
    }
}

/// Something that was played.
struct Heard {
    uri: String,
    /// Not before its name is known.
    item: Option<MusicItem>,
    at: tokio::time::Instant,
}

/// A page as it was read.
struct Seen {
    page: MusicPage,
    at: tokio::time::Instant,
}

pub(super) struct Memory {
    /// Whose pages these are.
    account: Option<String>,
    pages: Kept<Seen>,
    lists: Kept<Arc<Rows>>,
    names: HashMap<String, Known>,
    /// The songs of the list that was searched or put in order last.
    needed: HashSet<String>,
    /// The playlists of the library.
    owned: Option<(tokio::time::Instant, Found<ListRecord>)>,
    /// The playlists by the day they came into the library, the last one first.
    newest: Vec<String>,
    /// What was played, the last one first.
    heard: VecDeque<Heard>,
    /// Counts what makes pages old. One that was asked for before is not kept.
    changes: u64,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            account: None,
            pages: Kept::new(KEPT_PAGES, KEPT_FOR),
            lists: Kept::new(KEPT_LISTS, KEPT_FOR),
            names: HashMap::new(),
            needed: HashSet::new(),
            owned: None,
            newest: Vec::new(),
            heard: VecDeque::new(),
            changes: 0,
        }
    }
}

impl Memory {
    /// Another account must not see what the last one had.
    fn of(&mut self, account: &str) {
        if self.account.as_deref() != Some(account) {
            if self.account.is_some() {
                let changes = self.changes + 1;
                *self = Self {
                    changes,
                    ..Self::default()
                };
            }
            self.account = Some(account.to_string());
        }
    }

    /// What was played, the newest first: what Spotify told at a time, and what the car
    /// heard. Spotify knows the order across all devices, but not yet the last minutes.
    fn played(&self, told: Vec<MusicItem>, at: tokio::time::Instant) -> Vec<MusicItem> {
        let there: HashSet<String> = told.iter().map(|i| i.uri.clone()).collect();
        let here = self.heard.iter();
        let here = here.filter(|h| h.at >= at || !there.contains(&h.uri));
        let mut seen = HashSet::new();
        here.filter_map(|h| h.item.clone())
            .chain(told)
            .filter(|i| seen.insert(i.uri.clone()))
            .take(MAX_HEARD)
            .collect()
    }

    /// These pages also show what was played since they were made.
    fn finish(&self, mut page: MusicPage, at: tokio::time::Instant) -> MusicPage {
        if page.uri == MusicPage::RECENTS {
            let told = page.sections.drain(..).flat_map(|s| s.items).collect();
            page.sections = section("", self.played(told, at)).into_iter().collect();
        } else if page.uri == MusicPage::HOME {
            let shelf = page.sections.iter().position(|s| s.title == RECENT);
            let told = shelf.map(|n| std::mem::take(&mut page.sections[n].items));
            let quick = page.sections.first().into_iter().flat_map(|s| &s.items);
            let quick: HashSet<_> = quick.map(|i| i.uri.clone()).collect();
            let mut recent = self.played(told.unwrap_or_default(), at);
            recent.retain(|i| !quick.contains(&i.uri));
            recent.truncate(super::MAX_SHELF);
            match shelf {
                Some(n) if recent.is_empty() => drop(page.sections.remove(n)),
                Some(n) => page.sections[n].items = recent,
                None => page.sections.extend(section(RECENT, recent)),
            }
        }
        page
    }

    /// Something with this URI as it was shown, from any page.
    fn shown(&self, uri: &str) -> Option<MusicItem> {
        if uri == MusicPage::LIKED {
            return Some(super::liked_item(None));
        }
        let own = self.pages.values().map(|seen| &seen.page);
        let own = own
            .filter(|p| p.uri == uri && !p.title.is_empty())
            .map(|p| MusicItem {
                kind: parse_spotify_uri(uri).map_or(MusicKind::Playlist, |(kind, _)| kind),
                uri: uri.into(),
                title: p.title.clone(),
                subtitle: p.subtitle.clone(),
                image_url: p.image_url.clone(),
                artist_uri: p.artist_uri.clone(),
                ..MusicItem::default()
            });
        let items = self.pages.values().flat_map(|seen| &seen.page.sections);
        let mut items = items.flat_map(|s| &s.items).filter(|i| i.uri == uri);
        let known = self.names.get(uri).map(|known| known.item.clone());
        known
            .or_else(|| own.last())
            .or_else(|| items.next().cloned())
    }

    fn play(&mut self, uri: &str, item: Option<MusicItem>) {
        let now = tokio::time::Instant::now();
        if let Some(first) = self.heard.front_mut().filter(|h| h.uri == uri) {
            first.at = now;
            first.item = first.item.take().or(item);
            return;
        }
        let before = self.heard.iter().position(|h| h.uri == uri);
        let before = before.and_then(|n| self.heard.remove(n));
        self.heard.push_front(Heard {
            uri: uri.into(),
            item: item.or_else(|| before.and_then(|h| h.item)),
            at: now,
        });
        self.heard.truncate(MAX_HEARD);
    }
}

/// The pages seen last and the music heard last, in memory only.
#[derive(Default)]
pub struct Pages {
    memory: Mutex<Memory>,
    /// The names of a long list are asked for by one at a time: the next search in it finds
    /// them here.
    pub(super) naming: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for Pages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // What somebody listens to stays out of the log.
        f.debug_struct("Pages").finish_non_exhaustive()
    }
}

/// How long a list may take that has to be known by all its names.
const LONG_TIME: Duration = Duration::from_secs(20);

impl Pages {
    fn lock(&self) -> std::sync::MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A page from the player's own connection.
    pub async fn browse(&self, from: &dyn Catalog, uri: &str) -> ServiceResult<MusicPage> {
        self.page(from, &PageRequest::of(uri)).await
    }

    /// A page or a part of one, in the order and with the words that are asked for.
    pub async fn page(
        &self,
        from: &dyn Catalog,
        request: &PageRequest,
    ) -> ServiceResult<MusicPage> {
        let uri = request.uri.as_str();
        if !has_page(uri) {
            return Err(ServiceError::invalid("There is no page for this"));
        }
        let account = from.account();
        if uri == MusicPage::LIBRARY {
            let page = match self.kept(&account, uri).filter(|_| !request.fresh) {
                Some(page) => page,
                None => self.build(from, uri, PAGE_TIME).await?,
            };
            let newest = self.lock().newest.clone();
            return Ok(library::arranged(page, request, &newest));
        }
        let plain = request.is_plain();
        if plain
            && !request.fresh
            && let Some(page) = self.kept(&account, uri)
        {
            return Ok(page);
        }
        let songs = is_list(uri) && !matches!(parse_spotify_uri(uri), Some((MusicKind::Artist, _)));
        if !songs {
            if !plain {
                return Err(ServiceError::invalid("This page has no other order"));
            }
            return self.build(from, uri, PAGE_TIME).await;
        }
        let asked = self.asks(&account);
        let by_name = !request.find.is_empty()
            || matches!(request.sort, MusicSort::Title | MusicSort::Artist);
        let reading = Reading {
            pages: self,
            from,
            clock: Clock::of(if by_name { LONG_TIME } else { PAGE_TIME }),
        };
        // A later part belongs to the list that the first one was from.
        let age = match request {
            PageRequest { from: 1.., .. } => KEPT_FOR,
            PageRequest { fresh: true, .. } => Duration::ZERO,
            _ if plain => FRESH,
            // Somebody types, or tries one order after the other.
            _ => LIST_AGE,
        };
        let known = self.lock().lists.young(uri, age).cloned();
        let rows = match known {
            Some(rows) => rows,
            None => {
                let rows = Arc::new(lists::read(&reading, uri).await?);
                let mut memory = self.lock();
                if memory.changes == asked {
                    memory.lists.put(uri, Arc::clone(&rows));
                }
                rows
            }
        };
        let mut page = lists::part(&reading, &rows, request).await?;
        if plain {
            return Ok(self.keep_from(asked, page, reading.clock.complete()));
        }
        page.incomplete = !reading.clock.complete();
        Ok(page)
    }

    /// Reads a page that is no list of songs, and keeps it.
    async fn build(
        &self,
        from: &dyn Catalog,
        uri: &str,
        limit: Duration,
    ) -> ServiceResult<MusicPage> {
        let asked = self.asks(&from.account());
        let at = tokio::time::Instant::now();
        let reading = Reading {
            pages: self,
            from,
            clock: Clock::of(limit),
        };
        let page = match uri {
            MusicPage::LIBRARY => library::page(&reading).await?,
            MusicPage::RECENTS => library::recents(&reading).await?,
            MusicPage::ADD_TO => library::add_to(&reading).await?,
            MusicPage::HOME => start_page(&reading).await?,
            artist => artist_page(&reading, artist).await?,
        };
        Ok(self.keep_at(asked, page, reading.clock.complete(), at))
    }

    /// The number of changes so far, for a page of this account that is about to be read.
    pub(super) fn asks(&self, account: &str) -> u64 {
        let mut memory = self.lock();
        memory.of(account);
        memory.changes
    }

    /// A page that was seen before. After a short time it is `stale`.
    pub fn kept(&self, account: &str, uri: &str) -> Option<MusicPage> {
        let mut memory = self.lock();
        memory.of(account);
        let seen = memory.pages.get(uri)?;
        let (mut page, at) = (seen.page.clone(), seen.at);
        page.stale = at.elapsed() >= FRESH;
        Some(memory.finish(page, at))
    }

    /// Finishes a page of the Web API and keeps it for the way back when nothing is missing.
    pub fn keep(&self, account: &str, page: MusicPage, complete: bool) -> MusicPage {
        let asked = {
            let memory = self.lock();
            let same = memory.account.as_deref() == Some(account);
            // Somebody else signed in while the page was on its way.
            if same { memory.changes } else { u64::MAX }
        };
        self.keep_from(asked, page, complete)
    }

    fn keep_from(&self, asked: u64, page: MusicPage, complete: bool) -> MusicPage {
        self.keep_at(asked, page, complete, tokio::time::Instant::now())
    }

    fn keep_at(
        &self,
        asked: u64,
        mut page: MusicPage,
        complete: bool,
        at: tokio::time::Instant,
    ) -> MusicPage {
        page.incomplete = !complete;
        let mut memory = self.lock();
        if memory.changes != asked {
            return page;
        }
        if complete {
            let page = page.clone();
            memory.pages.put(&page.uri.clone(), Seen { page, at });
        }
        memory.finish(page, at)
    }

    /// Another account signed in to the Web API.
    pub fn forget(&self) {
        let mut memory = self.lock();
        let changes = memory.changes + 1;
        *memory = Memory {
            changes,
            ..Memory::default()
        };
    }

    /// The songs of a list that is still kept: all of them when they are known, else those
    /// that were on its page.
    pub fn songs(&self, uri: &str) -> Vec<String> {
        let mut memory = self.lock();
        if let Some(rows) = memory.lists.get(uri) {
            return rows.rows.iter().map(|row| row.uri.clone()).collect();
        }
        let page = memory.pages.get(uri).map(|seen| &seen.page);
        page.into_iter()
            .flat_map(|p| p.sections.iter().flat_map(|s| &s.items))
            .filter(|i| matches!(i.kind, MusicKind::Track | MusicKind::Episode))
            .map(|i| i.uri.clone())
            .collect()
    }

    /// The name of a page and its songs, while it is kept.
    pub fn list(&self, uri: &str) -> Option<(String, Vec<String>)> {
        let title = {
            let mut memory = self.lock();
            let page = memory.pages.get(uri).map(|seen| seen.page.title.clone());
            page.or_else(|| memory.lists.get(uri).map(|rows| rows.head.title.clone()))?
        };
        Some((title, self.songs(uri)))
    }

    /// The songs of a kept list in the order in which the screen shows them. `None` when the
    /// list, or a name that the order needs, is not known any more.
    pub fn ordered(&self, uri: &str, sort: MusicSort) -> Option<Vec<String>> {
        let rows = self.lock().lists.get(uri).cloned()?;
        let by_name = matches!(sort, MusicSort::Title | MusicSort::Artist);
        let known = |rows: &Rows| rows.rows.iter().all(|row| self.knows(&row.uri));
        if by_name && !known(&rows) {
            return None;
        }
        let order = self.sorted(&rows, sort, "");
        Some(order.iter().map(|row| row.uri.clone()).collect())
    }

    fn knows(&self, uri: &str) -> bool {
        self.lock().names.contains_key(uri)
    }

    /// The names that are known of these.
    pub(super) fn named(&self, uris: &[String]) -> HashMap<String, Known> {
        let memory = self.lock();
        let found = uris.iter().filter_map(|uri| {
            let known = memory.names.get(uri)?;
            Some((uri.clone(), known.clone()))
        });
        found.collect()
    }

    /// The names of these are not forgotten until another list needs all of its names.
    pub(super) fn needs(&self, account: &str, uris: &[String]) {
        let needed = uris.iter().cloned().collect();
        let mut memory = self.lock();
        if memory.account.as_deref() == Some(account) {
            memory.needed = needed;
        }
    }

    pub(super) fn learn(&self, account: &str, found: Vec<Known>) {
        let mut memory = self.lock();
        if memory.account.as_deref() != Some(account) {
            return;
        }
        if memory.names.len() + found.len() > KEPT_NAMES {
            let Memory { names, needed, .. } = &mut *memory;
            names.retain(|uri, _| needed.contains(uri));
        }
        let found = found.into_iter().map(|k| (k.item.uri.clone(), k));
        memory.names.extend(found);
    }

    /// The rows of a list by an order that only needs known names, or those with some words.
    pub(super) fn sorted(&self, rows: &Rows, sort: MusicSort, find: &str) -> Vec<lists::Row> {
        lists::sorted(rows, sort, find, &self.lock().names)
    }

    /// The name of a song that was on a page.
    pub fn song(&self, uri: &str) -> Option<MusicItem> {
        self.lock().shown(uri)
    }

    /// The playlists of the library. They are asked for once for several that need them.
    pub(crate) async fn owned(&self, from: &dyn Catalog) -> ServiceResult<Found<ListRecord>> {
        let asked = self.asks(&from.account());
        let known = self.lock().owned.clone();
        if let Some((_, lists)) = known.filter(|(at, _)| at.elapsed() < FRESH) {
            return Ok(lists);
        }
        let lists = from.lists().await?;
        let mut memory = self.lock();
        if lists.whole && memory.changes == asked {
            memory.owned = Some((tokio::time::Instant::now(), lists.clone()));
        }
        Ok(lists)
    }

    /// The library changed: what shows it is read again.
    pub fn library_changed(&self) {
        let old = [MusicPage::LIKED, MusicPage::LIBRARY, MusicPage::ADD_TO];
        let mut memory = self.lock();
        memory.changes += 1;
        memory.owned = None;
        memory.pages.drop_if(|uri| old.contains(&uri));
        memory.lists.drop_if(|uri| old.contains(&uri));
    }

    /// This playlist changed.
    pub fn list_changed(&self, uri: &str) {
        self.library_changed();
        let mut memory = self.lock();
        memory.pages.drop_if(|kept| kept == uri);
        memory.lists.drop_if(|kept| kept == uri);
    }

    /// Something went into the library or out of it: its own page says so.
    pub fn saved(&self, uri: &str, on: bool) {
        self.library_changed();
        let mut memory = self.lock();
        let pages = memory.pages.values_mut().map(|seen| &mut seen.page);
        for page in pages.filter(|page| page.uri == uri) {
            page.saved = Some(on);
        }
        if let Some(rows) = memory.lists.get(uri).cloned() {
            let mut rows = Rows::clone(&rows);
            rows.head.saved = Some(on);
            memory.lists.put(uri, Arc::new(rows));
        }
    }

    /// Puts the signs on the songs of a page: whether they are liked, as far as is known.
    pub fn sign(&self, page: &mut MusicPage, likes: &Likes) {
        let memory = self.lock();
        let liked = page.uri == MusicPage::LIKED;
        let items = page.sections.iter_mut().flat_map(|s| &mut s.items);
        let songs: Vec<_> = items.filter(|i| i.kind == MusicKind::Track).collect();
        let known = songs.iter().map(|song| {
            let known = memory.names.get(&song.uri);
            Release {
                uri: &song.uri,
                others: known.map_or(&[], |known| known.others.as_slice()),
                isrc: known.and_then(|known| known.isrc.as_deref()),
                known: known.is_some(),
            }
        });
        let shown = likes.shown_all(&known.collect::<Vec<_>>());
        for (song, shown) in songs.into_iter().zip(shown) {
            // What is on this page is liked, whatever else is known.
            song.saved = shown.or(liked.then_some(true));
        }
    }

    /// A list was started from the car.
    pub fn started(&self, uri: &str) {
        if is_list(uri) {
            let mut memory = self.lock();
            let item = memory.shown(uri);
            memory.play(uri, item);
        }
    }

    /// A song plays, no matter who started it: the list it is from was heard, or its album
    /// without one.
    pub fn heard(&self, now: &NowPlaying) {
        if !now.playing || now.origin == Some(MusicOrigin::Similar) {
            return;
        }
        let list = now.context_uri.as_deref().filter(|uri| is_list(uri));
        let Some(uri) = list.or(now.album_uri.as_deref()) else {
            return;
        };
        let mut memory = self.lock();
        if memory.heard.front().is_some_and(|h| h.uri == uri) {
            memory.play(uri, None);
            return;
        }
        let mut item = memory.shown(uri);
        if item.is_none()
            && list.is_none()
            && let (Some((kind, _)), Some(title)) = (plain_uri(uri), &now.album)
        {
            item = Some(MusicItem {
                kind,
                uri: uri.into(),
                title: title.clone(),
                subtitle: now.artist.clone(),
                image_url: now.image_url.clone(),
                artist_uri: now.artist_uri.clone(),
                ..MusicItem::default()
            });
        }
        memory.play(uri, item);
    }

    /// What was heard and has no name yet.
    pub(super) fn nameless(&self) -> Vec<String> {
        let memory = self.lock();
        let heard = memory.heard.iter().filter(|h| h.item.is_none());
        heard.map(|h| h.uri.clone()).collect()
    }

    pub(super) fn heard_something(&self) -> bool {
        !self.lock().heard.is_empty()
    }

    pub(super) fn playlists_added(&self, newest: Vec<String>) {
        self.lock().newest = newest;
    }

    pub(super) fn name(&self, items: &[MusicItem]) {
        let mut memory = self.lock();
        for heard in memory.heard.iter_mut().filter(|h| h.item.is_none()) {
            heard.item = items.iter().find(|i| i.uri == heard.uri).cloned();
        }
    }

    /// The library, for its names. An old one is good enough when no other comes in time.
    pub(crate) async fn library(&self, from: &dyn Catalog, limit: Duration) -> Option<MusicPage> {
        /// So old it may be without a question.
        const GOOD: Duration = Duration::from_secs(5 * 60);
        let old = {
            let mut memory = self.lock();
            memory.of(&from.account());
            let seen = memory.pages.get(MusicPage::LIBRARY);
            seen.map(|seen| (seen.at.elapsed(), seen.page.clone()))
        };
        match old {
            Some((age, page)) if age < GOOD => Some(page),
            old => match self.build(from, MusicPage::LIBRARY, limit).await {
                Ok(page) if !page.incomplete || old.is_none() => Some(page),
                _ => old.map(|(_, page)| page),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_used_are_kept() {
        let mut kept = Kept::new(2, Duration::from_secs(60));
        kept.put("a", 1);
        kept.put("b", 2);
        assert_eq!(kept.get("a"), Some(&1));
        kept.put("c", 3);
        assert_eq!(kept.get("b"), None);
        assert_eq!(kept.get("a"), Some(&1));
        let mut old = Kept::new(2, Duration::ZERO);
        old.put("a", 1);
        assert_eq!(old.get("a"), None);
    }
}
