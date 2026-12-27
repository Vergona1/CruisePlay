//! The photos of the contacts, kept beside the phone book cache, and how far the phone
//! was asked for them.
//!
//! Photos are personal data like the contacts: they stay on the device, the folder has mode
//! 0700 and its files 0600, and nothing here logs whose they are. A file is named by the
//! hash of what is in it, so two contacts with the same photo share it and a changed photo
//! has a new address ([`contact_photo`]). `index.json` says which card has which photo. A
//! card is known there by a hash of its name and numbers and never by its place in the
//! book, which moves when somebody is added.
//!
//! The book is read in slices, and the power may go after any of them. Each slice is
//! written down as a whole: first its files, then the index with the place of the next one.
//! What only the first step has reached is removed at the next start and read again.
//!
//! [`crate::photo_read`] does the reading.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use carlink_core::contact_photo::{self, HASH_BYTES, HASH_CHARS};
use carlink_core::{Contact, fsutil};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::PhoneError;
use crate::number;
use crate::vcard::{CardPhoto, MAX_CONTACTS, PhotoCard};

/// Most bytes of all photos together. 800 contacts of an iPhone had about 5 MB.
const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
/// A photo that was changed on the phone changes nothing in its lists, so all of them are
/// looked at again after this time.
const AGAIN_AFTER_S: u64 = 7 * 24 * 60 * 60;
/// Most favourites that are asked for.
pub const MAX_FAVOURITES: u16 = 50;
/// So far behind the end of the known book it is given up to wait for its last slice.
const BEHIND_THE_END: usize = 100;
const INDEX: &str = "index.json";
/// Another number makes an index of an older version count for nothing.
const VERSION: u32 = 1;

/// The folder of the photos.
pub fn folder(contacts_cache: &Path) -> PathBuf {
    contacts_cache.with_file_name("contact-photos")
}

/// Whose photos are asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// The favourites come first: they are on the first page of the phone screen.
    Favourites,
    /// Everybody.
    Contacts,
}

/// The next cards to ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// Of which list.
    pub part: Part,
    /// The first card, counted from 0 in the order of the phone.
    pub from: u16,
    /// In which pass. An answer that comes after another phone took over has an old one.
    pass: u32,
}

impl Place {
    /// How many cards there may be from here on.
    pub fn left(self) -> u16 {
        match self.part {
            Part::Favourites => MAX_FAVOURITES.saturating_sub(self.from).max(1),
            Part::Contacts => u16::MAX - self.from,
        }
    }
}

/// What one slice cost.
#[derive(Debug, Clone, Copy, Default)]
pub struct Cost {
    /// Bytes that came over the air.
    pub bytes: u64,
    /// How long that took.
    pub took: Duration,
}

/// What one pass through the book has brought. For the log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Totals {
    cards: u64,
    unusable: u64,
    bytes: u64,
    ms: u64,
}

/// The photo of one card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    /// Its address, with the name of the file in it.
    photo: String,
    bytes: u64,
    /// The pass that saw it last.
    pass: u32,
}

/// `index.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Index {
    version: u32,
    /// The phone they are from, by its address, as in `last-phone`.
    phone: String,
    /// The book the last pass began with: [`book_print`].
    book: String,
    pass: u32,
    /// Where the pass goes on. `None`: it is over.
    at: Option<Place>,
    /// When the last whole pass ended, seconds since 1970.
    done_s: Option<u64>,
    /// Cards were stepped over in this pass: nothing can be said of what it did not see.
    skipped: bool,
    read: Totals,
    /// By [`card_key`].
    cards: BTreeMap<String, Kept>,
}

/// The book that the phone gave last.
#[derive(Debug, Default)]
struct Book {
    print: String,
    len: usize,
}

#[derive(Debug, Default)]
struct State {
    index: Index,
    /// `None` until the contacts were read since the start.
    book: Option<Book>,
}

