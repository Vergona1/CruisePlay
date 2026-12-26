//! Asks the Starlink dish how it is doing.
//!
//! The dish answers gRPC without encryption at a fixed address in its own network, and
//! needs no account for it. Three requests are sent: its status, its history and its map
//! of the sky. Nothing here can change anything at the dish.
//!
//! The path and the numbers in [`number`] were compared with what a real dish answered
//! and with its own description of its messages (December 2026). Still the reader takes
//! what it finds: a field that is missing, that has another type or that nobody knows
//! costs only itself.
//!
//! The answers also hold ids, serial numbers and routers, and may hold where the dish is.
//! Those fields are skipped by their number and never kept, shown or logged. Where the
//! dish looks to and its map are shown, and never logged.

use std::time::Duration;

use axum::body::Bytes;
use axum::http::{Method, Request, StatusCode, Version, header};
use carlink_core::{
    DishAim, DishAlert, DishContact, DishSignal, DishState, DishUpdate, StarlinkHistory,
    StarlinkMap, StarlinkStatus,
};
use h2::client::SendRequest;
use tokio::net::TcpStream;

use super::history::history_of;
use super::sky::sky_of;

/// The one method of the dish that is called.
const METHOD: &str = "/SpaceX.API.Device.Device/Handle";

/// The dish is in the local network: who takes longer is not there.
const CONNECT_BUDGET: Duration = Duration::from_secs(3);

/// For the question about its status.
const ANSWER_BUDGET: Duration = Duration::from_secs(5);

/// For its history and its map. A real dish needs less than 0.2 s, and the next status
/// must not wait long for one that never comes.
const MORE_BUDGET: Duration = Duration::from_secs(2);

/// The longest answer is the map with 60 kB; more than this is not read.
const MOST_BYTES: usize = 256 * 1024;

/// Field numbers.
pub(super) mod number {
    // In the request, each an empty message.
    pub const GET_STATUS: u32 = 1004;
    pub const GET_HISTORY: u32 = 1007;
    pub const GET_MAP: u32 = 2008;

    // In the response.
    pub const DISH_STATUS: u32 = 2004;
    pub const DISH_HISTORY: u32 = 2006;
    pub const DISH_MAP: u32 = 2008;

    // In the status.
    pub const DEVICE_STATE: u32 = 2;
    pub const DROP_RATE: u32 = 1003;
    pub const OBSTRUCTION: u32 = 1004;
    pub const ALERTS: u32 = 1005;
    pub const DOWN_BPS: u32 = 1007;
    pub const UP_BPS: u32 = 1008;
    pub const LATENCY_MS: u32 = 1009;
    pub const AZIMUTH_DEG: u32 = 1011;
    pub const ELEVATION_DEG: u32 = 1012;
    pub const OUTAGE: u32 = 1014;
    pub const GPS: u32 = 1015;
    pub const CABLE_MBPS: u32 = 1016;
    pub const ABOVE_NOISE: u32 = 1018;
    pub const UPDATE_STATE: u32 = 1021;
    pub const ALWAYS_WEAK: u32 = 1022;
    pub const SERVICE: u32 = 1024;
    pub const UPDATE: u32 = 1026;
    pub const ALIGNMENT: u32 = 1027;
    pub const RESTART_READY: u32 = 1030;
    pub const DOWN_LIMIT: u32 = 1044;
    pub const UP_LIMIT: u32 = 1045;
    pub const SIGNAL_QUALITY: u32 = 1057;

    // In the messages inside it.
    pub const UPTIME_S: u32 = 1;
    pub const FRACTION_OBSTRUCTED: u32 = 1;
    pub const WATCHED_S: u32 = 4;
    pub const CURRENTLY_OBSTRUCTED: u32 = 5;
    pub const TIME_OBSTRUCTED: u32 = 9;
    pub const OUTAGE_CAUSE: u32 = 1;
    pub const GPS_VALID: u32 = 1;
    pub const GPS_SATELLITES: u32 = 2;
    pub const UPDATE_NOW: u32 = 1;
    pub const UPDATE_PROGRESS: u32 = 2;
    pub const UPDATE_WANTS_RESTART: u32 = 3;
    pub const MOTORS: u32 = 1;
    pub const TILT_DEG: u32 = 3;
    pub const UNCERTAINTY_DEG: u32 = 7;
    pub const WANTED_AZIMUTH_DEG: u32 = 8;
    pub const WANTED_ELEVATION_DEG: u32 = 9;

    // In the history. Each list has one value a second.
    pub const CURRENT: u32 = 1;
    pub const HISTORY_DROP_RATE: u32 = 1001;
    pub const HISTORY_LATENCY_MS: u32 = 1002;
    pub const HISTORY_DOWN_BPS: u32 = 1003;
    pub const HISTORY_UP_BPS: u32 = 1004;
    pub const HISTORY_POWER_IN_W: u32 = 1010;
    pub const HISTORY_POWER_USED_W: u32 = 1012;

    // In the map.
    pub const MAP_ROWS: u32 = 1;
    pub const MAP_COLS: u32 = 2;
    pub const MAP_CELLS: u32 = 3;
    pub const MAP_EDGE_DEG: u32 = 5;
    pub const MAP_FRAME: u32 = 6;
}

