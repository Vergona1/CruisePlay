//! **Made up.** A wire format and a unit that exist nowhere: for the tests and for
//! `carlinkd --simulate`. Nothing here says anything about the real unit, and least of all
//! that it can be locked: this one can, so that the pedal lock can be tried out.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::{PedalAbilities, PedalCurve, PedalLevel, PedalMode, PedalSerial, Shutdown};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use crate::keeper::{Failure, Listen};
use crate::service::{Heard, Job, Radio};
use crate::units::Address;
use crate::wire::{AntiTheft, Curves, News, Order, Packet, Places, Wire};
use crate::writes::{Write, Writes};

/// "made up" in ASCII at the end.
const ORDERS: &str = "00000001-0000-4000-8000-6d6164657570";
const NEWS: &str = "00000002-0000-4000-8000-6d6164657570";
/// The made-up unit turns this one down.
pub const WRONG_SERIAL: &str = "000000";
/// The name it sends out.
pub const NAME: &str = "Made-up pedal unit";

/// The made-up wire format: a letter and a number.
#[derive(Debug, Clone, Copy, Default)]
pub struct MadeUpWire {
    /// Which kind of unit it speaks to.
    pub lock: MadeUpLock,
}

/// How the made-up unit can be locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MadeUpLock {
    /// With a theft protection.
    #[default]
    AntiTheft,
    /// With a curve that stays at zero. It has one for all modes.
    Curve,
    /// The same, and each mode has a curve of its own.
    CurveOfMode,
    /// Nothing is known about it, as with a real unit.
    Unknown,
}

/// Points of a made-up curve.
const POINTS: usize = 5;
/// The one it has at first: throttle in even steps.
const USUAL: [u8; POINTS] = [0, 25, 50, 75, 100];

fn curve(points: &[u8]) -> PedalCurve {
    PedalCurve {
        bytes: points.to_vec(),
        gives_nothing: points.iter().all(|point| *point == 0),
    }
}

impl AntiTheft for MadeUpWire {
    fn set(&self, locked: bool) -> Packet {
        packet(vec![b'x', u8::from(locked)])
    }
}

impl Curves for MadeUpWire {
    fn by_mode(&self) -> bool {
        self.lock == MadeUpLock::CurveOfMode
    }

    fn read(&self, mode: Option<PedalMode>) -> Packet {
        packet([b"r".to_vec(), place(mode)].concat())
    }

    fn write(&self, mode: Option<PedalMode>, curve: &PedalCurve) -> Option<Packet> {
        let fits = curve.bytes.len() == POINTS;
        fits.then(|| packet([b"c".to_vec(), place(mode), curve.bytes.clone()].concat()))
    }

    fn nothing(&self) -> PedalCurve {
        curve(&[0; POINTS])
    }

    fn plain(&self) -> Option<PedalCurve> {
        Some(curve(&USUAL))
    }

    fn softer(&self, own: &PedalCurve) -> Option<PedalCurve> {
        let points: Vec<u8> = own.bytes.iter().map(|b| b - b / 10).collect();
        Some(curve(&points))
    }
}

fn mode_of(number: u8) -> Option<PedalMode> {
    PedalMode::ALL.get(usize::from(number)).copied()
}

/// The mode of a curve in a packet: nothing for a unit that has one for all.
fn place(mode: Option<PedalMode>) -> Vec<u8> {
    mode.map(number_of).into_iter().collect()
}

fn number_of(mode: PedalMode) -> u8 {
    PedalMode::ALL.iter().position(|m| *m == mode).unwrap_or(0) as u8
}

fn packet(bytes: Vec<u8>) -> Packet {
    Packet {
        to: ORDERS.to_owned(),
        bytes,
        answered: true,
    }
}

impl Wire for MadeUpWire {
    fn is_made_up(&self) -> bool {
        true
    }

    fn abilities(&self) -> PedalAbilities {
        PedalAbilities {
            brightness_steps: 4,
            control_lock: true,
        }
    }

    fn places(&self) -> Places {
        Places {
            write: vec![ORDERS.to_owned()],
            notify: vec![NEWS.to_owned()],
            read: vec![NEWS.to_owned()],
        }
    }

    fn proof(&self, serial: &PedalSerial) -> Option<Packet> {
        Some(packet([b"s", serial.expose().as_bytes()].concat()))
    }

    fn needs_proof(&self) -> bool {
        true
    }

    fn encode(&self, order: Order) -> Option<Packet> {
        Some(packet(match order {
            Order::Mode(mode) => vec![b'm', number_of(mode)],
            Order::Level(_, level) => vec![b'l', level.get().to_le_bytes()[0]],
            Order::Brightness(step) => vec![b'b', step],
            Order::ControlLock(locked) => vec![b'k', u8::from(locked)],
        }))
    }

