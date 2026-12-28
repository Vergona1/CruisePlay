//! Decides what is searched, connected, sent and shown, without any input or output.
//!
//! It is given the time, events and wishes, and gives [`Act`]s. The rules:
//!
//! * **Nothing is ever sent by itself.** An [`Act::Send`] comes only from a wish, and a
//!   wish only from a tap or a spoken word. A start, a reconnect or a crash sends nothing.
//! * A wish is shown at once and marked as asked. It counts when the unit tells the same,
//!   and goes back with a sentence when the unit does not in time.
//! * Quick taps end in one last wish: it is sent when the taps have stopped, one order at
//!   a time, and the next only after the unit has answered the one before.
//! * A wish that is some seconds old is never sent, whatever kept it. None waits for a
//!   connection, and all end with one that breaks.
//! * An order that may still lie in the radio when its time is over is taken back by
//!   ending the connection.
//! * What the unit tells by itself is shown: its own button counts more than a wish that
//!   was not sent yet.
//! * A level belongs to a mode. It is not carried to another one, and not assumed.
//! * A unit that is off is asked for no mode and no level.
//! * What the pedal lock wants goes alone: no mode and no level before it is done, and a
//!   word of the unit about its lock counts only when it cannot be from before the write.

use std::time::{Duration, Instant};

use carlink_core::{
    PedalAbilities, PedalAsked, PedalCurve, PedalFound, PedalLevel, PedalLevelWish, PedalLink,
    PedalMode, PedalProof, PedalStatus, ServiceError, ServiceResult, UnitLock,
};

use crate::units::{Address, tidy};
use crate::wire::{News, Order};

/// Taps that follow each other this fast are one wish.
pub const TAPS_END: Duration = Duration::from_millis(250);
/// The unit has so long to tell that an order was done.
pub const CONFIRM: Duration = Duration::from_secs(3);
/// The radio must have begun with an order by then, else it drops it. Shorter than
/// [`CONFIRM`], so that nothing begins when it is about to be given up.
pub const BEGIN: Duration = Duration::from_secs(2);
/// A sentence about a wish stands so long on the screen.
pub const NOTICE: Duration = Duration::from_secs(12);
/// After this a wish is not sent any more: nobody expects the gas pedal to change then.
pub const WISH_LIFE: Duration = Duration::from_secs(5);
/// One search. The unit sends its name out all the time while it has power.
pub const SEARCH: Duration = Duration::from_secs(10);
/// A connection that takes longer hangs.
pub const CONNECT: Duration = Duration::from_secs(20);
/// The unit has so long to say something about its serial number.
pub const PROOF: Duration = Duration::from_secs(5);
/// Looking for units to add ends by itself.
pub const LOOK: Duration = Duration::from_secs(90);
/// The pauses between the searches while it is away. The last one stays.
pub const PAUSES: [Duration; 7] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(40),
    Duration::from_secs(60),
    Duration::from_secs(120),
];
/// A connection that lasted so long was a good one: the pauses begin anew.
const STABLE: Duration = Duration::from_secs(30);
/// More units than this are near nobody.
const MAX_FOUND: usize = 12;

/// Said while there is no real wire format.
pub const NOT_SET_UP: &str =
    "the pedal unit is not set up yet: its commands have to be recorded first";
const NO_UNIT: &str = "no pedal unit was added yet";
const NO_BLUETOOTH: &str = "Bluetooth is off; it runs while the car is connected";
const PHONE_FIRST: &str = "the phone needs the radio now; try again in a moment";
const REFUSED: &str = "the unit does not take this serial number";
const NOT_REACHED: &str = "the pedal unit was not reached, and nothing was sent";
const NOT_THERE: &str =
    "the pedal unit is not connected; it is looked for now, and nothing was sent";
const OTHER_MODE: &str = "the mode changed meanwhile, and nothing was sent";
const UNIT_OFF: &str = "the unit is off; switch it on at the unit";
const NO_LEVEL_TOLD: &str = "the mode is set, but the unit did not tell its level";
const NOT_CONFIRMED: &str = "the pedal unit did not confirm it; this is what it last said";
const NOT_TAKEN: &str = "the pedal unit did not take it";
const LOST_MEANWHILE: &str = "the connection broke; it is not known whether the unit did it";
const NOT_FOUND: &str = "the pedal unit was not found; it is on only while the vehicle is";
const GONE: &str = "the connection to the pedal unit was lost";
const STRANGE: &str = "this device does not look like the pedal unit";
const SILENT: &str = "the pedal unit did not answer";
const BUTTON: &str = "it was changed on the pedal unit itself";
const LATER_WISH: &str = "another wish came after this one";
const MODE_FIRST: &str = "the pedal unit has not told its mode yet";
const LEVEL_FIRST: &str = "the pedal unit has not told the level of this mode yet";
const ONE_AT_A_TIME: &str = "the pedal unit is still busy with the lock";
const NO_CURVE_TOLD: &str = "the pedal unit did not tell its curve";

/// What the wire format says of the unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    /// What it can do.
    pub abilities: PedalAbilities,
    /// A connection counts only once the unit took the serial number.
    pub needs_proof: bool,
    /// It is the made-up one.
    pub made_up: bool,
    /// Whether the pedal gives nothing is another question in each mode.
    pub lock_by_mode: bool,
}