/// The stored photos. One that is [`off`](Self::off) has none and asks for none.
#[derive(Debug, Default)]
pub struct PhotoStore {
    dir: Option<PathBuf>,
    /// Held for a moment only, never while a file is written.
    state: Mutex<State>,
    /// One slice is written at a time.
    writing: Mutex<()>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The first bytes of the SHA-256.
fn hash(parts: &[&[u8]]) -> [u8; HASH_BYTES] {
    let mut sha = Sha256::new();
    for part in parts {
        sha.update(part);
    }
    let digest = sha.finalize();
    let mut short = [0; HASH_BYTES];
    short.copy_from_slice(&digest[..HASH_BYTES]);
    short
}

/// The address of the photo with this in its file.
pub fn address_of(file: &[u8]) -> String {
    contact_photo::address(&hash(&[file]))
}

/// A hash as text.
fn hex(hash: [u8; HASH_BYTES]) -> String {
    let address = contact_photo::address(&hash);
    contact_photo::hash_of(&address).unwrap_or_default().into()
}

/// What tells one card from another: its name and its numbers, in any order and however
/// they are written.
fn card_key(card: &Contact) -> String {
    let numbers = card.numbers.iter();
    let numbers: BTreeSet<String> = numbers
        .filter_map(|n| number::match_key(&n.number))
        .collect();
    let numbers: Vec<String> = numbers.into_iter().collect();
    hex(hash(&[
        card.name.as_bytes(),
        b"\n",
        numbers.join(",").as_bytes(),
    ]))
}

/// The same for the whole book, in any order.
fn book_print(contacts: &[Contact]) -> String {
    let mut keys: Vec<String> = contacts.iter().map(card_key).collect();
    keys.sort_unstable();
    hex(hash(&[keys.join(",").as_bytes()]))
}

/// Which card has which photo, at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Known(Arc<HashMap<String, String>>);

impl Known {
    /// The address of the photo of this card.
    pub fn photo_of(&self, card: &Contact) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&card_key(card)).cloned()
    }
}

impl PhotoStore {
    /// No photos: nothing is read, shown or stored.
    pub fn off() -> Self {
        Self::default()
    }

    /// The photos in `dir`. What is damaged counts as not there, and is asked for again.
    /// Blocks.
    pub fn open(dir: PathBuf) -> Self {
        let mut index = load_index(&dir.join(INDEX));
        let before = index.cards.len();
        index.cards.retain(|_, kept| {
            let file = file_of(&dir, &kept.photo);
            let len = file.and_then(|file| std::fs::metadata(file).ok());
            len.is_some_and(|m| m.is_file() && m.len() == kept.bytes)
        });
        if index.cards.len() < before {
            tracing::info!("photos of contacts are missing; all are read again");
            (index.at, index.done_s) = (None, None);
        }
        if dir.is_dir() {
            only_for_us(&dir);
            sweep(&dir, &index);
        }
        Self {
            dir: Some(dir),
            state: Mutex::new(State { index, book: None }),
            writing: Mutex::default(),
        }
    }

    /// Removes what an earlier start has stored in `dir`. Blocks.
    pub fn remove(dir: &Path) {
        if !dir.is_dir() {
            return;
        }
        sweep(dir, &Index::default());
        let gone = fsutil::remove(&dir.join(INDEX)).map_err(PhoneError::from);
        let gone = gone.and_then(|()| Ok(std::fs::remove_dir(dir)?));
        match gone {
            Ok(()) => tracing::info!("stored photos of contacts removed"),
            Err(e) => tracing::warn!(error = %e, "stored photos of contacts not all removed"),
        }
    }

    /// What can be shown while `phone` is connected (by its address; `None` when it is not
    /// known, or before the first one). Another phone than the one they are from has none.
    pub fn known(&self, phone: Option<&str>) -> Known {
        let state = locked(&self.state);
        let index = &state.index;
        if phone.is_some_and(|phone| !phone.eq_ignore_ascii_case(&index.phone)) {
            return Known::default();
        }
        let cards = index.cards.iter();
        let cards = cards.map(|(card, kept)| (card.clone(), kept.photo.clone()));
        Known(Arc::new(cards.collect()))
    }

