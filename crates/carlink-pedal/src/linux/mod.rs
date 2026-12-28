//! The unit over BlueZ, as a client of its GATT services.
//!
//! It shares the adapter with the iPhone and does as little there as it can:
//!
//! * It never switches Bluetooth on or off, and changes nothing of the adapter. When it is
//!   off (away from the car, with `phone.bluetooth_with_car`) this only waits.
//! * It searches for Bluetooth Low Energy only (`Transport = le`), and BlueZ keeps that
//!   wish apart from what others ask for. When searching is allowed is decided by
//!   [`crate::keeper`] and [`crate::calm`].
//! * It connects to the one address it is given, and pairs with nothing. If the unit turns
//!   out to want a pairing, that is a place to fill in (see the README).
//!
//! Searching, reading and writing each run beside the jobs, so that an order never waits
//! behind one of them. One packet is written at a time, and none that is too late.
//!
//! Names, addresses and contents never go into the log.

mod look;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::patience::{Patience, Say};
use carlink_core::{ServiceError, ServiceResult, Shutdown};
use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout};
use zbus::message::Type;
use zbus::wire::{OwnedObjectPath, OwnedVariant, Str};
use zbus::{Connection, MatchRule, MessageStream, Proxy};

pub use look::{Find, look};

use crate::keeper::{Failure, Listen};
use crate::service::{Heard, Job, Radio};
use crate::units::Address;
use crate::wire::Places;
use crate::writes::{Write, Writes};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const SERVICE: &str = "org.bluez.GattService1";
const CHARACTERISTIC: &str = "org.bluez.GattCharacteristic1";
const DESCRIPTOR: &str = "org.bluez.GattDescriptor1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

/// Longest one plain exchange with BlueZ may take.
const EXCHANGE: Duration = Duration::from_secs(5);
/// Longest a connection may take, and then the list of its services.
const CONNECT: Duration = Duration::from_secs(10);
const RESOLVE: Duration = Duration::from_secs(8);
/// How often it is asked whether that list is complete.
const RESOLVE_EVERY: Duration = Duration::from_millis(200);
/// Pause before trying to reach BlueZ again.
const RETRY: Duration = Duration::from_secs(5);
/// BlueZ comes some seconds after the daemon.
const PATIENCE: Duration = Duration::from_secs(45);
/// At the end the unit is let go, but nothing waits long for it.
const GOODBYE: Duration = Duration::from_secs(1);
/// Messages that come before it is known what stands where.
const MAX_EARLY: usize = 32;

type Props = HashMap<String, OwnedVariant>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

fn bus_error(e: impl std::fmt::Display) -> ServiceError {
    ServiceError::backend(e)
}

/// zbus waits for an answer without an end.
async fn bounded<T>(
    limit: Duration,
    exchange: impl Future<Output = Result<T, zbus::Error>>,
) -> ServiceResult<T> {
    match timeout(limit, exchange).await {
        Ok(answer) => answer.map_err(bus_error),
        Err(_) => Err(ServiceError::timeout("BlueZ did not answer")),
    }
}

async fn call<B>(
    conn: &Connection,
    path: &str,
    iface: &str,
    name: &str,
    args: &B,
) -> Result<zbus::Message, zbus::Error>
where
    B: serde::Serialize + zbus::wire::DynamicType,
{
    let proxy = Proxy::new(conn, BLUEZ, path.to_owned(), iface.to_owned()).await?;
    proxy.call_method(name, args).await
}

async fn get(
    conn: &Connection,
    path: &str,
    iface: &str,
    name: &str,
) -> ServiceResult<OwnedVariant> {
    bounded(EXCHANGE, async {
        let proxy = Proxy::new(conn, BLUEZ, path.to_owned(), PROPERTIES).await?;
        proxy.call("Get", &(iface, name)).await
    })
    .await
}

async fn flag(conn: &Connection, path: &str, iface: &str, name: &str) -> ServiceResult<bool> {
    let value = get(conn, path, iface, name).await?;
    bool::try_from(value).map_err(bus_error)
}

async fn objects(conn: &Connection) -> ServiceResult<Objects> {
    bounded(EXCHANGE, async {
        let proxy = Proxy::new(conn, BLUEZ, "/", OBJECT_MANAGER).await?;
        proxy.call("GetManagedObjects", &()).await
    })
    .await
}

fn text(props: &Props, key: &str) -> Option<String> {
    let value = props.get(key)?.clone();
    String::try_from(value).ok().filter(|t| !t.is_empty())
}