    fn anti_theft(&self) -> Option<&dyn AntiTheft> {
        (self.lock == MadeUpLock::AntiTheft).then_some(self)
    }

    fn curves(&self) -> Option<&dyn Curves> {
        let has = matches!(self.lock, MadeUpLock::Curve | MadeUpLock::CurveOfMode);
        has.then_some(self)
    }

    fn ask_lock(&self) -> Option<Packet> {
        (self.lock != MadeUpLock::Unknown).then(|| packet(vec![b'?']))
    }

    fn decode(&self, from: &str, bytes: &[u8]) -> Vec<News> {
        if from != NEWS {
            return Vec::new();
        }
        if let [b'c', told @ ..] = bytes
            && let Some((mode, points)) = told.split_last_chunk::<POINTS>()
        {
            return match *mode {
                [] => vec![News::Curve(None, curve(points))],
                [mode] => {
                    let mode = mode_of(mode).into_iter();
                    mode.map(|m| News::Curve(Some(m), curve(points))).collect()
                }
                _ => Vec::new(),
            };
        }
        let (pairs, _) = bytes.as_chunks::<2>();
        let news = pairs.iter().filter_map(|[what, value]| match what {
            b'm' => mode_of(*value).map(News::Mode),
            b'l' => PedalLevel::new(i8::from_le_bytes([*value])).map(News::Level),
            b'o' => Some(News::On(*value != 0)),
            b'b' => Some(News::Brightness(*value)),
            b'k' => Some(News::ControlLock(*value != 0)),
            b's' => Some(News::Serial(*value != 0)),
            b'x' => Some(News::Locked(*value != 0)),
            _ => None,
        });
        news.collect()
    }
}

/// What the made-up unit does.
#[derive(Debug)]
struct Body {
    bluetooth: bool,
    /// It has power and can be heard.
    awake: bool,
    /// It takes orders without telling about them.
    mute: bool,
    on: bool,
    mode: PedalMode,
    /// One for each mode.
    levels: [PedalLevel; 4],
    brightness: u8,
    /// The buttons do nothing.
    locked: bool,
    /// Its theft protection is on. It outlives the power, like the curve.
    barred: bool,
    /// One for each mode. A unit with one for all has it in each of them.
    curves: [[u8; POINTS]; 4],
    trusted: bool,
    /// Everything that was written to it.
    written: Vec<Vec<u8>>,
    connections: u32,
    /// What the button did and nobody was told yet.
    untold: bool,
    /// So long a packet needs to it.
    air: Duration,
    /// The radio does nothing before this moment.
    stalled: Option<Instant>,
    /// It is connected by a daemon that ended without a goodbye.
    held: bool,
}

impl Body {
    /// The pedal gives nothing.
    fn gives_nothing(&self) -> bool {
        self.barred || self.curves[usize::from(number_of(self.mode))] == [0; POINTS]
    }
}

/// It answers after a moment, as over the air.
const AIR: Duration = Duration::from_millis(80);

/// The made-up unit, with a radio that reaches only it. Cheap to clone.
#[derive(Debug, Clone)]
pub struct MadeUpUnit {
    body: Arc<Mutex<Body>>,
    changed: Arc<Notify>,
}

impl Default for MadeUpUnit {
    fn default() -> Self {
        Self {
            body: Arc::new(Mutex::new(Body {
                bluetooth: true,
                awake: true,
                mute: false,
                on: true,
                mode: PedalMode::City,
                levels: [PedalLevel::BASE; 4],
                brightness: 3,
                locked: false,
                barred: false,
                curves: [USUAL; 4],
                trusted: false,
                written: Vec::new(),
                connections: 0,
                untold: false,
                air: AIR,
                stalled: None,
                held: false,
            })),
            changed: Arc::new(Notify::new()),
        }
    }
}

