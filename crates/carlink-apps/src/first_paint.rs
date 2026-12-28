//! What the car screen is told while a page of the browser opens: which app it is, and when
//! the page has something to look at. A window is there long before its page: until then
//! the car screen keeps the picture of the app that opens, and not an empty window.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use carlink_core::AppId;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::signin::SignInWindow;
use crate::starlink::AccountWindow;
use crate::youtube::YouTubePlayer;

/// Whether one sees the page: it has drawn something, and that is words, a picture or a
/// video and not only the frame around them. A page that shows none of these after a
/// while counts too. It gives back nothing but yes or no.
pub(crate) const PAINTED_JS: &str = "(() => { try {
  if (location.href === 'about:blank' || location.protocol === 'data:') return false;
  const first = performance.getEntriesByName('first-contentful-paint')[0];
  if (!first) return false;
  if (performance.now() - first.startTime > 4000) return true;
  const seen = (e) => { const r = e.getBoundingClientRect();
    return r.width >= 60 && r.height >= 60 && r.bottom > 0 && r.top < innerHeight; };
  for (const v of document.querySelectorAll('video'))
    if (v.readyState >= 2 && seen(v)) return true;
  for (const i of document.images)
    if (i.complete && i.naturalWidth >= 60 && seen(i)) return true;
  return document.body.innerText.trim().length >= 80;
} catch (e) { return true; } })()";

/// Pause between two looks.
const LOOK: Duration = Duration::from_millis(250);

/// The first look holds up the window: no longer than this.
const FIRST_LOOK: Duration = Duration::from_millis(500);

/// After this the window is shown, whatever is in it.
const LIMIT: Duration = Duration::from_secs(12);

/// The app whose page opens or has not drawn yet, with a number that tells it from the next.
pub(crate) type Mark = Option<(u64, AppId)>;

fn number() -> u64 {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn take_away(marks: &watch::Sender<Mark>, number: u64) {
    marks.send_if_modified(|mark| {
        let same = mark.as_ref().is_some_and(|(n, _)| *n == number);
        if same {
            *mark = None;
        }
        same
    });
}

fn take_away_others(marks: &watch::Sender<Mark>, app: &AppId) {
    marks.send_if_modified(|mark| {
        let other = mark.as_ref().is_some_and(|(_, page)| page != app);
        if other {
            *mark = None;
        }
        other
    });
}

/// The page that is on its way to the front, whoever asked for it. The browser needs
/// seconds for its start.
#[derive(Debug, Clone)]
pub(crate) struct Opens(Arc<watch::Sender<Mark>>);

impl Default for Opens {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(None)))
    }
}

impl Opens {
    /// This one opens, until the answer is dropped.
    pub(crate) fn announce(&self, app: &AppId) -> Announced {
        let number = number();
        self.0.send_replace(Some((number, app.clone())));
        Announced {
            marks: self.0.clone(),
            number,
        }
    }

    /// The driver wants this now: another page is not on its way any more.
    pub(crate) fn note_wish(&self, app: &AppId) {
        take_away_others(&self.0, app);
    }
}

/// Takes the mark away at the end, also when the opening was given up.
#[derive(Debug)]
pub(crate) struct Announced {
    marks: Arc<watch::Sender<Mark>>,
    number: u64,
}

impl Drop for Announced {
    fn drop(&mut self) {
        take_away(&self.marks, self.number);
    }
}

/// What the car screen is told of the pages.
#[derive(Debug, Clone)]
pub(crate) struct PageMarks {
    pub(crate) opening: watch::Receiver<Mark>,
    pub(crate) drawing: watch::Receiver<Mark>,
}

/// An app that is a page of the browser.
#[derive(Debug, Clone)]
pub(crate) enum Page {
    YouTube(Arc<YouTubePlayer>),
    SignIn(Arc<SignInWindow>),
    Account(Arc<AccountWindow>),
}

impl Page {
    /// A page that cannot say it counts as drawn: nothing may hang over it.
    async fn has_painted(&self) -> bool {
        let answer = match self {
            Self::YouTube(player) => player.has_painted().await,
            Self::SignIn(window) => window.has_painted().await,
            Self::Account(window) => window.has_painted().await,
        };
        answer.unwrap_or(true)
    }
}

/// Which page is awaited.
#[derive(Debug)]
pub(crate) struct Pages {
    pub(crate) opens: Opens,
    mark: Arc<watch::Sender<Mark>>,
}

impl Pages {
    /// `opens` is shared with the player, which starts the browser too.
    pub(crate) fn new(opens: Opens) -> Self {
        Self {
            opens,
            mark: Arc::new(watch::Sender::new(None)),
        }
    }

    pub(crate) fn marks(&self) -> PageMarks {
        PageMarks {
            opening: self.opens.0.subscribe(),
            drawing: self.mark.subscribe(),
        }
    }

    /// Something else is in front.
    pub(crate) fn note_front(&self, app: &AppId) {
        take_away_others(&self.mark, app);
    }

    /// Looks at a page that comes to the front now, and follows it until it has drawn.
    /// The answer is the number of its mark, if it is still empty.
    pub(crate) async fn comes(&self, app: &AppId, page: Page) -> Option<u64> {
        self.follow(app, move || {
            let page = page.clone();
            async move { page.has_painted().await }
        })
        .await
    }

