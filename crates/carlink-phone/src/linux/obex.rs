//! Phone-book download over PBAP through obexd (spec 06 section 4.7).
//!
//! obexd runs on the session bus. The Pi is the PBAP client; the iPhone serves
//! its phone book once the owner enabled "Sync Contacts" for the device. The
//! download is written to the runtime directory (a tmpfs, mode 0700, owned by
//! the user that runs obexd), parsed, and removed. The file is removed by a
//! drop guard, so it also goes when the download is aborted (the phone
//! disconnects, the daemon shuts down); files a killed process left behind
//! are removed before the next download. Contacts never leave the device and
//! are never logged; only counts, byte sizes and transfer states are. The
//! favourites and the call history come the same way, in the same session while it
//! holds ([`pbap::read_lists`]), and the photos of the contacts in sessions of their own
//! ([`crate::photo_read`]).
//!
//! Completion is signal driven: obexd unregisters the transfer object in the
//! same pass in which it sets `Status` to `complete`, so polling the property
//! would almost never see that value. The `PropertiesChanged` signals of the
//! session are subscribed before `PullAll`; a slow poll is the fallback and
//! treats a vanished transfer object as finished (see [`crate::pbap`]).
//!
//! obexd takes its bus name before it offers `Client1`, so the name alone does
//! not mean that it can be used. While it runs, it also announces the Pi to
//! phones as a reader of phone books. [`start_service`] therefore starts it with
//! the daemon and not with the first read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::{ServiceError, ServiceResult, Shutdown};
use futures_util::StreamExt;
use tokio::sync::{OnceCell, mpsc, watch};
use tokio::time::{Instant, MissedTickBehavior};
use zbus::message::Type;
use zbus::wire::{OwnedObjectPath, OwnedVariant, Str, Variant};
use zbus::{Connection, MatchRule, MessageStream, Proxy};

use super::pipewire::prop_str;
use super::{bounded, bus_error};
use crate::hfp::{HfpEvent, ListNews};
use crate::music::PhoneMusicState;
use crate::once::SeenOnce;
use crate::pbap::{
    self, Folder, Lists, Order, Outcome, Outcomes, PhotosEnd, Pull, Source, TransferEnd,
};
use crate::phones::Phones;
use crate::photo_read::{self, PhotoCards};
use crate::photos::Place;
use crate::service::COMMAND_TIMEOUT;
use crate::vcard;

const OBEX: &str = "org.bluez.obex";
const CLIENT_PATH: &str = "/org/bluez/obex";
const CLIENT_IFACE: &str = "org.bluez.obex.Client1";
const PBAP_IFACE: &str = "org.bluez.obex.PhonebookAccess1";
const TRANSFER_IFACE: &str = "org.bluez.obex.Transfer1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";

/// Longest the daemon tries to start obexd ahead of the first read. The session
/// bus may come up after the daemon.
const START_WAIT: Duration = Duration::from_secs(120);
/// Longest obexd may take to open the session: it connects to the phone first.
const SESSION_TIMEOUT: Duration = Duration::from_secs(30);
/// The service in the text of a timeout.
const WHAT: &str = "obexd";
/// Longest a download may take before it is abandoned.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(60);
/// How often the transfer status is read when no signal arrives.
const STATUS_EVERY: Duration = Duration::from_millis(500);

/// Distinguishes the temporary files of overlapping downloads.
static NEXT_FILE: AtomicU32 = AtomicU32::new(0);

/// Removes the downloaded file when dropped, whichever way the download ends:
/// parsed, failed, or cancelled half way.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        // Missing is fine: the transfer may never have created it.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// An open obexd session. When dropped without [`ObexSession::close`] (the
/// download was cancelled: phone gone, shutdown) it is closed from a task of
/// its own, so obexd does not keep the link to the phone. If the runtime is
/// already stopping, obexd closes the session with our bus connection.
struct ObexSession {
    conn: Connection,
    path: Option<OwnedObjectPath>,
}

impl ObexSession {
    async fn close(mut self) {
        if let Some(path) = self.path.clone() {
            // The path stays until the answer: cancelled here, the drop retries.
            remove_session(&self.conn, path).await;
            self.path = None;
        }
    }
}

impl Drop for ObexSession {
    fn drop(&mut self) {
        let Some(path) = self.path.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let conn = self.conn.clone();
            runtime.spawn(async move { remove_session(&conn, path).await });
        }
    }
}

