//! The pedal lock: the gas pedal gives nothing until the owner types his PIN, and so long
//! CruisePlay is shut for everybody.
//!
//! The lock is in the unit at the pedal ([`LockUnit`]), not here. So
//!
//! - what the pedal does is only ever told by the unit. Without its word the screen says
//!   that it is not known;
//! - **locking** is the one act of CruisePlay that wants the gear P. It takes the throttle
//!   away, and in traffic that would be dangerous. It is a button held down and then the
//!   PIN, with a fresh report of P, asked again directly before the bytes go out. Nothing
//!   else locks: no voice, no phone, no start, no reconnect and no late answer;
//! - **unlocking** is always possible, in any gear. After the right PIN the unit is told
//!   again and again while the page is open, and only its own word opens the screen;
//! - the unit's word goes before our file, also when its own button was pressed. After a
//!   write only a word counts that came after it: until then the pedal may be off;
//! - when each mode has a curve of its own, the button on the unit leaves the curve of the
//!   lock behind in the mode from before. That is noted ([`Kept::zeros`]) and put right,
//!   so that no later tap and no press of the button takes the throttle away in traffic.
//!
//! [`people`] keeps everything else of the daemon shut meanwhile.

mod kept;
#[cfg(test)]
pub mod made_up;
pub mod people;
mod pin;
#[cfg(test)]
mod real_tests;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use carlink_core::pair::{Files, Paired};
use carlink_core::vehicle::{DataSource, Gear};
use carlink_core::{
    LockAbility, LockHold, LockNote, LockPlace, LockStep, LockUnit, LockUnitState, MayWrite,
    PedalCurve, PedalLockCommand, PedalLockStatus, PedalPin, ServiceError, ServiceResult,
    ShellEvent, Shut, Shutdown, Stamp, UnitLock, VehicleBus, VehicleState,
};
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, MissedTickBehavior, timeout};

use crate::hub::Hub;
use kept::{Curves, Held, Kept, KeptCurve, reset_file};
use pin::{PinHash, wait_after};

/// On the part of the card that every computer can read. The daemon cannot write there.
pub const RESET_FILE: &str = "/boot/firmware/cruiseplay-reset-pedal-pin.txt";

/// The truck tells its gear about every 0.6 s. An older one is not known any more.
/// (The clock of the gear is a real one: a slow computer may not fail the tests.)
const GEAR_AGE_MS: u64 = if cfg!(test) { 600_000 } else { 3_000 };
/// A truck that rolls faster is not in P, whatever the gear says, m/s.
const ROLLS_MPS: f32 = 0.5;
/// So long after the button was held the PIN is taken.
const ASKED_FOR: Duration = Duration::from_secs(60);
/// A finger that came from the web page counts for so long.
const REMOTE: Duration = Duration::from_secs(10);
/// The permission for a write runs out after this.
const WRITE_WITHIN: Duration = Duration::from_secs(5);
/// Longest time for one message to the unit, with a connection that has to come up.
const ORDER: Duration = Duration::from_secs(8);
/// The unit gets so long to say that it did it.
const ANSWER: Duration = Duration::from_secs(5);
/// So long the unit is told to work again after one right PIN. Not for ever: the owner may
/// have gone away, and the unit come back when somebody else sits there.
const TRY_FOR: Duration = Duration::from_secs(120);
const TRY_AGAIN: Duration = Duration::from_secs(1);
/// Everything that gets old is looked at this often, and the reset file less often.
const LOOK: Duration = Duration::from_secs(1);
/// While something is on its way that is only allowed in P, the gear is looked at this often.
const LOOK_AT_GEAR: Duration = Duration::from_millis(50);
const LOOK_AT_CARD: Duration = Duration::from_secs(10);
/// While the card takes nothing, each wrong try costs at least this.
const NO_CARD: Duration = Duration::from_secs(30);
/// After a trial that broke off the own curve is put back by itself: so often while the
/// unit is there, and not sooner again than this.
const MENDS: u32 = 3;
const MEND_AGAIN: Duration = Duration::from_secs(30);

const NO_PIN: &str = "The PIN was lost. Reset it with the card, or try the button on the unit";
const NO_WORD: &str = "The unit has not confirmed it. The pedal may be off";
const NO_ANSWER: &str =
    "The pedal unit has not confirmed yet. Trying again. You can try the button on it too";
const NOT_YET: &str = "The unit did not confirm. Type the PIN again, or try the button on the unit";
const OTHER_UNIT: &str = "Another pedal unit is connected. The locked one is not here";
const NO_CURVE: &str = "The saved curve was lost, and this unit has no other way back";
const NOT_WORKS: &str = "The pedal unit has not said that the pedal works now";
const NOT_SAVED: &str = "The Pi could not save that";
const OTHER_MODE: &str = "The mode was changed on the pedal unit. Try again";
const LEFT_PARK: &str = "The gear left Park, so the pedal is not locked: the unit is told to work";
const NOT_BACK: &str = "The pedal has not got its own curve back yet. Try this again";
const TRIAL_LEFT: &str = "The gear left Park. The pedal gets its own curve back in Park";

/// Why it is not certain that the truck stands in P at this moment.
fn in_park(state: &VehicleState, now: Stamp) -> ServiceResult<()> {
    // Only the truck itself, no adapter and nothing that we worked out.
    let own = |source| {
        matches!(
            source,
            DataSource::Iap2Location | DataSource::Iap2VehicleStatus | DataSource::CarPlayInfo
        )
    };
    let gear = state
        .gear
        .filter(|g| own(g.source) && g.is_fresh(now, GEAR_AGE_MS));
    let rolls = state
        .speed_mps
        .is_some_and(|v| v.is_fresh(now, GEAR_AGE_MS) && v.value >= ROLLS_MPS);
    match gear.map(|g| g.value) {
        Some(Gear::Park) if !rolls => Ok(()),
        Some(Gear::Unknown) | None => Err(ServiceError::denied(
            "The pedal can only be locked in Park, and the truck does not say which gear is in",
        )),
        _ => Err(ServiceError::denied("The pedal can only be locked in Park")),
    }
}

/// A wait after wrong tries.
#[derive(Debug, Clone, Copy)]
struct Wait {
    until: Instant,
    whole: Duration,
    /// After so many wrong tries.
    wrong: u32,
}

impl Wait {
    fn new(whole: Duration, wrong: u32) -> Self {
        Self {
            until: Instant::now() + whole,
            whole,
            wrong,
        }
    }

    /// Seconds that are left, the begun one with them.
    fn left(self) -> Option<u32> {
        let left = self.until.saturating_duration_since(Instant::now());
        let seconds = left.as_millis().div_ceil(1_000) as u32;
        (seconds > 0).then_some(seconds)
    }
}