/// The alerts by their number, and what each says.
const ALERTS: [(u32, DishAlert); 17] = [
    (1, DishAlert::MotorsStuck),
    (2, DishAlert::TooHot),
    (3, DishAlert::Hot),
    (4, DishAlert::UnexpectedPlace),
    (5, DishAlert::NotUpright),
    (6, DishAlert::SlowCable),
    (8, DishAlert::UpdateWaiting),
    (9, DishAlert::Heating),
    (10, DishAlert::PowerSupplyHot),
    (11, DishAlert::SavingPower),
    (17, DishAlert::WeakSignal),
    (18, DishAlert::SlowCable),
    (19, DishAlert::MapReset),
    (20, DishAlert::WaterInDish),
    (21, DishAlert::WaterInRouter),
    (22, DishAlert::SlowCable),
    (23, DishAlert::NoCable),
];

/// Alerts that are not shown, because the driver can do nothing with them: 7 (roaming, only
/// in old versions), 14 (old data inside the dish) and 16 (little current of a motor).
const QUIET: [u32; 3] = [7, 14, 16];

/// Why the service is off, by the number of the reason.
const fn service_off(number: u64) -> Option<DishAlert> {
    match number {
        // Not told, and all well.
        0 | 1 => None,
        // Too far away, at sea, a country, an area or a cell without service.
        3 | 4 | 6 | 8 | 10 | 16 | 17 => Some(DishAlert::WrongPlace),
        11 => Some(DishAlert::PlaceUnknown),
        14 => Some(DishAlert::TooFast),
        // No plan, its data used up, the account turned off.
        2 | 7 | 12 => Some(DishAlert::AccountStopped),
        // 13 (version too old), 15 (limits for aircraft), and what a newer version adds.
        _ => Some(DishAlert::ServiceOff),
    }
}

/// Why there is no internet, by the number of the cause.
const fn cause(number: u64) -> DishState {
    match number {
        1 => DishState::Starting,
        2 => DishState::Stowed,
        3 => DishState::TooHot,
        // No schedule, no satellites, it turns itself, it searches the sky.
        4 | 5 | 9 | 13 => DishState::Searching,
        6 => DishState::Obstructed,
        // No downlink, no answer to its pings, a test of the cable, no sending allowed.
        7 | 8 | 10 | 14 => DishState::NoInternet,
        11 => DishState::Asleep,
        _ => DishState::Unknown,
    }
}

const fn update(number: u64) -> DishUpdate {
    match number {
        1 => DishUpdate::UpToDate,
        2 => DishUpdate::Loading,
        3..=5 => DishUpdate::Installing,
        6 => DishUpdate::NeedsRestart,
        7 => DishUpdate::Off,
        8 => DishUpdate::Failed,
        _ => DishUpdate::Unknown,
    }
}

/// The value of a field as it lies in the message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Value<'a> {
    Whole(u64),
    Eight([u8; 8]),
    Four([u8; 4]),
    Bytes(&'a [u8]),
}

impl<'a> Value<'a> {
    /// A number that makes sense for a speed or a time: finite and not below 0.
    pub fn number(self) -> Option<f32> {
        self.float().filter(|number| *number >= 0.0)
    }

    /// A share from 0 to 1, as percent.
    fn percent(self) -> Option<f32> {
        let part = self.number().filter(|part| *part <= 1.0)?;
        Some(part * 100.0)
    }

    /// An angle, which may be below 0.
    fn degrees(self) -> Option<f32> {
        self.float().filter(|deg| deg.abs() <= 360.0)
    }

    fn float(self) -> Option<f32> {
        let number = match self {
            Self::Whole(n) => n as f32,
            Self::Four(b) => f32::from_le_bytes(b),
            Self::Eight(b) => f64::from_le_bytes(b) as f32,
            Self::Bytes(_) => return None,
        };
        number.is_finite().then_some(number)
    }

    pub fn whole(self) -> Option<u64> {
        match self {
            Self::Whole(n) => Some(n),
            _ => None,
        }
    }

    fn message(self) -> Option<Message<'a>> {
        match self {
            Self::Bytes(b) => Some(Message(b)),
            _ => None,
        }
    }
}

/// A message in the wire format of Protocol Buffers.
#[derive(Debug, Clone, Copy)]
pub(super) struct Message<'a>(pub &'a [u8]);

impl<'a> Message<'a> {
    /// The value of field `number`. Of several the last counts, as the format says.
    pub fn field(self, number: u32) -> Option<Value<'a>> {
        self.fields()
            .filter(|(n, _)| *n == number)
            .last()
            .map(|(_, value)| value)
    }

    pub fn message(self, number: u32) -> Option<Message<'a>> {
        self.field(number)?.message()
    }

    fn whole(self, number: u32) -> Option<u64> {
        self.field(number)?.whole()
    }

    /// Whether a flag is set. One that is not set is left out of the message.
    fn is_set(self, number: u32) -> bool {
        self.whole(number).is_some_and(|on| on != 0)
    }

    /// All fields, up to the first byte that makes no sense.
    fn fields(self) -> impl Iterator<Item = (u32, Value<'a>)> {
        let mut rest = self.0;
        std::iter::from_fn(move || next_field(&mut rest))
    }
}