/// Asks obexd to end a session. A failure is only logged.
async fn remove_session(conn: &Connection, path: OwnedObjectPath) {
    let removed = bounded(COMMAND_TIMEOUT, WHAT, async {
        Proxy::new(conn, OBEX, CLIENT_PATH, CLIENT_IFACE)
            .await
            .map_err(bus_error)?
            .call_method("RemoveSession", &(path,))
            .await
            .map(|_| ())
            .map_err(bus_error)
    });
    if let Err(e) = removed.await {
        tracing::debug!(error = %e, "obexd session not removed");
    }
}

/// obexd as the source of one phone's book.
struct ObexBook {
    address: String,
    runtime_dir: PathBuf,
    /// Gets each list as soon as it is read.
    events: Option<mpsc::Sender<HfpEvent>>,
    /// The session bus, connected at the first use.
    bus: OnceCell<Connection>,
    /// How the last read of each list ended, for the log.
    known: Outcomes,
    /// The photos of this phone hear who is in the book.
    phones: Arc<Phones>,
}

impl ObexBook {
    fn new(
        address: String,
        runtime_dir: PathBuf,
        events: Option<mpsc::Sender<HfpEvent>>,
        phones: Arc<Phones>,
    ) -> Self {
        Self {
            address,
            runtime_dir,
            events,
            bus: OnceCell::new(),
            known: [None; 3],
            phones,
        }
    }

    async fn bus(&self) -> ServiceResult<&Connection> {
        self.bus
            .get_or_try_init(|| {
                bounded(COMMAND_TIMEOUT, "the session bus", async {
                    Connection::session().await.map_err(bus_error)
                })
            })
            .await
            .map_err(|_| ServiceError::unavailable("no session bus"))
    }

    async fn tell(&self, news: ListNews) {
        if let Some(events) = &self.events {
            let phone = self.address.clone();
            let _ = events.send(HfpEvent::Lists { phone, news }).await;
        }
    }
}

#[async_trait]
impl Lists for ObexBook {
    type Session = ObexSession;

    async fn open(&self) -> ServiceResult<ObexSession> {
        open_session(self.bus().await?, &self.address).await
    }

    async fn close(&self, session: ObexSession) {
        session.close().await;
    }

    async fn fetch(&self, session: &ObexSession, folder: Folder) -> ServiceResult<String> {
        fetch(&session.conn, session, folder.pull(), &self.runtime_dir).await
    }

    /// Hands on what `folder` brought, and logs it without names.
    async fn report(&self, folder: Folder, read: ServiceResult<String>) -> Outcome {
        let known = pbap::outcome_of(&self.known, folder);
        let (event, outcome) = match folder {
            Folder::Contacts => {
                let phones = Arc::clone(&self.phones);
                let address = self.address.to_ascii_uppercase();
                let parse = move |text: &str| {
                    let contacts = vcard::parse_vcards(text);
                    if !contacts.is_empty() {
                        // Not before: a phone that is new is noted while its book comes.
                        phones.photos_of(&address).book_is(&contacts);
                    }
                    contacts
                };
                match parsed(folder, known, read, parse).await {
                    Ok(contacts) => (ListNews::PhoneBook(contacts), Outcome::Read),
                    Err(why) => (ListNews::NoPhoneBook(why.into()), why),
                }
            }
            Folder::Favourites => {
                let cards = parsed(folder, known, read, vcard::parse_vcards).await;
                let outcome = cards.as_ref().err().copied();
                let event = ListNews::Favourites(cards.map_err(Into::into));
                (event, outcome.unwrap_or(Outcome::Read))
            }
            Folder::Calls => {
                let parse = |text: &str| vcard::parse_calls(text, usize::from(pbap::MAX_CALLS));
                let calls = parsed(folder, known, read, parse).await;
                let outcome = calls.as_ref().err().copied();
                let event = ListNews::Calls(calls.map_err(Into::into));
                (event, outcome.unwrap_or(Outcome::Read))
            }
        };
        self.tell(event).await;
        outcome
    }

    async fn report_not_asked(&self, folder: Folder) {
        let why = pbap::Reason::NotAsked;
        if pbap::outcome_of(&self.known, folder) != Some(Outcome::Failed(why)) {
            tracing::info!(?folder, "list of the phone not read: {why}");
        }
        let how = Outcome::Failed(why).into();
        self.tell(match folder {
            Folder::Contacts => ListNews::NoPhoneBook(how),
            Folder::Favourites => ListNews::Favourites(Err(how)),
            Folder::Calls => ListNews::Calls(Err(how)),
        })
        .await;
    }
}

