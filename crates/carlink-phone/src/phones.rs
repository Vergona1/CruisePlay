//! What is stored of each phone: its contacts and their photos, apart from those of every
//! other one.
//!
//! ```text
//! /var/lib/carlink/
//!     last-phone  phones-told         of the Pi: they say whom to call
//!     phones/
//!         index.json                  which folder belongs to which phone
//!         <random id>/
//!             contacts.json
//!             contact-photos/
//! ```
//!
//! The folder has a random name and not the address, because paths get into logs.
//! `index.json` is the only file that puts the two together. The phone that was here last is
//! at its top, so no clock is needed to tell which one was not here for longest. It is written
//! before anything that depends on it, and a folder that it does not name is removed at the
//! next start. That is all it takes to survive a power cut at any point.
//!
//! The card can also refuse one write while the program goes on. What was left undone is
//! remembered then and done before the next work on the card ([`Phones::catch_up`]).
//!
//! There is no good copy of the index, like of the lists themselves: when it is damaged, the
//! phones bring everything again.
//!
//! Favourites and calls of a phone are in memory only ([`crate::service`]).
//!
//! **Profiles** with a setup of their own come later. A profile then names the phones of one
//! person and keeps its own things elsewhere; nothing in here has to move for that.
//!
//! Everything in here works on the card and blocks. Nothing is logged that tells whose phone
//! or which folder it is.

use std::collections::HashMap;
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use carlink_core::config::PhoneConfig;
use carlink_core::{contact_photo, fsutil};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::contacts::ContactBook;
use crate::error::PhoneError;
use crate::photos::{self, PhotoStore};
use crate::{is_bluetooth_address, reconnect};

/// Most phones that are remembered. The one that was not here for longest goes first.
const MAX_PHONES: usize = 16;
/// Most bytes of the photos of all phones together. One phone has 32 MiB at most.
const MAX_PHOTO_BYTES: u64 = 128 * 1024 * 1024;
const INDEX: &str = "index.json";
const CONTACTS: &str = "contacts.json";
const VERSION: u32 = 1;
/// Characters in the name of a folder.
const ID_CHARS: usize = 16;

type Done = Result<(), PhoneError>;

/// One phone in `index.json`.
#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    /// Its Bluetooth address, in capitals.
    phone: String,
    /// The owner has removed it. The entry stays until its files and its pairing are gone, so
    /// that a start after a power cut can finish that.
    #[serde(default)]
    deleting: bool,
    /// Its pairing was removed in this run. Only the card is behind, and a pairing that is
    /// there now is a new one.
    #[serde(skip)]
    unpaired: bool,
}

impl Entry {
    fn new(phone: &str) -> Self {
        Self {
            id: new_id(),
            phone: phone.to_owned(),
            deleting: false,
            unpaired: false,
        }
    }
}

/// `index.json`: the phone that was here last comes first.
#[derive(Clone, Serialize, Deserialize)]
struct Index {
    version: u32,
    phones: Vec<Entry>,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            version: VERSION,
            phones: Vec::new(),
        }
    }
}

impl Index {
    /// `None` when it is damaged.
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut index: Self = serde_json::from_slice(bytes).ok()?;
        let mut seen = Vec::new();
        index.phones.retain(|e| {
            let good = is_id(&e.id) && is_bluetooth_address(&e.phone);
            let new = !seen.contains(&e.id) && !seen.contains(&e.phone);
            seen.extend([e.id.clone(), e.phone.clone()]);
            good && new
        });
        (index.version == VERSION).then_some(index)
    }

    fn place(&self, phone: &str) -> Option<usize> {
        self.phones.iter().position(|e| e.phone == phone)
    }

    /// The folder of a phone that is not being deleted.
    fn id_of(&self, phone: &str) -> Option<&str> {
        let entry = &self.phones[self.place(phone)?];
        (!entry.deleting).then_some(entry.id.as_str())
    }
}

