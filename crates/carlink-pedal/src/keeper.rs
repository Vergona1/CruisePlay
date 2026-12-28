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
//! * A wish that is some seconds old is never sent, whatever kept it.
//! * What the unit tells by itself is shown: its own button counts more than a wish that
//!   was not sent yet.
//! * A level belongs to a mode. It is not carried to another one, and not assumed.

use std::time::{Duration, Instant};

use carlink_core::{
    PedalAbilities, PedalAsked, PedalFound, PedalLevel, PedalLevelWish, PedalLink, PedalMode,
    PedalProof, PedalStatus, ServiceError, ServiceResult,
};

use crate::units::{Address, tidy};
use crate::wire::{News, Order};

/// Taps that follow each other this fast are one wish.
pub const TAPS_END: Duration = Duration::from_millis(250);
/// The unit has so long to tell that an order was done.
pub const CONFIRM: Duration = Duration::from_secs(3);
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

/// What the wire format says of the unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    /// What it can do.
    pub abilities: PedalAbilities,
    /// A connection counts only once the unit took the serial number.
    pub needs_proof: bool,
    /// It is the made-up one.
    pub made_up: bool,
}

/// What somebody wants. Empty parts stay as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ask {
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
    /// The order could not be written.
    NotSent(u32),
}

/// What is to be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Listen for devices, or stop that.
    Scan(bool),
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
    /// A wish has come to its end.
    Settled {
        /// The number that [`Keeper::ask`] gave.
        ticket: u64,
        /// `Ok` only when the unit has confirmed all of it.
        result: ServiceResult<()>,
    },
}

/// What the unit has told since it is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Told {
    mode: Option<PedalMode>,
    level: Option<PedalLevel>,
    on: Option<bool>,
    brightness: Option<u8>,
    control_lock: Option<bool>,
}

impl Told {
    fn hear(&mut self, news: News) {
        match news {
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
            News::Serial(_) => {}
        }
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
    brightness: Option<u8>,
    control_lock: Option<bool>,
}

impl Goal {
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