fn varint(rest: &mut &[u8]) -> Option<u64> {
    let mut value = 0_u64;
    for shift in (0..64).step_by(7) {
        let (first, tail) = rest.split_first()?;
        *rest = tail;
        value |= u64::from(first & 0x7F) << shift;
        if first & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn next_field<'a>(rest: &mut &'a [u8]) -> Option<(u32, Value<'a>)> {
    let key = varint(rest)?;
    let number = u32::try_from(key >> 3).ok().filter(|n| *n > 0)?;
    let value = match key & 7 {
        0 => Value::Whole(varint(rest)?),
        1 => {
            let (value, tail) = rest.split_first_chunk::<8>()?;
            *rest = tail;
            Value::Eight(*value)
        }
        2 => {
            let long = usize::try_from(varint(rest)?).ok()?;
            let (value, tail) = rest.split_at_checked(long)?;
            *rest = tail;
            Value::Bytes(value)
        }
        5 => {
            let (value, tail) = rest.split_first_chunk::<4>()?;
            *rest = tail;
            Value::Four(*value)
        }
        // Groups are not in use since long ago.
        _ => return None,
    };
    Some((number, value))
}

pub(super) fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value & 0x7F) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// A field that holds a message or text.
pub(super) fn put_bytes(out: &mut Vec<u8>, number: u32, bytes: &[u8]) {
    put_varint(out, u64::from(number) << 3 | 2);
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// A message as gRPC sends it: not compressed, and its length.
fn framed(message: &[u8]) -> Bytes {
    let mut out = vec![0];
    out.extend_from_slice(&(message.len() as u32).to_be_bytes());
    out.extend_from_slice(message);
    out.into()
}

/// What the answer says. `None` when there is no status of a dish in it.
fn status_of<'a>(response: &'a [u8]) -> Option<StarlinkStatus> {
    let status = Message(response).message(number::DISH_STATUS)?;
    let read = |n| status.field(n).and_then(Value::number);
    let latency_ms = read(number::LATENCY_MS).filter(|ms| *ms > 0.0);
    // A value of 0 is left out of the message. While it answers pings that is a 0, and
    // not a number it does not know.
    let or_nothing = |n, as_it_is: fn(Value<'a>) -> Option<f32>| match status.field(n) {
        None => latency_ms.map(|_| 0.0),
        Some(value) => as_it_is(value),
    };
    let drop_pct = or_nothing(number::DROP_RATE, Value::percent);
    let down_bps = or_nothing(number::DOWN_BPS, Value::number);
    let up_bps = or_nothing(number::UP_BPS, Value::number);
    let outage = status.message(number::OUTAGE);
    let state = match outage {
        Some(outage) => cause(outage.whole(number::OUTAGE_CAUSE).unwrap_or(0)),
        // Nothing it sends comes back.
        None if drop_pct.is_some_and(|lost| lost >= 100.0) => DishState::NoInternet,
        None if latency_ms.is_some() => DishState::Online,
        None => DishState::Unknown,
    };
    let view = status.message(number::OBSTRUCTION);
    let share = |n| match view?.field(n) {
        None => Some(0.0),
        Some(part) => part.percent(),
    };
    let known = [latency_ms, drop_pct, down_bps, up_bps];
    let any = known.iter().any(Option::is_some) || outage.is_some() || view.is_some();
    if !any {
        return None;
    }
    let gps = status.message(number::GPS);
    let signal_pct = status
        .field(number::SIGNAL_QUALITY)
        .and_then(Value::percent);
    let signal = if status.is_set(number::ALWAYS_WEAK) {
        DishSignal::AlwaysWeak
    } else if status.is_set(number::ABOVE_NOISE) {
        DishSignal::Good
    } else if signal_pct.is_some() {
        DishSignal::Weak
    } else {
        // An old version, which knows none of these.
        DishSignal::Unknown
    };
    let (update, update_pct) = update_of(status);
    Some(StarlinkStatus {
        contact: DishContact::Reached,
        state,
        obstructed: view.map(|view| view.is_set(number::CURRENTLY_OBSTRUCTED)),
        obstructed_pct: share(number::FRACTION_OBSTRUCTED),
        obstructed_time_pct: share(number::TIME_OBSTRUCTED),
        watched_s: view
            .and_then(|view| view.field(number::WATCHED_S)?.number())
            .map(|seconds| seconds as u64),
        down_bps,
        up_bps,
        latency_ms,
        drop_pct,
        uptime_s: status
            .message(number::DEVICE_STATE)
            .and_then(|state| state.whole(number::UPTIME_S)),
        signal,
        signal_pct,
        gps_ok: gps.map(|gps| gps.is_set(number::GPS_VALID)),
        gps_satellites: gps
            .and_then(|gps| u32::try_from(gps.whole(number::GPS_SATELLITES).unwrap_or(0)).ok()),
        cable_mbps: status
            .whole(number::CABLE_MBPS)
            .and_then(|mbps| u32::try_from(mbps).ok())
            .filter(|mbps| *mbps > 0),
        aim: aim_of(status),
        update,
        update_pct,
        alerts: alerts_of(status),
    })
}

