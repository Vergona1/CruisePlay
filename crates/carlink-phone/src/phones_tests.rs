//! Tests of [`Phones`] with made-up phones, and with a power cut at every point.

use std::collections::BTreeSet;

use carlink_core::Contact;

use super::*;
use crate::photos::Cost;
use crate::photos::tests::{address, contact, picture};
use crate::vcard::{CardPhoto, PhotoCard};

pub(crate) const A: &str = "AA:BB:CC:DD:EE:01";
pub(crate) const B: &str = "AA:BB:CC:DD:EE:02";
pub(crate) const C: &str = "AA:BB:CC:DD:EE:03";
const NOW: u64 = 1_800_000_000;

/// Reads the photo of everybody in `book`: the same made-up one for all of them.
pub(crate) fn fill(store: &PhotoStore, phone: &str, book: &[Contact], seed: u8) {
    store.book_is(book);
    while let Some(at) = store.next(phone, false, NOW) {
        let slice = book.iter().skip(at.from.into()).take(2);
        let cards = slice.map(|who| PhotoCard {
            who: Some(who.clone()),
            photo: CardPhoto::Picture(picture(seed)),
        });
        store.take(at, 2, cards.collect(), Cost::default(), NOW);
    }
}

fn people(name: &str) -> Vec<Contact> {
    vec![contact(name, "555-0199"), contact("Mom", "555-0142")]
}

fn names(book: &ContactBook) -> Vec<&str> {
    book.contacts().iter().map(|c| c.name.as_str()).collect()
}

struct Bench {
    dir: tempfile::TempDir,
    with_photos: bool,
}

impl Bench {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            with_photos: true,
        }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// What a start of the program finds.
    fn start(&self) -> Arc<Phones> {
        Arc::new(Phones::new(&PhoneConfig {
            contacts_cache_path: self.at("contacts.json"),
            contact_photos: self.with_photos,
            ..PhoneConfig::default()
        }))
    }

    /// The same, and the power goes after so many changes on the card.
    fn start_for(&self, steps: u32) -> Arc<Phones> {
        let phones = self.start();
        locked(&phones.disk).power = Some(steps);
        phones
    }

    fn index(&self) -> String {
        std::fs::read_to_string(self.at("phones/index.json")).unwrap_or_default()
    }

    fn last_is(&self, phone: &str) {
        reconnect::save_last(&self.at("last-phone"), Some(phone));
    }

    /// The files of the version before: one list for everybody, and photos.
    fn old_files(&self, photos_of: &str, last: &str) {
        let book = people("Ana");
        let old = self.at("contacts.json");
        ContactBook::from_contacts(book.clone()).save(&old).unwrap();
        fill(&PhotoStore::open(photos::folder(&old)), photos_of, &book, 1);
        self.last_is(last);
    }

    /// The names of the folders of phones.
    fn folders(&self) -> BTreeSet<String> {
        let entries = std::fs::read_dir(self.at("phones")).into_iter().flatten();
        let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
        names.filter(|name| name != INDEX).collect()
    }
}

/// A phone sends its lists.
fn sends(phones: &Phones, phone: &str, name: &str, seed: u8) {
    phones.meet(phone);
    let book = people(name);
    phones.save(phone, &ContactBook::from_contacts(book.clone()));
    fill(&phones.photos_to_read(phone), phone, &book, seed);
}

/// Whose names and which photo a phone shows when it comes.
fn shows(phones: &Phones, phone: &str) -> (Vec<String>, Option<String>) {
    let Met { book, photos } = phones.meet(phone);
    let first = book.contacts().first();
    let photo = first.and_then(|c| photos.known(Some(phone)).photo_of(c));
    (names(&book).into_iter().map(str::to_owned).collect(), photo)
}

fn everything(name: &str, seed: u8) -> (Vec<String>, Option<String>) {
    (vec![name.to_owned(), "Mom".to_owned()], Some(address(seed)))
}

fn nothing() -> (Vec<String>, Option<String>) {
    (Vec::new(), None)
}

