//! Reads the photos of the contacts, a few cards at a time, platform neutral.
//!
//! This is the least important thing on the radio. [`crate::pbap::Reader`] starts it when
//! nothing else is due and drops it when something is; a call ends it here at once. Between
//! two slices the radio is left alone for a while, and longer while the phone plays music
//! over it: a hole in a song is heard, a photo that comes later is not missed. What was read
//! is in the [`PhotoStore`] after each slice, so the next start goes on behind it.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use carlink_core::ServiceResult;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::pbap::{self, Lists, PhotosEnd, Reason};
use crate::photos::{Cost, PhotoStore, Place};
use crate::vcard::parse_photo_cards;

/// How much is asked for at once, and the pause after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pace {
    cards: u16,
    pause: Duration,
}

const QUIET: Pace = Pace {
    cards: 25,
    pause: Duration::from_secs(2),
};
/// While the phone plays music over the same radio.
const WITH_MUSIC: Pace = Pace {
    cards: 5,
    pause: Duration::from_secs(10),
};
/// The session with the phone is not kept open over a longer pause.
const HOLD: Duration = Duration::from_secs(3);
/// Pause after a slice that failed.
const AFTER_FAILURE: Duration = Duration::from_secs(30);
/// Failures in a row before the phone is left in peace for longer.
const MOST_FAILURES: u32 = 5;

/// What is needed of a phone beside its [`Lists`].
#[async_trait]
pub trait PhotoCards: Lists {
    /// `count` cards from `place` on, with their photos.
    async fn fetch_photos(
        &self,
        session: &Self::Session,
        place: Place,
        count: u16,
    ) -> ServiceResult<String>;
}

fn unix_s() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// Reads what `store` misses of the phone `address`. `favourites`: the phone shares them.
/// `streams` tells whether it plays music over Bluetooth right now. `None`: a call came, or
/// the owner of `busy` is gone.
pub async fn read_photos<P: PhotoCards>(
    phone: &P,
    store: &Arc<PhotoStore>,
    address: &str,
    favourites: bool,
    streams: impl Fn() -> bool + Send,
    mut busy: watch::Receiver<bool>,
) -> Option<PhotosEnd> {
    tokio::select! {
        biased;
        _ = busy.wait_for(|busy| *busy) => None,
        end = read_slices(phone, store, address, favourites, streams) => Some(end),
    }
}