    /// The picture file behind an address, or `None` when there is none.
    pub async fn picture(self: &Arc<Self>, address: &str) -> Option<Vec<u8>> {
        // Looked at before anything is made of it: it comes from outside.
        contact_photo::hash_of(address)?;
        let (store, address) = (Arc::clone(self), address.to_owned());
        tokio::task::spawn_blocking(move || store.load(&address))
            .await
            .ok()?
    }

    fn load(&self, address: &str) -> Option<Vec<u8>> {
        let file = file_of(self.dir.as_ref()?, address)?;
        let bytes = fsutil::read_optional(&file).ok()??;
        if address_of(&bytes) == address {
            return Some(bytes);
        }
        // The card has lost some of it. Missed at the next start, it is asked for again.
        let _ = fsutil::remove(&file);
        None
    }

    /// The contacts of the phone were read just now.
    pub fn book_is(&self, contacts: &[Contact]) {
        if self.dir.is_none() {
            return;
        }
        let (print, len) = (book_print(contacts), contacts.len());
        locked(&self.state).book = Some(Book { print, len });
    }

    /// What to ask `phone` for next. `None`: nothing for now, because all was read not long
    /// ago and nobody was added or changed since. `favourites`: the phone shares them.
    pub fn next(&self, phone: &str, favourites: bool, now_s: u64) -> Option<Place> {
        self.dir.as_ref()?;
        let mut state = locked(&self.state);
        let State { index, book } = &mut *state;
        let book = book.as_ref()?;
        if !index.phone.eq_ignore_ascii_case(phone) {
            // Like the phone book: the one of the last phone is kept.
            *index = Index {
                version: VERSION,
                phone: phone.to_owned(),
                pass: index.pass,
                ..Index::default()
            };
        }
        if index.at.is_none() {
            // A clock that was wrong counts as a long time too.
            let old = |done: u64| now_s.abs_diff(done) >= AGAIN_AFTER_S;
            if index.book == book.print && !index.done_s.is_none_or(old) {
                return None;
            }
            index.pass = index.pass.wrapping_add(1);
            index.book.clone_from(&book.print);
            (index.read, index.skipped) = (Totals::default(), false);
            index.at = Some(Place {
                part: Part::Favourites,
                from: 0,
                pass: index.pass,
            });
        }
        if let Some(at) = index.at.as_mut()
            && at.part == Part::Favourites
            && !favourites
        {
            (at.part, at.from) = (Part::Contacts, 0);
        }
        index.at
    }

    /// Takes in the cards from `place` on, of which `asked` were asked for, and writes them
    /// down. `true` when a photo is new, changed or gone. Blocks.
    pub fn take(
        &self,
        place: Place,
        asked: u16,
        cards: Vec<PhotoCard>,
        cost: Cost,
        now_s: u64,
    ) -> bool {
        let Some(dir) = &self.dir else { return false };
        let _one = locked(&self.writing);
        let (mut stored, mut total) = {
            let state = locked(&self.state);
            if state.index.at != Some(place) {
                // From a read that was given up, or of another phone.
                return false;
            }
            let photos = state.index.cards.values();
            let stored: BTreeMap<String, u64> =
                photos.map(|k| (k.photo.clone(), k.bytes)).collect();
            let total: u64 = stored.values().sum();
            (stored, total)
        };

        let mut unusable = 0;
        let mut seen = Vec::new();
        let returned = cards.len();
        for PhotoCard { who, photo } in cards {
            let photo = match photo {
                CardPhoto::None => None,
                CardPhoto::Unusable => {
                    unusable += 1;
                    None
                }
                CardPhoto::Picture(file) => {
                    let photo = address_of(&file);
                    let bytes = file.len() as u64;
                    let there = stored.contains_key(&photo)
                        || (total + bytes <= MAX_TOTAL_BYTES && store_file(dir, &photo, &file));
                    if there {
                        if stored.insert(photo.clone(), bytes).is_none() {
                            total += bytes;
                        }
                        Some((photo, bytes))
                    } else {
                        unusable += 1;
                        None
                    }
                }
            };
            if let Some(who) = who {
                seen.push((card_key(&who), photo));
            }
        }

        let mut state = locked(&self.state);
        let State { index, book } = &mut *state;
        if index.at != Some(place) {
            return false;
        }
        let pass = index.pass;
        let mut changed = false;
        for (card, photo) in seen {
            // The same card twice, or a favourite: the photo that came first counts.
            if index.cards.get(&card).is_some_and(|k| k.pass == pass) {
                continue;
            }
            match photo {
                Some((photo, bytes)) => {
                    let kept = Kept { photo, bytes, pass };
                    let new = kept.photo.clone();
                    let old = index.cards.insert(card, kept);
                    changed |= old.is_none_or(|old| old.photo != new);
                }
                None => changed |= index.cards.remove(&card).is_some(),
            }
        }
        index.read.cards += returned as u64;
        index.read.unusable += unusable;
        index.read.bytes += cost.bytes;
        index.read.ms += u64::try_from(cost.took.as_millis()).unwrap_or(u64::MAX);
        let over = go_on(index, book.as_ref(), place, asked, returned);
        if over {
            changed |= finish(index, book.as_ref(), now_s);
        }
        self.write_down(dir, state, over);
        changed
    }