/// Where it looks to.
fn aim_of(status: Message<'_>) -> DishAim {
    let alignment = status.message(number::ALIGNMENT);
    let inside = |n| alignment?.field(n)?.degrees();
    let read = |n| status.field(n)?.degrees();
    let compass = |deg: f32| {
        // The dish counts from -180 to 180.
        let deg = deg.rem_euclid(360.0);
        if deg < 360.0 { deg } else { 0.0 }
    };
    DishAim {
        azimuth: read(number::AZIMUTH_DEG).map(compass),
        elevation: read(number::ELEVATION_DEG),
        tilt: inside(number::TILT_DEG).map(f32::abs),
        wanted_azimuth: inside(number::WANTED_AZIMUTH_DEG).map(compass),
        wanted_elevation: inside(number::WANTED_ELEVATION_DEG),
        uncertainty: inside(number::UNCERTAINTY_DEG).map(f32::abs),
        motors: match alignment.and_then(|a| a.whole(number::MOTORS)) {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        },
    }
}

/// What its software does, and how far that is.
fn update_of(status: Message<'_>) -> (DishUpdate, Option<f32>) {
    let more = status.message(number::UPDATE);
    let now = more
        .and_then(|more| more.whole(number::UPDATE_NOW))
        .or_else(|| status.whole(number::UPDATE_STATE));
    let now = update(now.unwrap_or(0));
    let runs = matches!(now, DishUpdate::Loading | DishUpdate::Installing);
    // While it loads, "wants a restart" only says that this update will need one.
    let wants = more.is_some_and(|more| more.is_set(number::UPDATE_WANTS_RESTART));
    if status.is_set(number::RESTART_READY) || wants && !runs {
        return (DishUpdate::NeedsRestart, None);
    }
    let progress = more.and_then(|more| more.field(number::UPDATE_PROGRESS)?.percent());
    (now, progress.filter(|_| runs))
}

/// What it complains about, each once.
fn alerts_of(status: Message<'_>) -> Vec<DishAlert> {
    let mut all = Vec::new();
    let mut add = |alert| {
        if !all.contains(&alert) {
            all.push(alert);
        }
    };
    if let Some(alerts) = status.message(number::ALERTS) {
        for (number, alert) in ALERTS {
            if alerts.whole(number) == Some(1) {
                add(alert);
            }
        }
        // One of a newer version. Never "no warnings" while there is one.
        let known = |n: &u32| QUIET.contains(n) || ALERTS.iter().any(|(known, _)| known == n);
        let mut others = alerts.fields().map(|(n, _)| n).filter(|n| !known(n));
        if others.any(|n| alerts.whole(n) == Some(1)) {
            add(DishAlert::Other);
        }
    }
    if let Some(alert) = status.whole(number::SERVICE).and_then(service_off) {
        add(alert);
    }
    // 1 is "no limit". The others are the plan, the owner, used up data and a slow plan.
    let limited = |n| matches!(status.whole(n), Some(2 | 3 | 5 | 6));
    if limited(number::DOWN_LIMIT) || limited(number::UP_LIMIT) {
        add(DishAlert::SpeedLimited);
    }
    all
}

/// Ends the task of the connection with the connection.
struct Ends(tokio::task::JoinHandle<()>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// An open connection.
struct Line {
    client: SendRequest<Bytes>,
    _ends: Ends,
}

impl Line {
    async fn open(stream: TcpStream) -> Option<Self> {
        let (client, connection) = h2::client::handshake(stream).await.ok()?;
        let ends = Ends(tokio::spawn(async move {
            let _ = connection.await;
        }));
        Some(Self {
            client,
            _ends: ends,
        })
    }

    /// Sends the question with this number and gives back the message of the answer.
    async fn ask(&self, addr: &str, what: u32) -> Option<Vec<u8>> {
        let request = Request::builder()
            .method(Method::POST)
            .version(Version::HTTP_2)
            .uri(format!("http://{addr}{METHOD}"))
            .header(header::CONTENT_TYPE, "application/grpc")
            .header(header::TE, "trailers")
            .body(())
            .ok()?;
        let mut client = self.client.clone().ready().await.ok()?;
        let (answer, mut body) = client.send_request(request, false).ok()?;
        let mut question = Vec::new();
        put_bytes(&mut question, what, &[]);
        body.send_data(framed(&question), true).ok()?;
        let answer = answer.await.ok()?;
        if answer.status() != StatusCode::OK {
            return None;
        }
        let mut body = answer.into_body();
        let mut read = Vec::new();
        while let Some(part) = body.data().await {
            let part = part.ok()?;
            let _ = body.flow_control().release_capacity(part.len());
            read.extend_from_slice(&part);
            if read.len() > MOST_BYTES {
                return None;
            }
        }
        let (head, message) = read.split_first_chunk::<5>()?;
        // Compressed answers were not asked for.
        let [0, a, b, c, d] = *head else {
            return None;
        };
        let long = u32::from_be_bytes([a, b, c, d]) as usize;
        message.get(..long).map(<[u8]>::to_vec)
    }
}

/// The dish at an address. Keeps its connection from one question to the next, and opens
/// a new one when that is gone.
pub struct Dish {
    addr: String,
    line: Option<Line>,
}

impl std::fmt::Debug for Dish {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut out = f.debug_struct("Dish");
        out.field("connected", &self.line.is_some())
            .finish_non_exhaustive()
    }
}

impl Dish {
    /// Nothing is asked yet.
    pub fn new(addr: impl Into<String>) -> Self {
        Self {
            addr: addr.into(),
            line: None,
        }
    }

    /// Closes the connection. The next question opens a new one.
    pub fn hang_up(&mut self) {
        self.line = None;
    }

