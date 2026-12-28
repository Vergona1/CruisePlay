use std::{
    collections::HashMap,
    future,
    sync::{Arc, Mutex},
    task::Waker,
};

use super::*;

const TICK: Duration = Duration::from_millis(500);
const MB: usize = 1 << 20;

/// How a made-up track behaves.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// Every piece comes at once.
    Good,
    /// Opens, and this much comes; then the request never gets an answer.
    Quiet(usize),
    /// Opening it gives no answer at all.
    Hangs,
    Fails(Missing),
}

struct Made {
    size: usize,
    minutes: u64,
    has: Mutex<usize>,
    way: Way,
}

impl Pieces for Arc<Made> {
    fn size(&self) -> usize {
        self.size
    }
    fn duration(&self) -> Duration {
        Duration::from_secs(self.minutes * 60)
    }
    fn here(&self) -> usize {
        *self.has.lock().unwrap()
    }
    fn ask(&self, start: usize, length: usize) {
        let mut has = self.has.lock().unwrap();
        let end = match self.way {
            Way::Quiet(most) => (start + length).min(most),
            _ => start + length,
        };
        *has = end.max(*has);
    }
    fn only_what_is_asked(&self) {}
}

struct Bench {
    store: Ahead<Arc<Made>>,
    now: Instant,
    ways: HashMap<usize, Way>,
    size: usize,
    minutes: u64,
    /// The numbers of the tracks that were opened, with the second.
    opened: Vec<(usize, u64)>,
    begin: Instant,
}

fn uri(n: usize) -> SpotifyUri {
    SpotifyUri::from_uri(&format!("spotify:track:{n:0>22}")).unwrap()
}

fn number(uri: &SpotifyUri) -> usize {
    let uri = uri.to_uri().unwrap();
    uri.trim_start_matches("spotify:track:").parse().unwrap()
}

impl Bench {
    fn new() -> Self {
        let now = Instant::now();
        let mut store = Ahead::new(now);
        store.limit(AheadLimits {
            tracks: 50,
            bytes: 256 * MB as u64,
            ..Default::default()
        });
        Self {
            store,
            now,
            ways: HashMap::new(),
            size: 5 * MB,
            minutes: 4,
            opened: Vec::new(),
            begin: now,
        }
    }

    fn want(&mut self, tracks: impl IntoIterator<Item = usize>) {
        let tracks = tracks.into_iter().map(uri).collect();
        self.store.want(tracks, self.now);
    }

    fn run(&mut self, seconds: u64) {
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..seconds * 2 {
            let (now, begin) = (self.now, self.begin);
            let (ways, opened) = (&self.ways, &mut self.opened);
            let (size, minutes) = (self.size, self.minutes);
            self.store.poll(&mut cx, now, true, 5 * MB, |uri| {
                let n = number(uri);
                opened.push((n, (now - begin).as_secs()));
                let way = ways.get(&n).copied().unwrap_or(Way::Good);
                Some(match way {
                    Way::Hangs => Box::pin(future::pending()) as Load<_>,
                    Way::Fails(why) => Box::pin(future::ready(Err(why))),
                    way => Box::pin(future::ready(Ok(Arc::new(Made {
                        size,
                        minutes,
                        has: Mutex::new(0),
                        way,
                    })))),
                })
            });
            self.now += TICK;
        }
    }

    fn whole(&self) -> Vec<usize> {
        let whole = self.store.ahead().filter(|(_, t)| t.is_all_here());
        whole.map(|(uri, _)| number(uri)).collect()
    }

    fn times(&self, track: usize) -> usize {
        self.opened.iter().filter(|(n, _)| *n == track).count()
    }
}