    fn drop(&mut self, order: Order) {
        match order {
            Order::Mode(_) => self.mode = None,
            Order::Level(..) => self.level = None,
            Order::Brightness(_) => self.brightness = None,
            Order::ControlLock(_) => self.control_lock = None,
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
    /// The order the unit has to confirm.
    sent: Option<(Order, Instant)>,
    /// Who waits for the end of a wish, and for what.
    tickets: Vec<(u64, Goal)>,
    last_ticket: u64,
    trouble: Option<String>,
    looking: Option<Instant>,
    found: Vec<(Address, PedalFound)>,
    last_found: u32,
    scanning: bool,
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
            unit: None,
            phase: Phase::Idle,
            no: 0,
            misses: 0,
            told: Told::default(),
            proof: PedalProof::Unknown,
            goal: Goal::default(),
            asked_at: None,
            sent: None,
            tickets: Vec::new(),
            last_ticket: 0,
            trouble: None,
            looking: None,
            found: Vec::new(),
            last_found: 0,
            scanning: false,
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

    /// The unit to use from now on, also when it is the same with another serial number.
    pub fn use_unit(&mut self, unit: Option<Address>, now: Instant) {
        self.leave();
        self.phase = Phase::Idle;
        self.give_up(&ServiceError::unavailable(NOT_REACHED));
        self.unit = unit;
        self.misses = 0;
        self.proof = PedalProof::Unknown;
        self.trouble = None;
        self.turn(now);
    }

    /// Looks for units to add, or ends that.
    pub fn look(&mut self, on: bool, now: Instant) -> ServiceResult<()> {
        if on && !self.bluetooth {
            return Err(ServiceError::unavailable(NO_BLUETOOTH));
        }
        self.found.clear();
        self.looking = on.then(|| now + LOOK);
        self.turn(now);
        Ok(())
    }

    /// The address behind a [`PedalFound::id`].
    pub fn found_address(&self, id: u32) -> Option<Address> {
        let found = self.found.iter().find(|(_, found)| found.id == id);
        found.map(|(address, _)| address.clone())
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
        let goal = self.goal_of(ask).inspect_err(|e| {
            self.trouble = Some(sentence(e.message()));
        })?;
        if let Some(mode) = goal.mode {
            if self.shown_mode() != Some(mode) {
                // It was meant for the mode before.
                self.goal.level = None;
            }
            self.goal.mode = Some(mode);
        }
        self.goal.level = goal.level.or(self.goal.level);
        self.goal.brightness = goal.brightness.or(self.goal.brightness);
        self.goal.control_lock = goal.control_lock.or(self.goal.control_lock);
        self.asked_at = Some(now);
        self.trouble = None;
        self.last_ticket += 1;
        self.tickets.push((self.last_ticket, goal));
        if let Phase::Pause { until } = &mut self.phase {
            // Somebody wants it now.
            *until = now;
        }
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
        if self.busy && !matches!(self.phase, Phase::Ready { .. } | Phase::Proof { .. }) {
            return no(PHONE_FIRST);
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
        let level = match (ask.level, mode) {
            (None, _) => None,
            (Some(_), None) => return no(MODE_FIRST),
            (Some(PedalLevelWish::To(level)), Some(mode)) => Some((mode, level)),
            (Some(PedalLevelWish::By(by)), Some(mode)) => {
                let level = self
                    .shown_level()
                    .filter(|_| self.shown_mode() == Some(mode));
                let Some(level) = level else {
                    return no(LEVEL_FIRST);
                };
                Some((mode, level.step(by)))
            }
        };
        Ok(Goal {
            mode: ask.mode,
            level,
            brightness: ask.brightness,
            control_lock: ask.control_lock,
        })
    }

    /// Something happened.
    pub fn event(&mut self, event: Event, now: Instant) {
        match event {
            Event::Bluetooth(on) => self.bluetooth = on,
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
            Event::NotSent(no) if no == self.no && self.sent.is_some() => {
                self.give_up(&ServiceError::backend(NOT_TAKEN));
            }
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
        if let Phase::Search { .. } = self.phase
            && self.unit.as_ref() == Some(&address)
        {
            self.scan(false);
            self.no += 1;
            self.phase = Phase::Connect { since: now };
            let no = self.no;
            self.acts.push(Act::Connect { address, no });
        }
    }

    fn ready(&mut self, now: Instant) {
        self.phase = Phase::Ready { since: now };
        self.trouble = None;
    }

    fn hear(&mut self, news: &[News], now: Instant) {
        let before = self.told;
        for news in news {
            self.told.hear(*news);
            match news {
                News::Serial(true) => {
                    self.proof = PedalProof::Accepted;
                    if let Phase::Proof { .. } = self.phase {
                        self.ready(now);
                    }
                }
                News::Serial(false) => {
                    self.proof = PedalProof::Refused;
                    self.leave();
                    self.phase = Phase::Refused;
                    self.give_up(&ServiceError::denied(REFUSED));
                    self.trouble = Some(sentence(REFUSED));
                    return;
                }
                _ => {}
            }
        }
        let confirmed = match self.sent {
            Some((order, _)) if self.told.has(order) => {
                self.sent = None;
                true
            }
            _ => false,
        };
        // The first word of the unit after connecting is no change.
        let went = before.on == Some(true) && self.told.on == Some(false);
        let moved = went || (before.mode.is_some() && before.mode != self.told.mode);
        // On the way to a mode that was asked for it may pass others.
        let on_the_way = matches!(self.sent, Some((Order::Mode(_), _)));
        if moved && !confirmed && !on_the_way {
            let level_sent = matches!(self.sent, Some((Order::Level(..), _)));
            if self.goal.mode.is_some() || self.goal.level.is_some() || level_sent {
                self.give_up(&ServiceError::denied(BUTTON));
            }
        }
    }

    /// Ends the connection, if there is one. News of it does not count any more.
    fn leave(&mut self) {
        if self.is_up() {
            self.acts.push(Act::Disconnect(self.no));
        }
        self.forget();
    }

    /// What was told belongs to the connection that is over.
    fn forget(&mut self) {
        self.no += 1;
        self.told = Told::default();
        if self.sent.is_some() {
            self.give_up(&ServiceError::unavailable(LOST_MEANWHILE));
        }
    }

    /// It is not there. Tried again after a pause.
    fn miss(&mut self, why: &str, now: Instant) {
        if let Phase::Connect { .. } = self.phase {
            // BlueZ may still be at it.
            self.acts.push(Act::Disconnect(self.no));
        }
        self.trouble = Some(sentence(why));
        self.forget();
        let pause = PAUSES[self.misses.min(PAUSES.len() - 1)];
        self.misses += 1;
        self.phase = Phase::Pause { until: now + pause };
    }

    /// Drops every wish. The screen goes back to what the unit told.
    fn give_up(&mut self, why: &ServiceError) {
        if self.goal == Goal::default() && self.sent.is_none() && self.tickets.is_empty() {
            return;
        }
        self.goal = Goal::default();
        self.sent = None;
        self.asked_at = None;
        for (ticket, _) in self.tickets.drain(..) {
            let result = Err(why.clone());
            self.acts.push(Act::Settled { ticket, result });
        }
        self.trouble = Some(sentence(why.message()));
    }

    fn scan(&mut self, on: bool) {
        if self.scanning != on {
            self.scanning = on;
            self.acts.push(Act::Scan(on));
        }
    }

    /// Lets the time pass. To be called at [`Keeper::due`], and harmless at any time.
    pub fn turn(&mut self, now: Instant) {
        if !self.bluetooth || self.looking.is_some_and(|until| now >= until) {
            self.looking = None;
        }
        let wanted = self.facts.is_some() && self.enabled && self.bluetooth && self.unit.is_some();
        if wanted {
            self.follow(now);
        } else if self.phase != Phase::Idle {
            self.leave();
            self.phase = Phase::Idle;
            self.misses = 0;
        }
        // Not beside a connection that is just coming up: the radio does one of them.
        let coming = matches!(self.phase, Phase::Connect { .. } | Phase::Proof { .. });
        let looks = self.looking.is_some() && !self.busy && !coming;
        self.scan(looks || matches!(self.phase, Phase::Search { .. }));
        if wanted {
            self.fulfil(now);
        } else {
            self.give_up(&ServiceError::unavailable(NO_BLUETOOTH));
        }
    }

    fn follow(&mut self, now: Instant) {
        let blocked = self.busy || self.looking.is_some();
        match self.phase {
            Phase::Search { .. } if blocked => self.phase = Phase::Idle,
            Phase::Search { since } if now >= since + SEARCH => self.miss(NOT_FOUND, now),
            Phase::Connect { .. } if self.busy => {
                self.leave();
                self.phase = Phase::Idle;
            }
            Phase::Connect { since } if now >= since + CONNECT => self.miss(NOT_FOUND, now),
            Phase::Proof { since } if now >= since + PROOF => {
                self.leave();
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
            let mut left = self.goal;
            for order in self.goal.orders().filter(|order| told.has(*order)) {
                left.drop(order);
            }
            self.goal = left;
        }
        if let Some((_, at)) = self.sent {
            if now >= at + CONFIRM {
                self.give_up(&ServiceError::timeout(NOT_CONFIRMED));
            }
            return;
        }
        if self.goal == Goal::default() {
            self.asked_at = None;
            for (ticket, goal) in std::mem::take(&mut self.tickets) {
                let done = goal.orders().all(|order| told.has(order));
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
            self.give_up(&ServiceError::unavailable(NOT_REACHED));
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
                    self.give_up(&ServiceError::denied(BUTTON));
                    return;
                }
            }
        }
        self.sent = Some((order, now));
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
            Phase::Pause { until } => Some(until),
        };
        let wish = match (self.sent, self.asked_at) {
            (Some((_, at)), _) => Some(at + CONFIRM),
            (None, Some(at)) if self.goal != Goal::default() => {
                let waits = self.goal.orders().next().is_some_and(|order| {
                    !matches!(self.phase, Phase::Ready { .. })
                        || matches!(order, Order::Level(..)) && self.told.mode.is_none()
                });
                Some(at + if waits { WISH_LIFE } else { TAPS_END })
            }
            _ => None,
        };
        [phase, wish, self.looking].into_iter().flatten().min()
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
            let sent = self.sent.is_some_and(|(order, _)| same_kind(order, kind));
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
                level: asks(Order::Level(PedalMode::Eco, PedalLevel::BASE)),
                brightness: asks(Order::Brightness(0)),
                control_lock: asks(Order::ControlLock(false)),
            },
            serial: self.proof,
            abilities: facts.abilities,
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
            trouble: self.trouble.clone(),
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