    /// Steps over the card at `place`, which cannot be read. Blocks.
    pub fn skip(&self, place: Place) {
        let Some(dir) = &self.dir else { return };
        let _one = locked(&self.writing);
        let mut state = locked(&self.state);
        if state.index.at == Some(place) {
            state.index.skipped = true;
            state.index.at = Some(Place {
                from: place.from.saturating_add(1),
                ..place
            });
            self.write_down(dir, state, false);
        }
    }

    /// Writes the index, and then removes the files that nobody has any more.
    fn write_down(&self, dir: &Path, state: MutexGuard<'_, State>, over: bool) {
        let index = state.index.clone();
        drop(state);
        if let Err(e) = save_index(dir, &index) {
            // They are shown from memory; the next start asks for them again.
            tracing::warn!(error = %e, "list of the contact photos not saved");
        } else if over {
            sweep(dir, &index);
        }
    }
}

/// Moves the place behind a slice. `true` at the end of the book.
fn go_on(
    index: &mut Index,
    book: Option<&Book>,
    place: Place,
    asked: u16,
    returned: usize,
) -> bool {
    let from = usize::from(place.from) + returned;
    let whole = returned == usize::from(asked);
    if place.part == Part::Favourites {
        let more = whole && from < usize::from(MAX_FAVOURITES);
        index.at = Some(if more {
            Place {
                from: u16::try_from(from).unwrap_or(MAX_FAVOURITES),
                ..place
            }
        } else {
            Place {
                part: Part::Contacts,
                from: 0,
                ..place
            }
        });
        return false;
    }
    // The phone may count cards that name nobody, so its book can be longer than ours.
    let known = book.map_or(0, |book| book.len);
    let end = returned == 0
        || (!whole && from >= known)
        || from >= (known + BEHIND_THE_END).min(MAX_CONTACTS);
    if returned == 0 && from < known {
        // It says nothing of the cards that it did not send.
        index.skipped = true;
    }
    index.at = (!end).then(|| Place {
        from: u16::try_from(from).unwrap_or(u16::MAX),
        ..place
    });
    end
}

/// The pass is over: what it did not see is gone from the phone. `true` when there was
/// such a photo.
fn finish(index: &mut Index, book: Option<&Book>, now_s: u64) -> bool {
    let before = index.cards.len();
    let pass = index.pass;
    // When somebody was added or removed meanwhile the places have moved, and a card can be
    // missed. The next pass, which comes at once, tells.
    if !index.skipped && book.is_some_and(|book| book.print == index.book) {
        index.cards.retain(|_, kept| kept.pass == pass);
    }
    index.done_s = Some(now_s);
    let Totals {
        cards,
        unusable,
        bytes,
        ms,
    } = index.read;
    tracing::info!(
        cards,
        photos = index.cards.len(),
        unusable,
        bytes,
        seconds = ms.div_ceil(1000),
        "photos of the contacts read"
    );
    index.cards.len() < before
}

/// The file of a photo. `None` when that is no address of one.
fn file_of(dir: &Path, address: &str) -> Option<PathBuf> {
    Some(dir.join(contact_photo::hash_of(address)?))
}