/// What somebody wants. Empty parts stay as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ask {
    /// The mode on the screen when it was asked. Another one now, and it is refused.
    pub on: Option<PedalMode>,
    /// The mode.
    pub mode: Option<PedalMode>,
    /// The level of `mode`, or of the mode that is shown.
    pub level: Option<PedalLevelWish>,
    /// The lights.
    pub brightness: Option<u8>,
    /// The buttons on the unit off.
    pub control_lock: Option<bool>,
}

/// Why a connection did not come up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// It did not answer.
    Away,
    /// It has not what the wire format needs.
    Strange,
}

/// What happened. The numbers are those of [`Act::Connect`]: news of an older connection
/// does not count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The radio is on or off.
    Bluetooth(bool),
    /// This device is still connected, by a daemon that ended without a goodbye. It does
    /// not send its name out then, so no search hears it.
    StillUp(Address),
    /// A device was heard during a search.
    Seen {
        /// Who.
        address: Address,
        /// The name it sends out.
        name: String,
        /// How strong, dBm.
        strength: i16,
        /// It may be a unit.
        likely: bool,
    },
    /// Connected, and everything the wire format needs is there.
    Connected(u32),
    /// It did not come up.
    Failed(u32, Failure),
    /// It was up and broke.
    Lost(u32),
    /// The unit told something.
    News(u32, Vec<News>),
    /// The unit has got the order, so it does not lie in the radio any more.
    Written(u32),
    /// The order was not written, and will not be.
    NotSent(u32),
}

/// What devices are listened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Listen {
    /// None.
    #[default]
    No,
    /// The unit in use.
    ForUnit,
    /// Units to add, with the strength each time they are heard.
    ToAdd,
}

/// What is to be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Listen for devices, or stop that.
    Scan(Listen),
    /// Connect to this one.
    Connect {
        /// Whom.
        address: Address,
        /// The number of this connection.
        no: u32,
    },
    /// Give up the connection with this number.
    Disconnect(u32),
    /// Send what proves the serial number, over this connection.
    Prove(u32),
    /// Write this order, over this connection.
    Send(u32, Order),
    /// Write what the lock wants, over this connection.
    SendLock(u32),
    /// Ask the unit whether it is locked, over this connection.
    AskLock(u32),
    /// The wish of the lock has come to its end. With the curve after [`LockWish::Read`].
    LockDone(ServiceResult<Option<PedalCurve>>),
    /// A wish has come to its end.
    Settled {
        /// The number that [`Keeper::ask`] gave.
        ticket: u64,
        /// `Ok` only when the unit has confirmed all of it.
        result: ServiceResult<()>,
    },
}

/// What the lock wants. The content stays with whoever asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockWish {
    /// Something that changes the lock or the curve. The unit is asked after it.
    Write,
    /// The curve, with its mode if each has one.
    Read(Option<PedalMode>),
}

/// How far that is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LockPhase {
    /// An order from before has to be done first.
    Waits,
    /// It is on its way.
    Sent {
        at: Instant,
        /// The unit has got it.
        written: bool,
        /// What it told since.
        curve: Option<PedalCurve>,
    },
    /// It is written or was refused, and the unit is asked for its state.
    Asks {
        at: Instant,
        done: ServiceResult<()>,
    },
}

/// The one wish of the lock that is open.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LockJob {
    wish: LockWish,
    phase: LockPhase,
}

/// What the unit has told since it is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Told {
    mode: Option<PedalMode>,
    level: Option<PedalLevel>,
    on: Option<bool>,
    brightness: Option<u8>,
    control_lock: Option<bool>,
    /// The pedal gives nothing.
    locked: Option<bool>,
}

impl Told {
    fn hear(&mut self, news: &News) {
        match *news {
            News::Mode(mode) => {
                if self.mode != Some(mode) {
                    self.level = None;
                }
                self.mode = Some(mode);
            }
            News::Level(level) => self.level = Some(level),
            News::On(on) => {
                self.on = Some(on);
                if !on {
                    self.mode = None;
                    self.level = None;
                }
            }
            News::Brightness(step) => self.brightness = Some(step),
            News::ControlLock(locked) => self.control_lock = Some(locked),
            News::Locked(locked) => self.locked = Some(locked),
            News::Serial(_) | News::Curve(..) => {}
        }
    }

    /// Something that was known before is different now.
    fn differs(&self, before: &Self) -> bool {
        fn other<T: PartialEq>(now: Option<T>, before: Option<T>) -> bool {
            before.is_some() && now.is_some() && now != before
        }
        other(self.mode, before.mode)
            || other(self.level, before.level)
            || other(self.on, before.on)
            || other(self.brightness, before.brightness)
            || other(self.control_lock, before.control_lock)
    }

    fn has(&self, order: Order) -> bool {
        match order {
            Order::Mode(mode) => self.mode == Some(mode),
            Order::Level(mode, level) => self.mode == Some(mode) && self.level == Some(level),
            Order::Brightness(step) => self.brightness == Some(step),
            Order::ControlLock(locked) => self.control_lock == Some(locked),
        }
    }
}

/// What is asked for and not confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Goal {
    mode: Option<PedalMode>,
    level: Option<(PedalMode, PedalLevel)>,
    /// So many steps from the level that the unit will tell for this mode.
    step: Option<(PedalMode, i8)>,
    brightness: Option<u8>,
    control_lock: Option<bool>,
}

impl Goal {
    /// It is about how the vehicle answers the foot.
    fn moves(&self) -> bool {
        self.mode.is_some() || self.level.is_some() || self.step.is_some()
    }