/// A unit that has a curve of ours and not its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    /// The lock was left with its button, and the curve that gives nothing is still in the
    /// mode from before.
    Zero(u32),
    /// A trial broke off.
    Trial(u32),
}

/// What is known at this moment.
#[derive(Debug, Default)]
struct Live {
    /// As on the card.
    kept: Kept,
    curves: Curves,
    /// The unit's word, see [`Live::hear`].
    told: LockUnitState,
    /// Something was written after this word. "The pedal works" is only believed when it
    /// is a newer one.
    stale: Option<u64>,
    step: LockStep,
    wait: Option<Wait>,
    /// When the button had been held to its end.
    asked: Option<Instant>,
    /// When the web page last touched the screen.
    remote: Option<Instant>,
    /// The PIN was right: the unit is told to work until then.
    trying: Option<Instant>,
    /// Meanwhile the locked unit was not reached once.
    missed: bool,
    /// The unit got a plain curve, for its own one was lost.
    plain_given: bool,
    trouble: Option<String>,
    /// The card took nothing: no new try before this.
    card_rests: Option<Instant>,
}

impl Live {
    /// Takes over what the unit says. After a write an old "the pedal works" is none.
    fn hear(&mut self, told: LockUnitState) {
        let old = self.stale.is_some_and(|word| told.word <= word);
        self.told = told;
        if old && told.lock == UnitLock::Enabled {
            self.told.lock = UnitLock::Unknown;
        }
    }

    /// A lock that the unit tells of is ours: there is a PIN, or a trace of one. Without
    /// that nobody could get in here again, so it does not shut CruisePlay.
    fn is_ours(&self) -> bool {
        let kept = &self.kept;
        kept.pin.is_some() || kept.held.is_some() || kept.reset || kept.lost
    }

    /// The unit that we keep locked is the one that talks.
    fn is_same_unit(&self) -> bool {
        let held = self.kept.held.and_then(|h| h.unit);
        held.is_none() || held == self.told.unit
    }

    /// See [`PedalLockStatus::shut`].
    fn shut(&self) -> bool {
        match self.told.lock {
            UnitLock::Locked => self.is_ours(),
            UnitLock::Enabled if self.is_same_unit() => false,
            // As last known. While it is being locked the unit has the next word.
            _ => self.kept.held.is_some() && self.step != LockStep::Locking,
        }
    }

    fn trying(&self) -> bool {
        self.trying.is_some_and(|until| Instant::now() < until)
    }

    fn asked(&self) -> Option<Instant> {
        self.asked.filter(|at| at.elapsed() < ASKED_FOR)
    }

    fn wait_left(&self) -> Option<u32> {
        self.wait.and_then(Wait::left)
    }

    /// The kept curve of the unit that talks.
    fn curve(&self) -> Option<&KeptCurve> {
        self.told.unit.and_then(|unit| self.curves.of.get(&unit))
    }

    fn curve_proven(&self) -> bool {
        self.curve().is_some_and(|c| c.proven && !c.open)
    }

    /// The unit whose own curve has to be put back after a trial that broke off.
    fn open_trial(&self) -> Option<u32> {
        let there = self.told.ability == LockAbility::Curve
            && self.told.lock == UnitLock::Enabled
            && !self.shut()
            && self.curve().is_some_and(|c| c.open);
        self.told.unit.filter(|_| there)
    }

    /// The unit with a mode that gives nothing, while the lock is over. In that mode itself
    /// its own word says all.
    fn open_zero(&self) -> Option<u32> {
        let unit = self.told.unit?;
        let mode = *self.kept.zeros.get(&unit)?;
        let works = self.told.lock == UnitLock::Enabled && mode != self.told.mode;
        // Locked and not shut: there is no PIN any more, so nobody wants that lock.
        let left = works || self.told.lock == UnitLock::Locked;
        (left && !self.shut()).then_some(unit)
    }

    /// That is being put right, and the unit has not answered yet.
    fn lifts(&self) -> bool {
        let unit = self.told.unit;
        self.step == LockStep::Restoring
            && self.told.lock == UnitLock::Unknown
            && unit.is_some_and(|unit| self.kept.zeros.contains_key(&unit))
    }

    /// What has to be put right in the unit that is there.
    fn open_curve(&self) -> Option<Open> {
        let zero = self.open_zero().map(Open::Zero);
        zero.or_else(|| self.open_trial().map(Open::Trial))
    }

    /// The unit that is locked, as far as we know.
    fn locked_unit(&self) -> Option<u32> {
        let held = self.kept.held.and_then(|h| h.unit);
        held.or(self.told.unit)
    }

    /// Where the pedal has to get a curve back so that it works again.
    fn way_back(&self) -> LockPlace {
        let unit = self.locked_unit();
        let there = unit.is_some() && unit == self.told.unit;
        let says = self.told.mode.filter(|_| there);
        let sent = unit.and_then(|unit| *self.kept.zeros.get(&unit)?);
        let mode = match self.told.lock {
            // It gives nothing in this very mode, whoever did that.
            UnitLock::Locked if there => says.or(sent),
            _ => sent.or(says),
        };
        LockPlace { unit, mode }
    }

    /// The saved curve for this place.
    fn own_curve(&self, place: LockPlace) -> Option<PedalCurve> {
        let kept = self.curves.of.get(&place.unit?)?;
        (kept.mode == place.mode).then(|| kept.curve.clone())
    }

    /// For whoever holds the connection to the unit.
    fn hold(&self) -> LockHold {
        let kept = [self.kept.held, self.kept.alone].into_iter().flatten();
        let mut locked: Vec<u32> = kept.filter_map(|held| held.unit).collect();
        if self.told.lock == UnitLock::Locked {
            locked.extend(self.told.unit.filter(|unit| !locked.contains(unit)));
        }
        let curves = &self.curves.of;
        let zeros = &self.kept.zeros;
        let trials = curves.iter().filter(|(_, kept)| kept.open);
        let mut trials: Vec<u32> = trials.map(|(unit, _)| *unit).collect();
        trials.extend(
            zeros
                .keys()
                .filter(|unit| !curves.get(unit).is_some_and(|c| c.open)),
        );
        let last = curves.keys().chain(zeros.keys()).chain(&locked);
        let last = last.copied().max().unwrap_or(0);
        LockHold {
            shut: self.shut(),
            busy: self.step != LockStep::Idle,
            urgent: self.trying(),
            locked,
            trials,
            zeros: zeros.iter().map(|(unit, mode)| (*unit, *mode)).collect(),
            last,
        }
    }

    /// The curve to go back to is not there any more.
    fn curve_lost(&self) -> bool {
        let place = self.way_back();
        // Which one is meant shows when the unit is there.
        let known = place.unit.is_some() && self.told.by_mode == place.mode.is_some();
        self.told.ability == LockAbility::Curve && known && self.own_curve(place).is_none()
    }