#[test]
fn three_phones_have_their_own_contacts_and_photos_also_after_a_restart() {
    let bench = Bench::new();
    let phones = bench.start();
    assert!(phones.last().is_none());
    assert_eq!(shows(&phones, A), nothing());
    sends(&phones, A, "Ana", 1);
    assert_eq!(shows(&phones, B), nothing(), "nothing of the first phone");
    sends(&phones, B, "Bo", 2);
    sends(&phones, C, "Cy", 3);
    for phones in [phones, bench.start()] {
        for (phone, name, seed) in [(A, "Ana", 1), (B, "Bo", 2), (C, "Cy", 3), (A, "Ana", 1)] {
            assert_eq!(shows(&phones, phone), everything(name, seed));
            // All was read: the phone is not asked for its photos again.
            let photos = phones.photos_to_read(phone);
            photos.book_is(&people(name));
            assert_eq!(photos.next(phone, true, NOW), None);
        }
    }
    assert_eq!(bench.folders().len(), 3);
    // No path tells whose it is.
    let of_a_phone = |name: &String| name.contains(':') || name.to_uppercase().contains("AABB");
    assert!(!bench.folders().iter().any(of_a_phone));
}

#[test]
fn there_is_one_living_store_for_each_phone() {
    let bench = Bench::new();
    let phones = bench.start();
    let first = phones.meet(A).photos;
    let other = phones.meet(B).photos;
    assert!(Arc::ptr_eq(&first, &phones.meet(A).photos));
    assert!(Arc::ptr_eq(&first, &phones.photos_to_read(A)));
    assert!(!Arc::ptr_eq(&first, &other));
}

#[test]
fn before_a_phone_is_here_those_of_the_last_drive_are_there() {
    let bench = Bench::new();
    let phones = bench.start();
    sends(&phones, A, "Ana", 1);
    sends(&phones, B, "Bo", 2);
    bench.last_is(A);
    let (phone, met) = bench.start().last().unwrap();
    assert_eq!((phone.as_str(), names(&met.book)[0]), (A, "Ana"));
    // Somebody whose contacts never came.
    bench.last_is(C);
    assert!(bench.start().last().is_none());
}

#[tokio::test]
async fn a_picture_is_found_whichever_phone_it_is_from() {
    let bench = Bench::new();
    let phones = bench.start();
    sends(&phones, A, "Ana", 1);
    sends(&phones, B, "Bo", 2);
    assert_eq!(phones.picture(&address(1)).await, Some(picture(1)));
    assert_eq!(phones.picture(&address(2)).await, Some(picture(2)));
    assert_eq!(phones.picture(&address(3)).await, None);
    assert_eq!(phones.picture("contact-photo:../../last-phone").await, None);
    phones.forget(A);
    assert_eq!(phones.picture(&address(1)).await, None);
}

#[test]
fn the_files_of_the_version_before_go_to_the_phone_they_are_from() {
    let bench = Bench::new();
    bench.old_files(A, A);
    let (phone, met) = bench.start().last().unwrap();
    assert_eq!((phone.as_str(), names(&met.book)[0]), (A, "Ana"));
    assert!(!bench.at("contacts.json").exists() && !bench.at("contact-photos").exists());
    // Those two are of the Pi.
    assert!(bench.at("last-phone").exists());
    let folders = bench.folders();
    let phones = bench.start();
    assert_eq!(shows(&phones, A), everything("Ana", 1));
    assert_eq!(shows(&phones, B), nothing());
    assert!(
        bench.folders().is_superset(&folders),
        "the second start changes nothing"
    );
}

#[test]
fn a_power_cut_at_any_point_of_the_take_over_loses_nothing() {
    for steps in 0..50 {
        let bench = Bench::new();
        bench.old_files(A, A);
        let phones = bench.start_for(steps);
        drop(phones.ready());
        let whole = locked(&phones.disk).power != Some(0);
        // Twice, and the second start after the cut is cut as well.
        drop(bench.start_for(1).ready());
        let phones = bench.start();
        assert_eq!(shows(&phones, A), everything("Ana", 1), "{steps} steps");
        assert_eq!(shows(&phones, B), nothing(), "{steps} steps");
        assert_eq!(bench.folders().len(), 1, "{steps} steps");
        assert!(!bench.at("contacts.json").exists() && !bench.at("contact-photos").exists());
        if whole {
            assert!(steps >= 3, "that was too easy: {steps}");
            return;
        }
    }
    panic!("the take-over does not end");
}