fn is(props: &Props, key: &str) -> Option<bool> {
    bool::try_from(props.get(key)?.clone()).ok()
}

fn strength(props: &Props) -> Option<i16> {
    i16::try_from(props.get("RSSI")?.clone()).ok()
}

/// `/org/bluez/<adapter>/dev_AA_BB_CC_DD_EE_FF`.
fn device_path(adapter: &str, address: &Address) -> String {
    format!("{adapter}/dev_{}", address.expose().replace(':', "_"))
}

async fn scan(conn: &Connection, adapter: &str, listen: Listen) -> ServiceResult<()> {
    bounded(EXCHANGE, async {
        if listen == Listen::No {
            return call(conn, adapter, ADAPTER, "StopDiscovery", &()).await;
        }
        // Each time it is heard, for the strength on the screen. Else once is enough, and
        // the phone has more of the radio.
        let every = listen == Listen::ToAdd;
        let filter: Props = HashMap::from([
            ("Transport".to_owned(), OwnedVariant::from(Str::from("le"))),
            ("DuplicateData".to_owned(), OwnedVariant::from(every)),
        ]);
        call(conn, adapter, ADAPTER, "SetDiscoveryFilter", &(filter,)).await?;
        call(conn, adapter, ADAPTER, "StartDiscovery", &()).await
    })
    .await
    .map(|_| ())
}

/// Connects and waits until BlueZ knows the services. BlueZ itself reads some general
/// ones for that; we write nothing.
async fn connect(conn: &Connection, device: &str) -> ServiceResult<()> {
    // It may be from before, see [`Heard::StillUp`].
    if !flag(conn, device, DEVICE, "Connected").await? {
        bounded(CONNECT, call(conn, device, DEVICE, "Connect", &())).await?;
    }
    let resolved = async {
        while !flag(conn, device, DEVICE, "ServicesResolved").await? {
            tokio::time::sleep(RESOLVE_EVERY).await;
        }
        Ok(())
    };
    timeout(RESOLVE, resolved)
        .await
        .unwrap_or_else(|_| Err(ServiceError::timeout("the services were not listed")))
}

async fn disconnect(conn: &Connection, device: &str) {
    let done = bounded(EXCHANGE, call(conn, device, DEVICE, "Disconnect", &())).await;
    if let Err(e) = done {
        tracing::debug!(kind = e.kind(), "the pedal unit was not let go");
    }
}

/// The characteristics of a device: UUID to path.
async fn characteristics(
    conn: &Connection,
    device: &str,
) -> ServiceResult<HashMap<String, String>> {
    let below = format!("{device}/");
    let objects = objects(conn).await?;
    let found = objects
        .iter()
        .filter(|(path, _)| path.as_str().starts_with(&below))
        .filter_map(|(path, ifaces)| {
            let uuid = text(ifaces.get(CHARACTERISTIC)?, "UUID")?;
            Some((uuid.to_ascii_lowercase(), path.as_str().to_owned()))
        });
    Ok(found.collect())
}

/// The adapter that the phone uses, seen from the unit.
#[derive(Debug, Clone)]
pub struct Bluez {
    adapter: String,
}

impl Bluez {
    /// `adapter`: such as `hci0`, from `phone.adapter`.
    pub fn new(adapter: &str) -> Self {
        Self {
            adapter: format!("/org/bluez/{adapter}"),
        }
    }
}

/// What the work on a connection gives. The numbers are those of the connection.
enum Coming {
    /// It came up, or not.
    Up(u32, Result<HashMap<String, String>, Failure>),
    /// What stands at this UUID.
    Read(u32, String, Vec<u8>),
}

/// How the writing of a packet ended.
enum Wrote {
    /// The unit has it. Without an answer of the unit that is not known, and not told.
    Done { answered: bool },
    /// It did not go out, or the unit refused it.
    Not,
    /// It has begun and may still arrive. The keeper ends the connection then.
    Unknown,
}

/// The connection to the unit.
#[derive(Debug)]
struct Link {
    no: u32,
    device: String,
    places: Places,
    /// UUID to path; `None` until it is up.
    found: Option<HashMap<String, String>>,
    /// Path and content of messages that came before that.
    early: Vec<(String, Vec<u8>)>,
    /// These UUIDs have told something by themselves: what was read there is older.
    told: HashSet<String>,
}

type Out = mpsc::Sender<(u32, Heard)>;