    /// The unit has told the level of this mode, so the steps have an end.
    fn count(&mut self, mode: PedalMode, from: PedalLevel) {
        if let Some((_, by)) = self.step.take_if(|(m, _)| *m == mode) {
            self.level = Some((mode, from.step(by)));
        }
    }

    fn orders(&self) -> impl Iterator<Item = Order> {
        // The mode first: the level is one of that mode.
        [
            self.mode.map(Order::Mode),
            self.level.map(|(mode, level)| Order::Level(mode, level)),
            self.brightness.map(Order::Brightness),
            self.control_lock.map(Order::ControlLock),
        ]
        .into_iter()
        .flatten()
    }

    /// Drops the orders that are done.
    fn drop_what(&mut self, done: impl Fn(Order) -> bool) {
        let goal = *self;
        for order in goal.orders().filter(|order| done(*order)) {
            match order {
                Order::Mode(_) => self.mode = None,
                Order::Level(..) => self.level = None,
                Order::Brightness(_) => self.brightness = None,
                Order::ControlLock(_) => self.control_lock = None,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Nothing to do, or it has to wait for the phone.
    Idle,
    Search {
        since: Instant,
    },
    Connect {
        since: Instant,
    },
    Proof {
        since: Instant,
    },
    Ready {
        since: Instant,
    },
    Pause {
        until: Instant,
    },
    /// The serial number is wrong. Trying again would not help.
    Refused,
}

/// The order that the unit has to confirm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sent {
    order: Order,
    at: Instant,
    /// The unit has got it.
    written: bool,
}

/// What is said about a wish.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Notice {
    text: String,
    until: Instant,
    /// The order that was not confirmed.
    order: Option<Order>,
}

/// Same kind of order: only one of a kind is wished for.
fn same_kind(a: Order, b: Order) -> bool {
    std::mem::discriminant(&a) == std::mem::discriminant(&b)
}

/// See the top of this file.
#[derive(Debug)]
pub struct Keeper {
    facts: Option<Facts>,
    enabled: bool,
    bluetooth: bool,
    busy: bool,
    music: bool,
    /// The owner wants a search, also beside music.
    urged: bool,
    unit: Option<Address>,
    phase: Phase,
    /// The connection that counts.
    no: u32,
    misses: usize,
    told: Told,
    proof: PedalProof,
    goal: Goal,
    /// When the last tap came.
    asked_at: Option<Instant>,
    sent: Option<Sent>,
    lock: Option<LockJob>,
    /// How often the unit told its lock since [`Keeper::take_lock_words`].
    lock_words: u64,
    /// CruisePlay is shut until the unit works again: it is always searched for.
    shut: bool,
    /// Who waits for the end of a wish, and for what.
    tickets: Vec<(u64, Goal)>,
    last_ticket: u64,
    /// Why there is no connection.
    trouble: Option<&'static str>,
    notice: Option<Notice>,
    looking: Option<Instant>,
    found: Vec<(Address, PedalFound)>,
    last_found: u32,
    scanning: Listen,
    acts: Vec<Act>,
}

impl Keeper {
    /// Without `facts` the unit is not spoken to at all.
    pub fn new(facts: Option<Facts>) -> Self {
        Self {
            facts,
            enabled: false,
            bluetooth: false,
            busy: false,
            music: false,
            urged: false,
            unit: None,
            phase: Phase::Idle,
            no: 0,
            misses: 0,
            told: Told::default(),
            proof: PedalProof::Unknown,
            goal: Goal::default(),
            asked_at: None,
            sent: None,
            lock: None,
            lock_words: 0,
            shut: false,
            tickets: Vec::new(),
            last_ticket: 0,
            trouble: None,
            notice: None,
            looking: None,
            found: Vec::new(),
            last_found: 0,
            scanning: Listen::No,
            acts: Vec::new(),
        }
    }

    /// What is to be done, in this order.
    pub fn take_acts(&mut self) -> Vec<Act> {
        std::mem::take(&mut self.acts)
    }

    /// `[pedal] enabled`.
    pub fn set_enabled(&mut self, enabled: bool, now: Instant) {
        self.enabled = enabled;
        self.turn(now);
    }

    /// The radio belongs to the phone.
    pub fn set_busy(&mut self, busy: bool, now: Instant) {
        self.busy = busy;
        self.turn(now);
    }

    /// The phone sends music over the same radio: no search begins by itself.
    pub fn set_music(&mut self, music: bool, now: Instant) {
        self.music = music;
        self.turn(now);
    }

    /// What the lock wants meanwhile. `held`: no other wish goes out. `shut`: the unit in use
    /// is searched for whatever else is going on, but a call.
    pub fn set_hold(&mut self, shut: bool, held: bool, now: Instant) {
        self.shut = shut;
        if shut {
            self.looking = None;
        }
        if shut || held {
            self.drop_goal();
        }
        self.turn(now);
    }

    /// What was not sent yet is not sent any more.
    fn drop_goal(&mut self) {
        (self.goal, self.asked_at) = (Goal::default(), None);
    }