    /// Asks how it is. Never fails: what went wrong is in the status.
    pub async fn status(&mut self) -> StarlinkStatus {
        if let Some(line) = self.line.take() {
            let answer = line.ask(&self.addr, number::GET_STATUS);
            match tokio::time::timeout(ANSWER_BUDGET, answer).await {
                Ok(answer) => {
                    if let Some(status) = answer.as_deref().and_then(status_of) {
                        self.line = Some(line);
                        return status;
                    }
                    // The connection ended, for example with a new start of the dish.
                }
                Err(_) => return StarlinkStatus::without_answer(DishContact::Unreachable),
            }
        }
        let connect = tokio::time::timeout(CONNECT_BUDGET, TcpStream::connect(&self.addr));
        let Ok(Ok(stream)) = connect.await else {
            return StarlinkStatus::without_answer(DishContact::Unreachable);
        };
        let first = async {
            let line = Line::open(stream).await?;
            let answer = line.ask(&self.addr, number::GET_STATUS).await?;
            Some((line, status_of(&answer)?))
        };
        match tokio::time::timeout(ANSWER_BUDGET, first).await {
            Ok(Some((line, status))) => {
                self.line = Some(line);
                status
            }
            _ => {
                tracing::debug!("what answers at the address of the dish is not understood");
                StarlinkStatus::without_answer(DishContact::Unreadable)
            }
        }
    }

    /// Its last 15 minutes. `None` when it did not tell them. Only asked over the
    /// connection of a status, which stays whatever comes of this.
    pub async fn history(&self) -> Option<StarlinkHistory> {
        history_of(&self.more(number::GET_HISTORY).await?)
    }

    /// Its map of the sky, in the same way.
    pub async fn map(&self) -> Option<StarlinkMap> {
        sky_of(&self.more(number::GET_MAP).await?)
    }

    async fn more(&self, what: u32) -> Option<Vec<u8>> {
        let answer = self.line.as_ref()?.ask(&self.addr, what);
        tokio::time::timeout(MORE_BUDGET, answer).await.ok()?
    }
}

/// For the tests of the answers.
#[cfg(test)]
pub(super) mod testing {
    use super::{put_bytes, put_varint};

    pub fn put_whole(out: &mut Vec<u8>, number: u32, value: u64) {
        put_varint(out, u64::from(number) << 3);
        put_varint(out, value);
    }

    pub fn put_float(out: &mut Vec<u8>, number: u32, value: f32) {
        put_varint(out, u64::from(number) << 3 | 5);
        out.extend_from_slice(&value.to_le_bytes());
    }

    pub fn put_floats(out: &mut Vec<u8>, number: u32, values: &[f32]) {
        let bytes = Vec::from_iter(values.iter().flat_map(|v| v.to_le_bytes()));
        put_bytes(out, number, &bytes);
    }

