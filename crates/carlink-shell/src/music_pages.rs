//! The pages of the music screen as the daemon sent them: which are known, which are on
//! their way, and what was just changed on them and is not true yet.
//!
//! A long list comes in parts, which are joined here. A page with gaps does not take the
//! place of a fuller one, and an old page stays until the new one is there. What comes
//! next is different: there the newest answer always counts.
//!
//! What did not come is asked for again by itself while the page is on the screen; see
//! [`crate::again`].

use std::sync::Arc;

use carlink_core::ServiceError;
use carlink_core::apps::{MusicItem, MusicPage, MusicSection};
use carlink_core::ipc::MusicCommand;
use carlink_core::music::{MusicOrigin, MusicSort, PageRequest};

use crate::again::Again;
use crate::wish::HOLD_MS;

/// Most pages kept.
const MAX_PAGES: usize = 24;
/// A page with gaps is asked for again this often. Some of them never have all their parts.
const GAP_TRIES: usize = 4;
/// An answer that is not there after this time is lost, ms.
const LOST_MS: u64 = 20_000;

/// Which list, in which order, with which words in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageKey {
    /// The address of the page.
    pub uri: String,
    /// The order that was asked for.
    pub sort: MusicSort,
    /// Only what has these words.
    pub find: String,
}

impl PageKey {
    /// The page as it is.
    pub fn of(uri: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            ..Self::default()
        }
    }

    fn asked(request: &PageRequest) -> Self {
        Self {
            uri: request.uri.clone(),
            sort: request.sort,
            find: request.find.clone(),
        }
    }

    /// The request for it from its beginning.
    pub(crate) fn request(&self) -> PageRequest {
        PageRequest {
            uri: self.uri.clone(),
            sort: self.sort,
            find: self.find.clone(),
            ..PageRequest::default()
        }
    }
}

/// A page, or why there is none.
type Answer = Result<Arc<MusicPage>, String>;

#[derive(Debug, Clone, PartialEq)]
struct Known {
    key: PageKey,
    page: Answer,
    /// Parts of the list that are here.
    parts: u32,
    /// The next one did not come.
    cut: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Asked {
    id: u64,
    request: PageRequest,
    at_ms: u64,
}

/// A page, or the next part of it, that did not come or came with gaps.
#[derive(Debug, Clone, PartialEq)]
struct Missing {
    key: PageKey,
    part: bool,
    again: Again,
    /// It came with gaps.
    gaps: bool,
    /// It is being asked for by itself: what is shown stays until the answer is there.
    quiet: bool,
}

impl Missing {
    fn is(&self, key: &PageKey, part: bool) -> bool {
        self.part == part && self.key == *key
    }
}

/// What was just tapped on a page and is not told yet.
#[derive(Debug, Clone, PartialEq)]
enum Wish {
    Saved {
        uri: String,
        on: bool,
    },
    EmptyQueue,
    OutOfQueue {
        uid: String,
    },
    Moved {
        uid: String,
        before: Option<String>,
    },
    OutOfList {
        list: String,
        uri: String,
        uid: Option<String>,
    },
}

impl Wish {
    fn is_about(&self, page: &str) -> bool {
        match self {
            Self::Saved { .. } => false,
            Self::OutOfList { list, .. } => list == page,
            _ => page == MusicPage::QUEUE,
        }
    }

    /// The commands that make it true.
    fn fails_with(&self, command: &str) -> bool {
        match self {
            Self::Saved { .. } => command == "music.set_saved",
            Self::OutOfList { .. } => command == "music.remove_from_playlist",
            _ => [
                "music.remove_queued",
                "music.move_queued",
                "music.clear_queue",
            ]
            .contains(&command),
        }
    }
}

/// See the module.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct MusicPages {
    known: Vec<Known>,
    asked: Vec<Asked>,
    /// Pages from a memory, to be asked for anew.
    old: Vec<PageKey>,
    missing: Vec<Missing>,
    wishes: Vec<(Wish, u64)>,
}

/// The songs of a list, or whatever else is on a page.
fn count(page: &MusicPage) -> usize {
    page.sections.iter().map(|s| s.items.len()).sum()
}

fn items(page: &MusicPage) -> impl Iterator<Item = &MusicItem> {
    page.sections.iter().flat_map(|s| &s.items)
}

/// Gives songs that came without their names what an older page knew of them.
fn keep_names(page: &mut MusicPage, old: &MusicPage) {
    for item in page.sections.iter_mut().flat_map(|s| &mut s.items) {
        let same = |old: &&MusicItem| old.uri == item.uri && old.subtitle.is_some();
        if item.subtitle.is_none()
            && let Some(old) = items(old).find(same)
        {
            *item = MusicItem {
                uid: item.uid.take(),
                saved: item.saved.or(old.saved),
                ..old.clone()
            };
        }
    }
}