#[test]
fn contacts_of_nobody_knows_whom_stay_hidden_until_a_phone_sends_new_ones() {
    // The photos are from the phone before the last one.
    let bench = Bench::new();
    bench.old_files(A, B);
    let phones = bench.start();
    assert!(phones.last().is_none());
    assert_eq!(shows(&phones, B), nothing());
    let known = phones.meet(A);
    assert!(known.book.is_empty(), "they may be of the other one");
    let photo = known.photos.known(Some(A)).photo_of(&people("Ana")[0]);
    assert_eq!(photo, Some(address(1)), "that is of this one for certain");
    assert!(bench.at("contacts.json").exists());
    phones.save(B, &ContactBook::from_contacts(people("Bo")));
    assert!(!bench.at("contacts.json").exists());

    // The photos are of other people.
    let bench = Bench::new();
    bench.old_files(A, A);
    ContactBook::from_contacts(vec![contact("Zoe", "555-0177")])
        .save(&bench.at("contacts.json"))
        .unwrap();
    assert!(bench.start().last().unwrap().1.book.is_empty());

    // There are no photos that would tell.
    let bench = Bench::new();
    bench.old_files(A, A);
    PhotoStore::remove(&bench.at("contact-photos"));
    let phones = bench.start();
    assert!(phones.last().is_none());
    assert_eq!(shows(&phones, A), nothing());
    // Whoever is removed, they may be of that phone.
    phones.begin_forget(C);
    assert!(!bench.at("contacts.json").exists());
}

#[test]
fn a_removed_phone_leaves_nothing_whenever_the_power_goes() {
    for steps in 0..50 {
        let bench = Bench::new();
        let phones = bench.start();
        sends(&phones, A, "Ana", 1);
        sends(&phones, B, "Bo", 2);
        locked(&phones.disk).power = Some(steps);
        phones.begin_forget(A);
        if steps == 0 {
            // It was not written down, and the pairing is still there.
            assert_eq!(shows(&bench.start(), A), everything("Ana", 1));
            continue;
        }
        phones.forget(A);
        let whole = locked(&phones.disk).power != Some(0);
        drop(bench.start_for(2).ready());
        let phones = bench.start();
        for phone in phones.deleting() {
            assert_eq!(phone, A);
            assert_eq!(bench.folders().len(), 1, "the files are gone already");
            phones.forget(&phone);
        }
        assert!(phones.deleting().is_empty());
        assert!(bench.start().deleting().is_empty());
        let index = std::fs::read_to_string(bench.at("phones/index.json")).unwrap();
        assert!(!index.contains(A) && index.contains(B));
        assert_eq!(bench.folders().len(), 1, "{steps} steps");
        assert_eq!(shows(&phones, B), everything("Bo", 2));
        assert_eq!(shows(&phones, A), nothing());
        if whole {
            return;
        }
    }
    panic!("the removal does not end");
}

#[test]
fn what_comes_late_does_not_bring_a_removed_phone_back() {
    let bench = Bench::new();
    let phones = bench.start();
    phones.meet(A);
    let mut gone = phones.gone();
    let late = phones.photos_to_read(A);
    let book = people("Ana");
    late.book_is(&book);
    let at = late.next(A, false, NOW).unwrap();
    phones.begin_forget(A);
    phones.save(A, &ContactBook::from_contacts(book.clone()));
    phones.forget(A);
    assert_eq!(gone.try_recv().unwrap(), A);
    let card = PhotoCard {
        who: Some(book[0].clone()),
        photo: CardPhoto::Picture(picture(1)),
    };
    assert!(!late.take(at, 1, vec![card], Cost::default(), NOW));
    late.skip(at, NOW);
    phones.save(A, &ContactBook::from_contacts(book.clone()));
    // Nor a read that only begins now.
    assert!(phones.photos_to_read(A).next(A, false, NOW).is_none());
    phones.photos_of(A).book_is(&book);
    assert!(!bench.index().contains(A));
    assert!(bench.folders().is_empty());
    // Paired again it is a new one.
    sends(&phones, A, "Ana", 1);
    assert_eq!(shows(&bench.start(), A), everything("Ana", 1));
}

/// The card takes nothing from now on, or everything again.
fn card_works(phones: &Phones, works: bool) {
    locked(&phones.disk).power = if works { None } else { Some(0) };
}

#[test]
fn a_write_that_failed_once_loses_nothing_when_the_program_goes_on() {
    let bench = Bench::new();
    let phones = bench.start_for(0);
    phones.meet(A);
    // Still not: the next start would not find them.
    phones.save(A, &ContactBook::from_contacts(people("Ana")));
    assert!(bench.folders().is_empty());
    card_works(&phones, true);
    phones.save(A, &ContactBook::from_contacts(people("Ana")));
    fill(&phones.photos_to_read(A), A, &people("Ana"), 1);
    assert_eq!(shows(&phones, A), everything("Ana", 1));
    assert_eq!(shows(&bench.start(), A), everything("Ana", 1));

    // Also when only photos come.
    let bench = Bench::new();
    let phones = bench.start_for(0);
    phones.meet(A);
    card_works(&phones, true);
    phones.photos_to_read(A);
    assert!(bench.index().contains(A));
}