#[async_trait]
impl PhotoCards for ObexBook {
    async fn fetch_photos(
        &self,
        session: &ObexSession,
        place: Place,
        count: u16,
    ) -> ServiceResult<String> {
        let wanted = Pull::photos(place, count);
        fetch(&session.conn, session, &wanted, &self.runtime_dir).await
    }
}

/// The entries of a list, or why there are none. Only their number is logged, and of a
/// failure only what the last read (`known`) did not bring already: the phone is asked
/// again and again.
async fn parsed<T: Send + 'static>(
    folder: Folder,
    known: Option<Outcome>,
    read: ServiceResult<String>,
    parse: impl FnOnce(&str) -> Vec<T> + Send + 'static,
) -> Result<Vec<T>, Outcome> {
    let read = match read {
        // A thousand cards take a moment: that stays off the async workers.
        Ok(text) => tokio::task::spawn_blocking(move || parse(&text))
            .await
            .map_err(bus_error),
        Err(e) => Err(e),
    };
    match read {
        Ok(entries) if entries.is_empty() => {
            tracing::info!(?folder, "list of the phone is empty (its switch off?)");
            Err(Outcome::Empty)
        }
        Ok(entries) => {
            tracing::info!(?folder, count = entries.len(), "list of the phone read");
            Ok(entries)
        }
        Err(e) => {
            let reason = pbap::reason(&e);
            if known != Some(Outcome::Failed(reason)) {
                tracing::info!(
                    ?folder,
                    ?reason,
                    error = %pbap::loggable(&e),
                    "list of the phone not read, it is asked again: {reason}"
                );
            }
            Err(Outcome::Failed(reason))
        }
    }
}

#[async_trait]
impl Source for ObexBook {
    async fn offered(&self) -> bool {
        match self.bus().await {
            Ok(conn) => offers_client(conn).await,
            Err(_) => false,
        }
    }

    async fn read(&self, folders: &[Folder]) -> ServiceResult<Outcomes> {
        pbap::read_lists(self, folders).await
    }
}

/// `true` when obexd can open sessions. The question starts it.
async fn offers_client(conn: &Connection) -> bool {
    bounded(COMMAND_TIMEOUT, WHAT, async {
        Proxy::new(conn, OBEX, CLIENT_PATH, INTROSPECTABLE)
            .await
            .map_err(bus_error)?
            .call::<_, _, String>("Introspect", &())
            .await
            .map_err(bus_error)
    })
    .await
    .is_ok_and(|xml| xml.contains(CLIENT_IFACE))
}

/// Starts obexd, so that a phone that pairs or connects can see that this
/// device reads phone books, and the first read finds it running.
pub(crate) async fn start_service(mut shutdown: Shutdown) {
    let obexd = ObexBook {
        address: String::new(),
        runtime_dir: PathBuf::new(),
        events: None,
        bus: OnceCell::new(),
        known: [None; 3],
        phones: Arc::new(Phones::off()),
    };
    tokio::select! {
        offered = pbap::wait_until_offered(&obexd, START_WAIT) => {
            if offered {
                tracing::info!("phone book service ready");
            } else {
                tracing::warn!("phone book service not available; is bluez-obexd installed?");
            }
        }
        _ = shutdown.wait() => {}
    }
}

/// Reads the lists of the phone `address` and sends them to the actor. Never during a call (spec 4.7). An empty book is not sent, so a cache is
/// kept. The log gets the reason of a failure, without address or names.
/// `None` when the daemon stops.
pub(crate) async fn sync_phonebook(
    address: String,
    runtime_dir: PathBuf,
    events: mpsc::Sender<HfpEvent>,
    order: Order,
    phones: Arc<Phones>,
    busy: watch::Receiver<bool>,
    mut shutdown: Shutdown,
) -> Option<Outcomes> {
    let Order {
        folders,
        delay,
        by_hand,
        known,
    } = order;
    let attempt = async {
        // Only one download runs at a time (`pbap::Reader`), so any download
        // file found now is a leftover.
        let dir = runtime_dir.clone();
        match tokio::task::spawn_blocking(move || remove_stale_downloads(&dir)).await {
            Ok(0) | Err(_) => {}
            Ok(removed) => tracing::info!(removed, "stale phone book downloads removed"),
        }
        let mut book = ObexBook::new(address, runtime_dir, Some(events), phones);
        book.known = known;
        if by_hand {
            book.tell(ListNews::Asked).await;
        }
        let outcomes = match pbap::read_once(&book, &folders, delay, busy).await? {
            Ok(outcomes) => outcomes,
            Err(e) => {
                for folder in &folders {
                    book.report(*folder, Err(e.clone())).await;
                }
                pbap::all_failed(&folders, pbap::reason(&e))
            }
        };
        Some(outcomes)
    };
    tokio::select! {
        outcomes = attempt => outcomes,
        _ = shutdown.wait() => None,
    }
}