    pub fn message(fill: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut out = Vec::new();
        fill(&mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::net::TcpListener;

    use super::testing::{message, put_float, put_floats, put_whole};
    use super::*;

    fn response(status: &[u8]) -> Vec<u8> {
        message(|out| {
            put_whole(out, 1, 7);
            put_bytes(out, number::DISH_STATUS, status);
        })
    }

    /// A dish that is online, with ids and fields that nobody knows.
    fn online() -> Vec<u8> {
        message(|out| {
            put_bytes(out, 1, &message(|out| put_bytes(out, 1, b"ut-SECRET-ID")));
            let state = message(|out| put_whole(out, number::UPTIME_S, 93_784));
            put_bytes(out, number::DEVICE_STATE, &state);
            put_float(out, number::DROP_RATE, 0.0);
            let view = message(|out| put_float(out, number::FRACTION_OBSTRUCTED, 0.0125));
            put_bytes(out, number::OBSTRUCTION, &view);
            let alerts = message(|out| {
                put_whole(out, 3, 1);
                put_whole(out, 8, 0);
                put_whole(out, 77, 1);
            });
            put_bytes(out, number::ALERTS, &alerts);
            put_float(out, number::DOWN_BPS, 84_500_000.0);
            put_float(out, number::UP_BPS, 9_200_000.0);
            put_float(out, number::LATENCY_MS, 31.5);
            put_float(out, number::AZIMUTH_DEG, -90.5);
            put_float(out, number::ELEVATION_DEG, 64.0);
            let gps = message(|out| {
                put_whole(out, number::GPS_VALID, 1);
                put_whole(out, number::GPS_SATELLITES, 14);
            });
            put_bytes(out, number::GPS, &gps);
            put_whole(out, number::CABLE_MBPS, 1000);
            put_whole(out, number::ABOVE_NOISE, 1);
            put_whole(out, number::SERVICE, 1);
            let update = message(|out| put_whole(out, number::UPDATE_NOW, 1));
            put_bytes(out, number::UPDATE, &update);
            let alignment = message(|out| {
                put_whole(out, number::MOTORS, 2);
                put_float(out, number::TILT_DEG, 26.0);
                put_float(out, number::WANTED_AZIMUTH_DEG, 12.0);
                put_float(out, number::WANTED_ELEVATION_DEG, 70.0);
                put_float(out, number::UNCERTAINTY_DEG, 1.5);
            });
            put_bytes(out, number::ALIGNMENT, &alignment);
            put_bytes(out, 1040, b"Router-SECRET-ID");
            put_whole(out, number::DOWN_LIMIT, 1);
            put_float(out, number::SIGNAL_QUALITY, 0.75);
            // A position, made up like all of this.
            put_bytes(out, 4000, b"12.34,-56.78");
        })
    }

    #[test]
    fn an_answer_is_read_and_ids_are_not_kept() {
        let status = status_of(&response(&online())).unwrap();
        assert_eq!(
            status,
            StarlinkStatus {
                contact: DishContact::Reached,
                state: DishState::Online,
                obstructed: Some(false),
                obstructed_pct: Some(1.25),
                obstructed_time_pct: Some(0.0),
                watched_s: None,
                down_bps: Some(84_500_000.0),
                up_bps: Some(9_200_000.0),
                latency_ms: Some(31.5),
                drop_pct: Some(0.0),
                uptime_s: Some(93_784),
                signal: DishSignal::Good,
                signal_pct: Some(75.0),
                gps_ok: Some(true),
                gps_satellites: Some(14),
                cable_mbps: Some(1000),
                aim: DishAim {
                    azimuth: Some(269.5),
                    elevation: Some(64.0),
                    tilt: Some(26.0),
                    wanted_azimuth: Some(12.0),
                    wanted_elevation: Some(70.0),
                    uncertainty: Some(1.5),
                    motors: Some(false),
                },
                update: DishUpdate::UpToDate,
                update_pct: None,
                alerts: vec![DishAlert::Hot, DishAlert::Other],
            }
        );
        let kept = format!("{status:?}");
        assert!(!kept.contains("SECRET") && !kept.contains("56.78"));
    }

    /// The status of a dish that answers pings and says this too.
    fn with(fill: impl FnOnce(&mut Vec<u8>)) -> StarlinkStatus {
        let status = message(|out| {
            put_float(out, number::LATENCY_MS, 25.0);
            fill(out);
        });
        status_of(&response(&status)).unwrap()
    }

    #[test]
    fn every_alert_has_the_number_of_a_real_dish() {
        let alert = |number| {
            let alerts = message(|out| put_whole(out, number, 1));
            with(|out| put_bytes(out, number::ALERTS, &alerts)).alerts
        };
        // Off because of the heat is not the same as slower because of it, and another
        // place is not a wrong posture.
        assert_eq!(alert(2), [DishAlert::TooHot]);
        assert_eq!(alert(3), [DishAlert::Hot]);
        assert_eq!(alert(4), [DishAlert::UnexpectedPlace]);
        assert_eq!(alert(5), [DishAlert::NotUpright]);
        for quiet in [7, 14, 16] {
            assert_eq!(alert(quiet), [], "{quiet}: nothing to do about it");
        }
        assert_eq!(alert(24), [DishAlert::Other], "of a newer version");
        let none = message(|out| put_whole(out, 24, 0));
        assert_eq!(with(|out| put_bytes(out, number::ALERTS, &none)).alerts, []);
        assert_eq!(alert(20), [DishAlert::WaterInDish]);
        assert_eq!(alert(23), [DishAlert::NoCable]);
        let slow = message(|out| {
            for number in [6, 18, 22] {
                put_whole(out, number, 1);
            }
        });
        let slow = with(|out| put_bytes(out, number::ALERTS, &slow)).alerts;
        assert_eq!(slow, [DishAlert::SlowCable], "one cable, one warning");
    }

    #[test]
    fn what_the_plan_does_not_allow_is_a_warning() {
        let service = |n| with(|out| put_whole(out, number::SERVICE, n)).alerts;
        assert_eq!((service(0), service(1)), (vec![], vec![]));
        assert_eq!(service(3), [DishAlert::WrongPlace]);
        assert_eq!(service(12), [DishAlert::AccountStopped]);
        assert_eq!(service(14), [DishAlert::TooFast]);
        assert_eq!(service(11), [DishAlert::PlaceUnknown]);
        for other in [13, 15, 99] {
            assert_eq!(service(other), [DishAlert::ServiceOff], "{other}");
        }
        let limit = |n| with(|out| put_whole(out, number::UP_LIMIT, n)).alerts;
        assert_eq!(limit(1), []);
        assert_eq!(limit(6), [DishAlert::SpeedLimited]);
    }

    #[test]
    fn an_update_tells_how_far_it_is_only_while_it_runs() {
        let update = |now, progress, restart| {
            let more = message(|out| {
                put_whole(out, number::UPDATE_NOW, now);
                put_float(out, number::UPDATE_PROGRESS, progress);
                put_whole(out, number::UPDATE_WANTS_RESTART, restart);
            });
            let status = with(|out| put_bytes(out, number::UPDATE, &more));
            (status.update, status.update_pct)
        };
        assert_eq!(update(2, 0.25, 0), (DishUpdate::Loading, Some(25.0)));
        assert_eq!(update(4, 7.0, 0), (DishUpdate::Installing, None));
        assert_eq!(update(1, 1.0, 0), (DishUpdate::UpToDate, None));
        assert_eq!(update(1, 1.0, 1), (DishUpdate::NeedsRestart, None));
        // Said from the start of an update that will need a restart.
        assert_eq!(update(2, 0.25, 1), (DishUpdate::Loading, Some(25.0)));
        assert_eq!(update(4, 0.5, 1), (DishUpdate::Installing, Some(50.0)));
        assert_eq!(update(6, 1.0, 0), (DishUpdate::NeedsRestart, None));
        assert_eq!(update(77, 0.5, 0), (DishUpdate::Unknown, None));
        let old = with(|out| put_whole(out, number::UPDATE_STATE, 6));
        assert_eq!(old.update, DishUpdate::NeedsRestart);
    }

    #[test]
    fn a_weak_signal_is_only_said_by_a_dish_that_measures_it() {
        let quality = |out: &mut Vec<u8>| put_float(out, number::SIGNAL_QUALITY, 0.1);
        assert_eq!(with(|_| {}).signal, DishSignal::Unknown);
        assert_eq!(with(quality).signal, DishSignal::Weak);
        let always = with(|out| {
            quality(out);
            put_whole(out, number::ABOVE_NOISE, 1);
            put_whole(out, number::ALWAYS_WEAK, 1);
        });
        assert_eq!(always.signal, DishSignal::AlwaysWeak);
    }

    #[test]
    fn a_strange_direction_is_none() {
        let azimuth = |deg| {
            with(|out| put_float(out, number::AZIMUTH_DEG, deg))
                .aim
                .azimuth
        };
        assert_eq!(azimuth(-0.0), Some(0.0));
        assert_eq!(azimuth(-1e-9), Some(0.0), "never 360");
        assert_eq!(azimuth(360.0), Some(0.0));
        assert_eq!(azimuth(f32::NAN), None);
        assert_eq!(azimuth(1e9), None);
        assert_eq!(with(|_| {}).aim, DishAim::default());
    }

    #[test]
    fn a_reason_for_no_internet_becomes_the_state() {
        let with = |why: Option<u64>| {
            let outage = message(|out| {
                if let Some(why) = why {
                    put_whole(out, number::OUTAGE_CAUSE, why);
                }
            });
            let status = message(|out| {
                // Its last latency may still be there.
                put_float(out, number::LATENCY_MS, 40.0);
                put_bytes(out, number::OUTAGE, &outage);
            });
            status_of(&response(&status)).unwrap().state
        };
        assert_eq!(with(Some(1)), DishState::Starting);
        assert_eq!(with(Some(2)), DishState::Stowed);
        assert_eq!(with(Some(5)), DishState::Searching);
        assert_eq!(with(Some(6)), DishState::Obstructed);
        // Never "online" while it reports an outage.
        assert_eq!(with(Some(99)), DishState::Unknown);
        assert_eq!(with(None), DishState::Unknown);
        let lost = message(|out| put_float(out, number::DROP_RATE, 1.0));
        let lost = status_of(&response(&lost)).unwrap();
        assert_eq!(lost.state, DishState::NoInternet);
        assert_eq!(with(Some(13)), DishState::Searching);
        assert_eq!(with(Some(14)), DishState::NoInternet);
    }

    #[test]
    fn missing_strange_and_broken_fields_cost_only_themselves() {
        let strange = message(|out| {
            // Text where a number belongs, a number where a message belongs.
            put_bytes(out, number::DOWN_BPS, b"fast");
            put_whole(out, number::ALERTS, 3);
            put_float(out, number::UP_BPS, f32::NAN);
            put_float(out, number::LATENCY_MS, 25.0);
        });
        let status = status_of(&response(&strange)).unwrap();
        assert_eq!(status.latency_ms, Some(25.0));
        assert_eq!((status.down_bps, status.up_bps), (None, None));
        assert_eq!((status.obstructed, status.uptime_s), (None, None));
        assert!(status.alerts.is_empty());

        // Nothing of it is known: that is no state.
        let other = message(|out| put_whole(out, 9_999, 1));
        assert_eq!(status_of(&response(&other)), None);
        assert_eq!(status_of(&[]), None);
        // Cut anywhere, and with every byte changed: never a panic.
        let whole = response(&online());
        for end in 0..whole.len() {
            let _ = status_of(&whole[..end]);
            let mut changed = whole.clone();
            changed[end] ^= 0xFF;
            let _ = status_of(&changed);
        }
        let huge = [&[0x12][..], &[0xFF; 9], &[0x01]].concat();
        assert!(Message(&huge).fields().next().is_none());
    }

    /// What was asked: the number of the connection, the path and the body.
    type Asked = Arc<Mutex<Vec<(usize, String, Vec<u8>)>>>;

    /// A question as it lies in its frame of gRPC.
    fn question(number: u32) -> Vec<u8> {
        framed(&message(|out| put_bytes(out, number, &[]))).to_vec()
    }

    /// A dish on loopback. `answer` gives the answer to a question, or `None` when there
    /// never comes one.
    async fn fake_dish(answer: fn(&[u8]) -> Option<Bytes>) -> (String, Asked) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let asked = Asked::default();
        let log = asked.clone();
        tokio::spawn(async move {
            let mut connection = 0;
            while let Ok((stream, _)) = listener.accept().await {
                connection += 1;
                let log = log.clone();
                tokio::spawn(async move {
                    let mut server = h2::server::handshake(stream).await.unwrap();
                    while let Some(Ok((mut request, mut respond))) = server.accept().await {
                        let log = log.clone();
                        tokio::spawn(async move {
                            let path = request.uri().path().to_owned();
                            let mut body = Vec::new();
                            while let Some(Ok(part)) = request.body_mut().data().await {
                                body.extend_from_slice(&part);
                            }
                            let answer = answer(&body);
                            log.lock().unwrap().push((connection, path, body));
                            let Some(answer) = answer else {
                                return std::future::pending().await;
                            };
                            let head = axum::http::Response::new(());
                            let mut out = respond.send_response(head, false).unwrap();
                            // In two pieces, and with the trailers of gRPC.
                            let cut = answer.len() / 2;
                            out.send_data(answer.slice(..cut), false).unwrap();
                            out.send_data(answer.slice(cut..), false).unwrap();
                            let mut trailers = axum::http::HeaderMap::new();
                            trailers.insert("grpc-status", "0".parse().unwrap());
                            out.send_trailers(trailers).unwrap();
                        });
                    }
                });
            }
        });
        (addr, asked)
    }

    async fn read(addr: &str) -> StarlinkStatus {
        Dish::new(addr).status().await
    }

    /// A dish that knows all three questions, with answers as long as the real ones.
    fn whole_dish(asked: &[u8]) -> Option<Bytes> {
        let ring = [30.0; 900];
        let answer = if asked == question(number::GET_STATUS) {
            response(&online())
        } else if asked == question(number::GET_HISTORY) {
            let history = message(|out| {
                put_whole(out, number::CURRENT, 5_000);
                for list in [1002, 1003, 1004, 1010, 1012] {
                    put_floats(out, list, &ring);
                }
            });
            message(|out| put_bytes(out, number::DISH_HISTORY, &history))
        } else if asked == question(number::GET_MAP) {
            let map = message(|out| {
                put_whole(out, number::MAP_ROWS, 123);
                put_whole(out, number::MAP_COLS, 123);
                put_floats(out, number::MAP_CELLS, &[1.0; 123 * 123]);
            });
            message(|out| put_bytes(out, number::DISH_MAP, &map))
        } else {
            panic!("no other question may be asked");
        };
        Some(framed(&answer))
    }

    #[tokio::test]
    async fn the_dish_is_only_asked_what_changes_nothing() {
        let (addr, asked) = fake_dish(whole_dish).await;
        let mut dish = Dish::new(&*addr);
        assert_eq!(dish.history().await, None, "there is no connection yet");
        let status = dish.status().await;
        assert_eq!(status.contact, DishContact::Reached);
        assert_eq!(status.state, DishState::Online);
        assert_eq!(dish.history().await.unwrap().seconds, 900);
        assert!(dish.map().await.unwrap().is_known());
        assert_eq!(dish.status().await.contact, DishContact::Reached);
        dish.hang_up();
        assert_eq!(dish.status().await.contact, DishContact::Reached);
        // Empty messages 1004, 1007 and 2008, as a real dish takes them.
        let (status, history, map) = ([0xE2, 0x3E, 0], [0xFA, 0x3E, 0], [0xC2, 0x7D, 0]);
        let asked = asked.lock().unwrap().clone();
        let expected = [
            (1, status),
            (1, history),
            (1, map),
            (1, status),
            (2, status),
        ];
        assert_eq!(asked.len(), expected.len());
        for ((on, path, body), (connection, what)) in asked.into_iter().zip(expected) {
            assert_eq!((on, path.as_str()), (connection, METHOD));
            assert_eq!(body, [&[0, 0, 0, 0, 3], &what[..]].concat());
        }
    }

    #[tokio::test]
    async fn a_history_that_never_comes_leaves_the_status() {
        let (addr, asked) = fake_dish(|asked| {
            let status = asked == question(number::GET_STATUS);
            status.then(|| whole_dish(asked)).flatten()
        })
        .await;
        let mut dish = Dish::new(&*addr);
        assert_eq!(dish.status().await.contact, DishContact::Reached);
        assert_eq!(dish.history().await, None);
        assert_eq!(dish.status().await.contact, DishContact::Reached);
        let asked = asked.lock().unwrap();
        assert!(asked.iter().all(|(connection, ..)| *connection == 1));
    }

    #[tokio::test]
    async fn a_new_start_of_the_dish_is_no_missed_answer() {
        // It closes each connection after one answer.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut server = h2::server::handshake(stream).await.unwrap();
                let (_, mut respond) = server.accept().await.unwrap().unwrap();
                let head = axum::http::Response::new(());
                let mut out = respond.send_response(head, false).unwrap();
                out.send_data(framed(&response(&online())), true).unwrap();
                server.graceful_shutdown();
                while server.accept().await.is_some() {}
            }
        });
        let mut dish = Dish::new(addr);
        for _ in 0..3 {
            assert_eq!(dish.status().await.contact, DishContact::Reached);
        }
    }

    #[tokio::test]
    async fn nobody_there_and_somebody_else_there_are_told_apart() {
        // A port that was free a moment ago.
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = free.local_addr().unwrap().to_string();
        drop(free);
        assert_eq!(read(&addr).await.contact, DishContact::Unreachable);
        assert_eq!(
            read("not an address").await.contact,
            DishContact::Unreachable
        );

        // A refusal has no message, and a web server speaks no HTTP/2.
        let (addr, _) = fake_dish(|_| Some(Bytes::new())).await;
        assert_eq!(read(&addr).await.contact, DishContact::Unreadable);
        let web = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = web.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt as _;
            while let Ok((mut stream, _)) = web.accept().await {
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            }
        });
        assert_eq!(read(&addr).await.contact, DishContact::Unreadable);
    }
}