/// The files, and what is known of them.
#[derive(Default)]
struct Disk {
    opened: bool,
    /// The index can be used. If the card did not give it, nothing is changed there.
    usable: bool,
    index: Index,
    /// The index on the card is older than `index`. A folder that is only in `index` is lost
    /// at the next start.
    behind: bool,
    /// The files of the version before are not all with their phone yet.
    taking_over: bool,
    /// There is a list from before the phones had folders, and nobody knows whose it is.
    hidden: bool,
    /// After so many steps the power goes.
    #[cfg(test)]
    power: Option<u32>,
}

impl Disk {
    /// Called before each change on the card.
    fn step(&mut self) -> Done {
        #[cfg(test)]
        if let Some(left) = &mut self.power {
            *left = left
                .checked_sub(1)
                .ok_or_else(|| PhoneError::Start("the power is gone".to_owned()))?;
        }
        Ok(())
    }

    /// Removes a folder with everything in it. One that is not there is fine.
    fn clear(&mut self, dir: &Path) -> Done {
        let entries = match std::fs::read_dir(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            // Not the type of what a link leads to.
            if entry.file_type()?.is_dir() {
                self.clear(&entry.path())?;
            } else {
                self.step()?;
                std::fs::remove_file(entry.path())?;
            }
        }
        self.step()?;
        Ok(std::fs::remove_dir(dir)?)
    }
}

/// What there is of a phone that has just come.
pub(crate) struct Met {
    pub book: ContactBook,
    pub photos: Arc<PhotoStore>,
}

impl std::fmt::Debug for Met {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Names and numbers of people are in it.
        f.debug_struct("Met").finish_non_exhaustive()
    }
}

/// The stored contacts and photos of all phones.
pub struct Phones {
    /// `phones/`, or `None`: nothing is stored.
    base: Option<PathBuf>,
    /// Where the one list for everybody was before. Its folder has `last-phone` too.
    old: PathBuf,
    with_photos: bool,
    /// Held while files are read and written, so everything here comes one after the other.
    disk: Mutex<Disk>,
    /// The one living store of each phone that was here since the start.
    stores: Mutex<HashMap<String, Arc<PhotoStore>>>,
    /// Phones of which nothing is left.
    gone: broadcast::Sender<String>,
}