impl MadeUpUnit {
    fn body(&self) -> MutexGuard<'_, Body> {
        self.body.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, what: impl FnOnce(&mut Body)) {
        what(&mut self.body());
        self.changed.notify_one();
    }

    /// Its address, made up as well.
    pub fn address() -> Address {
        // Of the kind that is given to no device.
        Address::parse("02:00:00:00:00:01").unwrap_or_else(|| unreachable!())
    }

    /// The radio of the Pi goes on or off.
    pub fn set_bluetooth(&self, on: bool) {
        self.change(|body| body.bluetooth = on);
    }

    /// The vehicle wakes it up or lets it sleep.
    pub fn set_awake(&self, awake: bool) {
        self.change(|body| body.awake = awake);
    }

    /// It answers no order any more.
    pub fn set_mute(&self, mute: bool) {
        self.change(|body| body.mute = mute);
    }

    /// So long a packet needs from now on.
    pub fn set_air(&self, air: Duration) {
        self.change(|body| body.air = air);
    }

    /// The radio is held up for so long.
    pub fn stall(&self, time: Duration) {
        self.change(|body| body.stalled = Some(Instant::now() + time));
    }

    /// A daemon was killed while it was connected: no search hears it any more.
    pub fn hold(&self) {
        self.change(|body| body.held = true);
    }

    /// It is switched on or off with its button.
    pub fn switch(&self, on: bool) {
        self.change(|body| (body.on, body.untold) = (on, true));
    }

    /// Somebody presses the button on it.
    pub fn press(&self, mode: PedalMode, level: PedalLevel) {
        self.change(|body| {
            body.mode = mode;
            body.levels[usize::from(number_of(mode))] = level;
            body.untold = true;
        });
    }

    /// Its theft protection is lifted or set with its button.
    pub fn bar(&self, barred: bool) {
        self.change(|body| (body.barred, body.untold) = (barred, true));
    }

    /// Whether the pedal gives nothing.
    pub fn is_barred(&self) -> bool {
        self.body().gives_nothing()
    }

    /// The curve of the mode that is on.
    pub fn curve(&self) -> [u8; POINTS] {
        self.curve_of(self.state().0)
    }

    /// The curve of this mode.
    pub fn curve_of(&self, mode: PedalMode) -> [u8; POINTS] {
        self.body().curves[usize::from(number_of(mode))]
    }

    /// Somebody else gives this mode another curve.
    pub fn set_curve(&self, mode: PedalMode, points: [u8; POINTS]) {
        self.change(|body| {
            body.curves[usize::from(number_of(mode))] = points;
            body.untold = true;
        });
    }

    /// Its mode and level.
    pub fn state(&self) -> (PedalMode, PedalLevel) {
        let body = self.body();
        (body.mode, body.levels[usize::from(number_of(body.mode))])
    }

    /// Everything that was written to it.
    pub fn written(&self) -> Vec<Vec<u8>> {
        self.body().written.clone()
    }

    /// How often it was connected.
    pub fn connections(&self) -> u32 {
        self.body().connections
    }

    /// Its whole state as a message.
    fn news(&self) -> Heard {
        let mut body = self.body();
        body.untold = false;
        let level = body.levels[usize::from(number_of(body.mode))].get();
        let bytes = vec![
            b'o',
            u8::from(body.on),
            b'm',
            number_of(body.mode),
            b'l',
            level.to_le_bytes()[0],
            b'b',
            body.brightness,
            b'k',
            u8::from(body.locked),
            b'x',
            u8::from(body.gives_nothing()),
        ];
        let from = NEWS.to_owned();
        Heard::Message { from, bytes }
    }

    fn take(&self, bytes: &[u8]) -> Option<Heard> {
        let mut body = self.body();
        body.written.push(bytes.to_vec());
        match *bytes {
            [b's', ref serial @ ..] => {
                body.trusted = serial != WRONG_SERIAL.as_bytes();
                let bytes = vec![b's', u8::from(body.trusted)];
                let from = NEWS.to_owned();
                return Some(Heard::Message { from, bytes });
            }
            _ if !body.trusted || body.mute => return None,
            [b'm', number] => body.mode = mode_of(number)?,
            [b'l', level] => {
                let at = usize::from(number_of(body.mode));
                body.levels[at] = PedalLevel::new(i8::from_le_bytes([level]))?;
            }
            [b'b', step] => body.brightness = step,
            [b'k', locked] => body.locked = locked != 0,
            // About these it says nothing by itself: it has to be asked.
            [b'x', barred] => {
                body.barred = barred != 0;
                return None;
            }
            [b'c', ref told @ ..] => {
                let (mode, points) = told.split_last_chunk::<POINTS>()?;
                match *mode {
                    [] => body.curves = [*points; 4],
                    [mode] => *body.curves.get_mut(usize::from(mode))? = *points,
                    _ => {}
                }
                return None;
            }
            [b'?'] => {
                let bytes = vec![b'x', u8::from(body.gives_nothing())];
                let from = NEWS.to_owned();
                return Some(Heard::Message { from, bytes });
            }
            [b'r', ref mode @ ..] => {
                let at = mode.first().copied().unwrap_or(number_of(body.mode));
                let points = body.curves.get(usize::from(at))?;
                let bytes = [b"c", mode, points.as_slice()].concat();
                let from = NEWS.to_owned();
                return Some(Heard::Message { from, bytes });
            }
            _ => return None,
        }
        drop(body);
        Some(self.news())
    }
}