#[test]
fn a_take_over_that_failed_once_goes_on_in_the_same_run() {
    // At each step, and then the phone comes, or another one sends its contacts.
    for steps in 0..3 {
        for first in [A, B] {
            let bench = Bench::new();
            bench.old_files(A, A);
            let phones = bench.start_for(steps);
            drop(phones.ready());
            phones.save(A, &ContactBook::from_contacts(people("New")));
            card_works(&phones, true);
            if first == B {
                sends(&phones, B, "Bo", 2);
            }
            assert_eq!(shows(&phones, A), everything("Ana", 1), "{steps} steps");
            sends(&phones, A, "Ann", 3);
            assert_eq!(names(&bench.start().meet(A).book)[0], "Ann");
            assert!(!bench.at("contacts.json").exists());
        }
    }
}

#[test]
fn a_phone_paired_again_after_a_removal_that_the_card_refused_is_a_new_one() {
    let removed = || {
        let bench = Bench::new();
        let phones = bench.start();
        sends(&phones, A, "Ana", 1);
        phones.begin_forget(A);
        card_works(&phones, false);
        phones.forget(A);
        assert!(bench.index().contains(A));
        // bluetoothd starts anew: a pairing that is there now is a new one.
        assert!(phones.deleting().is_empty());
        (bench, phones)
    };
    // The card works again when it is paired.
    let (bench, phones) = removed();
    card_works(&phones, true);
    phones.paired();
    assert!(!bench.index().contains(A) && bench.folders().is_empty());
    assert!(bench.start().deleting().is_empty());

    // Or only when it has sent its contacts.
    let (bench, phones) = removed();
    phones.paired();
    assert_eq!(shows(&phones, A), nothing());
    card_works(&phones, true);
    phones.save(A, &ContactBook::from_contacts(people("New")));
    fill(&phones.photos_to_read(A), A, &people("New"), 2);
    assert_eq!(shows(&phones, A), everything("New", 2));
    let phones = bench.start();
    assert!(phones.deleting().is_empty());
    assert_eq!(shows(&phones, A), everything("New", 2));
    assert_eq!(bench.folders().len(), 1);
}

#[test]
fn a_removed_phone_does_not_get_the_files_of_the_version_before_again() {
    let bench = Bench::new();
    bench.old_files(A, A);
    let phones = bench.start_for(1);
    assert!(
        phones.last().is_some(),
        "known, but its files are not there"
    );
    card_works(&phones, false);
    phones.begin_forget(A);
    card_works(&phones, true);
    phones.forget(A);
    assert!(!bench.at("contact-photos").exists() && !bench.at("contacts.json").exists());
    assert_eq!(shows(&bench.start(), A), nothing());
}

#[test]
fn a_phone_whose_pairing_stays_keeps_everything() {
    let bench = Bench::new();
    let phones = bench.start();
    sends(&phones, A, "Ana", 1);
    phones.begin_forget(A);
    assert_eq!(phones.deleting(), [A]);
    phones.keep_after_all(A);
    assert!(phones.deleting().is_empty());
    assert_eq!(shows(&bench.start(), A), everything("Ana", 1));
}

/// Makes the photos of this phone look like so many MiB.
fn grow(bench: &Bench, phones: &Phones, phone: &str, mib: u64) {
    let id = locked(&phones.disk).index.id_of(phone).unwrap().to_owned();
    let dir = photos::folder(&bench.at("phones").join(id).join(CONTACTS));
    let file = dir.join(INDEX);
    let text = std::fs::read_to_string(&file).unwrap();
    let mut index: serde_json::Value = serde_json::from_str(&text).unwrap();
    for (_, card) in index["cards"].as_object_mut().unwrap() {
        card["bytes"] = (mib * 1024 * 1024).into();
    }
    std::fs::write(file, index.to_string()).unwrap();
}