    /// The page did not come to the front after all.
    pub(crate) fn forget(&self, number: u64) {
        take_away(&self.mark, number);
    }

    async fn follow<F>(
        &self,
        app: &AppId,
        painted: impl Fn() -> F + Send + Sync + 'static,
    ) -> Option<u64>
    where
        F: Future<Output = bool> + Send,
    {
        let first = tokio::time::timeout(FIRST_LOOK, painted()).await;
        if first == Ok(true) {
            return None;
        }
        let number = number();
        let own: Mark = Some((number, app.clone()));
        self.mark.send_replace(own.clone());
        let mark = self.mark.clone();
        tokio::spawn(async move {
            let began = Instant::now();
            let mut changes = mark.subscribe();
            let looks = async {
                while !painted().await {
                    tokio::time::sleep(LOOK).await;
                }
            };
            tokio::select! {
                _ = changes.wait_for(|now| *now != own) => return,
                done = tokio::time::timeout(LIMIT, looks) => {
                    let took_ms = began.elapsed().as_millis() as u64;
                    tracing::info!(took_ms, in_time = done.is_ok(), "a page has drawn");
                }
            }
            take_away(&mark, number);
        });
        Some(number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn after(looks: u32) -> impl Fn() -> std::future::Ready<bool> + Send + Sync + 'static {
        let seen = AtomicU32::new(0);
        move || std::future::ready(seen.fetch_add(1, Ordering::SeqCst) >= looks)
    }

    fn empty() -> Pages {
        Pages::new(Opens::default())
    }

    fn app(pages: &Pages) -> Option<AppId> {
        let drawing = pages.marks().drawing;
        let mark = drawing.borrow().clone();
        mark.map(|(_, app)| app)
    }

    #[test]
    fn a_page_is_on_its_way_until_nobody_opens_it_or_something_else_is_wanted() {
        let opens = Opens::default();
        let now = || opens.0.borrow().clone().map(|(_, app)| app);
        let tube = opens.announce(&AppId::YouTube);
        assert_eq!(now(), Some(AppId::YouTube));
        // A second one opens it too: the end of the first changes nothing.
        let again = opens.announce(&AppId::YouTube);
        drop(tube);
        opens.note_wish(&AppId::YouTube);
        assert_eq!(now(), Some(AppId::YouTube));
        drop(again);
        assert_eq!(now(), None);
        let tube = opens.announce(&AppId::YouTube);
        opens.note_wish(&AppId::Home);
        assert_eq!(now(), None);
        let account = opens.announce(&AppId::StarlinkAccount);
        drop(tube);
        assert_eq!(now(), Some(AppId::StarlinkAccount));
        drop(account);
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_is_awaited_until_it_has_drawn() {
        let pages = empty();
        pages.follow(&AppId::YouTube, after(4)).await;
        assert_eq!(app(&pages), Some(AppId::YouTube));
        tokio::time::sleep(LOOK * 2).await;
        assert_eq!(app(&pages), Some(AppId::YouTube));
        tokio::time::sleep(LOOK * 3).await;
        assert_eq!(app(&pages), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_that_is_there_is_not_awaited() {
        let pages = empty();
        let mut changes = pages.marks().drawing;
        pages.follow(&AppId::YouTube, after(0)).await;
        tokio::time::sleep(LOOK).await;
        assert!(!changes.has_changed().unwrap());
        assert_eq!(*changes.borrow_and_update(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_that_never_draws_or_never_answers_is_shown_in_the_end() {
        let pages = empty();
        pages
            .follow(&AppId::Browser, || std::future::ready(false))
            .await;
        tokio::time::sleep(LIMIT - LOOK).await;
        assert_eq!(app(&pages), Some(AppId::Browser));
        tokio::time::sleep(LOOK * 2).await;
        assert_eq!(app(&pages), None);

        pages
            .follow(&AppId::Browser, std::future::pending::<bool>)
            .await;
        assert_eq!(app(&pages), Some(AppId::Browser));
        tokio::time::sleep(LIMIT + LOOK).await;
        assert_eq!(app(&pages), None);
    }

    #[tokio::test(start_paused = true)]
    async fn another_app_in_front_ends_the_wait_and_the_next_page_has_its_own() {
        let pages = empty();
        let never = || std::future::ready(false);
        pages.follow(&AppId::YouTube, never).await;
        pages.note_front(&AppId::YouTube);
        assert_eq!(app(&pages), Some(AppId::YouTube));
        pages.note_front(&AppId::Waze);
        assert_eq!(app(&pages), None);

        // The same app again: the wait of the first time does not end the second one.
        pages.follow(&AppId::YouTube, never).await;
        tokio::time::sleep(LIMIT / 2).await;
        pages.follow(&AppId::YouTube, never).await;
        tokio::time::sleep(LIMIT / 2 + LOOK).await;
        assert_eq!(app(&pages), Some(AppId::YouTube));
    }

    #[test]
    fn the_look_tells_nothing_of_the_page() {
        assert!(!PAINTED_JS.contains("return location"));
        for back in PAINTED_JS.split("return ").skip(1) {
            let boolean = [
                "true",
                "false",
                "r.width",
                "document.body.innerText.trim().length >=",
            ]
            .iter()
            .any(|b| back.starts_with(b));
            assert!(boolean, "{back}");
        }
    }
}