async fn read_slices<P: PhotoCards>(
    phone: &P,
    store: &Arc<PhotoStore>,
    address: &str,
    favourites: bool,
    streams: impl Fn() -> bool + Send,
) -> PhotosEnd {
    let pace = || if streams() { WITH_MUSIC } else { QUIET };
    let mut session = None;
    // Fewer cards after a failure: one of them may be the reason.
    let mut most = QUIET.cards;
    let mut failures = 0;
    let mut pause = Duration::ZERO;
    let end = loop {
        let Some(place) = store.next(address, favourites, unix_s()) else {
            break PhotosEnd::Done;
        };
        if pause > HOLD
            && let Some(open) = session.take()
        {
            phone.close(open).await;
        }
        tokio::time::sleep(pause).await;
        let open = match session.take() {
            Some(open) => open,
            None => match phone.open().await {
                Ok(open) => open,
                Err(e) => break PhotosEnd::Failed(pbap::reason(&e)),
            },
        };
        let count = pace().cards.min(most).min(place.left());
        let began = Instant::now();
        match phone.fetch_photos(&open, place, count).await {
            Ok(text) => {
                session = Some(open);
                let cost = Cost {
                    bytes: text.len() as u64,
                    took: began.elapsed(),
                };
                let to = Arc::clone(store);
                let stays = tokio::task::spawn_blocking(move || {
                    to.take(place, count, parse_photo_cards(&text), cost, unix_s());
                    to.waits_at(place)
                });
                if stays.await.unwrap_or(true) {
                    // It sent nothing in the middle of its book. Later it may again.
                    break PhotosEnd::Failed(Reason::Other);
                }
                failures = 0;
                most = most.saturating_mul(2).min(QUIET.cards);
                pause = pace().pause;
            }
            Err(e) => {
                // Also when it was too large: the phone may still be sending.
                phone.close(open).await;
                let why = pbap::reason(&e);
                let too_large = pbap::is_too_large(&e);
                // Asking for less helps there. When it does not, the phone sends more than it
                // was asked for, and that each time.
                failures += u32::from(!too_large || count == 1);
                let of_a_card = too_large || matches!(why, Reason::Timeout | Reason::Other);
                if !of_a_card || failures >= MOST_FAILURES {
                    break PhotosEnd::Failed(why);
                }
                pause = if too_large {
                    pace().pause
                } else {
                    AFTER_FAILURE
                };
                if count == 1 {
                    let to = Arc::clone(store);
                    let _ = tokio::task::spawn_blocking(move || to.skip(place, unix_s())).await;
                }
                most = (count / 4).max(1);
            }
        }
    };
    if let Some(open) = session {
        phone.close(open).await;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use carlink_core::contact_photo::MAX_BYTES;
    use carlink_core::{Contact, ServiceError};

    use crate::pbap::{Folder, Outcome, Outcomes, Reader};
    use crate::photos::Part;
    use crate::photos::tests::{PHONE, address, contact, picture};

    const REFUSED: &str = "org.bluez.obex.Error.Failed: OBEX Connect failed with 0x41";
    const DROPPED: &str = "org.bluez.obex.Error.Failed: The transport is not connected";

    const fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// One read of the stand-in: when, and of which cards.
    type Asked = (u64, Part, u16, u16);

    /// A phone with a book of made-up people.
    struct Phone {
        start: Instant,
        /// The photo of each, as text of its card.
        photos: Vec<Option<String>>,
        favourites: Vec<usize>,
        /// Every session is turned down with this.
        refuses: Option<&'static str>,
        /// The place of a card that breaks the link when it is asked for.
        poison: Option<usize>,
        /// So many reads fail at the beginning.
        bad: usize,
        /// Reads that bring nothing, counted from 0.
        empty_at: Vec<usize>,
        /// A call comes with the end of each read.
        calls: Option<watch::Sender<bool>>,
        /// Bytes that a slice may have.
        limit: usize,
        /// How long one slice takes.
        takes: Duration,
        asked: Mutex<Vec<Asked>>,
        /// When the lists were read, seconds since the start.
        lists: Mutex<Vec<(u64, Vec<Folder>)>>,
        opened: AtomicU32,
        refused: AtomicU32,
        /// Sessions that are open now. One that is dropped is closed too.
        open: Arc<AtomicU32>,
        /// How often a session or a list was asked for while another session was open.
        overlaps: AtomicU32,
        /// The favourites are not shared.
        no_favourites: AtomicBool,
    }

    struct Session(Arc<AtomicU32>);

    impl Drop for Session {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn photo(seed: u8) -> Option<String> {
        use base64::Engine as _;
        Some(base64::engine::general_purpose::STANDARD.encode(picture(seed)))
    }

    impl Phone {
        /// `n` people, each third one with a photo.
        fn new(n: usize) -> Self {
            let seed = |i: usize| u8::try_from(i % 250).unwrap();
            let photos = (0..n).map(|i| (i % 3 == 0).then(|| photo(seed(i)).unwrap()));
            Self {
                start: Instant::now(),
                photos: photos.collect(),
                favourites: vec![],
                refuses: None,
                poison: None,
                bad: 0,
                empty_at: vec![],
                calls: None,
                limit: usize::MAX,
                takes: secs(1),
                asked: Mutex::default(),
                lists: Mutex::default(),
                opened: AtomicU32::new(0),
                refused: AtomicU32::new(0),
                open: Arc::default(),
                overlaps: AtomicU32::new(0),
                no_favourites: AtomicBool::new(false),
            }
        }

        fn who(i: usize) -> Contact {
            contact(&format!("Person {i}"), &format!("555 01{i:05}"))
        }

        fn book(&self) -> Vec<Contact> {
            (0..self.photos.len()).map(Self::who).collect()
        }

        fn card(&self, i: usize) -> String {
            let who = Self::who(i);
            let photo = self.photos[i].as_ref();
            let photo = photo.map_or(String::new(), |text| {
                format!("PHOTO;ENCODING=b;TYPE=JPEG:{text}\r\n")
            });
            format!(
                "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:{}\r\nTEL;TYPE=CELL:{}\r\n{photo}END:VCARD\r\n",
                who.name, who.numbers[0].number
            )
        }

        /// Called when something begins that needs the phone for itself.
        fn only_one(&self) {
            let open = self.open.load(Ordering::SeqCst);
            self.overlaps.fetch_add(open, Ordering::SeqCst);
        }

        fn now(&self) -> u64 {
            self.start.elapsed().as_secs()
        }

        fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }

        /// What was asked for, without the times.
        fn slices(&self) -> Vec<(Part, u16, u16)> {
            let asked = self.asked();
            asked
                .into_iter()
                .map(|(_, p, from, n)| (p, from, n))
                .collect()
        }
    }

    #[async_trait]
    impl Lists for Phone {
        type Session = Session;
        async fn open(&self) -> ServiceResult<Session> {
            if let Some(text) = self.refuses {
                self.refused.fetch_add(1, Ordering::SeqCst);
                return Err(ServiceError::backend(text));
            }
            self.opened.fetch_add(1, Ordering::SeqCst);
            self.only_one();
            self.open.fetch_add(1, Ordering::SeqCst);
            Ok(Session(Arc::clone(&self.open)))
        }
        async fn close(&self, _: Session) {}
        async fn fetch(&self, _: &Session, _: Folder) -> ServiceResult<String> {
            Ok(String::new())
        }
        async fn report(&self, _: Folder, _: ServiceResult<String>) -> Outcome {
            Outcome::Read
        }
        async fn report_not_asked(&self, _: Folder) {}
    }

    #[async_trait]
    impl PhotoCards for Phone {
        async fn fetch_photos(&self, _: &Session, at: Place, n: u16) -> ServiceResult<String> {
            let asked = (self.now(), at.part, at.from, n);
            let nth = self.asked.lock().unwrap().len();
            self.asked.lock().unwrap().push(asked);
            tokio::time::sleep(self.takes).await;
            if nth < self.bad {
                return Err(ServiceError::backend(DROPPED));
            }
            if self.empty_at.contains(&nth) {
                return Ok(String::new());
            }
            if let Some(calls) = &self.calls {
                calls.send_replace(true);
            }
            let all: Vec<usize> = match at.part {
                Part::Favourites => self.favourites.clone(),
                Part::Contacts => (0..self.photos.len()).collect(),
            };
            let slice: Vec<usize> = all
                .into_iter()
                .skip(at.from.into())
                .take(n.into())
                .collect();
            if self.poison.is_some_and(|bad| slice.contains(&bad)) {
                return Err(ServiceError::backend(DROPPED));
            }
            let text: String = slice.into_iter().map(|i| self.card(i)).collect();
            if text.len() > self.limit {
                return Err(pbap::too_large());
            }
            Ok(text)
        }
    }

    struct Bench {
        phone: Arc<Phone>,
        store: Arc<PhotoStore>,
        busy: watch::Sender<bool>,
        music: Arc<AtomicBool>,
        dir: tempfile::TempDir,
    }

    impl Bench {
        fn new(phone: Phone) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let bench = Self {
                store: Arc::new(PhotoStore::open(dir.path().join("photos"))),
                phone: Arc::new(phone),
                busy: watch::Sender::new(false),
                music: Arc::default(),
                dir,
            };
            bench.store.book_is(&bench.phone.book());
            bench
        }

        /// The power went: what is on the disk is all there is.
        fn restart(&mut self) {
            self.store = Arc::new(PhotoStore::open(self.dir.path().join("photos")));
            self.store.book_is(&self.phone.book());
            self.phone.asked.lock().unwrap().clear();
        }

        /// One read as the reader starts it.
        fn job(&self) -> impl Future<Output = Option<PhotosEnd>> + Send + use<> {
            let (phone, store) = (Arc::clone(&self.phone), Arc::clone(&self.store));
            let (music, busy) = (Arc::clone(&self.music), self.busy.subscribe());
            async move {
                let favourites = !phone.no_favourites.load(Ordering::SeqCst);
                let streams = move || music.load(Ordering::SeqCst);
                read_photos(&*phone, &store, PHONE, favourites, streams, busy).await
            }
        }

        fn photos(&self) -> Vec<Option<String>> {
            let known = self.store.known(Some(PHONE));
            let book = self.phone.book();
            book.iter().map(|c| known.photo_of(c)).collect()
        }

        /// Whether each of the phone's photos is shown, and nothing else.
        fn complete(&self) -> bool {
            let shown = self.photos();
            let there = self.phone.photos.iter().map(Option::is_some);
            shown.len() == self.phone.photos.len() && shown.iter().map(Option::is_some).eq(there)
        }

        fn change(&mut self, change: impl FnOnce(&mut Phone)) {
            change(Arc::get_mut(&mut self.phone).unwrap());
        }
    }

    use Part::{Contacts, Favourites};

    #[tokio::test(start_paused = true)]
    async fn the_favourites_come_first_and_then_the_book_in_slices() {
        let mut phone = Phone::new(60);
        phone.favourites = vec![30, 33];
        let b = Bench::new(phone);
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        let slices = [
            (Favourites, 0, 25),
            (Contacts, 0, 25),
            (Contacts, 25, 25),
            (Contacts, 50, 25),
        ];
        assert_eq!(b.phone.slices(), slices);
        assert!(b.complete());
        assert_eq!(b.phone.opened.load(Ordering::SeqCst), 1);
        assert_eq!(b.phone.open.load(Ordering::SeqCst), 0);
        assert!((1..=4).contains(&b.store.changes()), "once a slice");
        // Nothing is asked for a second time.
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        assert_eq!(b.phone.slices().len(), 4);
        assert_eq!(b.phone.opened.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn with_music_less_is_read_at_once_and_no_session_waits() {
        let b = Bench::new(Phone::new(40));
        b.phone.no_favourites.store(true, Ordering::SeqCst);
        b.music.store(true, Ordering::SeqCst);
        let job = tokio::spawn(b.job());
        // In the middle of the first pause.
        tokio::time::sleep(secs(6)).await;
        assert_eq!(b.phone.slices(), [(Contacts, 0, 5)]);
        assert_eq!(b.phone.open.load(Ordering::SeqCst), 0);
        tokio::time::sleep(secs(10)).await;
        assert_eq!(b.phone.slices()[1..], [(Contacts, 5, 5)]);
        // The music is over.
        b.music.store(false, Ordering::SeqCst);
        assert_eq!(job.await.unwrap(), Some(PhotosEnd::Done));
        let slices = b.phone.slices();
        assert_eq!(slices[2..], [(Contacts, 10, 25), (Contacts, 35, 25)]);
        assert!(b.complete());
        assert_eq!(b.phone.opened.load(Ordering::SeqCst), 3);
        assert_eq!(b.phone.overlaps.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_ends_it_at_once_and_it_goes_on_later() {
        let b = Bench::new(Phone::new(60));
        let job = tokio::spawn(b.job());
        while b.phone.slices().len() < 3 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let ended = Instant::now();
        b.busy.send_replace(true);
        assert_eq!(job.await.unwrap(), None);
        assert!(ended.elapsed() < Duration::from_millis(1));
        assert_eq!(b.phone.open.load(Ordering::SeqCst), 0);
        assert_eq!(b.job().await, None, "nor does it begin in a call");
        b.busy.send_replace(false);
        b.phone.asked.lock().unwrap().clear();
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        assert_eq!(b.phone.slices(), [(Contacts, 25, 25), (Contacts, 50, 25)]);
        assert!(b.complete());
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_power_cut_it_goes_on_where_it_stopped() {
        let mut b = Bench::new(Phone::new(60));
        let job = tokio::spawn(b.job());
        while b.phone.slices().len() < 3 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        job.abort();
        assert!(job.await.is_err());
        b.restart();
        assert!(b.photos()[0].is_some(), "before the phone is there");
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        assert_eq!(b.phone.slices(), [(Contacts, 25, 25), (Contacts, 50, 25)]);
        assert!(b.complete());
        b.restart();
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        assert_eq!(b.phone.slices(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_changed_and_a_removed_photo_are_noticed() {
        let mut b = Bench::new(Phone::new(10));
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        b.change(|phone| {
            (phone.photos[0], phone.photos[3]) = (photo(200), None);
            // Somebody new makes it another book.
            phone.photos.push(photo(201));
        });
        b.store.book_is(&b.phone.book());
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        assert!(b.complete());
        assert_eq!(b.photos()[0], Some(address(200)));
        assert_eq!(b.photos()[10], Some(address(201)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_card_that_cannot_be_read_costs_only_itself() {
        let mut phone = Phone::new(40);
        phone.poison = Some(21);
        let b = Bench::new(phone);
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        let photos = b.photos();
        for (i, shown) in photos.iter().enumerate() {
            assert_eq!(shown.is_some(), i % 3 == 0 && i != 21, "{i}");
        }
        assert_eq!(b.phone.open.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_photo_that_is_too_large_or_broken_costs_only_itself() {
        let mut phone = Phone::new(30);
        let big = "A".repeat(2 * MAX_BYTES);
        phone.limit = MAX_BYTES;
        (phone.photos[4], phone.photos[7]) = (Some(big), Some("%%broken%%".into()));
        let b = Bench::new(phone);
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        let photos = b.photos();
        for (i, shown) in photos.iter().enumerate() {
            assert_eq!(shown.is_some(), i % 3 == 0, "{i}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_ends_it_and_a_link_that_drops_is_tried_with_less() {
        let mut phone = Phone::new(5);
        phone.refuses = Some(REFUSED);
        let mut b = Bench::new(phone);
        let refused = Some(PhotosEnd::Failed(Reason::Refused));
        assert_eq!(b.job().await, refused);
        b.change(|phone| (phone.refuses, phone.limit) = (None, usize::MAX));
        b.change(|phone| phone.poison = Some(0));
        // Fewer and fewer, until the one that is to blame is alone.
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        // At the end it gets a second chance.
        let slices = [(0, 25), (0, 6), (0, 1), (1, 1), (2, 2), (4, 4), (0, 1)];
        let slices = slices.map(|(from, count)| (Contacts, from, count));
        assert_eq!(b.phone.slices()[1..], slices);
    }

    #[tokio::test(start_paused = true)]
    async fn an_empty_answer_in_the_middle_is_asked_for_again() {
        let mut phone = Phone::new(300);
        phone.empty_at = vec![1];
        let b = Bench::new(phone);
        assert_eq!(b.job().await, Some(PhotosEnd::Failed(Reason::Other)));
        assert!(!b.complete());
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        assert!(b.complete());
    }

    #[tokio::test(start_paused = true)]
    async fn a_link_that_is_bad_for_a_while_costs_nobody_the_photo() {
        let mut phone = Phone::new(100);
        phone.bad = 4;
        phone.no_favourites = true.into();
        let b = Bench::new(phone);
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        assert!(b.complete());
        let slices = b.phone.slices();
        assert_eq!(
            slices[slices.len() - 2..],
            [(Contacts, 1, 1), (Contacts, 0, 1)]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_phone_that_sends_too_much_each_time_is_left_in_peace() {
        let mut phone = Phone::new(828);
        phone.limit = 0;
        let b = Bench::new(phone);
        let mut jobs = 0;
        while b.job().await != Some(PhotosEnd::Done) {
            jobs += 1;
            assert!(jobs < 5);
        }
        let asked = b.phone.slices().len();
        assert!(asked < 30, "{asked}");
        assert_eq!(b.job().await, Some(PhotosEnd::Done));
        assert_eq!(b.phone.slices().len(), asked);
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_stored_when_a_call_came_can_be_seen_in_the_store() {
        let mut phone = Phone::new(10);
        let busy = watch::Sender::new(false);
        phone.calls = Some(busy.clone());
        phone.no_favourites = true.into();
        let mut b = Bench::new(phone);
        b.busy = busy;
        assert_eq!(b.job().await, None);
        // The slice is still being written.
        while b.photos().iter().all(Option::is_none) {
            tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(5)))
                .await
                .unwrap();
        }
        assert_eq!(b.store.changes(), 1);
    }

    /// The reader with this phone, and lists that take a second.
    struct Drive {
        bench: Bench,
        reader: Reader,
        lists: Outcomes,
    }

    impl Drive {
        fn new(phone: Phone, refresh_min: u32) -> Self {
            Self {
                bench: Bench::new(phone),
                reader: Reader::new(refresh_min),
                lists: [Some(Outcome::Read); 3],
            }
        }

        /// Lets `s` seconds pass, with a look at the link in each.
        async fn run(&mut self, phone: Option<&str>, s: u64) {
            for _ in 0..s {
                let busy = *self.bench.busy.borrow();
                let (from, lists) = (Arc::clone(&self.bench.phone), self.lists);
                self.reader.poll(phone, busy, |_, order| async move {
                    tokio::time::sleep(order.delay).await;
                    from.only_one();
                    let read = (from.now(), order.folders.clone());
                    from.lists.lock().unwrap().push(read);
                    tokio::time::sleep(secs(1)).await;
                    let asked = |f: Folder| order.folders.contains(&f);
                    let mut outcomes = lists;
                    for (folder, outcome) in Folder::ALL.into_iter().zip(&mut outcomes) {
                        *outcome = outcome.filter(|_| asked(folder));
                    }
                    Some(outcomes)
                });
                self.reader.poll_photos(|_, favourites| {
                    let phone = &self.bench.phone;
                    phone.no_favourites.store(!favourites, Ordering::SeqCst);
                    self.bench.job()
                });
                tokio::time::sleep(secs(1)).await;
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_lists_and_a_call_go_first() {
        let mut d = Drive::new(Phone::new(100), 0);
        d.run(Some(PHONE), 5).await;
        assert!(d.bench.phone.asked().is_empty());
        d.run(Some(PHONE), 5).await;
        let asked = d.bench.phone.asked();
        let lists = d.bench.phone.lists.lock().unwrap().clone();
        assert!(asked[0].0 > lists[0].0, "{asked:?} after {lists:?}");
        assert_eq!(asked[0].1, Favourites);

        // A call: nothing is asked for, and after it the calls come before the photos.
        d.bench.busy.send_replace(true);
        let before = d.bench.phone.asked().len();
        d.run(Some(PHONE), 60).await;
        assert_eq!(d.bench.phone.asked().len(), before);
        d.bench.busy.send_replace(false);
        d.run(Some(PHONE), 60).await;
        let lists = d.bench.phone.lists.lock().unwrap().clone();
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[1].1, [Folder::Calls]);
        assert!(d.bench.phone.asked()[before].0 > lists[1].0);
        assert_eq!(d.bench.phone.overlaps.load(Ordering::SeqCst), 0);
        assert!(d.bench.complete());

        // Nothing more while the phone stays, and nothing without it.
        let all = d.bench.phone.asked().len();
        d.run(Some(PHONE), 600).await;
        d.run(None, 60).await;
        assert_eq!(d.bench.phone.asked().len(), all);
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_that_is_due_stops_the_photos_and_a_phone_that_leaves_too() {
        let mut phone = Phone::new(300);
        phone.takes = secs(5);
        let mut d = Drive::new(phone, 0);
        d.run(Some(PHONE), 30).await;
        assert!(!d.bench.phone.asked().is_empty());
        assert_eq!(d.bench.phone.open.load(Ordering::SeqCst), 1);
        d.reader.read_again();
        d.run(Some(PHONE), 4).await;
        assert_eq!(d.bench.phone.lists.lock().unwrap().len(), 2);
        assert_eq!(d.bench.phone.overlaps.load(Ordering::SeqCst), 0);
        let before = d.bench.phone.asked().len();
        d.run(Some(PHONE), 30).await;
        assert!(d.bench.phone.asked().len() > before);
        d.run(None, 1).await;
        let before = d.bench.phone.asked().len();
        d.run(None, 60).await;
        assert_eq!(d.bench.phone.asked().len(), before);
        assert_eq!(d.bench.phone.open.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_phone_that_refuses_photos_changes_nothing_for_its_lists() {
        let mut phone = Phone::new(5);
        phone.refuses = Some(REFUSED);
        let mut d = Drive::new(phone, 30);
        d.run(Some(PHONE), 3 * 3600).await;
        let lists = d.bench.phone.lists.lock().unwrap().clone();
        let times: Vec<u64> = lists.iter().map(|(at, _)| *at).collect();
        // Every half hour, as without photos.
        assert!((5..=7).contains(&times.len()), "{times:?}");
        assert!(
            times
                .windows(2)
                .all(|w| (1800..1810).contains(&(w[1] - w[0])))
        );
        // At the start, then after 5, 15, 60 and 60 min.
        let tries = d.bench.phone.refused.load(Ordering::SeqCst);
        assert!((4..=5).contains(&tries), "{tries} tries");
        // It lets go of them for one connection only for a while.
        d.bench.change(|phone| phone.refuses = None);
        d.run(Some(PHONE), 3700).await;
        assert!(d.bench.complete());
    }

    #[tokio::test(start_paused = true)]
    async fn without_contacts_no_photos_are_asked_for() {
        let mut d = Drive::new(Phone::new(5), 0);
        d.lists[0] = Some(Outcome::Failed(Reason::SwitchOff));
        d.run(Some(PHONE), 300).await;
        assert!(d.bench.phone.asked().is_empty());
        // One of the other lists that is off is no reason, and is asked for on time.
        d.run(None, 1).await;
        d.lists = [
            Outcome::Read,
            Outcome::Failed(Reason::SwitchOff),
            Outcome::Read,
        ]
        .map(Some);
        d.run(Some(PHONE), 300).await;
        assert!(d.bench.complete());
        assert!(
            d.bench
                .phone
                .slices()
                .iter()
                .all(|(part, ..)| *part == Contacts)
        );
    }
}