struct Session<'a> {
    conn: Connection,
    adapter: &'a str,
    out: &'a Out,
    /// What is wanted, and what BlueZ was asked for last.
    listen: Listen,
    asked: Listen,
    /// The unit in use.
    unit: Option<Address>,
    /// The devices that BlueZ knew when the search began. One at a time.
    scanning: JoinSet<Objects>,
    /// The names by path. Only while it scans.
    names: HashMap<String, String>,
    link: Option<Link>,
    coming: JoinSet<Coming>,
    writes: Writes,
    /// One at a time.
    writing: JoinSet<(u32, Wrote)>,
}

/// The receiver is gone.
struct Closed;

#[async_trait]
impl Radio for Bluez {
    async fn run(
        &self,
        jobs: &mut mpsc::UnboundedReceiver<Job>,
        out: mpsc::Sender<(u32, Heard)>,
        mut stop: Shutdown,
    ) {
        let mut patience = Patience::new(PATIENCE);
        loop {
            let mut link = None;
            let began = Instant::now();
            let ended = tokio::select! {
                ended = session(&self.adapter, jobs, &out, &mut link) => ended,
                () = stop.wait() => {
                    if let Some((conn, device)) = link {
                        let _ = timeout(GOODBYE, disconnect(&conn, &device)).await;
                    }
                    return;
                }
            };
            let Err(e) = ended else {
                return;
            };
            if began.elapsed() > PATIENCE {
                patience.over();
            }
            match patience.failed(false) {
                Say::Quiet => tracing::debug!(kind = e.kind(), "no BlueZ for the pedal unit"),
                Say::Info => tracing::info!(error = %e, "no BlueZ for the pedal unit yet"),
                Say::Warn => tracing::warn!(error = %e, "no BlueZ for the pedal unit"),
            }
            // The keeper gives everything up then and asks again later.
            if out.send((0, Heard::Bluetooth(false))).await.is_err() {
                return;
            }
            let pause = tokio::time::sleep(RETRY);
            tokio::pin!(pause);
            loop {
                tokio::select! {
                    () = &mut pause => break,
                    () = stop.wait() => return,
                    // They were for the session that is over.
                    job = jobs.recv() => if job.is_none() {
                        return;
                    },
                }
            }
        }
    }
}

/// Works until BlueZ goes away (an error) or nobody listens (`Ok`). `held` is the
/// connection to give back when this is dropped.
async fn session(
    adapter: &str,
    jobs: &mut mpsc::UnboundedReceiver<Job>,
    out: &Out,
    held: &mut Option<(Connection, String)>,
) -> ServiceResult<()> {
    let conn = bounded(EXCHANGE, Connection::system()).await?;
    let changes = |rule: zbus::Result<MatchRule<'static>>| {
        let conn = conn.clone();
        async move {
            bounded(EXCHANGE, async {
                MessageStream::for_match_rule(rule?, &conn, None).await
            })
            .await
        }
    };
    // Listened to before anything is asked, so that no change is missed.
    let mut changed = changes(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .path_namespace(adapter.to_owned())
            .interface(PROPERTIES)
            .member("PropertiesChanged")
            .build(),
    )
    .await?;
    let mut added = changes(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(OBJECT_MANAGER)
            .member("InterfacesAdded")
            .build(),
    )
    .await?;
    let mut owners = changes(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .interface("org.freedesktop.DBus")
            .member("NameOwnerChanged")
            .arg(0, BLUEZ)
            .build(),
    )
    .await?;
    let on = flag(&conn, adapter, ADAPTER, "Powered").await?;
    let mut s = Session {
        conn,
        adapter,
        out,
        listen: Listen::No,
        asked: Listen::No,
        unit: None,
        scanning: JoinSet::new(),
        names: HashMap::new(),
        link: None,
        coming: JoinSet::new(),
        writes: Writes::default(),
        writing: JoinSet::new(),
    };
    let gone = || ServiceError::unavailable("BlueZ went away");
    if s.tell(0, Heard::Bluetooth(on)).await.is_err() {
        return Ok(());
    }
    loop {
        *held = s.link.as_ref().map(|l| (s.conn.clone(), l.device.clone()));
        let done = tokio::select! {
            // What was heard goes before what is to be done next.
            biased;
            _ = owners.next() => return Err(gone()),
            change = changed.next() => match change {
                Some(Ok(message)) => s.changed(&message).await,
                Some(Err(_)) => Ok(()),
                None => return Err(gone()),
            },
            new = added.next() => match new {
                Some(Ok(message)) => s.added(&message).await,
                Some(Err(_)) => Ok(()),
                None => return Err(gone()),
            },
            Some(up) = s.coming.join_next() => match up {
                Ok(Coming::Up(no, found)) => s.came(no, found).await,
                Ok(Coming::Read(no, uuid, bytes)) => s.read(no, uuid, bytes).await,
                Err(_) => Ok(()),
            },
            Some(done) = s.writing.join_next() => s.wrote(done.ok()).await,
            Some(known) = s.scanning.join_next() => s.scanned(known.unwrap_or_default()).await,
            job = jobs.recv() => match job {
                Some(job) => s.job(job).await,
                None => return Ok(()),
            },
        };
        if done.is_err() {
            return Ok(());
        }
    }
}