/// Reads the photos that are missing of the contacts of the phone `address`, a few at a
/// time ([`photo_read::read_photos`]). `None` when a call came or the daemon stops.
pub(crate) async fn sync_photos(
    address: String,
    runtime_dir: PathBuf,
    favourites: bool,
    phones: Arc<Phones>,
    plays: watch::Receiver<PhoneMusicState>,
    busy: watch::Receiver<bool>,
    mut shutdown: Shutdown,
) -> Option<PhotosEnd> {
    let (all, of) = (Arc::clone(&phones), address.to_ascii_uppercase());
    // It works on the card.
    let photos = tokio::task::spawn_blocking(move || all.photos_to_read(&of)).await;
    let photos = photos.unwrap_or_default();
    let phone = ObexBook::new(address.clone(), runtime_dir, None, phones);
    let streams = || plays.borrow().streaming;
    let read = photo_read::read_photos(&phone, &photos, &address, favourites, streams, busy);
    let end = tokio::select! {
        end = read => end,
        _ = shutdown.wait() => None,
    };
    if let Some(PhotosEnd::Failed(reason)) = end {
        // Minutes pass until the next try, so each one may be told.
        tracing::info!(?reason, "photos of the contacts not all read yet: {reason}");
    }
    end
}

/// Removes download files left in `dir` by an earlier run. Returns how many
/// were removed. Blocking: call from `spawn_blocking`.
fn remove_stale_downloads(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(pbap::is_download_file)
        })
        .filter(|entry| std::fs::remove_file(entry.path()).is_ok())
        .count()
}

/// Connects to the phone.
async fn open_session(conn: &Connection, address: &str) -> ServiceResult<ObexSession> {
    let mut options: HashMap<String, OwnedVariant> = HashMap::new();
    options.insert("Target".into(), OwnedVariant::from(Str::from("pbap")));
    let path: OwnedObjectPath = bounded(SESSION_TIMEOUT, WHAT, async {
        Proxy::new(conn, OBEX, CLIENT_PATH, CLIENT_IFACE)
            .await
            .map_err(bus_error)?
            .call("CreateSession", &(address, options))
            .await
            .map_err(bus_error)
    })
    .await?;
    Ok(ObexSession {
        conn: conn.clone(),
        path: Some(path),
    })
}

/// The cards that `wanted` names.
async fn fetch(
    conn: &Connection,
    session: &ObexSession,
    wanted: &Pull,
    runtime_dir: &Path,
) -> ServiceResult<String> {
    let Some(path) = &session.path else {
        return Err(ServiceError::unavailable("the session is closed"));
    };
    // From here on the file may exist. The guard removes it when this future
    // is dropped at any await below, and after parsing otherwise.
    let target = TempFile(next_target(runtime_dir));
    let max_bytes = wanted.max_bytes;
    let pulled = pull(conn, path.as_str(), wanted, &target.0).await;

    // Disk work stays off the async workers.
    // The guard moves into the closure, so the file is removed once it has been
    // read (or right away when the pull failed).
    tokio::task::spawn_blocking(move || {
        let target = target;
        pulled.and_then(|()| read_text(&target.0, max_bytes))
    })
    .await
    .map_err(bus_error)?
}

/// A file name no other download of this process uses.
fn next_target(runtime_dir: &Path) -> PathBuf {
    let n = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    runtime_dir.join(pbap::download_file_name(std::process::id(), n))
}