    /// The PIN was right a moment ago, and the locked unit is not here.
    fn can_open_alone(&self) -> bool {
        self.trying() && self.missed && self.shut() && self.told.lock != UnitLock::Locked
    }

    /// What the owner has to know while it is open.
    fn note(&self) -> Option<LockNote> {
        if self.shut() {
            return None;
        }
        let trial = matches!(self.step, LockStep::Proving | LockStep::Restoring);
        if self.kept.alone.is_some() {
            Some(LockNote::OpenedAlone)
        } else if self.open_zero().is_some() || self.lifts() {
            Some(LockNote::NoThrottle)
        } else if self.told.lock == UnitLock::Locked {
            Some(LockNote::LockedElsewhere)
        } else if self.open_trial().is_some() && !trial {
            Some(LockNote::TrialCurve)
        } else {
            self.plain_given.then_some(LockNote::PlainCurve)
        }
    }

    /// Whether the pedal could be locked now, but for the gear.
    fn can_arm(&self) -> ServiceResult<()> {
        let no = |why| Err(ServiceError::denied(why));
        match self.told.ability {
            LockAbility::None => return no("This pedal unit cannot be locked"),
            LockAbility::Unknown => {
                return no("It is not known yet whether this pedal unit can be locked");
            }
            LockAbility::AntiTheft | LockAbility::Curve => {}
        }
        if self.kept.pin.is_none() {
            return no("Set a PIN first");
        }
        if self.told.unit.is_some() && self.told.lock == UnitLock::Locked {
            return no("The pedal unit says that it is locked already");
        }
        if self.told.unit.is_none() || self.told.lock != UnitLock::Enabled {
            return no(NOT_WORKS);
        }
        if self.told.ability == LockAbility::Curve && !self.told.plain {
            // Losing one file would be enough to have no way back.
            return no("This pedal unit has no way back without its saved curve: it is not locked");
        }
        if self.told.by_mode && self.told.mode.is_none() {
            return no("The pedal unit has not told its mode yet");
        }
        // The saved curve is the only way back for that mode: no other may replace it.
        if self
            .told
            .unit
            .is_some_and(|u| self.kept.zeros.contains_key(&u))
        {
            return no(LockNote::NoThrottle.words());
        }
        if self.open_trial().is_some() {
            return no(LockNote::TrialCurve.words());
        }
        if self.told.ability == LockAbility::Curve && !self.curve_proven() {
            return no("First try out that the pedal gets its own curve back");
        }
        if self.wait_left().is_some() {
            return no("Too many wrong PINs. Wait first");
        }
        Ok(())
    }
}

/// See the module documentation.
pub struct PedalLock {
    hub: Arc<Hub>,
    vehicle: VehicleBus,
    files: Files<Kept>,
    curve_files: Files<Curves>,
    reset: PathBuf,
    /// See [`carlink_core::config::PedalLockConfig::open_without_unit`].
    alone: bool,
    /// How many rounds the hash of a new PIN gets.
    rounds: fn() -> u32,
    unit: OnceLock<Arc<dyn LockUnit>>,
    live: Mutex<Live>,
    /// One command at a time.
    one: tokio::sync::Mutex<()>,
    /// One writer at a time, so that an older state never replaces a newer one.
    card: tokio::sync::Mutex<()>,
    /// [`Live::trying`] has changed.
    tries: Notify,
    switch: watch::Sender<bool>,
    shut: Shut,
    hold: watch::Sender<LockHold>,
}

impl PedalLock {
    /// Reads the small files and shows what it says, before anything else is shown. Without
    /// a unit ([`PedalLock::attach`]) nothing can be locked.
    pub fn load(hub: Arc<Hub>, vehicle: VehicleBus, folder: &Path, alone: bool) -> Arc<Self> {
        let reset = RESET_FILE.into();
        Self::load_as(hub, vehicle, folder, reset, pin::measure, alone)
    }

    fn load_as(
        hub: Arc<Hub>,
        vehicle: VehicleBus,
        folder: &Path,
        reset: PathBuf,
        rounds: fn() -> u32,
        alone: bool,
    ) -> Arc<Self> {
        let files = Files::<Kept>::new(folder);
        let curve_files = Files::<Curves>::new(folder);
        let (mut kept, lost) = files.read();
        kept.lost |= lost;
        let (curves, _) = curve_files.read();
        let shut = kept.held.is_some();
        if shut {
            tracing::info!("the pedal is locked as far as we know: CruisePlay stays shut");
        }
        let live = Live {
            // Nobody knows how long the power was away: a wait that had not ended begins
            // again.
            wait: wait_after(kept.wrong)
                .filter(|_| kept.served != kept.wrong)
                .map(|whole| Wait::new(whole, kept.wrong)),
            kept,
            curves,
            ..Live::default()
        };
        let (switch, shut) = Shut::new(shut);
        let lock = Arc::new(Self {
            hub,
            vehicle,
            files,
            curve_files,
            reset,
            alone,
            rounds,
            unit: OnceLock::new(),
            live: Mutex::new(live),
            one: tokio::sync::Mutex::default(),
            card: tokio::sync::Mutex::default(),
            tries: Notify::new(),
            switch,
            shut,
            hold: watch::Sender::new(LockHold::default()),
        });
        lock.publish();
        lock
    }

    /// The unit at the pedal. Only the first one counts; which of several real units is in
    /// use is told by its state.
    pub fn attach(&self, unit: Arc<dyn LockUnit>) {
        if self.unit.set(unit).is_err() {
            tracing::error!("the pedal lock has its unit already");
        }
    }

    /// For everything that takes a wish.
    pub fn shut(&self) -> Shut {
        self.shut.clone()
    }

    /// For the connection to the unit: what the lock wants meanwhile.
    pub fn hold(&self) -> watch::Receiver<LockHold> {
        self.hold.subscribe()
    }