#[test]
fn an_hour_is_loaded_and_no_more() {
    let mut bench = Bench::new();
    bench.want(1..=50);
    bench.run(30);
    assert!(bench.whole().starts_with(&[1, 2, 3]), "the first come fast");
    bench.run(600);
    assert_eq!(bench.whole(), (1..=15).collect::<Vec<_>>());
    assert_eq!(bench.opened.len(), 15);
    // The next one plays: one more is loaded, and nothing is opened twice.
    assert!(matches!(bench.store.take(&uri(1)), Taken::Track(_)));
    bench.want(2..=50);
    bench.run(60);
    assert_eq!(bench.whole(), (2..=16).collect::<Vec<_>>());
    assert_eq!(bench.opened.len(), 16);
}

#[test]
fn it_ends_at_the_bytes_and_a_giant_does_not_stop_the_rest() {
    let mut bench = Bench::new();
    bench.size = 30 * MB;
    bench.want(1..=50);
    bench.run(900);
    // 256 MB with the 5 MB of the track that plays.
    assert_eq!(bench.whole().len(), 8);
    let opened = bench.opened.len();
    bench.run(300);
    assert_eq!(
        bench.opened.len(),
        opened,
        "nothing is opened again and again"
    );
}

#[test]
fn what_stands_still_is_loaded_anew_and_the_ones_after_it_go_on() {
    let mut bench = Bench::new();
    bench.ways.insert(1, Way::Quiet(MB));
    bench.ways.insert(3, Way::Hangs);
    bench.want(1..=5);
    bench.run(24);
    assert!(bench.whole().is_empty());
    bench.run(40);
    assert_eq!(
        bench.whole(),
        [2],
        "the one that stood still is passed over"
    );
    assert!(
        bench.store.failing_since().is_none(),
        "something came since"
    );
    bench.ways.clear();
    bench.run(120);
    assert_eq!(bench.whole(), [1, 2, 3, 4, 5]);
}

#[test]
fn a_long_outage_costs_few_requests_and_loses_nothing() {
    let mut bench = Bench::new();
    for n in 4..=20 {
        bench.ways.insert(n, Way::Fails(Missing::NoAnswer));
    }
    bench.want(1..=20);
    bench.run(600);
    assert_eq!(bench.whole(), [1, 2, 3]);
    assert!(bench.opened.len() < 3 + 25, "{}", bench.opened.len());
    assert!(bench.store.failing_since().is_some());
    // A new session: it goes on at once, and what was there is not loaded again.
    bench.ways.clear();
    bench.store.try_anew(bench.now);
    bench.run(120);
    assert_eq!(bench.whole().len(), 15);
    assert_eq!(bench.times(1), 1);
}

#[test]
fn what_nobody_has_is_asked_for_once() {
    let mut bench = Bench::new();
    bench.ways.insert(2, Way::Fails(Missing::NotThere));
    bench.want(1..=4);
    bench.run(300);
    assert_eq!(bench.whole(), [1, 3, 4]);
    assert_eq!(bench.times(2), 1);
    assert!(bench.store.is_not_there(&uri(2)));
}

#[test]
fn many_skips_do_not_load_everything_anew() {
    let mut bench = Bench::new();
    bench.want(2..=50);
    bench.run(600);
    let opened = bench.opened.len();
    for now in 2..=7 {
        let Taken::Track(track) = bench.store.take(&uri(now)) else {
            panic!("{now} was there");
        };
        bench.want(now + 1..=50);
        bench.run(1);
        bench.store.keep(uri(now), track);
    }
    bench.run(300);
    assert_eq!(bench.opened.len(), opened + 6);
    // And back again: the last ones are still there.
    let mut now = None;
    for before in [6, 5, 4] {
        let Taken::Track(track) = bench.store.take(&uri(before)) else {
            panic!("{before} was there");
        };
        if let Some(last) = now.replace(track) {
            bench.store.keep(uri(before + 1), last);
        }
        bench.want(before + 1..=50);
    }
    assert!(bench.whole().starts_with(&[5, 6, 7, 8]));
}