    /// Takes a wish of the lock. Its end comes with [`Act::LockDone`]. An error: it cannot be
    /// done now, and nothing goes out. None waits for a connection.
    pub fn ask_lock(&mut self, wish: LockWish, now: Instant) -> ServiceResult<()> {
        let no = |why: &str| Err(ServiceError::unavailable(why));
        if self.lock.is_some() {
            return no(ONE_AT_A_TIME);
        }
        if self.facts.is_none() {
            return no(NOT_SET_UP);
        }
        if self.unit.is_none() {
            return no(NO_UNIT);
        }
        if !self.bluetooth {
            return no(NO_BLUETOOTH);
        }
        if self.phase == Phase::Refused {
            return Err(ServiceError::denied(REFUSED));
        }
        if !matches!(self.phase, Phase::Ready { .. }) {
            self.seek(now);
            return no(if self.busy { PHONE_FIRST } else { NOT_THERE });
        }
        self.drop_goal();
        let phase = LockPhase::Waits;
        self.lock = Some(LockJob { wish, phase });
        self.turn(now);
        Ok(())
    }

    /// Nobody waits for the wish of the lock any more. What the unit may not have got yet is
    /// taken back by ending the connection.
    pub fn drop_lock(&mut self, now: Instant) {
        let Some(LockJob { wish, phase }) = &self.lock else {
            return;
        };
        match phase {
            LockPhase::Waits => self.end_lock(Err(ServiceError::unavailable(NOT_REACHED))),
            LockPhase::Sent { written: false, .. } if *wish == LockWish::Write => {
                self.take_back(now);
            }
            // The question behind it changes nothing.
            LockPhase::Sent { .. } | LockPhase::Asks { .. } => {}
        }
        self.turn(now);
    }

    /// How often the unit has told its lock since the last call.
    pub fn take_lock_words(&mut self) -> u64 {
        std::mem::take(&mut self.lock_words)
    }

    /// What the unit in use says about its lock on this connection.
    pub fn unit_lock(&self) -> UnitLock {
        match self.told.locked {
            Some(true) if self.is_ready() => UnitLock::Locked,
            Some(false) if self.is_ready() => UnitLock::Enabled,
            _ => UnitLock::Unknown,
        }
    }

    /// The mode that is on, as the unit has told it.
    pub fn told_mode(&self) -> Option<PedalMode> {
        self.told.mode
    }

    /// The unit in use is connected.
    pub fn is_ready(&self) -> bool {
        matches!(self.phase, Phase::Ready { .. })
    }

    fn end_lock(&mut self, result: ServiceResult<Option<PedalCurve>>) {
        if self.lock.take().is_some() {
            self.acts.push(Act::LockDone(result));
        }
    }

    /// Something may lie in the radio still. Only the end of the connection takes it back.
    fn take_back(&mut self, now: Instant) {
        self.leave(now);
        self.phase = Phase::Pause {
            until: now + PAUSES[0],
        };
        self.urged = true;
    }

    /// The unit has got the packet of the lock, or it will not get it.
    fn lock_went(&mut self, went: bool, now: Instant) {
        let Some(job) = &mut self.lock else { return };
        let failed = || Err(ServiceError::backend(NOT_TAKEN));
        match (&mut job.phase, job.wish) {
            (LockPhase::Sent { written, .. }, LockWish::Read(_)) if went => *written = true,
            (LockPhase::Sent { .. }, LockWish::Read(_)) => self.end_lock(failed().map(|()| None)),
            // Also after a "no": the radio is not always sure of it.
            (LockPhase::Sent { .. }, LockWish::Write) => {
                let done = if went { Ok(()) } else { failed() };
                job.phase = LockPhase::Asks { at: now, done };
                self.acts.push(Act::AskLock(self.no));
            }
            (LockPhase::Asks { done, .. }, _) => {
                let done = done.clone().map(|()| None);
                self.end_lock(done);
            }
            (LockPhase::Waits, _) => {}
        }
    }

    /// Sends the wish of the lock when its turn has come, and looks whether it is too late.
    fn turn_lock(&mut self, now: Instant) {
        let ready = self.is_ready() && self.sent.is_none();
        let Some(job) = &mut self.lock else { return };
        match &job.phase {
            LockPhase::Waits if ready => {
                job.phase = LockPhase::Sent {
                    at: now,
                    written: false,
                    curve: None,
                };
                if job.wish == LockWish::Write {
                    // What it said before is worth nothing from here on.
                    self.told.locked = None;
                }
                self.acts.push(Act::SendLock(self.no));
            }
            LockPhase::Sent {
                written: true,
                curve: Some(curve),
                ..
            } => {
                let curve = curve.clone();
                self.end_lock(Ok(Some(curve)));
            }
            LockPhase::Sent { at, written, .. } if now >= *at + CONFIRM => {
                let written = *written;
                let why = if written {
                    NO_CURVE_TOLD
                } else {
                    NOT_CONFIRMED
                };
                self.end_lock(Err(ServiceError::timeout(why)));
                if !written {
                    self.take_back(now);
                }
            }
            LockPhase::Asks { at, done } if now >= *at + CONFIRM => {
                let done = done.clone().map(|()| None);
                self.end_lock(done);
                self.take_back(now);
            }
            _ => {}
        }
    }

    /// The owner wants the unit now: one search, also beside music.
    pub fn seek(&mut self, now: Instant) {
        self.urged = !matches!(self.phase, Phase::Ready { .. });
        if let Phase::Pause { until } = &mut self.phase {
            *until = now;
        }
        self.turn(now);
    }

    /// The unit to use from now on, also when it is the same with another serial number.
    pub fn use_unit(&mut self, unit: Option<Address>, now: Instant) {
        self.leave(now);
        self.phase = Phase::Idle;
        self.give_up(&ServiceError::unavailable(NOT_REACHED), now);
        self.unit = unit;
        self.misses = 0;
        self.proof = PedalProof::Unknown;
        (self.trouble, self.notice) = (None, None);
        self.urged = false;
        self.turn(now);
    }

