//! The liked songs and saved albums as Spotify told them last.
//!
//! A large library is many pages. The pages that came are kept when a read is cut short, and
//! the next one goes on after them. An answer without any content is an error: nobody may
//! take it for a library without songs.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::{ServiceError, ServiceResult};
use tokio::time::Instant;

use super::{Answer, Entry, SAVED};
use crate::spotify_pages::SavedItems;

/// The most entries that are read.
const MAX_LIBRARY: usize = 20_000;
/// How long the liked songs count as known. After that only what changed is asked for.
const LIBRARY_FRESH: Duration = Duration::from_secs(30);
/// How long they still serve when Spotify does not say what changed.
const LIBRARY_AGE: Duration = Duration::from_secs(10 * 60);
/// How often all of them are read again when Spotify cannot tell only the changes.
const LIBRARY_AGAIN: Duration = Duration::from_secs(3 * 60);
/// Longest wait for something newer while what is known still serves.
const BESIDE: Duration = Duration::from_secs(5);
/// How long the pages of a read that was cut short can be gone on with.
const PART_AGE: Duration = Duration::from_secs(30 * 60);
/// So often without an answer, the question for the changes counts as not possible.
const CHANGES_TRIES: u32 = 3;

/// Where the library comes from.
#[async_trait]
pub(super) trait Source: Send + Sync {
    /// A page of a set, the first one without a token. `None`: Spotify does not take the
    /// question.
    async fn page(&self, set: &'static str, next: &str) -> ServiceResult<Option<Answer>>;
    /// What changed in the liked songs and saved albums since a mark.
    async fn changes(&self, mark: &str) -> ServiceResult<Answer>;
}

/// Growing pauses for a question that has no answer.
#[derive(Debug, Default)]
struct Rest {
    times: u32,
    until: Option<Instant>,
}

impl Rest {
    fn failed(&mut self) {
        self.until = Some(Instant::now() + LIBRARY_FRESH * (1 << self.times.min(3)));
        self.times += 1;
    }

    fn lasts(&self) -> bool {
        self.until.is_some_and(|until| Instant::now() < until)
    }
}

/// What was read of the library.
#[derive(Debug)]
struct Library {
    /// When all of it, and when only the changes were asked for.
    read: Instant,
    asked: Instant,
    /// [`Saved::open`] when Spotify was asked last.
    open: u64,
    /// Where the next changes begin; empty when Spotify gave no mark.
    mark: String,
    changes: Rest,
    /// When each was added, and its URI. The last one first.
    entries: Vec<(i64, String)>,
    /// There are no more than these.
    whole: bool,
}

impl Library {
    /// It can serve without a question that was asked less than `limit` ago. After a change
    /// without an answer it cannot: only Spotify knows whether that came through.
    fn serves(&self, since: Instant, limit: Duration, open: u64) -> bool {
        self.open == open && since.elapsed() < limit
    }

    /// Takes in changes in their order.
    fn change(&mut self, changes: Vec<Entry>) {
        for new in changes {
            self.entries.retain(|(_, uri)| *uri != new.uri);
            if !new.gone {
                let at = self.entries.partition_point(|(at, _)| *at > new.at);
                self.entries.insert(at, (new.at, new.uri));
            }
        }
    }
}

/// A set of the library that is being read, page by page.
#[derive(Debug)]
pub(super) struct Part {
    began: Instant,
    open: u64,
    entries: Vec<(i64, String)>,
    next: String,
    /// Of the first page: what changes while the others are read comes again.
    mark: Option<String>,
    /// Changes made here in the meantime.
    changes: Vec<Entry>,
}

impl Part {
    pub(super) fn new(open: u64) -> Self {
        Self {
            began: Instant::now(),
            open,
            entries: Vec::new(),
            next: String::new(),
            mark: None,
            changes: Vec::new(),
        }
    }

    /// Reads the pages that are missing. What came stays when this fails or is dropped.
    pub(super) async fn go_on(
        &mut self,
        from: &dyn Source,
        set: &'static str,
    ) -> ServiceResult<()> {
        loop {
            let Some(answer) = from.page(set, &self.next).await? else {
                // Perhaps the token is too old.
                *self = Self::new(self.open);
                return Err(ServiceError::unavailable("Spotify refused the library"));
            };
            let again = !answer.next.is_empty() && answer.next == self.next;
            if answer.is_nothing() || again {
                return Err(ServiceError::backend("Spotify gave an empty library page"));
            }
            self.mark.get_or_insert(answer.mark);
            let there = answer.entries.into_iter().filter(|entry| !entry.gone);
            self.entries
                .extend(there.map(|entry| (entry.at, entry.uri)));
            self.next = answer.next;
            if self.next.is_empty() || self.entries.len() >= MAX_LIBRARY {
                self.entries.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
                return Ok(());
            }
        }
    }

    pub(super) fn uris(self) -> Vec<String> {
        self.entries.into_iter().map(|(_, uri)| uri).collect()
    }
}

#[derive(Debug, Default)]
struct Shelf {
    account: String,
    known: Option<Library>,
    part: Option<Part>,
    pages: Rest,
}

/// The liked songs and saved albums that were read, for one session after the other.
#[derive(Debug, Default)]
pub(crate) struct Saved {
    shelf: tokio::sync::Mutex<Shelf>,
    /// Changes of an account that Spotify took and that are not on the shelf yet. A change
    /// does not wait for a library that is being read.
    done: Mutex<Vec<(String, Entry)>>,
    /// Counts the changes that Spotify did not confirm. They may have come through.
    open: AtomicU64,
}

/// A change on its way to Spotify. Dropped without an answer, it counts as open.
pub(super) struct Sending<'a> {
    saved: &'a Saved,
    over: bool,
}