/// Writes one photo. A failure is no reason to stop: that photo is not shown.
fn store_file(dir: &Path, address: &str, file: &[u8]) -> bool {
    let Some(path) = file_of(dir, address) else {
        return false;
    };
    let written = make_folder(dir).and_then(|()| {
        fsutil::write_atomic_private(&path, file)?;
        Ok(())
    });
    if let Err(e) = &written {
        tracing::debug!(error = %e, "photo of a contact not stored");
    }
    written.is_ok()
}

/// Makes the folder, which only our user can look into.
fn make_folder(dir: &Path) -> Result<(), PhoneError> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    Ok(builder.create(dir)?)
}

/// The same for a folder that is there, whoever made it.
fn only_for_us(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::Permissions::from_mode(0o700);
        if let Err(e) = std::fs::set_permissions(dir, mode) {
            tracing::warn!(error = %e, "folder of the contact photos not closed to others");
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn load_index(path: &Path) -> Index {
    let bytes = fsutil::read_optional(path).ok().flatten();
    let index: Option<Index> = bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok());
    index
        .filter(|index| index.version == VERSION)
        .unwrap_or_default()
}

fn save_index(dir: &Path, index: &Index) -> Result<(), PhoneError> {
    let bytes = serde_json::to_vec(index)
        .map_err(|e| PhoneError::Start(format!("contact photo list encoding: {e}")))?;
    make_folder(dir)?;
    fsutil::write_atomic_private(&dir.join(INDEX), &bytes)?;
    Ok(())
}

/// Removes the photos that `index` does not name, and what a cut-off write has left. Files
/// that are not ours stay.
fn sweep(dir: &Path, index: &Index) {
    let photos = index.cards.values();
    let wanted: BTreeSet<&str> = photos
        .filter_map(|kept| contact_photo::hash_of(&kept.photo))
        .collect();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let hash = name.strip_suffix(".tmp").unwrap_or(name);
        let ours = hash.len() == HASH_CHARS && hash.bytes().all(|b| b.is_ascii_hexdigit());
        if ours && (hash != name || !wanted.contains(hash)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use carlink_core::PhoneNumber;

    pub(crate) const PHONE: &str = "AA:BB:CC:DD:EE:01";
    const OTHER_PHONE: &str = "AA:BB:CC:DD:EE:02";
    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 24 * 60 * 60;

    /// A made-up picture, another one for each `seed`.
    pub(crate) fn picture(seed: u8) -> Vec<u8> {
        let mut file = vec![0xff, 0xd8, 0xff];
        file.extend([seed; 40]);
        file
    }

    pub(crate) fn address(seed: u8) -> String {
        address_of(&picture(seed))
    }

    pub(crate) fn contact(name: &str, number: &str) -> Contact {
        Contact {
            name: name.into(),
            numbers: vec![PhoneNumber {
                label: "mobile".into(),
                number: number.into(),
            }],
            address: None,
            photo: None,
        }
    }

    fn card(who: &Contact, seed: Option<u8>) -> PhotoCard {
        PhotoCard {
            who: Some(who.clone()),
            photo: seed.map_or(CardPhoto::None, |seed| CardPhoto::Picture(picture(seed))),
        }
    }

    fn next(store: &PhotoStore, now_s: u64) -> (Part, u16) {
        let at = store.next(PHONE, true, now_s).unwrap();
        (at.part, at.from)
    }

    fn people() -> Vec<Contact> {
        vec![
            contact("Ana", "+1 555 010 2030"),
            contact("Bo", "555-0199"),
            contact("Cy", "555-0142"),
        ]
    }

    /// Reads the whole book in slices of two, as the phone has it.
    fn pass(store: &PhotoStore, book: &[(Contact, Option<u8>)], now_s: u64) -> bool {
        let mut changed = false;
        while let Some(at) = store.next(PHONE, false, now_s) {
            let slice = book.iter().skip(at.from.into()).take(2);
            let slice = slice.map(|(who, seed)| card(who, *seed)).collect();
            changed |= store.take(at, 2, slice, Cost::default(), now_s);
        }
        changed
    }

    /// The names of the files in the folder.
    fn files(dir: &Path) -> BTreeSet<String> {
        let entries = std::fs::read_dir(dir).unwrap().flatten();
        entries
            .map(|e| e.file_name().into_string().unwrap())
            .filter(|name| name != INDEX)
            .collect()
    }

    fn file(seed: u8) -> String {
        contact_photo::hash_of(&address(seed)).unwrap().to_owned()
    }

    #[test]
    fn photos_come_back_after_a_restart_and_share_their_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = folder(&tmp.path().join("contacts.json"));
        let who = people();
        let store = PhotoStore::open(dir.clone());
        assert_eq!(store.next(PHONE, false, NOW), None, "no book yet");
        store.book_is(&who);
        let book: Vec<_> = who.iter().cloned().zip([Some(1), None, Some(1)]).collect();
        assert!(pass(&store, &book, NOW));
        assert_eq!(files(&dir), BTreeSet::from([file(1)]));

        let store = PhotoStore::open(dir.clone());
        let known = store.known(None);
        let photos: Vec<_> = who.iter().map(|c| known.photo_of(c)).collect();
        assert_eq!(photos, [Some(address(1)), None, Some(address(1))]);
        assert_eq!(store.load(&address(1)), Some(picture(1)));
        // The same card, written in another way.
        let ana = contact("Ana", "(555) 010-2030");
        assert_eq!(known.photo_of(&ana), Some(address(1)));
        assert_eq!(known.photo_of(&contact("Ana", "555 010 2031")), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&dir.join(file(1))), 0o600);
            assert_eq!(mode(&dir.join(INDEX)), 0o600);
        }
    }

    #[test]
    fn a_pass_goes_on_where_the_power_went() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        let who = people();
        let store = PhotoStore::open(dir.clone());
        store.book_is(&who);
        let first = store.next(PHONE, true, NOW).unwrap();
        assert_eq!((first.part, first.from), (Part::Favourites, 0));
        let favourites = vec![card(&who[2], Some(3))];
        assert!(store.take(first, 25, favourites, Cost::default(), NOW));
        let second = store.next(PHONE, true, NOW).unwrap();
        assert_eq!((second.part, second.from), (Part::Contacts, 0));
        let slice = vec![card(&who[0], Some(1)), card(&who[1], None)];
        assert!(store.take(second, 2, slice, Cost::default(), NOW));
        drop(store);
        // Written, but the power went before the index was.
        std::fs::write(dir.join(file(9)), picture(9)).unwrap();
        std::fs::write(dir.join(format!("{}.tmp", file(8))), b"half").unwrap();

        let store = PhotoStore::open(dir.clone());
        assert_eq!(files(&dir), BTreeSet::from([file(1), file(3)]));
        store.book_is(&who);
        assert_eq!(next(&store, NOW), (Part::Contacts, 2));
        let third = store.next(PHONE, true, NOW).unwrap();
        // The favourite has its photo already.
        let last = vec![card(&who[2], Some(3))];
        assert!(!store.take(third, 2, last, Cost::default(), NOW));
        assert_eq!(store.next(PHONE, true, NOW), None);
        // An answer that comes late changes nothing.
        let late = vec![card(&who[2], None)];
        assert!(!store.take(third, 2, late, Cost::default(), NOW));
        assert_eq!(store.known(None).photo_of(&who[2]), Some(address(3)));
    }

    #[test]
    fn all_are_read_again_after_a_week_or_when_the_book_has_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PhotoStore::open(tmp.path().join("p"));
        let mut who = people();
        store.book_is(&who);
        let mut book: Vec<_> = who
            .iter()
            .cloned()
            .zip([Some(1), Some(2), Some(3)])
            .collect();
        assert!(pass(&store, &book, NOW));
        // In another order it is the same book.
        who.reverse();
        store.book_is(&who);
        assert_eq!(store.next(PHONE, false, NOW + 6 * DAY), None);

        // One was changed on the phone and one removed there.
        (book[0].1, book[1].1) = (Some(7), None);
        assert!(pass(&store, &book, NOW + 7 * DAY));
        let known = store.known(Some(PHONE));
        let photos: Vec<_> = book.iter().map(|(c, _)| known.photo_of(c)).collect();
        assert_eq!(photos, [Some(address(7)), None, Some(address(3))]);
        assert_eq!(
            files(&tmp.path().join("p")),
            BTreeSet::from([file(3), file(7)])
        );
        assert_eq!(store.load(&address(1)), None);

        // Somebody new at the top moves all places, and somebody is gone.
        book.insert(0, (contact("Al", "555-0111"), None));
        book.pop();
        let who: Vec<Contact> = book.iter().map(|(c, _)| c.clone()).collect();
        store.book_is(&who);
        assert!(pass(&store, &book, NOW + 8 * DAY));
        let known = store.known(Some(PHONE));
        let photos: Vec<_> = who.iter().map(|c| known.photo_of(c)).collect();
        assert_eq!(photos, [None, Some(address(7)), None]);
        assert_eq!(files(&tmp.path().join("p")), BTreeSet::from([file(7)]));
    }

    #[test]
    fn a_book_that_changes_in_the_middle_costs_nobody_the_photo() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PhotoStore::open(tmp.path().join("p"));
        let who = people();
        store.book_is(&who);
        let all = || vec![Some(1), Some(2), Some(3)];
        let book: Vec<_> = who.iter().cloned().zip(all()).collect();
        assert!(pass(&store, &book, NOW));
        let later = NOW + 7 * DAY;
        let first = store.next(PHONE, false, later).unwrap();
        // The first two; then one of them is removed, so the third takes a read place.
        let slice = book[..2].iter().map(|(c, p)| card(c, *p)).collect();
        assert!(!store.take(first, 2, slice, Cost::default(), later));
        store.book_is(&who[1..]);
        let second = store.next(PHONE, false, later).unwrap();
        assert_eq!(second.from, 2, "it goes on");
        store.take(second, 2, vec![], Cost::default(), later);
        assert_eq!(store.known(None).photo_of(&who[2]), Some(address(3)));
        // The next pass comes at once, and only then the one who is gone goes.
        assert!(pass(&store, &book[1..], later));
        let known = store.known(None);
        assert_eq!(known.photo_of(&who[0]), None);
        assert_eq!(known.photo_of(&who[2]), Some(address(3)));
    }

    #[test]
    fn another_phone_shows_none_of_them() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PhotoStore::open(tmp.path().join("p"));
        let who = people();
        store.book_is(&who);
        let book: Vec<_> = who.iter().cloned().zip([Some(1), None, None]).collect();
        assert!(pass(&store, &book, NOW));
        assert_eq!(store.known(Some(OTHER_PHONE)), Known::default());
        assert!(store.known(Some(PHONE)).photo_of(&who[0]).is_some());
        // Its own begin from nothing, also with the same people in it.
        let old = store.next(PHONE, false, NOW + 7 * DAY).unwrap();
        let new = store.next(OTHER_PHONE, false, NOW).unwrap();
        assert_eq!((new.part, new.from), (old.part, old.from));
        assert_eq!(store.known(Some(OTHER_PHONE)), Known::default());
        assert_eq!(store.known(Some(PHONE)), Known::default());
        // The last answer of the first phone comes when the other one is asked already.
        let late = vec![card(&who[0], Some(1))];
        assert!(!store.take(old, 2, late, Cost::default(), NOW));
        assert_eq!(store.known(None), Known::default());
    }

    #[test]
    fn damaged_files_are_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        let who = people();
        let book: Vec<_> = who.iter().cloned().zip([Some(1), Some(2), None]).collect();
        let fill = || {
            let store = PhotoStore::open(dir.clone());
            store.book_is(&who);
            pass(&store, &book, NOW)
        };
        assert!(fill() && !fill());
        // Shorter, and of the right length with something else in it.
        std::fs::write(dir.join(file(1)), b"cut").unwrap();
        assert!(fill());
        std::fs::write(dir.join(file(1)), picture(5)).unwrap();
        let load = || PhotoStore::open(dir.clone()).load(&address(1));
        assert_eq!(load(), None);
        assert!(fill());
        assert_eq!(load(), Some(picture(1)));
        std::fs::write(dir.join(INDEX), b"{ not json").unwrap();
        assert!(fill());
        assert_eq!(load(), Some(picture(1)));
    }

    #[test]
    fn a_book_with_more_or_fewer_cards_than_expected_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let who = people();
        // The slices of a phone that ignores the first card and the number that were asked
        // for, one that sends nothing, and one with many cards that name nobody.
        for (n, (sends, most)) in [(3, 60), (0, 1), (2, 60)].into_iter().enumerate() {
            let store = PhotoStore::open(tmp.path().join(n.to_string()));
            store.book_is(&who);
            let mut reads = 0;
            while let Some(at) = store.next(PHONE, false, NOW) {
                let nobody = PhotoCard {
                    who: None,
                    photo: CardPhoto::None,
                };
                store.take(at, 2, vec![nobody; sends], Cost::default(), NOW);
                reads += 1;
                assert!(reads <= most);
            }
        }
    }

    #[test]
    fn a_card_that_is_stepped_over_keeps_its_photo() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PhotoStore::open(tmp.path().join("p"));
        let who = people();
        store.book_is(&who);
        let book: Vec<_> = who.iter().cloned().zip([Some(1), Some(2), None]).collect();
        assert!(pass(&store, &book, NOW));
        let later = NOW + 7 * DAY;
        let first = store.next(PHONE, false, later).unwrap();
        store.skip(first);
        assert_eq!(store.next(PHONE, false, later).unwrap().from, 1);
        assert!(!pass(&store, &book, later));
        assert_eq!(store.known(None).photo_of(&who[0]), Some(address(1)));
    }

    #[test]
    fn all_photos_together_have_a_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PhotoStore::open(tmp.path().join("p"));
        let who = people();
        store.book_is(&who);
        let at = store.next(PHONE, false, NOW).unwrap();
        locked(&store.state).index.cards.insert(
            "somebody".into(),
            Kept {
                photo: address(9),
                bytes: MAX_TOTAL_BYTES - 50,
                pass: 0,
            },
        );
        // There is room for one of 43 bytes, which two have.
        let slice = vec![
            card(&who[0], Some(1)),
            card(&who[1], Some(2)),
            card(&who[2], Some(1)),
        ];
        assert!(store.take(at, 3, slice, Cost::default(), NOW));
        let known = store.known(None);
        let photos: Vec<_> = who.iter().map(|c| known.photo_of(c)).collect();
        assert_eq!(photos, [Some(address(1)), None, Some(address(1))]);
    }

    #[tokio::test]
    async fn only_addresses_of_photos_reach_the_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(PhotoStore::open(tmp.path().join("p")));
        std::fs::write(tmp.path().join("secret"), b"x").unwrap();
        let who = people();
        store.book_is(&who);
        let book: Vec<_> = who.iter().cloned().zip([Some(1), None, None]).collect();
        pass(&store, &book, NOW);
        assert_eq!(store.picture(&address(1)).await, Some(picture(1)));
        for bad in [
            address(2),
            "contact-photo:../secret".to_owned(),
            format!("contact-photo:{}", "../".repeat(11)),
            "contact-photo:index.json".to_owned(),
            "https://example.com/a.jpg".to_owned(),
            String::new(),
        ] {
            assert_eq!(store.picture(&bad).await, None, "{bad}");
        }
        assert_eq!(Arc::new(PhotoStore::off()).picture(&address(1)).await, None);
    }

    #[test]
    fn switched_off_nothing_is_left_or_asked_for() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        let who = people();
        let store = PhotoStore::open(dir.clone());
        store.book_is(&who);
        let book: Vec<_> = who.iter().cloned().zip([Some(1), None, None]).collect();
        pass(&store, &book, NOW);
        PhotoStore::remove(&dir);
        assert!(!dir.exists());
        PhotoStore::remove(&dir);

        let off = PhotoStore::off();
        off.book_is(&who);
        assert_eq!(off.next(PHONE, true, NOW), None);
        assert_eq!(off.known(None), Known::default());
    }
}