    /// Looks for units to add, or ends that.
    pub fn look(&mut self, on: bool, now: Instant) -> ServiceResult<()> {
        if on && !self.bluetooth {
            return Err(ServiceError::unavailable(NO_BLUETOOTH));
        }
        // They stay good after the end: the page ends the search when one is chosen, and
        // adds it after its number and its name were typed.
        if on {
            self.found.clear();
        }
        self.looking = on.then(|| now + LOOK);
        self.turn(now);
        Ok(())
    }

    /// The address behind a [`PedalFound::id`].
    pub fn found_address(&self, id: u32) -> Option<Address> {
        let found = self.found.iter().find(|(_, found)| found.id == id);
        found.map(|(address, _)| address.clone())
    }

    /// One of them was added.
    pub fn end_look(&mut self, now: Instant) {
        self.found.clear();
        self.looking = None;
        self.turn(now);
    }

    /// The mode on the screen.
    fn shown_mode(&self) -> Option<PedalMode> {
        self.goal.mode.or(self.told.mode)
    }

    /// The level on the screen: never the one of another mode.
    fn shown_level(&self) -> Option<PedalLevel> {
        let mode = self.shown_mode();
        match self.goal.level {
            Some((_, level)) => Some(level),
            None if mode == self.told.mode => self.told.level,
            None => None,
        }
    }

    /// Takes a wish. The number comes back in [`Act::Settled`]. An error: it cannot be
    /// done now, and nothing changes.
    pub fn ask(&mut self, ask: Ask, now: Instant) -> ServiceResult<u64> {
        let goal = match self.goal_of(ask) {
            Ok(goal) => goal,
            Err(e) => {
                self.say(e.message(), None, now);
                if !matches!(self.phase, Phase::Ready { .. }) {
                    // Somebody wants it: the next time it may be there.
                    self.seek(now);
                }
                return Err(e);
            }
        };
        if let Some(mode) = goal.mode {
            if self.shown_mode() != Some(mode) {
                // It was meant for the mode before.
                (self.goal.level, self.goal.step) = (None, None);
            }
            self.goal.mode = Some(mode);
        }
        if goal.level.is_some() || goal.step.is_some() {
            (self.goal.level, self.goal.step) = (goal.level, goal.step);
        }
        self.goal.brightness = goal.brightness.or(self.goal.brightness);
        self.goal.control_lock = goal.control_lock.or(self.goal.control_lock);
        self.asked_at = Some(now);
        self.notice = None;
        self.last_ticket += 1;
        self.tickets.push((self.last_ticket, goal));
        self.turn(now);
        Ok(self.last_ticket)
    }

    fn goal_of(&self, ask: Ask) -> ServiceResult<Goal> {
        let no = |why: &str| Err(ServiceError::unavailable(why));
        let Some(facts) = self.facts else {
            return no(NOT_SET_UP);
        };
        if self.unit.is_none() {
            return no(NO_UNIT);
        }
        if !self.enabled {
            return no("the pedal unit is switched off in the settings");
        }
        if !self.bluetooth {
            return no(NO_BLUETOOTH);
        }
        if self.phase == Phase::Refused {
            return Err(ServiceError::denied(REFUSED));
        }
        if !matches!(self.phase, Phase::Ready { .. }) {
            // Nothing waits for a connection: by then the foot may be on the gas again.
            return no(if self.busy { PHONE_FIRST } else { NOT_THERE });
        }
        if self.lock.is_some() {
            return no(ONE_AT_A_TIME);
        }
        if (ask.mode.is_some() || ask.level.is_some()) && self.told.on == Some(false) {
            return no(UNIT_OFF);
        }
        if ask.on.is_some() && ask.on != self.shown_mode() {
            return Err(ServiceError::denied(OTHER_MODE));
        }
        let can = facts.abilities;
        if ask
            .brightness
            .is_some_and(|step| step > can.brightness_steps)
            || (ask.brightness.is_some() && can.brightness_steps == 0)
            || (ask.control_lock.is_some() && !can.control_lock)
        {
            return Err(ServiceError::not_supported("the pedal unit cannot do this"));
        }
        let mode = ask.mode.or(self.shown_mode());
        let (mut level, mut step) = (None, None);
        match (ask.level, mode) {
            (None, _) => {}
            (Some(_), None) => return no(MODE_FIRST),
            (Some(PedalLevelWish::To(to)), Some(mode)) => level = Some((mode, to)),
            (Some(PedalLevelWish::By(by)), Some(mode)) => {
                let shown = self
                    .shown_level()
                    .filter(|_| self.shown_mode() == Some(mode));
                match shown {
                    Some(from) => level = Some((mode, from.step(by))),
                    // Counted when the unit has told the level of the new mode.
                    None if ask.mode.is_some() => step = Some((mode, by)),
                    None => return no(LEVEL_FIRST),
                }
            }
        }
        Ok(Goal {
            mode: ask.mode,
            level,
            step,
            brightness: ask.brightness,
            control_lock: ask.control_lock,
        })
    }