impl std::fmt::Debug for Phones {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Phones").finish_non_exhaustive()
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_id(name: &str) -> bool {
    name.len() == ID_CHARS && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A new name for a folder. The seed is from the operating system.
fn new_id() -> String {
    format!("{:016x}", RandomState::new().build_hasher().finish())
}

/// Says that something on the card did not work. No path: only what it was.
fn note(what: &str, done: Done) {
    if let Err(e) = done {
        let e = match e {
            PhoneError::Start(text) => text,
            other => std::error::Error::source(&other).map_or_else(
                || "the card did not take it".to_owned(),
                ToString::to_string,
            ),
        };
        tracing::warn!(error = %e, "{what}");
    }
}

impl Phones {
    fn at(base: Option<PathBuf>, old: PathBuf, with_photos: bool) -> Self {
        Self {
            base,
            old,
            with_photos,
            disk: Mutex::default(),
            stores: Mutex::default(),
            gone: broadcast::channel(MAX_PHONES * 2).0,
        }
    }

    /// Nothing is stored and nobody is known.
    pub fn off() -> Self {
        Self::at(None, PathBuf::new(), false)
    }

    /// The phones beside `phone.contacts_cache_path`. Touches nothing yet: the card is read
    /// with the first question, and that must not be asked where something waits for it.
    pub fn new(cfg: &PhoneConfig) -> Self {
        let old = cfg.contacts_cache_path.clone();
        Self::at(Some(old.with_file_name("phones")), old, cfg.contact_photos)
    }

    /// Hears of each phone of which nothing is left.
    pub(crate) fn gone(&self) -> broadcast::Receiver<String> {
        self.gone.subscribe()
    }

    /// The files, opened at the first use.
    fn ready(&self) -> MutexGuard<'_, Disk> {
        let mut disk = locked(&self.disk);
        if !disk.opened {
            disk.opened = true;
            if let Some(base) = &self.base {
                self.open(&mut disk, base);
            }
        }
        disk
    }

    fn open(&self, disk: &mut Disk, base: &Path) {
        match fsutil::read_optional(&base.join(INDEX)) {
            Ok(bytes) => {
                let index = bytes.map(|bytes| Index::read(&bytes));
                if matches!(index, Some(None)) {
                    tracing::warn!("the list of the phones is damaged; contacts are read again");
                }
                disk.index = index.flatten().unwrap_or_default();
                disk.usable = true;
            }
            Err(_) => {
                tracing::warn!("the list of the phones cannot be read; nothing is stored now");
                return;
            }
        }
        if base.is_dir() {
            photos::only_for_us(base);
        }
        let taken = self.take_over(disk, base);
        disk.taking_over = taken.is_err();
        note("contacts of an earlier version not taken over yet", taken);
        let finished = self.finish(disk, base);
        note("contacts of a removed phone not all deleted yet", finished);
        tracing::info!(phones = disk.index.phones.len(), "phones known");
    }

    /// Gives the one list for everybody, and its photos, to the phone that they are from.
    /// Each step can be the last one before a power cut, and the next start goes on.
    ///
    /// Only the photos say whose they are. The contacts belong to the same phone when it was
    /// also the last one connected and the photos are of people in them. Else they stay where
    /// they are and nobody sees them, until a phone has sent new ones.
    fn take_over(&self, disk: &mut Disk, base: &Path) -> Done {
        let old_photos = photos::folder(&self.old);
        let (has_book, has_photos) = (self.old.is_file(), old_photos.is_dir());
        disk.hidden = has_book;
        if !has_book && !has_photos {
            return Ok(());
        }
        let owner = photos::owner(&old_photos);
        let removed = |phone: &String| {
            let place = disk.index.place(phone);
            place.is_some_and(|i| disk.index.phones[i].deleting)
        };
        let Some(owner) = owner.filter(|phone| !removed(phone)) else {
            return disk.clear(&old_photos);
        };
        let last = reconnect::load_last(&reconnect::last_phone_path(&self.old));
        let was_last = last.is_some_and(|last| last.eq_ignore_ascii_case(&owner));
        let fits = has_book
            && was_last
            && photos::fit(&old_photos, ContactBook::load(&self.old).contacts());
        if disk.index.place(&owner).is_none() {
            let entry = Entry::new(&owner);
            let place = if was_last { 0 } else { disk.index.phones.len() };
            disk.index.phones.insert(place, entry);
            self.write(disk, base)?;
        }
        let Some(id) = disk.index.id_of(&owner) else {
            return Ok(());
        };
        let home = base.join(id);
        photos::make_folder(&home)?;
        // The contacts first: what says whose they are is with the photos.
        if fits {
            disk.step()?;
            fsutil::rename(&self.old, &home.join(CONTACTS))?;
            disk.hidden = false;
        }
        let new_photos = photos::folder(&home.join(CONTACTS));
        if new_photos.exists() {
            // An older version of the program ran in between. The phone has them all.
            disk.clear(&old_photos)?;
        } else {
            disk.step()?;
            fsutil::rename(&old_photos, &new_photos)?;
        }
        tracing::info!(contacts = fits, "contacts now belong to their phone");
        Ok(())
    }

    /// Removes what a power cut has left: files of phones that the owner has removed, folders
    /// that the index does not name, and photos after they were switched off.
    fn finish(&self, disk: &mut Disk, base: &Path) -> Done {
        if disk.index.phones.iter().any(|e| e.deleting) {
            // They may be of that phone.
            self.drop_hidden(disk)?;
        }
        let Ok(entries) = std::fs::read_dir(base) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|name| is_id(name)) else {
                continue;
            };
            let mut known = disk.index.phones.iter();
            if !known.any(|e| e.id == name && !e.deleting) {
                disk.clear(&entry.path())?;
            } else if !self.with_photos {
                disk.clear(&photos::folder(&entry.path().join(CONTACTS)))?;
            }
        }
        Ok(())
    }

    fn write(&self, disk: &mut Disk, base: &Path) -> Done {
        let bytes = serde_json::to_vec(&disk.index)
            .map_err(|e| PhoneError::Start(format!("list of the phones: {e}")))?;
        disk.behind = true;
        disk.step()?;
        photos::make_folder(base)?;
        fsutil::write_atomic_private(&base.join(INDEX), &bytes)?;
        disk.behind = false;
        Ok(())
    }

    /// Does what the card refused earlier in this run. Each part is tried, whatever became of
    /// the others.
    fn catch_up(&self, disk: &mut Disk) {
        let Some(base) = self.base.as_ref().filter(|_| disk.usable) else {
            return;
        };
        let removed = disk.index.phones.iter().filter(|e| e.unpaired);
        let removed: Vec<String> = removed.map(|e| e.phone.clone()).collect();
        for phone in removed {
            let done = self.delete(disk, base, &phone);
            note("contacts of a removed phone not all deleted yet", done);
        }
        if disk.taking_over {
            let taken = self.take_over(disk, base);
            disk.taking_over = taken.is_err();
            note("contacts of an earlier version not taken over yet", taken);
        }
        if disk.behind {
            let written = self.write(disk, base);
            note("the list of the phones could not be written", written);
        }
    }

    /// A phone was paired just now. A removal that the card refused is finished before
    /// anybody can take the new pairing for the old one.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn paired(&self) {
        self.catch_up(&mut self.ready());
    }

    /// The old list of nobody knows whom is no longer needed.
    fn drop_hidden(&self, disk: &mut Disk) -> Done {
        if disk.hidden {
            disk.step()?;
            fsutil::remove(&self.old)?;
            disk.hidden = false;
        }
        Ok(())
    }

    /// The folder of a phone that is known and not being deleted.
    fn home(&self, disk: &Disk, phone: &str) -> Option<PathBuf> {
        let base = self.base.as_ref().filter(|_| disk.usable)?;
        Some(base.join(disk.index.id_of(phone)?))
    }

    /// The one store of this phone. The caller has the disk, so there cannot be two.
    fn store(&self, phone: &str, home: &Path) -> Arc<PhotoStore> {
        if !self.with_photos {
            return Arc::default();
        }
        if let Some(store) = locked(&self.stores).get(phone) {
            return Arc::clone(store);
        }
        let store = Arc::new(PhotoStore::open(photos::folder(&home.join(CONTACTS))));
        locked(&self.stores).insert(phone.to_owned(), Arc::clone(&store));
        store
    }

    /// Nothing writes into the folder of this phone any more.
    fn close(&self, phone: &str) {
        let store = locked(&self.stores).remove(phone);
        if let Some(store) = store {
            store.close();
        }
    }

    fn stored(&self, disk: &Disk, phone: &str) -> Met {
        let Some(home) = self.home(disk, phone) else {
            return Met {
                book: ContactBook::new(),
                photos: Arc::default(),
            };
        };
        Met {
            book: ContactBook::load(&home.join(CONTACTS)),
            photos: self.store(phone, &home),
        }
    }

    /// What there is of the phone of the last drive, to be shown before one is here.
    pub(crate) fn last(&self) -> Option<(String, Met)> {
        let disk = self.ready();
        let last = reconnect::load_last(&reconnect::last_phone_path(&self.old))?;
        let last = last.to_ascii_uppercase();
        disk.index.id_of(&last)?;
        let met = self.stored(&disk, &last);
        Some((last, met))
    }

    /// This phone is here. It gets a folder if it is new, and moves to the top.
    pub(crate) fn meet(&self, phone: &str) -> Met {
        let mut disk = self.ready();
        self.catch_up(&mut disk);
        if let Some(base) = self.base.as_ref().filter(|_| disk.usable) {
            note(
                "the phone could not be noted",
                self.move_to_top(&mut disk, base, phone),
            );
        }
        self.stored(&disk, phone)
    }

    fn move_to_top(&self, disk: &mut Disk, base: &Path, phone: &str) -> Done {
        let phones = &mut disk.index.phones;
        let place = phones.iter().position(|e| e.phone == phone);
        let mut removed = None;
        let entry = match place {
            // Paired again, while the card still refuses to forget the old pairing.
            Some(place) if phones[place].unpaired => {
                removed = Some(phones.remove(place).id);
                Entry::new(phone)
            }
            Some(place) if phones[place].deleting => return Ok(()),
            Some(0) => return Ok(()),
            Some(place) => phones.remove(place),
            None => Entry::new(phone),
        };
        phones.insert(0, entry);
        let mut left = Vec::new();
        while phones.iter().filter(|e| !e.deleting).count() > MAX_PHONES {
            let Some(oldest) = phones.iter().rposition(|e| !e.deleting) else {
                break;
            };
            left.push(phones.remove(oldest));
        }
        // Without its entry a folder is removed at the next start at the latest.
        self.write(disk, base)?;
        if let Some(id) = removed {
            disk.clear(&base.join(id))?;
        }
        for oldest in left {
            tracing::info!("the phone that was not here for longest is not remembered any more");
            self.close(&oldest.phone);
            let _ = self.gone.send(oldest.phone);
            disk.clear(&base.join(oldest.id))?;
        }
        Ok(())
    }

    /// Stores the contacts that this phone has sent. Nothing for one that was removed since,
    /// and nothing while the next start would not find them: then the old ones are not
    /// removed either.
    pub(crate) fn save(&self, phone: &str, book: &ContactBook) {
        let mut disk = self.ready();
        self.catch_up(&mut disk);
        if disk.behind {
            return;
        }
        let Some(home) = self.home(&disk, phone) else {
            return;
        };
        let saved = disk.step().and_then(|()| {
            photos::make_folder(&home)?;
            book.save(&home.join(CONTACTS))?;
            self.drop_hidden(&mut disk)
        });
        note("contacts not saved", saved);
    }

    /// The photos of a phone that has come before. Nothing for one that was removed since:
    /// only [`meet`](Self::meet) notes a phone, so what comes late does not bring one back.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn photos_of(&self, phone: &str) -> Arc<PhotoStore> {
        let disk = self.ready();
        let home = self.home(&disk, phone);
        home.map_or_else(Arc::default, |home| self.store(phone, &home))
    }

    /// The same before more are read. There is room for all that one phone may have: when the
    /// others take too much, the one that was not here for longest loses its photos.
    pub(crate) fn photos_to_read(&self, phone: &str) -> Arc<PhotoStore> {
        let mut disk = self.ready();
        self.catch_up(&mut disk);
        if self.home(&disk, phone).is_some() {
            note(
                "photos of another phone not removed",
                self.make_room(&mut disk, phone),
            );
        }
        drop(disk);
        self.photos_of(phone)
    }

    fn make_room(&self, disk: &mut Disk, phone: &str) -> Done {
        let others = disk.index.phones.iter().filter(|e| e.phone != phone);
        let others: Vec<(String, PathBuf, u64)> = others
            .filter_map(|e| {
                let photos = photos::folder(&self.home(disk, &e.phone)?.join(CONTACTS));
                let bytes = photos::stored_bytes(&photos);
                Some((e.phone.clone(), photos, bytes))
            })
            .collect();
        let mut total: u64 = others.iter().map(|(_, _, bytes)| bytes).sum();
        for (other, photos, bytes) in others.iter().rev() {
            if total <= MAX_PHOTO_BYTES - photos::MAX_TOTAL_BYTES {
                break;
            }
            if *bytes > 0 {
                tracing::info!("photos of a phone that was not here for long make room");
                self.close(other);
                disk.clear(photos)?;
                total -= bytes;
            }
        }
        Ok(())
    }

    /// The picture file behind an address, or `None` when there is none. Only photos of
    /// phones that were here since the start are found.
    pub async fn picture(self: &Arc<Self>, address: &str) -> Option<Vec<u8>> {
        // Looked at before anything is made of it: it comes from outside.
        contact_photo::hash_of(address)?;
        let stores: Vec<_> = locked(&self.stores).values().cloned().collect();
        let address = address.to_owned();
        let find = move || stores.iter().find_map(|store| store.load(&address));
        tokio::task::spawn_blocking(find).await.ok()?
    }

    /// The owner removes this phone. A list of nobody knows whom may be of it, and goes at
    /// once. From here on a power cut does not bring it back: the next
    /// start goes on with [`deleting`](Self::deleting).
    pub(crate) fn begin_forget(&self, phone: &str) {
        let hidden = self.drop_hidden(&mut self.ready());
        note("contacts of nobody known not deleted yet", hidden);
        self.mark(phone, true);
    }

    /// Its pairing could not be removed, so it stays.
    pub(crate) fn keep_after_all(&self, phone: &str) {
        self.mark(phone, false);
    }

    fn mark(&self, phone: &str, deleting: bool) {
        let mut disk = self.ready();
        let (Some(base), Some(place)) = (&self.base, disk.index.place(phone)) else {
            return;
        };
        disk.index.phones[place].deleting = deleting;
        note(
            "the removal of a phone could not be noted",
            self.write(&mut disk, base),
        );
    }

    /// Phones whose removal was cut off. Their files are gone, their pairing may not be. Not
    /// those whose pairing was removed in this run: one that is there now is a new one.
    pub(crate) fn deleting(&self) -> Vec<String> {
        let mut disk = self.ready();
        self.catch_up(&mut disk);
        let phones = disk.index.phones.iter();
        let phones = phones.filter(|e| e.deleting && !e.unpaired);
        phones.map(|e| e.phone.clone()).collect()
    }

    /// Deletes everything of this phone, whose pairing is gone.
    pub(crate) fn forget(&self, phone: &str) {
        let mut disk = self.ready();
        self.close(phone);
        if let Some(base) = self.base.as_ref().filter(|_| disk.usable) {
            let done = self.delete(&mut disk, base, phone);
            note("contacts of a removed phone not all deleted yet", done);
        }
        drop(disk);
        // Whoever has them in memory.
        let _ = self.gone.send(phone.to_owned());
    }

    fn delete(&self, disk: &mut Disk, base: &Path, phone: &str) -> Done {
        let Some(place) = disk.index.place(phone) else {
            return Ok(());
        };
        let entry = &mut disk.index.phones[place];
        (entry.deleting, entry.unpaired) = (true, true);
        let id = entry.id.clone();
        // It may be of this phone.
        self.drop_hidden(disk)?;
        if disk.taking_over {
            // Else the next start would give them to this phone again.
            let old_photos = photos::folder(&self.old);
            if photos::owner(&old_photos).is_some_and(|owner| owner == phone) {
                disk.clear(&old_photos)?;
            }
        }
        disk.clear(&base.join(id))?;
        // Last: it is what a start after a power cut knows of all this.
        let entry = disk.index.phones.remove(place);
        let written = self.write(disk, base);
        if written.is_err() {
            disk.index.phones.push(entry);
        }
        written
    }
}

#[cfg(test)]
#[path = "phones_tests.rs"]
pub(crate) mod tests;