impl Session<'_> {
    async fn tell(&self, no: u32, heard: Heard) -> Result<(), Closed> {
        self.out.send((no, heard)).await.map_err(|_| Closed)
    }

    async fn job(&mut self, job: Job) -> Result<(), Closed> {
        match job {
            Job::Scan { listen, unit } => {
                self.names.clear();
                (self.listen, self.unit) = (listen, unit);
                self.search();
            }
            Job::Connect {
                address,
                no,
                places,
            } => {
                self.end_work();
                let device = device_path(self.adapter, &address);
                self.link = Some(Link {
                    no,
                    device: device.clone(),
                    places: places.clone(),
                    found: None,
                    early: Vec::new(),
                    told: HashSet::new(),
                });
                let conn = self.conn.clone();
                self.coming
                    .spawn(async move { Coming::Up(no, come_up(&conn, &device, &places).await) });
            }
            Job::Disconnect(no) => {
                if let Some(link) = self.link.take_if(|link| link.no == no) {
                    self.end_work();
                    disconnect(&self.conn, &link.device).await;
                }
            }
            Job::Write(write) => {
                self.writes.push(write);
                return self.write().await;
            }
        }
        Ok(())
    }

    /// Nothing goes on for the connection that is over: a new set, so that no end of the
    /// old work is told later.
    fn end_work(&mut self) {
        self.coming = JoinSet::new();
        self.writing = JoinSet::new();
        self.writes = Writes::default();
    }

    /// Brings BlueZ to what is wanted. It takes seconds when BlueZ is slow.
    fn search(&mut self) {
        if !self.scanning.is_empty() || self.asked == self.listen {
            return;
        }
        let (conn, adapter) = (self.conn.clone(), self.adapter.to_owned());
        let (before, listen) = (self.asked, self.listen);
        self.asked = listen;
        self.scanning.spawn(async move {
            // The keeper ends a search by itself and tries again, so that an error is no
            // more than a search without a find.
            let failed = |e: ServiceError| {
                tracing::debug!(error = %e, ?listen, "searching for the pedal unit");
            };
            if before != Listen::No {
                let _ = scan(&conn, &adapter, Listen::No).await.map_err(failed);
            }
            if listen == Listen::No || scan(&conn, &adapter, listen).await.map_err(failed).is_err()
            {
                return Objects::new();
            }
            objects(&conn).await.unwrap_or_default()
        });
    }

    /// The search has begun or ended.
    async fn scanned(&mut self, known: Objects) -> Result<(), Closed> {
        if self.listen != Listen::No && self.asked == self.listen {
            let unit = self.unit.as_ref().map(|u| device_path(self.adapter, u));
            // Those that BlueZ hears already are not told as new.
            for (path, ifaces) in &known {
                let Some(props) = ifaces.get(DEVICE) else {
                    continue;
                };
                let ours = unit.as_deref() == Some(path.as_str());
                if ours && is(props, "Connected") == Some(true) {
                    if let (None, Some(unit)) = (&self.link, &self.unit) {
                        let up = Heard::StillUp(unit.clone());
                        self.tell(0, up).await?;
                    }
                    continue;
                }
                self.device(path.as_str(), props).await?;
            }
        }
        self.search();
        Ok(())
    }

    /// Begins with the next packet, if none is on its way.
    async fn write(&mut self) -> Result<(), Closed> {
        while self.writing.is_empty() {
            let mut late = Vec::new();
            let next = self.writes.next(Instant::now(), &mut late);
            for no in late {
                self.tell(no, Heard::NotSent).await?;
            }
            let Some(write) = next else {
                break;
            };
            let link = self.link.as_ref().filter(|link| link.no == write.no);
            let path = link.and_then(|l| l.found.as_ref()?.get(&write.packet.to));
            let Some(path) = path.cloned() else {
                self.tell(write.no, Heard::NotSent).await?;
                continue;
            };
            let conn = self.conn.clone();
            self.writing.spawn(async move {
                let no = write.no;
                (no, write_value(&conn, path, write).await)
            });
        }
        Ok(())
    }

    /// The packet that was on its way has come to its end.
    async fn wrote(&mut self, done: Option<(u32, Wrote)>) -> Result<(), Closed> {
        match done {
            Some((no, Wrote::Done { answered: true })) => self.tell(no, Heard::Written).await?,
            Some((no, Wrote::Not)) => self.tell(no, Heard::NotSent).await?,
            _ => {}
        }
        self.write().await
    }

    async fn came(
        &mut self,
        no: u32,
        found: Result<HashMap<String, String>, Failure>,
    ) -> Result<(), Closed> {
        let Some(link) = self.link.as_mut().filter(|link| link.no == no) else {
            return Ok(());
        };
        let found = match found {
            Ok(found) => found,
            // The keeper says "disconnect" to that.
            Err(why) => return self.tell(no, Heard::Failed(why)).await,
        };
        link.found = Some(found.clone());
        let early = std::mem::take(&mut link.early);
        let read = link.places.read.clone();
        self.tell(no, Heard::Connected).await?;
        for (path, bytes) in early {
            self.message(&path, bytes).await?;
        }
        for uuid in read {
            let Some(path) = found.get(&uuid).cloned() else {
                continue;
            };
            let conn = self.conn.clone();
            self.coming.spawn(async move {
                let args = (Props::new(),);
                let value = call(&conn, &path, CHARACTERISTIC, "ReadValue", &args);
                let bytes = bounded(EXCHANGE, value).await.and_then(|answer| {
                    let bytes = answer.body().deserialize::<Vec<u8>>();
                    bytes.map_err(bus_error)
                });
                let bytes = bytes.unwrap_or_else(|e| {
                    tracing::debug!(error = %e, "the state of the pedal unit was not read");
                    Vec::new()
                });
                Coming::Read(no, uuid, bytes)
            });
        }
        Ok(())
    }

    /// What was read after connecting.
    async fn read(&mut self, no: u32, from: String, bytes: Vec<u8>) -> Result<(), Closed> {
        let link = self.link.as_ref().filter(|link| link.no == no);
        let news = link.is_some_and(|link| !link.told.contains(&from));
        if news && !bytes.is_empty() {
            return self.tell(no, Heard::Message { from, bytes }).await;
        }
        Ok(())
    }

    /// The unit tells something at `path`.
    async fn message(&mut self, path: &str, bytes: Vec<u8>) -> Result<(), Closed> {
        let Some(link) = self.link.as_mut() else {
            return Ok(());
        };
        let Some(found) = &link.found else {
            if link.early.len() < MAX_EARLY {
                link.early.push((path.to_owned(), bytes));
            }
            return Ok(());
        };
        let from = found.iter().find(|(_, p)| *p == path);
        // A read is told as a change too; its answer was passed on already.
        let from = from.filter(|(uuid, _)| link.places.notify.contains(uuid));
        let (no, from) = (link.no, from.map(|(uuid, _)| uuid.clone()));
        match from {
            Some(from) => {
                link.told.insert(from.clone());
                self.tell(no, Heard::Message { from, bytes }).await
            }
            None => Ok(()),
        }
    }

    async fn device(&mut self, path: &str, props: &Props) -> Result<(), Closed> {
        let name = text(props, "Name").or_else(|| self.names.get(path).cloned());
        if let Some(name) = &name {
            self.names.insert(path.to_owned(), name.clone());
        }
        // Without a strength it was not heard now: BlueZ only remembers it.
        let Some(strength) = strength(props) else {
            return Ok(());
        };
        let prefix = format!("{}/dev_", self.adapter);
        let address = path.strip_prefix(&prefix).map(|a| a.replace('_', ":"));
        let Some(address) = address.as_deref().and_then(Address::parse) else {
            return Ok(());
        };
        let name = name.unwrap_or_default();
        let seen = Heard::Seen {
            address,
            name,
            strength,
        };
        self.tell(0, seen).await
    }

    async fn added(&mut self, message: &zbus::Message) -> Result<(), Closed> {
        if self.listen == Listen::No {
            return Ok(());
        }
        let body = message.body();
        let Ok((path, ifaces)) = body.deserialize::<(OwnedObjectPath, HashMap<String, Props>)>()
        else {
            return Ok(());
        };
        match ifaces.get(DEVICE) {
            Some(props) => self.device(path.as_str(), props).await,
            None => Ok(()),
        }
    }

    async fn changed(&mut self, message: &zbus::Message) -> Result<(), Closed> {
        let header = message.header();
        let Some(path) = header.path().map(|p| p.as_str().to_owned()) else {
            return Ok(());
        };
        let ours = self
            .link
            .as_ref()
            .is_some_and(|l| path.starts_with(&l.device));
        // Most of it is about the iPhone, and stays unread.
        if path != self.adapter && !ours && self.listen == Listen::No {
            return Ok(());
        }
        let body = message.body();
        let Ok((iface, props, _)) = body.deserialize::<(String, Props, Vec<String>)>() else {
            return Ok(());
        };
        match iface.as_str() {
            ADAPTER if path == self.adapter => {
                if let Some(on) = is(&props, "Powered") {
                    if !on {
                        (self.listen, self.asked) = (Listen::No, Listen::No);
                        self.scanning = JoinSet::new();
                        self.end_work();
                        self.link = None;
                    }
                    self.tell(0, Heard::Bluetooth(on)).await?;
                }
            }
            DEVICE => {
                let device = self.link.as_ref().is_some_and(|l| l.device == path);
                if device && is(&props, "Connected") == Some(false) {
                    // One that is still coming up says so itself.
                    if let Some(link) = self.link.take_if(|l| l.found.is_some()) {
                        self.end_work();
                        self.tell(link.no, Heard::Lost).await?;
                    }
                }
                if self.listen != Listen::No {
                    self.device(&path, &props).await?;
                }
            }
            CHARACTERISTIC if ours => {
                if let Some(value) = props.get("Value")
                    && let Ok(bytes) = Vec::<u8>::try_from(value.clone())
                {
                    self.message(&path, bytes).await?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Writes one packet, if it is not too late for it at the very last moment.
async fn write_value(conn: &Connection, path: String, write: Write) -> Wrote {
    let kind = if write.packet.answered {
        "request"
    } else {
        "command"
    };
    let options: Props = HashMap::from([("type".to_owned(), OwnedVariant::from(Str::from(kind)))]);
    let args = (write.packet.bytes.as_slice(), options);
    let proxy = Proxy::new(conn, BLUEZ, path, CHARACTERISTIC);
    let Ok(Ok(proxy)) = timeout(EXCHANGE, proxy).await else {
        return Wrote::Not;
    };
    if !write.may_begin(Instant::now()) {
        return Wrote::Not;
    }
    match timeout(EXCHANGE, proxy.call_method("WriteValue", &args)).await {
        Ok(Ok(_)) => Wrote::Done {
            answered: write.packet.answered,
        },
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "the pedal unit did not take a packet");
            Wrote::Not
        }
        Err(_) => Wrote::Unknown,
    }
}

/// Connects, looks whether everything is there and listens to it.
async fn come_up(
    conn: &Connection,
    device: &str,
    places: &Places,
) -> Result<HashMap<String, String>, Failure> {
    let away = |e: ServiceError| {
        tracing::debug!(error = %e, "the pedal unit did not connect");
        Failure::Away
    };
    connect(conn, device).await.map_err(away)?;
    let found = characteristics(conn, device).await.map_err(away)?;
    let all = [&places.write, &places.notify, &places.read];
    if all
        .into_iter()
        .flatten()
        .any(|uuid| !found.contains_key(uuid))
    {
        return Err(Failure::Strange);
    }
    for path in places.notify.iter().filter_map(|uuid| found.get(uuid)) {
        let listens = call(conn, path, CHARACTERISTIC, "StartNotify", &());
        bounded(EXCHANGE, listens).await.map_err(away)?;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_found_by_its_address() {
        let address = Address::parse("02:00:00:00:00:01").unwrap();
        assert_eq!(
            device_path("/org/bluez/hci0", &address),
            "/org/bluez/hci0/dev_02_00_00_00_00_01"
        );
    }

    #[test]
    fn a_device_that_is_only_remembered_has_no_strength() {
        let mut props = Props::from([("Name".to_owned(), OwnedVariant::from(Str::from("x")))]);
        assert_eq!(text(&props, "Name").as_deref(), Some("x"));
        assert_eq!(strength(&props), None);
        props.insert("RSSI".to_owned(), OwnedVariant::from(-60_i16));
        assert_eq!(strength(&props), Some(-60));
    }
}