    /// Something happened.
    pub fn event(&mut self, event: Event, now: Instant) {
        match event {
            Event::Bluetooth(on) => {
                self.bluetooth = on;
                if !on {
                    self.found.clear();
                }
            }
            Event::StillUp(address) => self.connect(&address, now),
            Event::Seen {
                address,
                name,
                strength,
                likely,
            } => self.seen(address, &name, strength, likely, now),
            Event::Connected(no) if no == self.no => {
                if let Phase::Connect { .. } = self.phase {
                    if self.facts.is_some_and(|f| f.needs_proof) {
                        self.phase = Phase::Proof { since: now };
                        self.acts.push(Act::Prove(no));
                    } else {
                        self.ready(now);
                    }
                }
            }
            Event::Failed(no, failure) if no == self.no => {
                if let Phase::Connect { .. } = self.phase {
                    let why = match failure {
                        Failure::Away => NOT_FOUND,
                        Failure::Strange => STRANGE,
                    };
                    self.miss(why, now);
                }
            }
            Event::Lost(no) if no == self.no => {
                if let Phase::Ready { since } = self.phase
                    && now.duration_since(since) >= STABLE
                {
                    self.misses = 0;
                }
                if self.is_up() {
                    self.miss(GONE, now);
                }
            }
            Event::News(no, news) if no == self.no && self.is_up() => self.hear(&news, now),
            Event::Written(no) if no == self.no => match &mut self.sent {
                Some(sent) => sent.written = true,
                None => self.lock_went(true, now),
            },
            Event::NotSent(no) if no == self.no && self.sent.is_some() => {
                self.give_up(&ServiceError::backend(NOT_TAKEN), now);
            }
            Event::NotSent(no) if no == self.no => self.lock_went(false, now),
            // Of a connection that is over.
            _ => {}
        }
        self.turn(now);
    }

    fn is_up(&self) -> bool {
        matches!(
            self.phase,
            Phase::Connect { .. } | Phase::Proof { .. } | Phase::Ready { .. }
        )
    }

    fn seen(&mut self, address: Address, name: &str, strength: i16, likely: bool, now: Instant) {
        if self.looking.is_some() && likely {
            let bars = match strength {
                -55.. => 4,
                -67..-55 => 3,
                -78..-67 => 2,
                -88..-78 => 1,
                _ => 0,
            };
            let name = tidy(name);
            if let Some((_, found)) = self.found.iter_mut().find(|(a, _)| *a == address) {
                found.bars = bars;
                if !name.is_empty() {
                    found.name = name;
                }
            } else if self.found.len() < MAX_FOUND {
                self.last_found += 1;
                let found = PedalFound {
                    id: self.last_found,
                    name,
                    bars,
                    added: false,
                };
                self.found.push((address.clone(), found));
            }
        }
        self.connect(&address, now);
    }

    /// Connects, when this is the unit that is searched for.
    fn connect(&mut self, address: &Address, now: Instant) {
        if let Phase::Search { .. } = self.phase
            && self.unit.as_ref() == Some(address)
        {
            self.scan(Listen::No);
            self.no += 1;
            self.phase = Phase::Connect { since: now };
            let (address, no) = (address.clone(), self.no);
            self.acts.push(Act::Connect { address, no });
        }
    }

    fn ready(&mut self, now: Instant) {
        self.phase = Phase::Ready { since: now };
        (self.trouble, self.urged) = (None, false);
    }

    /// A sentence about a wish. It goes away by itself, and when it is not true any more.
    fn say(&mut self, what: &str, order: Option<Order>, now: Instant) {
        self.notice = Some(Notice {
            text: sentence(what),
            until: now + NOTICE,
            order,
        });
    }

    fn hear(&mut self, news: &[News], now: Instant) {
        let before = self.told;
        let by_mode = self.facts.is_some_and(|facts| facts.lock_by_mode);
        for news in news {
            if let News::Mode(mode) = news
                && by_mode
                && self.told.mode != Some(*mode)
            {
                // That was said of another curve.
                self.told.locked = None;
            }
            match (&mut self.lock, news) {
                // It may be older than what is on its way to the unit.
                (
                    Some(LockJob {
                        wish: LockWish::Write,
                        phase: LockPhase::Sent { .. },
                    }),
                    News::Locked(_),
                ) => continue,
                (_, News::Locked(_)) => self.lock_words += 1,
                (
                    Some(LockJob {
                        wish: LockWish::Read(wanted),
                        phase: LockPhase::Sent { curve, .. },
                    }),
                    News::Curve(of, told),
                ) if of == wanted => *curve = Some(told.clone()),
                _ => {}
            }
            self.told.hear(news);
            match news {
                News::Serial(true) => {
                    self.proof = PedalProof::Accepted;
                    if let Phase::Proof { .. } = self.phase {
                        self.ready(now);
                    }
                }
                News::Serial(false) => {
                    self.proof = PedalProof::Refused;
                    self.leave(now);
                    self.phase = Phase::Refused;
                    (self.trouble, self.notice) = (Some(REFUSED), None);
                    return;
                }
                _ => {}
            }
        }
        let late = |notice: &Notice| notice.order.is_some_and(|order| self.told.has(order));
        if self.told.differs(&before) || self.notice.as_ref().is_some_and(late) {
            self.notice = None;
        }
        let confirmed = match self.sent {
            Some(sent) if self.told.has(sent.order) => {
                self.sent = None;
                true
            }
            _ => false,
        };
        let sent = self.sent.map(|sent| sent.order);
        let mode_sent = matches!(sent, Some(Order::Mode(_)));
        let level_sent = matches!(sent, Some(Order::Level(..)));
        let moves = self.goal.moves() || mode_sent || level_sent;
        if moves && self.told.on == Some(false) {
            self.give_up(&ServiceError::unavailable(UNIT_OFF), now);
            return;
        }
        // The first word of the unit after connecting is no change, and on the way to a
        // mode that was asked for it may pass others.
        let moved = before.mode.is_some() && before.mode != self.told.mode;
        if moves && moved && !confirmed && !mode_sent {
            self.give_up(&ServiceError::denied(BUTTON), now);
        }
    }