/// Pulls what `wanted` names into `target`.
async fn pull(conn: &Connection, session: &str, wanted: &Pull, target: &Path) -> ServiceResult<()> {
    let pbap = Proxy::new(conn, OBEX, session.to_owned(), PBAP_IFACE)
        .await
        .map_err(bus_error)?;
    bounded(COMMAND_TIMEOUT, WHAT, async {
        pbap.call_method("Select", &(wanted.location, wanted.folder))
            .await
            .map_err(bus_error)
    })
    .await?;

    let target_text = target.to_string_lossy().into_owned();
    let mut filters: HashMap<String, OwnedVariant> = HashMap::new();
    filters.insert("Format".into(), OwnedVariant::from(Str::from("vcard30")));
    let fields: Vec<String> = wanted.fields.iter().map(|s| (*s).to_owned()).collect();
    filters.insert(
        "Fields".into(),
        OwnedVariant::try_from(Variant::from(fields)).map_err(bus_error)?,
    );

    // Both are uint16 for obexd.
    if let Some(from) = wanted.from {
        filters.insert("Offset".into(), OwnedVariant::from(from));
    }
    if let Some(max) = wanted.max {
        filters.insert("MaxCount".into(), OwnedVariant::from(max));
    }

    // Subscribed before PullAll: the transfer object lives under the session
    // path, and a short transfer can complete before PullAll's reply is read.
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(OBEX)
        .interface(PROPERTIES)
        .member("PropertiesChanged")
        .path_namespace(session.to_owned())
        .build()
        .map_err(bus_error)?;
    let mut signals = MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(bus_error)?;

    let (transfer, props): (OwnedObjectPath, HashMap<String, OwnedVariant>) =
        bounded(COMMAND_TIMEOUT, WHAT, async {
            pbap.call("PullAll", &(target_text, filters))
                .await
                .map_err(bus_error)
        })
        .await?;

    wait_for_transfer(
        conn,
        transfer.as_str(),
        prop_str(&props, "Status"),
        &mut signals,
        wanted,
        target,
    )
    .await
}

/// Logs each distinct transfer status once at info (first contact: the values
/// obexd really sends). Never logs content.
/// A slice of a list is one of many, so it says nothing.
struct StatusLog {
    seen: SeenOnce,
    quiet: bool,
}

impl StatusLog {
    fn note(&mut self, status: &str, via: &'static str) {
        if !self.quiet && self.seen.first_time(status) {
            tracing::info!(status, via, "phone book transfer status");
        }
    }
}

/// Maps a finished transfer to the result of the pull.
fn finish(end: TransferEnd) -> ServiceResult<()> {
    match end {
        TransferEnd::Finished => Ok(()),
        TransferEnd::Failed => Err(ServiceError::backend("phone book transfer failed")),
    }
}

/// `true` when `e` says the object or its interface no longer exists.
fn object_gone(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _) if pbap::is_object_gone_error(name.as_str()))
}

/// The `Status` of the transfer carried by one `PropertiesChanged` signal, when
/// the signal is about `transfer` and changes it.
fn status_in_signal(msg: &zbus::message::Message, transfer: &str) -> Option<String> {
    let header = msg.header();
    if header.path().map(|p| p.as_str()) != Some(transfer) {
        return None;
    }
    let body = msg.body();
    let (iface, changed, _invalidated): (String, HashMap<String, OwnedVariant>, Vec<String>) =
        body.deserialize().ok()?;
    if iface != TRANSFER_IFACE {
        return None;
    }
    prop_str(&changed, "Status")
}