/// The way back leads to what was heard, and not to what was only loaded.
#[test]
fn what_was_passed_over_is_not_behind() {
    let mut bench = Bench::new();
    bench.want(1..=6);
    bench.run(60);
    let Taken::Track(first) = bench.store.take(&uri(1)) else {
        panic!("it was there");
    };
    assert!(matches!(bench.store.take(&uri(5)), Taken::Track(_)));
    bench.store.keep(uri(1), first);
    bench.want([6, 7]);
    let behind: Vec<_> = bench.store.behind().map(|(uri, _)| number(uri)).collect();
    assert_eq!(behind, [1]);
    assert!(
        matches!(bench.store.take(&uri(4)), Taken::Track(_)),
        "still loaded"
    );
}

#[test]
fn little_memory_ends_the_loading_and_less_gives_some_back() {
    let free = Arc::new(Mutex::new(Some(4_u64 << 30)));
    let seen = free.clone();
    let mut bench = Bench::new();
    bench.store.limit(AheadLimits {
        tracks: 50,
        bytes: 256 * MB as u64,
        memory: Some(Box::new(move || *seen.lock().unwrap())),
        minutes: 60,
    });
    bench.want(1..=50);
    bench.run(60);
    *free.lock().unwrap() = Some(1200 << 20);
    bench.run(6);
    let had = bench.whole().len();
    assert!((4..14).contains(&had), "{had}");
    bench.run(120);
    assert_eq!(bench.whole().len(), had, "it stays, and nothing is added");
    *free.lock().unwrap() = Some(500 << 20);
    bench.run(60);
    assert_eq!(bench.whole(), [1, 2], "the next two stay");

    let mut bench = Bench::new();
    bench.store.limit(AheadLimits {
        tracks: 50,
        memory: Some(Box::new(|| None)),
        ..Default::default()
    });
    bench.want(1..=50);
    bench.run(600);
    assert!(bench.whole().len() <= 8, "{:?}", bench.whole());
}

#[test]
fn an_empty_list_gives_everything_back() {
    let mut bench = Bench::new();
    bench.want(1..=5);
    bench.run(60);
    let Taken::Track(played) = bench.store.take(&uri(1)) else {
        panic!("it was there");
    };
    bench.store.keep(uri(1), played);
    assert_eq!(bench.store.behind().count(), 1);
    bench.want([]);
    assert_eq!(
        bench.store.ahead().count() + bench.store.behind().count(),
        0
    );
    assert!(!bench.store.has_work());
}

/// Before, a phone was started beside the last song of a list, long after the outage.
#[test]
fn an_outage_that_is_over_is_forgotten() {
    let failed = |tracks: &[usize]| {
        let mut bench = Bench::new();
        for n in tracks {
            bench.ways.insert(*n, Way::Fails(Missing::NoAnswer));
        }
        bench.want(tracks.iter().copied());
        bench.run(20);
        assert!(bench.store.failing_since().is_some());
        bench
    };
    // The last song begins, and nothing is left to load.
    let mut bench = failed(&[2]);
    assert!(matches!(bench.store.take(&uri(2)), Taken::Nothing));
    assert!(bench.store.failing_since().is_none());
    let mut bench = failed(&[2]);
    bench.want([]);
    assert!(bench.store.failing_since().is_none());
    // Named as the next one it is still the one that failed.
    let mut bench = failed(&[2]);
    bench.store.want_first(uri(2), bench.now);
    assert!(bench.store.failing_since().is_some());

    // More is to be loaded: the bytes of the song that plays show that the outage is over.
    let mut bench = failed(&[2, 3]);
    bench.store.take(&uri(2));
    assert!(bench.store.failing_since().is_some());
    assert!(!bench.store.plays(5 * MB, MB), "another song, not new bytes");
    assert!(!bench.store.plays(5 * MB, MB));
    assert!(bench.store.failing_since().is_some());
    assert!(bench.store.plays(5 * MB, 2 * MB));
    assert!(bench.store.failing_since().is_none());

    // And so does a new session.
    let mut bench = failed(&[2, 3]);
    bench.store.try_anew(bench.now);
    assert!(bench.store.failing_since().is_none());
}