#[async_trait]
impl Radio for MadeUpUnit {
    async fn run(
        &self,
        jobs: &mut mpsc::UnboundedReceiver<Job>,
        heard: mpsc::Sender<(u32, Heard)>,
        mut stop: Shutdown,
    ) {
        let mut bluetooth = None;
        let mut listens = false;
        let mut unit = None;
        let mut link: Option<u32> = None;
        let mut writes = Writes::default();
        // On its way to the unit, and when it is there.
        let mut flies: Option<(Write, Instant)> = None;
        loop {
            let now = Instant::now();
            let (on, awake, held, air, stalled) = {
                let body = self.body();
                let awake = body.bluetooth && body.awake;
                let stalled = body.stalled.filter(|until| now < *until);
                (body.bluetooth, awake, body.held, body.air, stalled)
            };
            let mut say = Vec::new();
            if bluetooth != Some(on) {
                bluetooth = Some(on);
                say.push((0, Heard::Bluetooth(on)));
            }
            if !awake {
                self.body().held = false;
                if let Some(no) = link.take() {
                    self.body().trusted = false;
                    (writes, flies) = (Writes::default(), None);
                    say.push((no, Heard::Lost));
                }
            }
            if let Some((write, _)) = flies.take_if(|(_, there)| now >= *there) {
                let answer = self.take(&write.packet.bytes);
                say.push((write.no, Heard::Written));
                say.extend(answer.map(|answer| (write.no, answer)));
            }
            if stalled.is_none() && flies.is_none() {
                let mut late = Vec::new();
                flies = match writes.next(now, &mut late) {
                    Some(write) if write.may_begin(now) => Some((write, now + air)),
                    Some(write) => {
                        late.push(write.no);
                        None
                    }
                    None => None,
                };
                let refused = !late.is_empty() && flies.is_none();
                say.extend(late.into_iter().map(|no| (no, Heard::NotSent)));
                if refused {
                    // Another one may be behind it.
                    self.changed.notify_one();
                }
            }
            if listens && awake && stalled.is_none() {
                if !held {
                    say.push((
                        0,
                        Heard::Seen {
                            address: Self::address(),
                            name: NAME.to_owned(),
                            strength: -58,
                        },
                    ));
                } else if unit == Some(Self::address()) {
                    say.push((0, Heard::StillUp(Self::address())));
                }
            }
            if let Some(no) = link
                && self.body().untold
            {
                say.push((no, self.news()));
            }
            for news in say {
                if heard.send(news).await.is_err() {
                    return;
                }
            }
            let there = flies.as_ref().map(|(_, there)| *there);
            let next = [there, stalled].into_iter().flatten().min();
            let job = tokio::select! {
                () = stop.wait() => return,
                () = self.changed.notified() => continue,
                () = tokio::time::sleep_until(next.unwrap_or(now)), if next.is_some() => continue,
                () = tokio::time::sleep(Duration::from_secs(1)), if listens => continue,
                job = jobs.recv(), if stalled.is_none() => match job {
                    Some(job) => job,
                    None => return,
                },
            };
            match job {
                Job::Scan { listen, unit: used } => {
                    (listens, unit) = (listen != Listen::No, used);
                }
                Job::Disconnect(no) => {
                    writes.forget(no);
                    flies.take_if(|(write, _)| write.no == no);
                    if link.take_if(|up| *up == no).is_some() {
                        self.body().trusted = false;
                    }
                }
                Job::Connect { address, no, .. } => {
                    tokio::time::sleep(AIR).await;
                    let news = if awake && address == Self::address() {
                        link = Some(no);
                        let mut body = self.body();
                        (body.connections, body.held) = (body.connections + 1, false);
                        drop(body);
                        vec![Heard::Connected, self.news()]
                    } else {
                        vec![Heard::Failed(Failure::Away)]
                    };
                    for news in news {
                        if heard.send((no, news)).await.is_err() {
                            return;
                        }
                    }
                }
                Job::Write(write) if link == Some(write.no) => writes.push(write),
                Job::Write(write) => {
                    if heard.send((write.no, Heard::NotSent)).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_made_up_format_says_that_it_is_made_up() {
        assert!(MadeUpWire::default().is_made_up());
        assert!(MadeUpWire::default().is_likely(NAME));
    }

    #[test]
    fn what_is_not_understood_says_nothing() {
        let wire = MadeUpWire::default();
        assert!(wire.decode("elsewhere", b"m\x01").is_empty());
        for odd in [&b""[..], b"m", b"m\x09", b"l\x09", b"??", b"zz\x00"] {
            assert!(wire.decode(NEWS, odd).is_empty(), "{odd:?}");
        }
        let news = wire.decode(NEWS, b"m\x02l\xfe");
        let level = PedalLevel::new(-2).unwrap();
        assert_eq!(news, [News::Mode(PedalMode::Sport), News::Level(level)]);
    }
}