/// Waits until the transfer completes, fails or times out.
///
/// `initial` is the status `PullAll` returned. Signals drive the wait; every
/// [`STATUS_EVERY`] the property is also read, and a transfer object that is
/// gone by then counts as finished (the file decides, see
/// [`pbap::transfer_outcome`]). It is given up once `target` is larger than `wanted` may be.
async fn wait_for_transfer(
    conn: &Connection,
    transfer: &str,
    initial: Option<String>,
    signals: &mut MessageStream,
    wanted: &Pull,
    target: &Path,
) -> ServiceResult<()> {
    let quiet = wanted.from.is_some();
    let mut log = StatusLog {
        seen: SeenOnce::default(),
        quiet,
    };
    if let Some(status) = initial.as_deref() {
        log.note(status, "reply");
    }
    if let Some(end) = pbap::transfer_outcome(initial.as_deref(), false) {
        return finish(end);
    }

    let props = Proxy::new(conn, OBEX, transfer.to_owned(), PROPERTIES)
        .await
        .map_err(bus_error)?;
    let deadline = tokio::time::sleep_until(Instant::now() + TRANSFER_TIMEOUT);
    tokio::pin!(deadline);
    let mut poll = tokio::time::interval_at(Instant::now() + STATUS_EVERY, STATUS_EVERY);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        let (status, gone) = tokio::select! {
            () = &mut deadline => return Err(ServiceError::timeout("phone book transfer")),
            msg = signals.next() => match msg {
                None => return Err(ServiceError::unavailable("obexd signal stream ended")),
                // A message that does not decode is not ours to judge.
                Some(Err(_)) => continue,
                Some(Ok(msg)) => match status_in_signal(&msg, transfer) {
                    Some(status) => {
                        log.note(&status, "signal");
                        (Some(status), false)
                    }
                    None => continue,
                },
            },
            _ = poll.tick() => {
                // In memory, so this does not block.
                if std::fs::metadata(target).is_ok_and(|m| m.len() > wanted.max_bytes) {
                    return Err(pbap::too_large());
                }
                let read = props.call::<_, _, OwnedVariant>("Get", &(TRANSFER_IFACE, "Status"));
                // Bounded here: the deadline is not polled while this waits.
                let Ok(read) = tokio::time::timeout(COMMAND_TIMEOUT, read).await else {
                    return Err(ServiceError::timeout("obexd did not answer"));
                };
                match read {
                    Ok(value) => {
                        let status = String::try_from(value).unwrap_or_default();
                        log.note(&status, "poll");
                        (Some(status), false)
                    }
                    Err(e) if object_gone(&e) => {
                        if !quiet {
                            tracing::info!("phone book transfer object is gone; reading the file");
                        }
                        (None, true)
                    }
                    Err(e) => return Err(bus_error(e)),
                }
            }
        };
        if let Some(end) = pbap::transfer_outcome(status.as_deref(), gone) {
            return finish(end);
        }
    }
}