impl Sending<'_> {
    /// Spotify took it.
    pub(super) fn done(mut self, account: String, change: Entry) {
        let done = self.saved.done.lock();
        done.unwrap_or_else(PoisonError::into_inner)
            .push((account, change));
        self.over = true;
    }

    /// Spotify took it, and it was for another set than this one.
    pub(super) fn elsewhere(mut self) {
        self.over = true;
    }
}

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        if !self.over {
            self.saved.open.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl Saved {
    pub(super) fn sending(&self) -> Sending<'_> {
        Sending {
            saved: self,
            over: false,
        }
    }

    /// The library of an account, asked for only as far as that is needed.
    pub(super) async fn items(
        &self,
        account: &str,
        from: &dyn Source,
    ) -> ServiceResult<SavedItems> {
        // Held while asking, so that several at once ask only one time.
        let mut shelf = self.shelf.lock().await;
        if shelf.account != account {
            *shelf = Shelf {
                account: account.into(),
                ..Shelf::default()
            };
        }
        self.take_in(&mut shelf);
        let open = self.open.load(Ordering::SeqCst);
        shelf.renew(open, from).await?;
        self.take_in(&mut shelf);
        let known = shelf.known.as_ref();
        let known = known.ok_or_else(|| ServiceError::unavailable("Spotify did not answer"))?;
        Ok(SavedItems {
            uris: known.entries.iter().map(|(_, uri)| uri.clone()).collect(),
            whole: known.whole,
        })
    }

    fn take_in(&self, shelf: &mut Shelf) {
        let done = std::mem::take(&mut *self.done.lock().unwrap_or_else(PoisonError::into_inner));
        for (account, change) in done {
            if account != shelf.account {
                continue;
            }
            if let Some(part) = &mut shelf.part {
                part.changes.push(change.clone());
            }
            if let Some(known) = &mut shelf.known {
                known.change(vec![change]);
            }
        }
    }
}

/// Something newer is nice to have when what is known `serves`, and worth waiting for
/// otherwise. `None` when the short time was over.
async fn beside<T>(
    serves: bool,
    work: impl Future<Output = ServiceResult<T>>,
) -> Option<ServiceResult<T>> {
    if serves {
        tokio::time::timeout(BESIDE, work).await.ok()
    } else {
        Some(work.await)
    }
}

impl Shelf {
    /// Afterwards [`Self::known`] is good enough, or there is an error.
    async fn renew(&mut self, open: u64, from: &dyn Source) -> ServiceResult<()> {
        let mut serves = false;
        if let Some(known) = &mut self.known {
            if known.serves(known.asked, LIBRARY_FRESH, open) {
                return Ok(());
            }
            serves = known.serves(known.asked, LIBRARY_AGE, open);
            let rests = serves && known.changes.lasts();
            if !known.mark.is_empty() && !rests {
                match beside(serves, from.changes(&known.mark)).await {
                    Some(Ok(answer)) if answer.possible => {
                        known.change(answer.entries);
                        if !answer.mark.is_empty() {
                            known.mark = answer.mark;
                        }
                        (known.asked, known.open) = (Instant::now(), open);
                        known.changes = Rest::default();
                        return Ok(());
                    }
                    Some(Ok(_)) => {
                        tracing::debug!("Spotify does not tell what changed in the library");
                        known.mark.clear();
                    }
                    failed => {
                        known.changes.failed();
                        // At first it is rather the connection: reading all of it would
                        // fail as well.
                        if known.changes.times < CHANGES_TRIES {
                            return match failed {
                                Some(Err(e)) if !serves => Err(e),
                                _ => Ok(()),
                            };
                        }
                    }
                }
            } else if rests && known.changes.times < CHANGES_TRIES {
                return Ok(());
            }
            if known.serves(known.read, LIBRARY_AGAIN, open) || (serves && self.pages.lasts()) {
                return Ok(());
            }
        }
        self.read(serves, open, from).await
    }

    /// Reads all of it, or a few pages more of that.
    async fn read(&mut self, serves: bool, open: u64, from: &dyn Source) -> ServiceResult<()> {
        drop(self.part.take_if(|part| part.began.elapsed() >= PART_AGE));
        let part = self.part.get_or_insert_with(|| Part::new(open));
        let before = part.entries.len();
        match beside(serves, part.go_on(from, SAVED)).await {
            Some(Ok(())) => {}
            failed => {
                if failed.is_some() || part.entries.len() == before {
                    self.pages.failed();
                }
                return match failed {
                    Some(Err(e)) if !serves => Err(e),
                    _ => Ok(()),
                };
            }
        }
        self.pages = Rest::default();
        if let Some(part) = self.part.take() {
            let before = self.known.as_mut();
            let changes = before.map(|known| std::mem::take(&mut known.changes));
            let mut library = Library {
                read: Instant::now(),
                asked: part.began,
                open: part.open,
                mark: part.mark.unwrap_or_default(),
                changes: changes.unwrap_or_default(),
                entries: part.entries,
                whole: part.next.is_empty(),
            };
            library.change(part.changes);
            self.known = Some(library);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