/// A reason as the start of a sentence.
fn capital(text: &str) -> String {
    let mut chars = text.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl MusicPages {
    fn at(&self, key: &PageKey) -> Option<&Known> {
        self.known.iter().find(|k| k.key == *key)
    }

    /// The page, or why there is none; `None` while it is not known.
    pub(crate) fn get(&self, key: &PageKey) -> Option<&Answer> {
        self.at(key).map(|k| &k.page)
    }

    /// The newest page of this address in any order. Its head is the same in all of them.
    pub(crate) fn any(&self, uri: &str) -> Option<&Arc<MusicPage>> {
        let mut same = self.known.iter().rev().filter(|k| k.key.uri == uri);
        same.find_map(|k| k.page.as_ref().ok())
    }

    /// The newest that is known of something that stands on a page.
    pub(crate) fn item(&self, uri: &str) -> Option<&MusicItem> {
        let mut pages = self.known.iter().rev().filter_map(|k| k.page.as_ref().ok());
        pages.find_map(|page| items(page).find(|item| item.uri == uri))
    }

    /// It was asked for no longer than `wait_ms` ago, from its beginning.
    pub(crate) fn pending(&self, key: &PageKey, now_ms: u64, wait_ms: u64) -> bool {
        self.asked.iter().any(|asked| {
            asked.request.from == 0
                && PageKey::asked(&asked.request) == *key
                && now_ms.saturating_sub(asked.at_ms) < wait_ms
        })
    }

    /// Notes a request.
    pub(crate) fn expect(&mut self, id: u64, request: &PageRequest, now_ms: u64) {
        let key = PageKey::asked(request);
        let part = request.from > 0;
        self.asked
            .retain(|a| PageKey::asked(&a.request) != key || (a.request.from > 0) != part);
        self.asked.push(Asked {
            id,
            request: request.clone(),
            at_ms: now_ms,
        });
        let quiet = self.missing.iter_mut().find(|m| m.is(&key, part));
        if quiet.is_some_and(|m| std::mem::take(&mut m.quiet)) {
            return;
        }
        self.missing.retain(|m| m.key != key || (part && !m.part));
        // An error is no reason to show it again while the next answer is due.
        self.known.retain(|k| k.key != key || k.page.is_ok());
        if let Some(known) = self.known.iter_mut().find(|k| k.key == key) {
            known.cut = false;
        }
    }

    /// The daemon that was asked is gone.
    pub(crate) fn forget_asked(&mut self) {
        self.asked.clear();
        self.wishes.clear();
        self.came_back();
    }

    /// Drops a page, so that it is loading again.
    pub(crate) fn forget(&mut self, uri: &str) {
        self.known.retain(|k| k.key.uri != uri);
        self.missing.retain(|m| m.key.uri != uri);
    }

    /// Takes in an answer.
    pub(crate) fn answer(
        &mut self,
        id: u64,
        result: Result<Box<MusicPage>, ServiceError>,
        now_ms: u64,
    ) {
        let Some(at) = self.asked.iter().position(|a| a.id == id) else {
            return;
        };
        let Asked { request, at_ms, .. } = self.asked.remove(at);
        let key = PageKey::asked(&request);
        if request.from > 0 {
            return self.join(&key, request.from, result, now_ms);
        }
        let mut page = match result {
            Ok(page) => *page,
            Err(error) => {
                self.did_not_come(&key, false, &error, now_ms);
                // An old page is better than none.
                if !matches!(self.get(&key), Some(Ok(_))) {
                    self.put(key, Err(capital(error.message())), 0);
                }
                return;
            }
        };
        // What was tapped before the question was asked is in the answer.
        self.wishes
            .retain(|(wish, since)| *since > at_ms || !wish.is_about(&key.uri));
        self.note_gaps(&key, page.incomplete, now_ms);
        if page.stale && !request.fresh && !self.old.contains(&key) {
            self.old.push(key.clone());
        }
        let mut parts = 1;
        if let Some(Known {
            page: Ok(have),
            parts: there,
            ..
        }) = self.at(&key)
        {
            let fuller = !have.incomplete || count(have) > count(&page);
            if page.incomplete && key.uri == MusicPage::QUEUE {
                // The songs before it are over: only the names are taken from there.
                keep_names(&mut page, have);
            } else if page.incomplete && fuller {
                return;
            }
            // The parts behind an unchanged beginning still hold.
            let first = count(&page);
            let same = |(a, b): (&MusicItem, &MusicItem)| a.uri == b.uri && a.uid == b.uid;
            if *there > 1
                && page.total == have.total
                && first > 0
                && first < count(have)
                && items(&page).zip(items(have)).all(same)
            {
                parts = *there;
                let mut sections = have.sections.clone();
                let new = page.sections.into_iter().flat_map(|s| s.items);
                let old = sections.iter_mut().flat_map(|s| &mut s.items);
                old.zip(new).for_each(|(old, new)| *old = new);
                page.sections = sections;
            }
        }
        self.put(key, Ok(Arc::new(page)), parts);
    }

    fn put(&mut self, key: PageKey, page: Answer, parts: u32) {
        // Of the searches in a list only the last one is kept.
        self.known
            .retain(|k| k.key != key && (key.find.is_empty() || !is_search_in(&k.key, &key.uri)));
        if self.known.len() >= MAX_PAGES {
            drop(self.known.remove(0));
        }
        self.known.push(Known {
            key,
            page,
            parts,
            cut: false,
        });
    }

    /// Puts a part of a list behind what is there.
    fn join(
        &mut self,
        key: &PageKey,
        from: u32,
        result: Result<Box<MusicPage>, ServiceError>,
        now_ms: u64,
    ) {
        match &result {
            Ok(_) => self.missing.retain(|m| !m.is(key, true)),
            Err(error) => self.did_not_come(key, true, error, now_ms),
        }
        let Some(known) = self.known.iter_mut().find(|k| k.key == *key) else {
            return;
        };
        let part = match result {
            Ok(part) if count(&part) > 0 => part,
            _ => {
                known.cut = true;
                return;
            }
        };
        known.cut = false;
        let Ok(page) = &mut known.page else { return };
        if from != known.parts * MusicPage::PART as u32 {
            return;
        }
        known.parts += 1;
        let page = Arc::make_mut(page);
        page.total = part.total.or(page.total);
        for section in part.sections {
            match page
                .sections
                .last_mut()
                .filter(|s| s.title == section.title)
            {
                Some(last) => last.items.extend(section.items),
                None => page.sections.push(section),
            }
        }
    }

    /// How many songs of the list are still to come, and where the next part begins.
    pub(crate) fn rest(&self, key: &PageKey) -> Option<(u32, u32)> {
        let known = self.at(key)?;
        let total = known.page.as_ref().ok()?.total?;
        let next = known.parts * MusicPage::PART as u32;
        (total > next).then(|| (total - next, next))
    }

    /// The next part did not come.
    pub(crate) fn is_cut(&self, key: &PageKey) -> bool {
        self.at(key).is_some_and(|k| k.cut)
    }

    /// Whether the next part should be asked for: it is not on its way, and did not fail.
    pub(crate) fn wants_part(&self, key: &PageKey, now_ms: u64) -> Option<PageRequest> {
        let (_, from) = self.rest(key)?;
        let there = self.asked.iter().any(|a| {
            a.request.from > 0
                && PageKey::asked(&a.request) == *key
                && now_ms.saturating_sub(a.at_ms) < LOST_MS
        });
        (!there && !self.is_cut(key)).then(|| PageRequest {
            from,
            ..key.request()
        })
    }

    /// The page or its next part that did not come, noted when it is not yet.
    fn missing(&mut self, key: &PageKey, part: bool) -> &mut Missing {
        let at = self.missing.iter().position(|m| m.is(key, part));
        let at = at.unwrap_or_else(|| {
            if self.missing.len() >= MAX_PAGES {
                drop(self.missing.remove(0));
            }
            self.missing.push(Missing {
                key: key.clone(),
                part,
                again: Again::default(),
                gaps: false,
                quiet: false,
            });
            self.missing.len() - 1
        });
        &mut self.missing[at]
    }

    fn did_not_come(&mut self, key: &PageKey, part: bool, error: &ServiceError, now_ms: u64) {
        if !error.is_retryable() {
            return self.missing.retain(|m| !m.is(key, part));
        }
        let missing = self.missing(key, part);
        missing.gaps = false;
        missing.again.after_a_pause(now_ms);
    }

    fn note_gaps(&mut self, key: &PageKey, incomplete: bool, now_ms: u64) {
        if !incomplete {
            return self.missing.retain(|m| !m.is(key, false));
        }
        let missing = self.missing(key, false);
        if !std::mem::replace(&mut missing.gaps, true) {
            missing.again = Again::default();
        }
        if missing.again.failures() < GAP_TRIES {
            missing.again.after_a_pause(now_ms);
        }
    }

    /// Spotify or the internet is there again: what did not come may come now.
    pub(crate) fn came_back(&mut self) {
        let mut missing = std::mem::take(&mut self.missing);
        missing.retain_mut(|m| {
            let mut asked = self.asked.iter().map(|a| &a.request);
            let on_its_way = asked.any(|r| m.is(&PageKey::asked(r), r.from > 0));
            let known = self.known.iter().position(|k| k.key == m.key);
            match known {
                // The list asks for it when it is needed.
                Some(at) if m.part && !on_its_way => {
                    self.known[at].cut = false;
                    return false;
                }
                // In place of the reason it is loading again.
                Some(at) if !m.part && self.known[at].page.is_err() => {
                    drop(self.known.remove(at));
                }
                Some(_) if !on_its_way => m.again.at_once(),
                _ => {}
            }
            m.again.came_back();
            true
        });
        self.missing = missing;
    }

    /// What has to be asked for now for the page that is shown: an old one anew, and what
    /// did not come, had gaps or was never asked for. Says so once.
    pub(crate) fn take_due(&mut self, key: &PageKey, now_ms: u64) -> Option<PageRequest> {
        let whole = |fresh| PageRequest {
            fresh,
            ..key.request()
        };
        let old = self.old.len();
        self.old.retain(|k| k != key);
        if self.old.len() < old {
            return Some(whole(true));
        }
        let there = self.at(key).map(|k| k.page.is_ok());
        match self.asked_at(key) {
            None if there.is_none() => return Some(whole(false)),
            Some(at) if now_ms.saturating_sub(at) >= LOST_MS => {
                let again = &mut self.missing(key, false).again;
                if again.due_in(now_ms).is_none() {
                    again.after_a_pause(now_ms);
                }
            }
            _ => {}
        }
        let mut due = |part| {
            let mut mine = self.missing.iter_mut().filter(|m| m.is(key, part));
            mine.find_map(|m| m.again.take_due(now_ms).map(|_| m.quiet = true))
        };
        if due(false).is_some() {
            return Some(whole(there == Some(true)));
        }
        due(true)?;
        let part = self.rest(key).filter(|_| self.is_cut(key));
        if part.is_none() {
            self.missing.retain(|m| !m.is(key, true));
        }
        part.map(|(_, from)| PageRequest {
            from,
            ..key.request()
        })
    }

    /// When the page was asked for from its beginning, while there is no answer.
    fn asked_at(&self, key: &PageKey) -> Option<u64> {
        let whole = |a: &&Asked| a.request.from == 0 && PageKey::asked(&a.request) == *key;
        self.asked.iter().find(whole).map(|a| a.at_ms)
    }

    /// How long until [`Self::take_due`] has something for this page, ms.
    pub(crate) fn due_in(&self, key: &PageKey, now_ms: u64) -> Option<u64> {
        let mine = self.missing.iter().filter(|m| m.key == *key);
        let next = mine.filter_map(|m| m.again.due_in(now_ms));
        let lost = self.asked_at(key).map(|at| at + LOST_MS);
        let lost = lost.filter(|at| *at > now_ms).map(|at| at - now_ms);
        next.chain(lost).min()
    }

    /// Something went into the library or out of it: every page and row with it says so.
    pub(crate) fn on_saved(&mut self, uri: &str, saved: Option<bool>) {
        self.wishes
            .retain(|(wish, _)| !matches!(wish, Wish::Saved { uri: u, .. } if u == uri));
        for page in self.known.iter_mut().filter_map(|k| k.page.as_mut().ok()) {
            if page.uri != uri && !items(page).any(|item| item.uri == uri) {
                continue;
            }
            let page = Arc::make_mut(page);
            if page.uri == uri {
                page.saved = saved;
            }
            for item in page.sections.iter_mut().flat_map(|s| &mut s.items) {
                if item.uri == uri {
                    item.saved = saved;
                }
            }
        }
    }

    /// Gives everything on the pages this name.
    #[cfg(test)]
    pub(crate) fn rename_all(&mut self, name: &str) {
        for page in self.known.iter_mut().filter_map(|k| k.page.as_mut().ok()) {
            let page = Arc::make_mut(page);
            page.title = name.to_owned();
            page.subtitle = page.subtitle.as_ref().map(|_| name.to_owned());
            for section in &mut page.sections {
                if !section.title.is_empty() && section.origin.is_some() {
                    section.title = name.to_owned();
                }
                for item in &mut section.items {
                    item.title = name.to_owned();
                    item.subtitle = item.subtitle.as_ref().map(|_| name.to_owned());
                }
            }
        }
    }

    // ---- What was just tapped ----

    /// Takes in a command that changes something on a page.
    pub(crate) fn note(&mut self, command: &MusicCommand, now_ms: u64) {
        let wish = match command.clone() {
            MusicCommand::SetSaved { uri, on } => {
                self.wishes
                    .retain(|(wish, _)| !matches!(wish, Wish::Saved { uri: u, .. } if *u == uri));
                Wish::Saved { uri, on }
            }
            MusicCommand::ClearQueue => Wish::EmptyQueue,
            MusicCommand::QueueAgain { .. } => {
                self.wishes.retain(|(wish, _)| *wish != Wish::EmptyQueue);
                return;
            }
            MusicCommand::RemoveQueued { uid } => Wish::OutOfQueue { uid },
            MusicCommand::MoveQueued { uid, before } => Wish::Moved { uid, before },
            MusicCommand::RemoveFromPlaylist { playlist, uri, uid } => Wish::OutOfList {
                list: playlist,
                uri,
                uid,
            },
            _ => return,
        };
        self.wishes.push((wish, now_ms));
    }

    /// A command did not work: what it should have done is not shown any more.
    pub(crate) fn failed(&mut self, command: &str) {
        self.wishes.retain(|(wish, _)| !wish.fails_with(command));
    }

    /// Ends the wishes that nothing was heard of.
    pub(crate) fn prune(&mut self, now_ms: u64) {
        self.wishes
            .retain(|(_, since)| now_ms.saturating_sub(*since) < HOLD_MS);
    }

    /// How long the next wish has, ms.
    pub(crate) fn wait(&self, now_ms: u64) -> Option<u64> {
        let next = self.wishes.iter().map(|(_, since)| since + HOLD_MS).min()?;
        Some(next.saturating_sub(now_ms).max(1))
    }

    /// Whether it is in the library, as it was told or just tapped.
    pub(crate) fn saved(&self, uri: &str, told: Option<bool>) -> Option<bool> {
        let mut wishes = self.wishes.iter().rev();
        let tapped = wishes.find_map(|(wish, _)| match wish {
            Wish::Saved { uri: u, on } if u == uri => Some(*on),
            _ => None,
        });
        tapped.or(told)
    }

    /// The page with what was just tapped on it.
    pub(crate) fn wished(&self, page: &Arc<MusicPage>) -> Arc<MusicPage> {
        let mut shown = page.clone();
        for (wish, _) in self.wishes.iter().filter(|(w, _)| w.is_about(&page.uri)) {
            apply(Arc::make_mut(&mut shown), wish);
        }
        shown
    }
}

fn is_search_in(key: &PageKey, uri: &str) -> bool {
    key.uri == uri && !key.find.is_empty()
}

fn apply(page: &mut MusicPage, wish: &Wish) {
    let is_queue = |s: &&mut MusicSection| s.origin == Some(MusicOrigin::Queue);
    let is = |item: &MusicItem, uid: &str| item.uid.as_deref() == Some(uid);
    let queue = page.sections.iter_mut().find(is_queue);
    match wish {
        Wish::Saved { .. } => {}
        Wish::OutOfList { uri, uid, .. } => {
            let mut left = 1;
            for section in &mut page.sections {
                section.items.retain(|item| {
                    let gone = left > 0 && item.uri == *uri && item.uid == *uid;
                    left -= usize::from(gone);
                    !gone
                });
            }
        }
        Wish::EmptyQueue => {
            queue.into_iter().for_each(|queue| queue.items.clear());
        }
        Wish::OutOfQueue { uid } => {
            let queue = queue.into_iter();
            queue.for_each(|queue| queue.items.retain(|item| !is(item, uid)));
        }
        Wish::Moved { uid, before } => {
            let Some(queue) = queue else { return };
            let Some(from) = queue.items.iter().position(|item| is(item, uid)) else {
                return;
            };
            let song = queue.items.remove(from);
            let before = before.as_deref();
            let to = before.and_then(|uid| queue.items.iter().position(|item| is(item, uid)));
            queue.items.insert(to.unwrap_or(queue.items.len()), song);
        }
    }
    page.sections.retain(|section| !section.items.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "spotify:playlist:made-up";

    fn songs(from: usize, count: usize) -> Vec<MusicItem> {
        (from..from + count)
            .map(|n| MusicItem {
                uri: format!("spotify:track:{n}"),
                uid: Some(format!("u{n}")),
                ..MusicItem::default()
            })
            .collect()
    }

    fn page(uri: &str, items: Vec<MusicItem>, total: u32) -> MusicPage {
        MusicPage {
            uri: uri.into(),
            total: Some(total),
            sections: vec![MusicSection {
                items,
                ..MusicSection::default()
            }],
            ..MusicPage::default()
        }
    }

    fn told(pages: &mut MusicPages, request: &PageRequest, page: MusicPage, now_ms: u64) {
        pages.expect(1, request, now_ms);
        pages.answer(1, Ok(Box::new(page)), now_ms);
    }

    fn uids(page: &MusicPage) -> Vec<&str> {
        items(page).filter_map(|i| i.uid.as_deref()).collect()
    }

    #[test]
    fn the_parts_of_a_long_list_are_joined_and_a_lost_one_is_said() {
        let (mut pages, key) = (MusicPages::default(), PageKey::of(LIST));
        told(
            &mut pages,
            &key.request(),
            page(LIST, songs(0, 200), 450),
            0,
        );
        assert_eq!(pages.rest(&key), Some((250, 200)));
        let part = pages.wants_part(&key, 0).expect("a part");
        assert_eq!(part.from, 200);
        pages.expect(2, &part, 0);
        assert_eq!(pages.wants_part(&key, 100), None, "it is on its way");
        assert!(!pages.pending(&key, 100, 1_000), "the page itself is there");
        pages.answer(2, Err(ServiceError::unavailable("no internet")), 100);
        assert!(pages.is_cut(&key) && pages.wants_part(&key, 100).is_none());
        assert_eq!(count(pages.get(&key).unwrap().as_ref().unwrap()), 200);
        // Asked for again by hand.
        pages.expect(3, &part, 200);
        assert!(!pages.is_cut(&key));
        pages.answer(3, Ok(Box::new(page(LIST, songs(200, 200), 450))), 300);
        assert_eq!(pages.rest(&key), Some((50, 400)));
        // The same part twice counts once.
        pages.expect(4, &part, 300);
        pages.answer(4, Ok(Box::new(page(LIST, songs(200, 200), 450))), 300);
        assert_eq!(count(pages.get(&key).unwrap().as_ref().unwrap()), 400);

        // Another order is another list.
        let sorted = PageKey {
            sort: MusicSort::Title,
            ..key.clone()
        };
        assert_eq!(pages.get(&sorted), None);
        assert!(pages.any(LIST).is_some());

        // A newer beginning keeps the rest while it is the same, and else drops it.
        told(
            &mut pages,
            &key.request(),
            page(LIST, songs(0, 200), 450),
            400,
        );
        assert_eq!(count(pages.get(&key).unwrap().as_ref().unwrap()), 400);
        told(
            &mut pages,
            &key.request(),
            page(LIST, songs(1, 200), 449),
            500,
        );
        assert_eq!(count(pages.get(&key).unwrap().as_ref().unwrap()), 200);
        assert_eq!(pages.rest(&key), Some((249, 200)));
    }

    #[test]
    fn a_page_with_gaps_takes_no_fuller_ones_place_and_is_asked_for_again() {
        let (mut pages, key) = (MusicPages::default(), PageKey::of(LIST));
        told(&mut pages, &key.request(), page(LIST, songs(0, 9), 9), 0);
        let gaps = |n| MusicPage {
            incomplete: true,
            ..page(LIST, songs(0, n), 9)
        };
        told(&mut pages, &key.request(), gaps(4), 1_000);
        assert_eq!(count(pages.get(&key).unwrap().as_ref().unwrap()), 9);
        // Some never have all their parts: a few times, and always later.
        let mut now = 1_000;
        for pause in [5_000, 15_000, 30_000, 60_000] {
            assert_eq!(pages.take_due(&key, now + pause - 1), None);
            assert_eq!(pages.due_in(&key, now), Some(pause));
            now += pause;
            let request = pages.take_due(&key, now).expect("asked for again");
            assert!(request.fresh && request.from == 0);
            assert_eq!(pages.take_due(&key, now), None, "once");
            told(&mut pages, &request, gaps(3), now);
        }
        assert_eq!(pages.take_due(&key, 9_000_000), None);
        assert_eq!(pages.due_in(&key, now), None);
        pages.came_back();
        assert!(pages.take_due(&key, now).is_some(), "now it may have them");
        told(&mut pages, &key.request(), gaps(3), now);
        // One that is whole ends it, and the next gap counts anew.
        told(&mut pages, &key.request(), page(LIST, songs(0, 9), 9), now);
        assert_eq!(pages.due_in(&key, now), None);
        told(&mut pages, &key.request(), gaps(3), now);
        assert_eq!(pages.due_in(&key, now), Some(5_000));

        // Of two with gaps the fuller one stays.
        pages.forget(LIST);
        told(&mut pages, &key.request(), gaps(4), 70_000);
        told(&mut pages, &key.request(), gaps(2), 71_000);
        assert_eq!(count(pages.get(&key).unwrap().as_ref().unwrap()), 4);
        told(&mut pages, &key.request(), gaps(6), 72_000);
        assert_eq!(count(pages.get(&key).unwrap().as_ref().unwrap()), 6);
    }

    #[test]
    fn of_what_comes_next_the_newest_answer_counts_also_with_gaps() {
        let (mut pages, key) = (MusicPages::default(), PageKey::of(MusicPage::QUEUE));
        let named = |mut item: MusicItem| {
            item.title = format!("Name of {}", item.uri);
            item.subtitle = Some("Sample Band".into());
            item
        };
        let first = songs(0, 3).into_iter().map(named).collect();
        told(&mut pages, &key.request(), page(&key.uri, first, 3), 0);
        // One song on, and without a connection the names are missing.
        let mut next = MusicPage {
            incomplete: true,
            ..page(&key.uri, songs(1, 2), 2)
        };
        next.sections[0].items[1].uid = Some("another".into());
        told(&mut pages, &key.request(), next, 1_000);
        let shown = pages.get(&key).unwrap().as_ref().unwrap();
        assert_eq!(uids(shown), ["u1", "another"]);
        let names: Vec<_> = items(shown).map(|i| i.title.as_str()).collect();
        assert_eq!(
            names,
            ["Name of spotify:track:1", "Name of spotify:track:2"]
        );
        assert!(pages.take_due(&key, 6_000).is_some(), "asked for again");
    }

    #[test]
    fn an_old_page_is_asked_for_anew_once() {
        let (mut pages, key) = (MusicPages::default(), PageKey::of(LIST));
        let old = MusicPage {
            stale: true,
            ..page(LIST, songs(0, 9), 9)
        };
        told(&mut pages, &key.request(), old.clone(), 0);
        let fresh = PageRequest {
            fresh: true,
            ..key.request()
        };
        assert_eq!(pages.take_due(&key, 0), Some(fresh.clone()));
        assert_eq!(pages.take_due(&key, 0), None);
        pages.expect(2, &fresh, 0);
        assert!(pages.get(&key).is_some(), "it is shown meanwhile");
        pages.answer(2, Ok(Box::new(old)), 10);
        let nothing_newer = pages.take_due(&key, 10);
        assert_eq!(nothing_newer, None);
        pages.expect(3, &fresh, 20);
        pages.answer(3, Err(ServiceError::unavailable("no internet")), 30);
        assert!(pages.get(&key).is_some_and(Result::is_ok));
    }

    #[test]
    fn what_did_not_come_is_asked_for_again_while_it_can_pass() {
        let offline = || Err(ServiceError::unavailable("no internet"));
        let (mut pages, key) = (MusicPages::default(), PageKey::of(LIST));
        let why = |pages: &MusicPages| pages.get(&key).cloned().and_then(Result::err);
        pages.expect(1, &key.request(), 0);
        pages.answer(1, offline(), 0);
        let mut now = 0;
        for (id, pause) in [
            (2, 5_000),
            (3, 15_000),
            (4, 30_000),
            (5, 60_000),
            (6, 60_000),
        ] {
            assert_eq!(pages.take_due(&key, now + pause - 1), None);
            now += pause;
            assert_eq!(pages.take_due(&key, now), Some(key.request()));
            pages.expect(id, &key.request(), now);
            assert_eq!(pages.take_due(&key, now), None, "it is on its way");
            assert_eq!(why(&pages).as_deref(), Some("No internet"), "it stays");
            pages.answer(id, offline(), now);
        }
        // The connection is back: it is loading, and asked for once.
        pages.came_back();
        assert_eq!(pages.get(&key), None);
        assert_eq!(pages.take_due(&key, now), Some(key.request()));
        pages.expect(7, &key.request(), now);
        pages.came_back();
        assert_eq!(pages.take_due(&key, now), None, "it is on its way");
        pages.answer(7, offline(), now);
        assert_eq!(pages.due_in(&key, now), Some(5_000), "from the first pause");

        // An old page stays, and is asked for again too.
        let old = page(LIST, songs(0, 9), 9);
        told(&mut pages, &key.request(), old, now);
        assert_eq!(pages.due_in(&key, now), None);
        pages.expect(8, &key.request(), now);
        pages.answer(8, offline(), now);
        assert!(pages.get(&key).is_some_and(Result::is_ok));
        let again = pages.take_due(&key, now + 5_000).expect("again");
        assert!(again.fresh);

        // This will be the same the next time.
        pages.forget(LIST);
        pages.expect(9, &key.request(), now);
        pages.answer(9, Err(ServiceError::denied("needs Premium")), now);
        pages.came_back();
        assert_eq!(pages.take_due(&key, u64::MAX), None);
        assert_eq!(why(&pages).as_deref(), Some("Needs Premium"));
    }

    #[test]
    fn an_answer_that_never_comes_is_not_waited_for() {
        let (mut pages, key) = (MusicPages::default(), PageKey::of(LIST));
        assert_eq!(pages.take_due(&key, 0), Some(key.request()), "never asked");
        pages.expect(1, &key.request(), 0);
        assert_eq!(pages.take_due(&key, LOST_MS - 1), None);
        assert_eq!(pages.due_in(&key, 0), Some(LOST_MS));
        assert_eq!(pages.take_due(&key, LOST_MS), None);
        assert_eq!(pages.due_in(&key, LOST_MS), Some(5_000));
        // It is only late: it still counts.
        let mut late = pages.clone();
        late.answer(1, Ok(Box::new(page(LIST, songs(0, 9), 9))), LOST_MS);
        assert!(late.get(&key).is_some() && late.due_in(&key, LOST_MS).is_none());
        let again = pages.take_due(&key, LOST_MS + 5_000);
        assert_eq!(again, Some(key.request()));
        pages.expect(2, &key.request(), LOST_MS + 5_000);
        assert_eq!(pages.take_due(&key, LOST_MS + 6_000), None);
    }

    #[test]
    fn a_part_that_did_not_come_is_asked_for_again() {
        let offline = || Err(ServiceError::unavailable("no internet"));
        let (mut pages, key) = (MusicPages::default(), PageKey::of(LIST));
        let first = page(LIST, songs(0, 200), 450);
        told(&mut pages, &key.request(), first, 0);
        let part = pages.wants_part(&key, 0).expect("a part");
        pages.expect(2, &part, 0);
        pages.answer(2, offline(), 0);
        assert_eq!(pages.take_due(&key, 4_999), None);
        assert_eq!(pages.take_due(&key, 5_000), Some(part.clone()));
        pages.expect(3, &part, 5_000);
        // The foot of the list stays, and nobody else asks for it.
        assert!(pages.is_cut(&key) && pages.wants_part(&key, 5_000).is_none());
        pages.answer(3, offline(), 5_000);
        assert_eq!(pages.due_in(&key, 5_000), Some(15_000));
        // The connection is back: the list asks when it needs it.
        pages.came_back();
        assert!(!pages.is_cut(&key) && pages.take_due(&key, 5_000).is_none());
        assert_eq!(pages.wants_part(&key, 5_000), Some(part.clone()));
        pages.expect(4, &part, 5_000);
        pages.answer(4, Ok(Box::new(page(LIST, songs(200, 200), 450))), 5_000);
        assert_eq!(pages.rest(&key), Some((50, 400)));
        assert_eq!(pages.due_in(&key, 5_000), None);
        // One that came with nothing is no failure of the connection.
        let last = pages.wants_part(&key, 5_000).expect("a part");
        pages.expect(5, &last, 5_000);
        pages.answer(5, Ok(Box::new(page(LIST, Vec::new(), 450))), 5_000);
        assert!(pages.is_cut(&key) && pages.due_in(&key, 5_000).is_none());
    }

    #[test]
    fn what_was_tapped_shows_until_the_answer_a_failure_or_four_seconds() {
        let mut queue = page(MusicPage::QUEUE, songs(0, 3), 3);
        queue.sections[0].origin = Some(MusicOrigin::Queue);
        let queue = Arc::new(queue);
        let seen = |pages: &MusicPages| {
            let page = pages.wished(&queue);
            uids(&page).join(" ")
        };
        let moved = |uid: &str, before: Option<&str>| MusicCommand::MoveQueued {
            uid: uid.into(),
            before: before.map(str::to_owned),
        };
        let mut pages = MusicPages::default();
        pages.note(&moved("u2", Some("u0")), 100);
        assert_eq!(seen(&pages), "u2 u0 u1");
        pages.note(&moved("u2", None), 100);
        assert_eq!(seen(&pages), "u0 u1 u2");
        pages.note(&MusicCommand::RemoveQueued { uid: "u1".into() }, 200);
        assert_eq!(seen(&pages), "u0 u2");
        pages.note(&MusicCommand::ClearQueue, 300);
        assert_eq!(seen(&pages), "");
        pages.failed("music.set_saved");
        assert_eq!(seen(&pages), "", "that was another one");
        pages.failed("music.clear_queue");
        assert_eq!(seen(&pages), "u0 u1 u2");
        pages.note(&MusicCommand::ClearQueue, 300);
        pages.note(&MusicCommand::QueueAgain { uris: Vec::new() }, 350);
        assert_eq!(seen(&pages), "u0 u1 u2", "taken back");

        pages.note(&MusicCommand::RemoveQueued { uid: "u1".into() }, 400);
        // Asked before the tap: it cannot know of it.
        let request = PageRequest::of(MusicPage::QUEUE);
        told(&mut pages, &request, (*queue).clone(), 390);
        assert_eq!(seen(&pages), "u0 u2");
        pages.prune(1_400);
        assert_eq!(pages.wait(1_400), Some(3_000));
        told(&mut pages, &request, (*queue).clone(), 500);
        assert_eq!(seen(&pages), "u0 u1 u2");
        pages.note(&MusicCommand::RemoveQueued { uid: "u1".into() }, 600);
        pages.prune(600 + HOLD_MS);
        assert_eq!(pages.wait(600 + HOLD_MS), None);
        assert_eq!(seen(&pages), "u0 u1 u2");
    }

    #[test]
    fn a_saved_page_and_a_song_out_of_a_list_show_at_once() {
        let (mut pages, key) = (MusicPages::default(), PageKey::of(LIST));
        told(&mut pages, &key.request(), page(LIST, songs(0, 3), 3), 0);
        let uri = LIST.to_owned();
        pages.note(&MusicCommand::SetSaved { uri, on: true }, 0);
        assert_eq!(pages.saved(LIST, Some(false)), Some(true));
        pages.on_saved(LIST, None);
        assert_eq!(pages.saved(LIST, None), None);
        pages.note(
            &MusicCommand::RemoveFromPlaylist {
                playlist: LIST.into(),
                uri: "spotify:track:1".into(),
                uid: Some("u1".into()),
            },
            0,
        );
        let page = pages.get(&key).unwrap().clone().unwrap();
        assert_eq!(uids(&pages.wished(&page)), ["u0", "u2"]);
        pages.failed("music.remove_from_playlist");
        assert_eq!(count(&pages.wished(&page)), 3);
    }

    #[test]
    fn of_the_searches_in_a_list_only_the_last_one_is_kept() {
        let mut pages = MusicPages::default();
        let find = |words: &str| PageKey {
            find: words.into(),
            ..PageKey::of(LIST)
        };
        for key in [find(""), find("a"), find("ab")] {
            told(&mut pages, &key.request(), page(LIST, songs(0, 1), 1), 0);
        }
        assert!(pages.get(&find("a")).is_none());
        assert!(pages.get(&find("ab")).is_some() && pages.get(&find("")).is_some());
    }
}