    /// Ends the connection, if there is one. News of it does not count any more.
    fn leave(&mut self, now: Instant) {
        if self.is_up() {
            self.acts.push(Act::Disconnect(self.no));
        }
        self.forget(now);
    }

    /// What was told belongs to the connection that is over, and so do the wishes.
    fn forget(&mut self, now: Instant) {
        self.no += 1;
        self.told = Told::default();
        let sent = self.sent.is_some();
        let why = if sent { LOST_MEANWHILE } else { NOT_REACHED };
        self.give_up(&ServiceError::unavailable(why), now);
        self.end_lock(Err(ServiceError::unavailable(LOST_MEANWHILE)));
    }

    /// It is not there. Tried again after a pause.
    fn miss(&mut self, why: &'static str, now: Instant) {
        if let Phase::Connect { .. } = self.phase {
            // BlueZ may still be at it.
            self.acts.push(Act::Disconnect(self.no));
        }
        (self.trouble, self.urged) = (Some(why), false);
        self.forget(now);
        let pause = PAUSES[self.misses.min(PAUSES.len() - 1)];
        self.misses += 1;
        self.phase = Phase::Pause { until: now + pause };
    }

    /// Drops every wish. The screen goes back to what the unit told.
    fn give_up(&mut self, why: &ServiceError, now: Instant) {
        if self.goal == Goal::default() && self.sent.is_none() && self.tickets.is_empty() {
            return;
        }
        self.goal = Goal::default();
        let sent = self.sent.take().map(|sent| sent.order);
        self.asked_at = None;
        for (ticket, _) in self.tickets.drain(..) {
            let result = Err(why.clone());
            self.acts.push(Act::Settled { ticket, result });
        }
        self.say(why.message(), sent, now);
    }

    fn scan(&mut self, listen: Listen) {
        if self.scanning != listen {
            self.scanning = listen;
            self.acts.push(Act::Scan(listen));
        }
    }

    /// The unit is not searched for because of the music.
    fn waits_for_music(&self) -> bool {
        let own = self.music && !self.urged && !self.shut;
        own && matches!(self.phase, Phase::Idle | Phase::Pause { .. })
    }

    /// Lets the time pass. To be called at [`Keeper::due`], and harmless at any time.
    pub fn turn(&mut self, now: Instant) {
        if !self.bluetooth || self.looking.is_some_and(|until| now >= until) {
            self.looking = None;
        }
        self.notice.take_if(|notice| now >= notice.until);
        if !self.bluetooth || self.unit.is_none() {
            self.urged = false;
        }
        let wanted = self.facts.is_some() && self.enabled && self.bluetooth && self.unit.is_some();
        if wanted {
            self.follow(now);
        } else if self.phase != Phase::Idle {
            self.leave(now);
            self.phase = Phase::Idle;
            self.misses = 0;
        }
        // Not beside a connection that is just coming up: the radio does one of them.
        let coming = matches!(self.phase, Phase::Connect { .. } | Phase::Proof { .. });
        let looks = self.looking.is_some() && !self.busy && !coming;
        self.scan(match self.phase {
            _ if looks => Listen::ToAdd,
            Phase::Search { .. } => Listen::ForUnit,
            _ => Listen::No,
        });
        if wanted {
            self.fulfil(now);
            self.turn_lock(now);
        } else {
            self.give_up(&ServiceError::unavailable(NO_BLUETOOTH), now);
        }
    }

    fn follow(&mut self, now: Instant) {
        let alone = self.music && !self.urged && !self.shut;
        let blocked = self.busy || self.looking.is_some() || alone;
        match self.phase {
            Phase::Search { .. } if blocked => self.phase = Phase::Idle,
            Phase::Search { since } if now >= since + SEARCH => self.miss(NOT_FOUND, now),
            Phase::Connect { .. } if self.busy => {
                self.leave(now);
                self.phase = Phase::Idle;
            }
            Phase::Connect { since } if now >= since + CONNECT => self.miss(NOT_FOUND, now),
            Phase::Proof { since } if now >= since + PROOF => {
                self.leave(now);
                self.miss(SILENT, now);
            }
            _ => {}
        }
        let due = match self.phase {
            Phase::Idle => true,
            Phase::Pause { until } => now >= until,
            _ => false,
        };
        if due && !blocked {
            self.phase = Phase::Search { since: now };
        }
    }