#[test]
fn the_photos_of_the_phone_that_was_away_for_longest_make_room() {
    let bench = Bench::new();
    let phones = bench.start();
    let address_of = |n: u8| format!("AA:BB:CC:DD:EE:{n:02X}");
    let comes = |n: u8| {
        sends(&phones, &address_of(n), "Ana", n);
        grow(&bench, &phones, &address_of(n), 30);
    };
    (1..=4).for_each(comes);
    let has_photos = |n: u8| {
        let id = locked(&phones.disk)
            .index
            .id_of(&address_of(n))
            .unwrap()
            .to_owned();
        photos::folder(&bench.at("phones").join(id).join(CONTACTS)).exists()
    };
    // The first one was here again, so the second one is the one to go.
    phones.meet(&address_of(1));
    comes(5);
    assert_eq!(
        [1, 2, 3, 4, 5].map(has_photos),
        [true, false, true, true, true]
    );
    let kept = phones.meet(&address_of(2)).book;
    assert_eq!(names(&kept), ["Ana", "Mom"], "contacts are small and stay");
    // There is room for all that one phone may have.
    phones.photos_to_read(&address_of(2));
    assert_eq!(
        [1, 2, 3, 4, 5].map(has_photos),
        [true, false, false, true, true]
    );
}

#[test]
fn only_so_many_phones_are_remembered() {
    let bench = Bench::new();
    let phones = bench.start();
    sends(&phones, A, "Ana", 1);
    for n in 0..MAX_PHONES {
        phones.meet(&format!("AA:BB:CC:DD:FF:{n:02X}"));
    }
    assert!(bench.folders().is_empty(), "the others have sent nothing");
    assert_eq!(locked(&phones.disk).index.phones.len(), MAX_PHONES);
    assert_eq!(shows(&phones, A), nothing());
}

#[test]
fn a_damaged_list_of_the_phones_starts_anew_and_an_unreadable_one_is_left_alone() {
    let bench = Bench::new();
    sends(&bench.start(), A, "Ana", 1);
    std::fs::write(bench.at("phones/index.json"), "{\"vers").unwrap();
    std::fs::create_dir(bench.at("phones/not ours")).unwrap();
    let phones = bench.start();
    assert_eq!(shows(&phones, A), nothing());
    let left = bench.folders();
    assert_eq!(
        left,
        BTreeSet::from(["not ours".to_owned()]),
        "nobody knows whose"
    );
    sends(&phones, A, "Ana", 1);
    assert_eq!(shows(&bench.start(), A), everything("Ana", 1));

    let folders = bench.folders();
    let index = bench.at("phones/index.json");
    let good = std::fs::read(&index).unwrap();
    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir(&index).unwrap();
    let phones = bench.start();
    sends(&phones, A, "Bo", 2);
    phones.forget(B);
    std::fs::remove_dir(&index).unwrap();
    std::fs::write(&index, good).unwrap();
    assert_eq!(bench.folders(), folders);
    assert_eq!(shows(&bench.start(), A), everything("Ana", 1));
}

#[test]
fn switched_off_the_photos_go_and_the_contacts_stay() {
    let mut bench = Bench::new();
    bench.old_files(A, A);
    bench.with_photos = false;
    let phones = bench.start();
    assert_eq!(names(&phones.meet(A).book), ["Ana", "Mom"]);
    assert!(phones.photos_to_read(A).next(A, false, NOW).is_none());
    let id = bench.folders().pop_first().unwrap();
    let home = bench.at("phones").join(id);
    assert!(home.join(CONTACTS).exists() && !photos::folder(&home.join(CONTACTS)).exists());
}

#[tokio::test]
async fn without_a_place_nothing_is_stored() {
    let phones = Arc::new(Phones::off());
    assert!(phones.last().is_none());
    phones.save(A, &ContactBook::from_contacts(people("Ana")));
    assert!(phones.meet(A).book.is_empty());
    phones.begin_forget(A);
    phones.forget(A);
    assert_eq!(phones.picture(&address(1)).await, None);
}

#[cfg(unix)]
#[test]
fn nobody_else_can_look_into_the_folders() {
    use std::os::unix::fs::PermissionsExt as _;
    let bench = Bench::new();
    sends(&bench.start(), A, "Ana", 1);
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let home = bench
        .at("phones")
        .join(bench.folders().pop_first().unwrap());
    for folder in [
        bench.at("phones"),
        home.clone(),
        home.join("contact-photos"),
    ] {
        assert_eq!(mode(&folder), 0o700);
    }
    assert_eq!(mode(&bench.at("phones/index.json")), 0o600);
    assert_eq!(mode(&home.join(CONTACTS)), 0o600);
}

#[test]
fn a_new_name_is_another_one_each_time() {
    let names: BTreeSet<String> = (0..100).map(|_| new_id()).collect();
    assert!(names.len() == 100 && names.iter().all(|name| is_id(name)));
}
