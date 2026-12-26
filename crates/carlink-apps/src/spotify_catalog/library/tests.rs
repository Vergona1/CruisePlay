use super::*;

const PAGES: usize = 5;

/// A library of [`PAGES`] pages with one song each; the token is the number of the page.
#[derive(Default)]
struct Fake {
    /// Seconds for a page.
    slow: u64,
    /// Pages that come without any content.
    empty: Mutex<Vec<usize>>,
    /// What the question for changes gives.
    changes: Mutex<Vec<ServiceResult<Answer>>>,
    asked: Mutex<Vec<String>>,
    /// Pages are not there.
    down: Mutex<bool>,
    /// Entries in each page.
    many: usize,
}

fn entry(uri: &str, at: i64, gone: bool) -> Entry {
    let uri = uri.into();
    Entry { at, uri, gone }
}

fn down<T>() -> ServiceResult<T> {
    Err(ServiceError::unavailable("Spotify did not answer"))
}

impl Fake {
    fn log(&self, what: String) {
        self.asked.lock().unwrap().push(what);
    }

    /// What was asked since the last time.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

#[async_trait]
impl Source for Fake {
    async fn page(&self, _set: &'static str, next: &str) -> ServiceResult<Option<Answer>> {
        self.log(format!("page {next}"));
        tokio::time::sleep(Duration::from_secs(self.slow)).await;
        if *self.down.lock().unwrap() {
            return down();
        }
        let page: usize = next.parse().unwrap_or(0);
        if self.empty.lock().unwrap().contains(&page) {
            return Ok(Some(Answer::default()));
        }
        let names = (0..self.many.max(1)).map(|n| match n {
            0 => format!("s{page}"),
            n => format!("s{page}-{n}"),
        });
        Ok(Some(Answer {
            entries: names.map(|name| entry(&name, page as i64, false)).collect(),
            next: match page + 1 {
                PAGES => String::new(),
                next => next.to_string(),
            },
            mark: format!("mark{page}"),
            possible: false,
        }))
    }

    async fn changes(&self, mark: &str) -> ServiceResult<Answer> {
        self.log(format!("since {mark}"));
        self.changes.lock().unwrap().pop().unwrap_or_else(down)
    }
}

async fn wait(seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

const ALL: [&str; PAGES] = ["s4", "s3", "s2", "s1", "s0"];

#[tokio::test(start_paused = true)]
async fn an_empty_answer_is_no_library() {
    let (saved, from) = (Saved::default(), Fake::default());
    from.empty.lock().unwrap().push(0);
    assert!(saved.items("me", &from).await.is_err());
    // Nor is it the end of one.
    *from.empty.lock().unwrap() = vec![3];
    assert!(saved.items("me", &from).await.is_err());
    from.empty.lock().unwrap().clear();
    from.asked();
    let read = saved.items("me", &from).await.unwrap();
    assert_eq!(read.uris, ALL);
    assert!(read.whole);
    assert_eq!(from.asked(), ["page 3", "page 4"], "only what was missing");
    // The library that is known stays when an empty answer comes later.
    from.empty.lock().unwrap().push(0);
    from.changes.lock().unwrap().push(Ok(Answer::default()));
    wait(200).await;
    assert_eq!(saved.items("me", &from).await.unwrap().uris, ALL);
    assert_eq!(from.asked(), ["since mark0", "page "]);
    // Another account has nothing of it.
    assert!(saved.items("you", &from).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_read_that_was_cut_short_goes_on() {
    let saved = Saved::default();
    let from = Fake {
        slow: 3,
        ..Fake::default()
    };
    let short = Duration::from_secs(7);
    let read = tokio::time::timeout(short, saved.items("me", &from)).await;
    assert!(read.is_err());
    // A change in the meantime is in what comes out, and waits for nothing.
    let me = || "me".to_string();
    saved.sending().done(me(), entry("s0", 0, true));
    saved.sending().done(me(), entry("new", 9, false));
    saved.sending().done("you".into(), entry("other", 9, false));
    let read = tokio::time::timeout(short * 2, saved.items("me", &from)).await;
    let read = read.expect("in time").unwrap();
    assert_eq!(read.uris, ["new", "s4", "s3", "s2", "s1"]);
    assert_eq!(
        from.asked(),
        ["page ", "page 1", "page 2", "page 2", "page 3", "page 4"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_slow_read_of_all_of_it_holds_up_nothing() {
    let saved = Saved::default();
    let from = Fake {
        slow: 2,
        ..Fake::default()
    };
    saved.items("me", &from).await.unwrap();
    from.changes.lock().unwrap().push(Ok(Answer::default()));
    from.asked();
    wait(200).await;
    // Two pages fit in the time each time.
    for _ in 0..2 {
        let at = Instant::now();
        assert_eq!(saved.items("me", &from).await.unwrap().uris, ALL);
        assert!(at.elapsed() <= BESIDE);
        wait(45).await;
    }
    saved.items("me", &from).await.unwrap();
    let asked = from.asked();
    assert_eq!(asked.iter().filter(|what| *what == "page ").count(), 1);
    assert_eq!(asked.last().unwrap(), "page 4");
}

#[tokio::test(start_paused = true)]
async fn a_library_that_is_too_large_is_not_whole() {
    let saved = Saved::default();
    let from = Fake {
        many: MAX_LIBRARY / 2,
        ..Fake::default()
    };
    let read = saved.items("me", &from).await.unwrap();
    assert_eq!(read.uris.len(), MAX_LIBRARY);
    assert!(!read.whole);
}

#[tokio::test(start_paused = true)]
async fn only_what_changed_is_asked_for() {
    let (saved, from) = (Saved::default(), Fake::default());
    saved.items("me", &from).await.unwrap();
    from.asked();
    saved.items("me", &from).await.unwrap();
    assert!(from.asked().is_empty(), "still fresh");
    from.changes.lock().unwrap().push(Ok(Answer {
        entries: vec![entry("s2", 9, true), entry("new", 9, false)],
        mark: "later".into(),
        possible: true,
        ..Answer::default()
    }));
    wait(31).await;
    let read = saved.items("me", &from).await.unwrap();
    assert_eq!(read.uris, ["new", "s4", "s3", "s1", "s0"]);
    // After a change without an answer only Spotify knows.
    drop(saved.sending());
    assert!(saved.items("me", &from).await.is_err());
    assert_eq!(from.asked(), ["since mark0", "since later"]);
}

#[tokio::test(start_paused = true)]
async fn a_question_that_fails_is_not_asked_all_the_time() {
    let (saved, from) = (Saved::default(), Fake::default());
    saved.items("me", &from).await.unwrap();
    from.asked();
    // As while the recordings are learned.
    for _ in 0..90 {
        assert_eq!(saved.items("me", &from).await.unwrap().uris, ALL);
        wait(2).await;
    }
    assert_eq!(from.asked(), ["since mark0"; 3], "after 30, 60 and 120 s");
    // It works for everything else: then all of it is read again.
    for _ in 0..150 {
        saved.items("me", &from).await.unwrap();
        wait(2).await;
    }
    let asked = from.asked();
    let of = |what: &str| asked.iter().filter(|a| a.starts_with(what)).count();
    assert!((1..=2).contains(&of("since")), "{asked:?}");
    assert!((PAGES..=2 * PAGES).contains(&of("page")), "{asked:?}");
    // Nothing answers: the pages have pauses too.
    *from.down.lock().unwrap() = true;
    for _ in 0..240 {
        let _ = saved.items("me", &from).await;
        wait(2).await;
    }
    assert!(from.asked().len() < 12);
}