    /// This unit was removed from the list: nothing of it is kept any more.
    pub async fn forget_unit(&self, unit: u32) {
        let gone = |curves: &mut Curves| drop(curves.of.remove(&unit));
        let _ = self.save_curves(gone).await;
        let _ = self
            .save(|kept| kept.zeros.retain(|of, _| *of != unit))
            .await;
        self.publish();
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn status(&self, live: &Live) -> PedalLockStatus {
        let shut = live.shut();
        let can = live
            .can_arm()
            .and_then(|()| self.vehicle.read(|v| in_park(v, Stamp::now())));
        let wait = live.wait.filter(|w| w.left().is_some());
        let step = match live.step {
            LockStep::Idle if live.trying() => LockStep::Unlocking,
            step => step,
        };
        PedalLockStatus {
            shut,
            ability: live.told.ability,
            unit: live.told.lock,
            confirmed: live.told.lock == UnitLock::Locked
                || live.kept.held.is_some_and(|h| h.confirmed),
            made_up: live.told.made_up,
            has_pin: live.kept.pin.is_some(),
            reset_by_card: live.kept.reset,
            step,
            tries_left: pin::FREE.saturating_sub(live.kept.wrong),
            wait_s: wait.and_then(Wait::left),
            wait_of_s: wait.map(|w| w.whole.as_secs() as u32),
            arming: !shut && live.asked().is_some(),
            cannot_arm: can.err().filter(|_| !shut).map(|e| e.message().to_owned()),
            curve_proven: live.curve_proven(),
            curve_lost: shut && live.curve_lost(),
            can_open_alone: self.alone && live.can_open_alone(),
            trouble: live.trouble.clone(),
            note: live.note(),
            locked_units: live.hold().locked,
            trials: live.hold().trials,
        }
    }

    /// Tells everybody. The page is there before the rest is shut, and goes after it is
    /// open again.
    fn publish(&self) {
        let live = &mut *self.live();
        let shut = live.shut();
        let was = self.shut.is_shut();
        if was && !shut {
            let works = live.told.lock == UnitLock::Enabled;
            tracing::info!(works, "CruisePlay is open again");
            (live.trying, live.trouble) = (None, None);
        }
        // First of all: nothing for the unit may slip in between.
        let hold = live.hold();
        self.hold.send_if_modified(|old| {
            let changed = *old != hold;
            *old = hold;
            changed
        });
        let status = ShellEvent::PedalLock(self.status(live));
        if shut {
            self.hub.show(status);
            if !was {
                tracing::info!("the pedal is locked: CruisePlay is shut");
                self.switch.send_replace(true);
            }
        } else {
            if was {
                self.switch.send_replace(false);
            }
            self.hub.show(status);
        }
    }

    fn step(&self, step: LockStep) {
        self.live().step = step;
        self.publish();
    }

    /// Changes what is kept and has it on the card before this returns. When the card does
    /// not take it nothing is changed.
    async fn save(&self, change: impl FnOnce(&mut Kept)) -> ServiceResult<()> {
        self.save_to(&self.files, |live| &mut live.kept, change)
            .await
    }

    /// The same for the curves.
    async fn save_curves(&self, change: impl FnOnce(&mut Curves)) -> ServiceResult<()> {
        self.save_to(&self.curve_files, |live| &mut live.curves, change)
            .await
    }

    async fn save_to<T>(
        &self,
        files: &Files<T>,
        of: fn(&mut Live) -> &mut T,
        change: impl FnOnce(&mut T),
    ) -> ServiceResult<()>
    where
        T: Paired + Clone + PartialEq + Send + 'static,
    {
        let _turn = self.card.lock().await;
        let old = of(&mut self.live()).clone();
        let mut new = old.clone();
        change(&mut new);
        if new == old {
            return Ok(());
        }
        let files = files.clone();
        let written = tokio::task::spawn_blocking(move || files.write(&mut new).map(|()| new));
        match written.await {
            Ok(Ok(new)) => {
                let mut live = self.live();
                *of(&mut live) = new;
                live.card_rests = None;
                Ok(())
            }
            failed => {
                if let Ok(Err(error)) = failed {
                    tracing::warn!(%error, "the pedal lock was not saved");
                }
                self.live().card_rests = Some(Instant::now() + LOOK_AT_CARD);
                Err(ServiceError::unavailable(NOT_SAVED))
            }
        }
    }

    /// The finger on the screen came from the web page.
    pub fn touched_from_afar(&self) {
        self.live().remote = Some(Instant::now());
    }

    /// The page is gone: the unit is not tried any more.
    pub fn stop_trying(&self) {
        self.live().trying = None;
        self.tries.notify_one();
        self.publish();
    }

    /// Does what the screen asks for. It is done or refused now and never waits for its
    /// turn, and it goes on to its end when nobody listens any more.
    pub async fn perform(self: &Arc<Self>, command: PedalLockCommand) -> ServiceResult<()> {
        if command == PedalLockCommand::StopTrying {
            self.stop_trying();
            return Ok(());
        }
        let me = self.clone();
        let work = tokio::spawn(async move {
            let Ok(_one) = me.one.try_lock() else {
                return Err(ServiceError::unavailable("Still busy with the last tap"));
            };
            me.live().trouble = None;
            let done = me.work(command).await;
            {
                let told = me.unit.get().map(|unit| *unit.watch().borrow());
                let mut live = me.live();
                live.hear(told.unwrap_or_default());
                live.step = LockStep::Idle;
                live.trouble = done.as_ref().err().map(|e| e.message().to_owned());
            }
            me.publish();
            done
        });
        let failed = |_| Err(ServiceError::Backend("The lock failed".into()));
        work.await.unwrap_or_else(failed)
    }

    async fn work(&self, command: PedalLockCommand) -> ServiceResult<()> {
        match command {
            PedalLockCommand::Disarm { pin } => return self.disarm(pin).await,
            PedalLockCommand::OpenAlone => return self.open_alone().await,
            _ => {}
        }
        self.shut.check()?;
        match command {
            PedalLockCommand::SetPin { pin, again, old } => self.set_pin(pin, again, old).await,
            PedalLockCommand::RemovePin { old } => {
                self.verify(&old).await?;
                let gone = |kept: &mut Kept| {
                    (kept.pin, kept.wrong, kept.alone) = (None, 0, None);
                };
                self.save(gone).await
            }
            PedalLockCommand::BeginArm => {
                self.live().can_arm()?;
                self.vehicle.read(|v| in_park(v, Stamp::now()))?;
                self.live().asked = Some(Instant::now());
                Ok(())
            }
            PedalLockCommand::CancelArm => {
                self.live().asked = None;
                Ok(())
            }
            PedalLockCommand::Arm { pin } => self.arm(&pin).await,
            PedalLockCommand::ProveCurve => self.prove().await,
            PedalLockCommand::RestoreCurve => {
                let open = self.live().open_curve();
                match open.ok_or_else(|| ServiceError::unavailable(NOT_WORKS))? {
                    Open::Zero(id) => self.lift(id).await,
                    Open::Trial(id) => self.mend(id, true).await,
                }
            }
            PedalLockCommand::Disarm { .. }
            | PedalLockCommand::OpenAlone
            | PedalLockCommand::StopTrying => Ok(()),
        }
    }

    // ----- the PIN -----

    async fn set_pin(
        &self,
        pin: PedalPin,
        again: PedalPin,
        old: Option<PedalPin>,
    ) -> ServiceResult<()> {
        if !pin.is_possible() {
            return Err(ServiceError::invalid("A PIN has 4 to 8 digits"));
        }
        if pin != again {
            return Err(ServiceError::invalid("The two PINs are not the same"));
        }
        if self.live().kept.pin.is_some() {
            let old = old.ok_or_else(|| ServiceError::invalid("Type the old PIN first"))?;
            self.verify(&old).await?;
        }
        self.step(LockStep::Checking);
        let rounds = self.rounds;
        let hash = tokio::task::spawn_blocking(move || PinHash::new(&pin, rounds())).await;
        let hash = hash.map_err(|_| ServiceError::Backend(NOT_SAVED.into()))?;
        let set = |kept: &mut Kept| {
            (kept.pin, kept.wrong) = (Some(hash), 0);
            (kept.reset, kept.lost) = (false, false);
        };
        self.save(set).await
    }

    /// Whether this is the PIN. A try counts from before it is looked at, on the card.
    async fn verify(&self, pin: &PedalPin) -> ServiceResult<()> {
        let hash = {
            let live = self.live();
            if live.wait_left().is_some() {
                return Err(ServiceError::denied("Too many wrong PINs. Wait first"));
            }
            live.kept.pin.clone()
        };
        let hash = hash.ok_or_else(|| ServiceError::denied(NO_PIN))?;
        if !pin.is_possible() {
            return Err(ServiceError::invalid("A PIN has 4 to 8 digits"));
        }
        self.step(LockStep::Checking);
        let count = |kept: &mut Kept| {
            (kept.wrong, kept.served) = (kept.wrong.saturating_add(1), 0);
        };
        let on_card = self.save(count).await.is_ok();
        if !on_card {
            // The owner has to get in with a broken card too. The waits are stricter then.
            count(&mut self.live().kept);
        }
        let typed = pin.clone();
        // Away from the threads that move the picture and the sound along.
        let right = tokio::task::spawn_blocking(move || hash.is(&typed)).await;
        if right.unwrap_or(false) {
            if self.save(|kept| kept.wrong = 0).await.is_err() {
                self.live().kept.wrong = 0;
            }
            self.live().wait = None;
            return Ok(());
        }
        let mut live = self.live();
        let wrong = live.kept.wrong;
        let least = (!on_card).then_some(NO_CARD);
        let wait = wait_after(wrong).max(least);
        live.wait = wait.map(|whole| Wait::new(whole, wrong));
        Err(ServiceError::denied(PedalLockStatus::WRONG_PIN))
    }

    /// Notes on the card that the present wait has ended, so that the next start does not
    /// begin it again. A next wrong PIN still gets the next longer one.
    async fn note_served(&self) {
        let wrong = {
            let live = self.live();
            let rests = live.card_rests.is_some_and(|at| Instant::now() < at);
            match live.wait {
                Some(wait) if wait.left().is_none() && !rests => wait.wrong,
                _ => return,
            }
        };
        // A try that is looked at right now has its own wait before it.
        let served = |kept: &mut Kept| {
            if kept.wrong == wrong {
                kept.served = wrong;
            }
        };
        let saved = self.save(served).await.is_ok();
        let mut live = self.live();
        if saved && live.wait.is_some_and(|w| w.left().is_none()) {
            live.wait = None;
        }
    }

    // ----- locking -----

    fn unit(&self) -> ServiceResult<&Arc<dyn LockUnit>> {
        let unit = self.unit.get();
        unit.ok_or_else(|| ServiceError::unavailable("There is no connection to the pedal unit"))
    }

    /// For one write: only in P, only for a moment, and not after `over` was called.
    fn may_write(&self) -> (MayWrite, impl FnOnce() + use<>) {
        let (vehicle, until) = (self.vehicle.clone(), Instant::now() + WRITE_WITHIN);
        let over = Arc::new(AtomicBool::new(false));
        let is_over = over.clone();
        let may = MayWrite::new(move || {
            if is_over.load(Ordering::SeqCst) || Instant::now() >= until {
                return Err(ServiceError::timeout("The pedal unit was too slow"));
            }
            vehicle.read(|v| in_park(v, Stamp::now()))
        });
        let end = move || over.store(true, Ordering::SeqCst);
        (may, end)
    }

    /// Does `work` as long as it is certain that the truck stands in P. Else it is dropped,
    /// at once: the unit then takes back what may still be on its way.
    async fn while_in_park<T>(&self, work: impl Future<Output = T>) -> ServiceResult<T> {
        let left = async {
            loop {
                if let Err(error) = self.vehicle.read(|v| in_park(v, Stamp::now())) {
                    return error;
                }
                tokio::time::sleep(LOOK_AT_GEAR).await;
            }
        };
        tokio::select! {
            biased;
            error = left => Err(error),
            done = work => Ok(done),
        }
    }

    /// Whether it may be locked now. The live state is asked, not the last picture of it.
    fn check_arm(&self) -> ServiceResult<()> {
        let told = *self.unit()?.watch().borrow();
        self.live().hear(told);
        self.live().can_arm()?;
        self.vehicle.read(|v| in_park(v, Stamp::now()))
    }

    async fn arm(&self, pin: &PedalPin) -> ServiceResult<()> {
        let unit = self.unit()?.clone();
        {
            let mut live = self.live();
            let asked = live.asked();
            live.asked = None;
            let asked = asked.ok_or_else(|| ServiceError::denied("Hold the button down first"))?;
            if live.remote.is_some_and(|at| at + REMOTE >= asked) {
                return Err(ServiceError::denied(
                    "The pedal can only be locked with a finger on the screen of the truck",
                ));
            }
        }
        self.check_arm()?;
        self.verify(pin).await?;
        // After a cut the PIN helps only when the unit is still in the list.
        unit.keep()
            .await
            .map_err(|_| ServiceError::unavailable(NOT_SAVED))?;
        // That took a moment.
        self.check_arm()?;
        let told = self.live().told;
        let place = LockPlace {
            unit: told.unit,
            mode: told.mode,
        };
        let by_curve = told.ability == LockAbility::Curve;
        if by_curve {
            self.keep_curve(unit.as_ref(), place).await?;
            self.check_arm()?;
            if self.live().told.mode != place.mode {
                return Err(ServiceError::unavailable(OTHER_MODE));
            }
        }
        self.live().step = LockStep::Locking;
        // First on the card: after a cut in the next moment the screen is shut until the
        // unit says that nothing has happened.
        let held = Held {
            unit: told.unit,
            confirmed: false,
        };
        let zero = place.unit.filter(|_| by_curve);
        let begin = |kept: &mut Kept| {
            kept.held = Some(held);
            if let Some(unit) = zero {
                kept.zeros.insert(unit, place.mode);
            }
        };
        self.save(begin).await?;
        self.publish();
        let (may, over) = self.may_write();
        let before = unit.watch().borrow().word;
        self.live().stale = Some(before);
        let sent = timeout(ORDER, self.while_in_park(unit.lock(place, &may))).await;
        over();
        let slow = || Err(ServiceError::timeout("The unit was too slow"));
        let sent = sent.map_or_else(|_| slow(), |sent| sent.and_then(|sent| sent));
        if let Err(error) = &sent
            && !may.was_given()
        {
            // Nothing has gone out, so its last word still holds.
            self.live().stale = None;
            self.let_go(zero).await;
            return Err(error.clone());
        }
        let wanted = (told.unit, UnitLock::Locked);
        let answer = said(unit.as_ref(), wanted, before, ANSWER);
        let Ok(lock) = self.while_in_park(answer).await else {
            return Err(self.take_back(unit.as_ref()));
        };
        match lock {
            UnitLock::Locked => {
                let confirmed = Held {
                    confirmed: true,
                    ..held
                };
                // One that is not saved is as good: it stands there as unconfirmed.
                let _ = self.save(|kept| kept.held = Some(confirmed)).await;
                Ok(())
            }
            // That could be older than the message, or it locks a moment later. So it is
            // told to work once, and its answer to that counts.
            UnitLock::Enabled if self.make_work(unit.as_ref(), place).await => {
                // Whether that mode has its own curve again is looked at later.
                self.let_go(None).await;
                Err(ServiceError::unavailable(
                    "The unit did not lock. It says that the pedal works",
                ))
            }
            // It may be locked: it counts as that, and the page says that it is not known.
            UnitLock::Enabled | UnitLock::Unknown => Err(ServiceError::unavailable(NO_WORD)),
        }
    }

    /// The gear left Park while the lock was on its way. It may have arrived, or do so in a
    /// moment. The PIN was right just now, so the unit is told to work as after a PIN: again
    /// and again, until it says that it does.
    fn take_back(&self, unit: &dyn LockUnit) -> ServiceError {
        tracing::warn!("the gear left Park while the pedal was being locked");
        let told = *unit.watch().borrow();
        {
            let mut live = self.live();
            live.hear(told);
            live.step = LockStep::Idle;
            (live.trying, live.missed) = (Some(Instant::now() + TRY_FOR), false);
        }
        self.publish();
        self.tries.notify_one();
        ServiceError::denied(LEFT_PARK)
    }

    /// The pedal is not locked. `unsent`: this unit was not sent the curve of the lock.
    async fn let_go(&self, unsent: Option<u32>) {
        let done = |kept: &mut Kept| {
            (kept.held, kept.reset) = (None, false);
            if let Some(unit) = unsent {
                kept.zeros.remove(&unit);
            }
        };
        let _ = self.save(done).await;
    }

    /// Has the curve of today on the card, both copies, before another one replaces it.
    async fn keep_curve(&self, unit: &dyn LockUnit, place: LockPlace) -> ServiceResult<()> {
        let id = place
            .unit
            .ok_or_else(|| ServiceError::unavailable(NO_WORD))?;
        let curve = read_curve(unit, place).await?;
        let keep = move |curves: &mut Curves| {
            if let Some(old) = curves.of.get_mut(&id) {
                (old.curve, old.mode) = (curve, place.mode);
            }
        };
        self.save_curves(keep).await
    }

    /// Tries out once for each unit that its curve can be put back: a slightly softer one
    /// goes in, and the own one after it. Only in P. The own curve is on the card before;
    /// after a cut in the middle it is taken from there, never from the unit.
    async fn prove(&self) -> ServiceResult<()> {
        let unit = self.unit()?.clone();
        let told = *unit.watch().borrow();
        let id = match (told.ability, told.unit, told.lock) {
            (LockAbility::Curve, Some(id), UnitLock::Enabled) => id,
            (LockAbility::Curve, ..) => {
                return Err(ServiceError::unavailable(NOT_WORKS));
            }
            _ => return Err(ServiceError::not_supported("This unit needs no such trial")),
        };
        if told.by_mode && told.mode.is_none() {
            return Err(ServiceError::unavailable(NOT_WORKS));
        }
        if self.live().kept.zeros.contains_key(&id) {
            // The curve that is saved is still needed.
            return Err(ServiceError::denied(LockNote::NoThrottle.words()));
        }
        let place = LockPlace {
            unit: Some(id),
            mode: told.mode,
        };
        self.vehicle.read(|v| in_park(v, Stamp::now()))?;
        self.step(LockStep::Proving);
        let unit = unit.as_ref();
        if self.live().curves.of.get(&id).is_some_and(|c| c.open) {
            self.mend(id, true).await?;
        }
        let own = read_curve(unit, place).await?;
        let softer = unit.softer(&own).filter(|s| *s != own && !s.gives_nothing);
        let softer = softer.ok_or_else(|| {
            ServiceError::not_supported("The curve of this unit cannot be tried out")
        })?;
        let mark = |proven, open| {
            let kept = KeptCurve {
                curve: own.clone(),
                mode: place.mode,
                proven,
                open,
            };
            move |all: &mut Curves| drop(all.of.insert(id, kept))
        };
        self.save_curves(mark(false, true)).await?;
        let (sent, wrote) = self.write_in_park(unit, place, &softer).await;
        if !sent {
            // Nothing has gone out, so there is nothing to put back.
            let _ = self.save_curves(mark(false, false)).await;
            return wrote;
        }
        let took = read_curve(unit, place).await.is_ok_and(|now| now == softer);
        // Also this only in P: the answer of the pedal does not change under the foot. After
        // P was left the trial stays open, and [`Self::mend_trials`] ends it.
        self.put_back(unit, place, &own).await?;
        self.save_curves(mark(took, false)).await?;
        if !took {
            return Err(ServiceError::unavailable(
                "The unit did not take the curve as it was sent. It has its own one again",
            ));
        }
        self.live().plain_given = false;
        Ok(())
    }

    /// Writes a curve that gives throttle, only in P. The first answer: whether something may
    /// have gone out.
    async fn write_in_park(
        &self,
        unit: &dyn LockUnit,
        place: LockPlace,
        curve: &PedalCurve,
    ) -> (bool, ServiceResult<()>) {
        let (may, over) = self.may_write();
        let write = self.while_in_park(unit.write_curve(place, curve, &may));
        let wrote = timeout(ORDER, write).await;
        over();
        let slow = || Err(ServiceError::timeout("The unit was too slow"));
        let wrote = wrote.map_or_else(|_| slow(), |wrote| wrote.and_then(|wrote| wrote));
        (may.was_given(), wrote)
    }

    /// Writes the own curve in P and reads whether it is there.
    async fn put_back(
        &self,
        unit: &dyn LockUnit,
        place: LockPlace,
        own: &PedalCurve,
    ) -> ServiceResult<()> {
        let _ = self.write_in_park(unit, place, own).await;
        if self.vehicle.read(|v| in_park(v, Stamp::now())).is_err() {
            return Err(ServiceError::unavailable(TRIAL_LEFT));
        }
        if read_curve(unit, place).await.is_ok_and(|now| now == *own) {
            return Ok(());
        }
        Err(ServiceError::unavailable(NOT_BACK))
    }

    /// Puts the own curve back into the mode that was left with the button on the unit while
    /// it gave nothing. In any gear and by itself, as that is an unlocking and not the mode
    /// that is on: until then one more press of the button takes the throttle away.
    async fn lift(&self, id: u32) -> ServiceResult<()> {
        let unit = self.unit()?.clone();
        let unit = unit.as_ref();
        let (place, own) = {
            let live = self.live();
            let mode = live.kept.zeros.get(&id).copied();
            let mode = mode.ok_or_else(|| ServiceError::unavailable(NOT_WORKS))?;
            let place = LockPlace {
                unit: Some(id),
                mode,
            };
            (place, live.own_curve(place))
        };
        self.step(LockStep::Restoring);
        let slow = |_| ServiceError::timeout("The unit was too slow");
        let now = timeout(ORDER, unit.read_curve(place)).await;
        let now = now.map_err(slow)??;
        if now.bytes.is_empty() {
            return Err(ServiceError::unavailable(NOT_BACK));
        }
        // Another one that gives throttle was chosen since, or it never got there.
        if now.gives_nothing {
            let wrote = timeout(ORDER, unit.unlock(place, own.as_ref())).await;
            wrote.map_err(slow)??;
            let now = read_curve(unit, place).await?;
            if own.as_ref().is_some_and(|own| *own != now) {
                return Err(ServiceError::unavailable(NOT_BACK));
            }
            if own.is_none() {
                self.live().plain_given = true;
            }
        }
        self.save(|kept| kept.zeros.retain(|of, _| *of != id)).await
    }

    /// Puts the own curve back after a trial that broke off, in Park. By itself only when
    /// the curve of that trial is what is in the unit: somebody may have chosen another
    /// one since. With `wished` in any case.
    async fn mend(&self, id: u32, wished: bool) -> ServiceResult<()> {
        let unit = self.unit()?.clone();
        let unit = unit.as_ref();
        self.vehicle.read(|v| in_park(v, Stamp::now()))?;
        let own = self.live().curves.of.get(&id).cloned();
        let own = own.ok_or_else(|| ServiceError::unavailable(NO_CURVE))?;
        let (own, mode) = (own.curve, own.mode);
        let place = LockPlace {
            unit: Some(id),
            mode,
        };
        if self.live().step != LockStep::Proving {
            self.step(LockStep::Restoring);
        }
        let now = read_curve(unit, place).await?;
        if now != own {
            if !wished && unit.softer(&own).as_ref() != Some(&now) {
                return Err(ServiceError::unavailable(
                    "The unit has another curve than that of the trial",
                ));
            }
            self.put_back(unit, place, &own).await?;
        }
        let closed = |all: &mut Curves| {
            if let Some(kept) = all.of.get_mut(&id) {
                kept.open = false;
            }
        };
        self.save_curves(closed).await
    }

    /// Looks after a curve of ours that was left in a unit, as soon as that is there. After a
    /// trial only in P, after the lock at once.
    async fn mend_trials(&self) {
        let mut tries = 0;
        loop {
            tokio::time::sleep(LOOK).await;
            let open = self.live().open_curve();
            let Some(open) = open else {
                tries = 0;
                continue;
            };
            let parked = || self.vehicle.read(|v| in_park(v, Stamp::now())).is_ok();
            let may = tries < MENDS && (matches!(open, Open::Zero(_)) || parked());
            let Some(turn) = self.one.try_lock().ok().filter(|_| may) else {
                continue;
            };
            // It may be done since.
            if self.live().open_curve() != Some(open) {
                continue;
            }
            tries += 1;
            let done = match open {
                Open::Zero(id) => self.lift(id).await,
                Open::Trial(id) => self.mend(id, false).await,
            };
            self.step(LockStep::Idle);
            drop(turn);
            match done {
                Ok(()) => tracing::info!("the pedal has its own curve again"),
                Err(error) => {
                    tracing::warn!(kind = error.kind(), "the own curve was not put back");
                    tokio::time::sleep(MEND_AGAIN).await;
                }
            }
        }
    }

    // ----- unlocking -----

    async fn disarm(&self, pin: Option<PedalPin>) -> ServiceResult<()> {
        if !self.shut.is_shut() {
            return Ok(());
        }
        if !self.live().kept.reset {
            if self.live().kept.pin.is_none() {
                return Err(ServiceError::denied(NO_PIN));
            }
            let pin = pin.ok_or_else(|| ServiceError::invalid("Type the PIN"))?;
            self.verify(&pin).await?;
        }
        {
            let mut live = self.live();
            (live.trying, live.missed) = (Some(Instant::now() + TRY_FOR), false);
        }
        self.tries.notify_one();
        Ok(())
    }

    /// The PIN was right a moment ago and the locked unit is not here: CruisePlay opens
    /// without it. When that unit comes back and is still locked, the page does too. It is
    /// not unlocked by itself then: somebody else may sit there.
    async fn open_alone(&self) -> ServiceResult<()> {
        if !self.alone || !self.live().can_open_alone() {
            return Err(ServiceError::denied("Type the PIN first"));
        }
        let open = |kept: &mut Kept| (kept.alone, kept.reset) = (kept.held.take(), false);
        if self.save(open).await.is_err() {
            // The owner has to get in with a broken card too. The next start is shut again.
            open(&mut self.live().kept);
        }
        tracing::warn!("CruisePlay was opened without the locked pedal unit");
        self.live().trying = None;
        self.tries.notify_one();
        Ok(())
    }

    fn say(&self, trouble: &str) {
        self.live().trouble = Some(trouble.to_owned());
        self.publish();
    }

    /// Tells the unit to work again for as long as somebody with the right PIN waits.
    async fn unlock_when_asked(&self) {
        loop {
            self.tries.notified().await;
            while self.live().trying() && self.shut.is_shut() {
                let round = async {
                    self.unlock_once().await;
                    tokio::time::sleep(TRY_AGAIN).await;
                };
                tokio::select! {
                    // The page is gone, or there is a new PIN: the loop says which.
                    () = self.tries.notified() => {}
                    () = round => {}
                }
            }
            let gave_up = self.live().trying.take().is_some();
            if gave_up && self.shut.is_shut() {
                // What the owner can do nothing about by typing again stays there.
                let why = self.live().trouble.clone();
                let stays = [OTHER_UNIT, NO_CURVE].into_iter();
                let stays = stays.into_iter().find(|w| why.as_deref() == Some(*w));
                self.say(stays.unwrap_or(NOT_YET));
            }
            self.publish();
        }
    }

    async fn unlock_once(&self) {
        let unit = match self.unit() {
            Ok(unit) => unit,
            Err(e) => {
                self.live().missed = true;
                return self.say(e.message());
            }
        };
        let told = *unit.watch().borrow();
        let place = {
            let mut live = self.live();
            live.hear(told);
            live.way_back()
        };
        if told.unit.is_some() && place.unit != told.unit {
            self.live().missed = true;
            return self.say(OTHER_UNIT);
        }
        if told.ability == LockAbility::Curve && !told.plain && self.live().curve_lost() {
            return self.say(NO_CURVE);
        }
        if self.make_work(unit.as_ref(), place).await {
            self.live().hear(*unit.watch().borrow());
            self.agree().await;
            return self.publish();
        }
        self.live().missed = true;
        self.say(NO_ANSWER);
    }

    /// Tells the unit once to work, and whether it says after that that it does. Without
    /// a saved curve it gets a plain one.
    async fn make_work(&self, unit: &dyn LockUnit, place: LockPlace) -> bool {
        let (before, ability) = {
            let told = *unit.watch().borrow();
            (told.word, told.ability)
        };
        let curve = {
            let mut live = self.live();
            live.stale = Some(before);
            live.own_curve(place)
        };
        // From here on the pedal may work, also when nobody hears of it any more: only a new
        // word makes the lock certain again.
        let doubt = |kept: &mut Kept| {
            if let Some(held) = &mut kept.held {
                held.confirmed = false;
            }
        };
        if self.save(doubt).await.is_err() {
            doubt(&mut self.live().kept);
        }
        self.publish();
        let sent = timeout(ORDER, unit.unlock(place, curve.as_ref())).await;
        if let Ok(Err(error)) = &sent {
            tracing::info!(kind = error.kind(), "the pedal unit was not reached");
        }
        let works = matches!(sent, Ok(Ok(())))
            && said(unit, (place.unit, UnitLock::Enabled), before, ANSWER).await
                == UnitLock::Enabled;
        if works && curve.is_none() && ability == LockAbility::Curve {
            tracing::warn!("the curve of the pedal was lost: it has a plain one now");
            self.live().plain_given = true;
        }
        works
    }

    // ----- following the unit and the card -----

    /// The unit's word replaces what the card says.
    async fn agree(&self) {
        let (held, told) = {
            let live = self.live();
            let rests = live.card_rests.is_some_and(|at| Instant::now() < at);
            if rests || matches!(live.step, LockStep::Locking) {
                return;
            }
            if live.told.lock == UnitLock::Enabled && !live.is_same_unit() {
                return;
            }
            let old = live.stale.is_some_and(|word| live.told.word <= word);
            if live.told.lock == UnitLock::Locked && (old || !live.is_ours()) {
                return;
            }
            (live.kept.held, live.told)
        };
        let new = match told.lock {
            UnitLock::Unknown => return,
            UnitLock::Enabled => None,
            // Another one that is kept locked stays that.
            UnitLock::Locked if held.is_some_and(|h| h.unit.is_some() && h.unit != told.unit) => {
                return;
            }
            UnitLock::Locked => Some(Held {
                unit: told.unit,
                confirmed: true,
            }),
        };
        let change = |kept: &mut Kept| {
            // Something happened since we looked: the next look decides.
            if kept.held != held {
                return;
            }
            if kept.held.is_some() && new.is_none() {
                kept.reset = false;
            }
            kept.held = new;
            // It says so of the very mode that was sent the curve of the lock.
            if let Some(unit) = told.unit
                && new.is_none()
                && kept.zeros.get(&unit) == Some(&told.mode)
            {
                kept.zeros.remove(&unit);
            }
            // The unit that was not reached has told how it stands with it.
            if kept
                .alone
                .is_some_and(|a| a.unit.is_none() || a.unit == told.unit)
            {
                kept.alone = None;
            }
        };
        let _ = self.save(change).await;
    }

    async fn follow(&self) {
        let mut tick = tokio::time::interval(LOOK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut rx: Option<watch::Receiver<LockUnitState>> = None;
        loop {
            let news = async {
                match &mut rx {
                    Some(rx) => rx.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            let there = tokio::select! {
                _ = tick.tick() => true,
                there = news => there,
            };
            if !there {
                rx = None;
                self.live().told = LockUnitState::default();
            } else if rx.is_none() {
                rx = self.unit.get().map(|unit| unit.watch());
            }
            if let Some(rx) = &mut rx {
                let told = *rx.borrow_and_update();
                self.live().hear(told);
            }
            self.agree().await;
            self.note_served().await;
            self.publish();
        }
    }

    /// The way back for a forgotten PIN: a file that only somebody with the card or the
    /// console can put there. It counts once.
    async fn follow_card(&self) {
        loop {
            let path = self.reset.clone();
            let found = tokio::task::spawn_blocking(move || reset_file(&path)).await;
            if let Ok(Some(mark)) = found
                && self.live().kept.reset_file.as_ref() != Some(&mark)
            {
                let forget = |kept: &mut Kept| {
                    (kept.pin, kept.wrong, kept.held) = (None, 0, None);
                    (kept.lost, kept.alone) = (false, None);
                    (kept.reset, kept.reset_file) = (true, Some(mark));
                };
                if self.save(forget).await.is_ok() {
                    tracing::warn!("the PIN of the pedal was reset with a file on the card");
                    self.live().wait = None;
                    self.agree().await;
                    self.publish();
                }
            }
            tokio::time::sleep(LOOK_AT_CARD).await;
        }
    }

    /// Follows the unit until shutdown.
    pub async fn run(self: Arc<Self>, mut stop: Shutdown) {
        tokio::select! {
            () = stop.wait() => {}
            _ = async {
                tokio::join!(
                    self.follow(),
                    self.unlock_when_asked(),
                    self.follow_card(),
                    self.mend_trials()
                )
            } => {}
        }
    }
}

/// What this unit says as soon as it says `wanted`, or after `time`. Only a word after
/// the one with the number `before` counts: without one it is not known.
async fn said(
    unit: &dyn LockUnit,
    (id, wanted): (Option<u32>, UnitLock),
    before: u64,
    time: Duration,
) -> UnitLock {
    let mut rx = unit.watch();
    let new = |now: &LockUnitState| now.word > before && (id.is_none() || now.unit == id);
    let _ = timeout(time, rx.wait_for(|now| new(now) && now.lock == wanted)).await;
    let now = *rx.borrow();
    if new(&now) {
        now.lock
    } else {
        UnitLock::Unknown
    }
}

/// The present curve, unless it is the lock itself.
async fn read_curve(unit: &dyn LockUnit, place: LockPlace) -> ServiceResult<PedalCurve> {
    let read = timeout(ORDER, unit.read_curve(place)).await;
    let curve = read.unwrap_or_else(|_| Err(ServiceError::timeout("The unit was too slow")))?;
    if curve.gives_nothing || curve.bytes.is_empty() {
        return Err(ServiceError::unavailable(
            "The unit did not tell a curve that gives throttle",
        ));
    }
    Ok(curve)
}