/// Reads the transferred file, refusing anything above the size cap. Blocking:
/// call from `spawn_blocking`.
fn read_text(path: &Path, max_bytes: u64) -> ServiceResult<String> {
    let meta = std::fs::metadata(path).map_err(bus_error)?;
    tracing::debug!(bytes = meta.len(), "phone book file received");
    if meta.len() > max_bytes {
        return Err(pbap::too_large());
    }
    let bytes = std::fs::read(path).map_err(bus_error)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex;
    use zbus::connection::{AuthMechanism, Builder};
    use zbus::fdo;

    const SESSION: &str = "/org/bluez/obex/client/session0";
    const TRANSFER: &str = "/org/bluez/obex/client/session0/transfer0";
    const FOLDERS: &[Folder] = &Folder::ALL;
    const CARD: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nTEL:5550102030\r\nEND:VCARD\r\n";

    /// The first bytes of a JPEG file, in the place of the next line.
    const PHOTO: &str = "PHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ\r\n SkZJRg==\r\nTEL";

    /// What the stand-in for obexd saw.
    #[derive(Default)]
    struct Seen {
        opened: u32,
        closed: u32,
        files: Vec<PathBuf>,
        filters: Vec<Vec<String>>,
        /// `Offset` and `MaxCount`, for a pull that has both as uint16.
        slices: Vec<(u16, u16)>,
        folders: Vec<String>,
    }

    struct Client {
        seen: Arc<Mutex<Seen>>,
        refuse: Option<&'static str>,
    }

    #[zbus::interface(name = "org.bluez.obex.Client1")]
    impl Client {
        fn create_session(
            &self,
            _destination: String,
            _options: HashMap<String, OwnedVariant>,
        ) -> fdo::Result<OwnedObjectPath> {
            if let Some(text) = self.refuse {
                return Err(fdo::Error::Failed(text.to_owned()));
            }
            self.seen.lock().unwrap().opened += 1;
            Ok(OwnedObjectPath::try_from(SESSION).unwrap())
        }

        fn remove_session(&self, _session: OwnedObjectPath) {
            self.seen.lock().unwrap().closed += 1;
        }
    }

    struct Book {
        seen: Arc<Mutex<Seen>>,
        status: &'static str,
    }

    #[zbus::interface(name = "org.bluez.obex.PhonebookAccess1")]
    impl Book {
        /// This phone has no favourites switched on.
        fn select(&self, _location: String, folder: String) -> fdo::Result<()> {
            let off = folder == "fav";
            self.seen.lock().unwrap().folders.push(folder);
            if off {
                return Err(fdo::Error::Failed("OBEX SetPath failed with 0x43".into()));
            }
            Ok(())
        }

        fn pull_all(
            &self,
            target: String,
            filters: HashMap<String, OwnedVariant>,
        ) -> (OwnedObjectPath, HashMap<String, OwnedVariant>) {
            let mut seen = self.seen.lock().unwrap();
            let number = |name| u16::try_from(filters.get(name)?.try_clone().ok()?).ok();
            let slice = number("Offset").zip(number("MaxCount"));
            let card = match slice {
                // One person is in this book.
                Some((0, _)) => CARD.replace("TEL", PHOTO),
                Some(_) => String::new(),
                None => CARD.to_owned(),
            };
            std::fs::write(&target, card).unwrap();
            seen.slices.extend(slice);
            seen.files.push(target.into());
            let mut filters: Vec<String> = filters.into_keys().collect();
            filters.sort();
            seen.filters.push(filters);
            let status = OwnedVariant::from(Str::from(self.status));
            (
                OwnedObjectPath::try_from(TRANSFER).unwrap(),
                HashMap::from([("Status".to_owned(), status)]),
            )
        }
    }

    /// A transfer that never ends.
    struct Transfer;

    #[zbus::interface(name = "org.bluez.obex.Transfer1")]
    impl Transfer {
        #[zbus(property)]
        fn status(&self) -> String {
            "active".to_owned()
        }
    }

    /// A stand-in for obexd that does not offer `Client1` yet, and the
    /// connection to it. `status` is what a new transfer reports.
    async fn obexd(status: &'static str) -> (Connection, Connection, Arc<Mutex<Seen>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        for stream in [&ours, &theirs] {
            stream.set_nonblocking(true).unwrap();
        }
        let seen = Arc::new(Mutex::new(Seen::default()));
        let book = Book {
            seen: Arc::clone(&seen),
            status,
        };
        let service = Builder::tcp_stream(theirs)
            .server(zbus::Guid::generate())
            .p2p()
            .auth_mechanism(AuthMechanism::Anonymous)
            .serve_at(SESSION, book)
            .serve_at(TRANSFER, Transfer)
            .build();
        let client = Builder::tcp_stream(ours)
            .p2p()
            .auth_mechanism(AuthMechanism::Anonymous)
            .build();
        let (service, client) = tokio::try_join!(service, client).unwrap();
        (service, client, seen)
    }

    async fn offer(service: &Connection, seen: &Arc<Mutex<Seen>>, refuse: Option<&'static str>) {
        let client = Client {
            seen: Arc::clone(seen),
            refuse,
        };
        let server = service.object_server();
        server.at(CLIENT_PATH, client).await.unwrap();
    }

    fn book(conn: Connection, dir: &Path) -> ObexBook {
        ObexBook {
            address: "AA:BB:CC:DD:EE:01".into(),
            runtime_dir: dir.to_path_buf(),
            events: None,
            bus: OnceCell::new_with(Some(conn)),
            known: [None; 3],
            phones: Arc::new(Phones::off()),
        }
    }

    /// What was told, which has to be of the phone that was read.
    fn news(event: Option<HfpEvent>) -> ListNews {
        match event {
            Some(HfpEvent::Lists { phone, news }) if phone == "AA:BB:CC:DD:EE:01" => news,
            other => panic!("{other:?}"),
        }
    }

    /// Waits until `done` holds for what the stand-in saw.
    async fn wait_for(seen: &Mutex<Seen>, done: impl Fn(&Seen) -> bool) {
        let wait = async {
            while !done(&seen.lock().unwrap()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(COMMAND_TIMEOUT, wait).await.unwrap();
    }

    #[tokio::test]
    async fn the_client_is_noticed_once_it_is_there_and_then_the_book_loads() {
        let dir = tempfile::tempdir().unwrap();
        let (service, conn, seen) = obexd("complete").await;
        let mut book = book(conn, dir.path());
        let (events, mut told) = mpsc::channel(8);
        book.events = Some(events);
        assert!(!book.offered().await);
        let early = book.read(FOLDERS).await.unwrap_err();
        assert_eq!(pbap::reason(&early), pbap::Reason::ServiceNotReady);

        offer(&service, &seen, None).await;
        assert!(book.offered().await);
        let off = Outcome::Failed(pbap::Reason::SwitchOff);
        let want = [Some(Outcome::Read), Some(off), Some(Outcome::Read)];
        assert_eq!(book.read(FOLDERS).await.unwrap(), want);
        // Each list is handed on by itself, and one that is off stops no other.
        let next = told.recv().await;
        assert!(matches!(news(next), ListNews::PhoneBook(all) if all.len() == 1));
        let next = told.recv().await;
        let off = carlink_core::ContactsRead::SwitchOff;
        assert_eq!(news(next), ListNews::Favourites(Err(off)));
        let next = told.recv().await;
        assert!(matches!(news(next), ListNews::Calls(Ok(all)) if all.len() == 1));
        let seen = seen.lock().unwrap();
        assert_eq!((seen.opened, seen.closed), (1, 1), "one session for all");
        assert_eq!(seen.folders, ["pb", "fav", "cch"]);
        assert_eq!(seen.filters[0], ["Fields", "Format"]);
        assert_eq!(seen.filters[1], ["Fields", "Format", "MaxCount"]);
        assert!(seen.files.iter().all(|file| !file.exists()));
    }

    #[tokio::test]
    async fn photos_come_in_slices_and_go_into_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let (service, conn, seen) = obexd("complete").await;
        offer(&service, &seen, None).await;
        let mut book = book(conn, dir.path());
        book.phones = Arc::new(Phones::new(&carlink_core::config::PhoneConfig {
            contacts_cache_path: dir.path().join("contacts.json"),
            ..Default::default()
        }));
        book.phones.meet(&book.address);
        let (events, mut told) = mpsc::channel(8);
        book.events = Some(events);
        let read = book.read(&[Folder::Contacts]).await.unwrap();
        assert_eq!(read, [Some(Outcome::Read), None, None]);
        let ListNews::PhoneBook(people) = news(told.recv().await) else {
            panic!("no contacts");
        };

        let busy = watch::Sender::new(false);
        let (address, store) = (
            book.address.clone(),
            book.phones.photos_to_read(&book.address),
        );
        let read =
            photo_read::read_photos(&book, &store, &address, false, || false, busy.subscribe());
        assert_eq!(read.await, Some(PhotosEnd::Done));
        assert_eq!(store.changes(), 1);
        let photo = store.known(Some(&address)).photo_of(&people[0]);
        let file = store.picture(&photo.unwrap()).await.unwrap();
        assert!(file.starts_with(&[0xff, 0xd8, 0xff]) && file.ends_with(b"JFIF"));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.slices, [(0, 25)]);
        assert_eq!(seen.filters[1], ["Fields", "Format", "MaxCount", "Offset"]);
        assert_eq!((seen.opened, seen.closed), (2, 2));
        assert!(seen.files.iter().all(|file| !file.exists()));
    }

    #[tokio::test]
    async fn an_answer_that_is_too_large_is_given_up_while_it_comes() {
        let dir = tempfile::tempdir().unwrap();
        // The transfer never ends.
        let (service, conn, seen) = obexd("active").await;
        offer(&service, &seen, None).await;
        let book = book(conn, dir.path());
        let session = book.open().await.unwrap();
        let wanted = Pull {
            max_bytes: 10,
            ..pbap::CONTACTS
        };
        let read = fetch(&session.conn, &session, &wanted, dir.path()).await;
        assert!(pbap::is_too_large(&read.unwrap_err()));
        assert!(!seen.lock().unwrap().files[0].exists());
    }

    #[tokio::test]
    async fn the_answer_of_the_phone_becomes_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let (service, conn, seen) = obexd("complete").await;
        offer(&service, &seen, Some("OBEX Connect failed with 0x41")).await;
        let error = book(conn, dir.path()).read(FOLDERS).await.unwrap_err();
        assert_eq!(pbap::reason(&error), pbap::Reason::Refused);
    }

    #[tokio::test]
    async fn a_read_that_is_dropped_leaves_no_file_and_no_session() {
        let dir = tempfile::tempdir().unwrap();
        let (service, conn, seen) = obexd("active").await;
        offer(&service, &seen, None).await;
        let book = book(conn, dir.path());
        let read = tokio::spawn(async move { book.read(FOLDERS).await });
        wait_for(&seen, |seen| !seen.files.is_empty()).await;
        let file = seen.lock().unwrap().files[0].clone();
        assert!(file.exists());
        read.abort();
        assert!(read.await.is_err());
        assert!(!file.exists());
        wait_for(&seen, |seen| seen.closed == 1).await;
    }
}