    /// Sends the wish, and looks whether it is done or too late.
    fn fulfil(&mut self, now: Instant) {
        let told = self.told;
        if self.sent.is_none() && matches!(self.phase, Phase::Ready { .. }) {
            self.goal.drop_what(|order| told.has(order));
            if let (None, Some(mode), Some(level)) = (self.goal.mode, told.mode, told.level) {
                let tickets = self.tickets.iter_mut().map(|(_, goal)| goal);
                for goal in tickets.chain([&mut self.goal]) {
                    goal.count(mode, level);
                }
                self.goal.drop_what(|order| told.has(order));
            }
        }
        if let Some(sent) = self.sent {
            if now >= sent.at + CONFIRM {
                self.give_up(&ServiceError::timeout(NOT_CONFIRMED), now);
                if !sent.written {
                    // Nobody expects it any more.
                    self.take_back(now);
                }
            }
            return;
        }
        if self.goal == Goal::default() {
            self.asked_at = None;
            for (ticket, goal) in std::mem::take(&mut self.tickets) {
                let done = goal.step.is_none() && goal.orders().all(|order| told.has(order));
                let result = if done {
                    Ok(())
                } else {
                    Err(ServiceError::denied(LATER_WISH))
                };
                self.acts.push(Act::Settled { ticket, result });
            }
            return;
        }
        let Some(asked_at) = self.asked_at else {
            return;
        };
        if now >= asked_at + WISH_LIFE {
            let why = match self.goal.step {
                Some(_) if self.goal.mode.is_none() => NO_LEVEL_TOLD,
                _ => NOT_REACHED,
            };
            self.give_up(&ServiceError::unavailable(why), now);
            return;
        }
        if !matches!(self.phase, Phase::Ready { .. }) || now < asked_at + TAPS_END {
            return;
        }
        let Some(order) = self.goal.orders().next() else {
            return;
        };
        if let Order::Level(mode, _) = order {
            match told.mode {
                Some(now_on) if now_on == mode => {}
                // It is told in a moment, or the wish gets too old.
                None => return,
                Some(_) => {
                    self.give_up(&ServiceError::denied(BUTTON), now);
                    return;
                }
            }
        }
        self.sent = Some(Sent {
            order,
            at: now,
            written: false,
        });
        self.acts.push(Act::Send(self.no, order));
    }

    /// When [`Keeper::turn`] has something to do by itself.
    pub fn due(&self) -> Option<Instant> {
        let phase = match self.phase {
            Phase::Idle | Phase::Ready { .. } | Phase::Refused => None,
            Phase::Search { since } => Some(since + SEARCH),
            Phase::Connect { since } => Some(since + CONNECT),
            Phase::Proof { since } => Some(since + PROOF),
            // While the phone has the radio only its end counts.
            Phase::Pause { .. } if self.busy || self.looking.is_some() => None,
            Phase::Pause { .. } if self.waits_for_music() => None,
            Phase::Pause { until } => Some(until),
        };
        let wish = match (self.sent, self.asked_at) {
            (Some(sent), _) => Some(sent.at + CONFIRM),
            (None, Some(at)) if self.goal != Goal::default() => {
                let waits = match self.goal.orders().next() {
                    Some(Order::Level(..)) => self.told.mode.is_none(),
                    Some(_) => false,
                    // The steps, which count from what the unit tells.
                    None => true,
                };
                Some(at + if waits { WISH_LIFE } else { TAPS_END })
            }
            _ => None,
        };
        let notice = self.notice.as_ref().map(|notice| notice.until);
        let lock = self.lock.as_ref().and_then(|job| match &job.phase {
            LockPhase::Waits => None,
            LockPhase::Sent { at, .. } | LockPhase::Asks { at, .. } => Some(*at + CONFIRM),
        });
        let all = [phase, wish, notice, self.looking, lock];
        all.into_iter().flatten().min()
    }

    fn link(&self) -> PedalLink {
        if self.unit.is_none() {
            return PedalLink::UnknownDevice;
        }
        if self.facts.is_none() || !self.enabled || !self.bluetooth {
            return PedalLink::Off;
        }
        match self.phase {
            Phase::Idle if self.misses > 0 => PedalLink::Gone,
            Phase::Idle | Phase::Search { .. } => PedalLink::Searching,
            Phase::Connect { .. } | Phase::Proof { .. } => PedalLink::Connecting,
            Phase::Ready { .. } => PedalLink::Ready,
            Phase::Pause { .. } | Phase::Refused => PedalLink::Gone,
        }
    }

    /// Everything for the screen except the units. `is_added` tells which of the found
    /// ones is one of them.
    pub fn status(&self, is_added: impl Fn(&Address) -> bool) -> PedalStatus {
        let facts = self.facts.unwrap_or_default();
        let asks = |kind: Order| {
            let sent = self.sent.is_some_and(|sent| same_kind(sent.order, kind));
            sent || self.goal.orders().any(|order| same_kind(order, kind))
        };
        PedalStatus {
            link: self.link(),
            commands_known: self.facts.is_some(),
            made_up: facts.made_up,
            mode: self.shown_mode(),
            level: self.shown_level(),
            on: self.told.on,
            brightness: self.goal.brightness.or(self.told.brightness),
            control_lock: self.goal.control_lock.or(self.told.control_lock),
            asked: PedalAsked {
                mode: asks(Order::Mode(PedalMode::Eco)),
                level: asks(Order::Level(PedalMode::Eco, PedalLevel::BASE))
                    || self.goal.step.is_some(),
                brightness: asks(Order::Brightness(0)),
                control_lock: asks(Order::ControlLock(false)),
            },
            serial: self.proof,
            abilities: facts.abilities,
            waits_for_music: self.link() != PedalLink::Off
                && self.unit.is_some()
                && self.waits_for_music(),
            looking: self.looking.is_some(),
            found: self
                .found
                .iter()
                .map(|(address, found)| PedalFound {
                    added: is_added(address),
                    ..found.clone()
                })
                .collect(),
            units: Vec::new(),
            trouble: match &self.notice {
                Some(notice) => Some(notice.text.clone()),
                None => self.trouble.map(sentence),
            },
        }
    }
}

/// With a capital at its beginning and a full stop.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    let mut out: String = first.into_iter().chain(chars).collect();
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

#[cfg(test)]
#[path = "keeper_tests.rs"]
mod tests;
