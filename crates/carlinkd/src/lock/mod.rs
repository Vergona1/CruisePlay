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
//! - the unit's word goes before our file, also when its own button was pressed.
//!
//! [`people`] keeps everything else of the daemon shut meanwhile.

mod kept;
pub mod made_up;
pub mod people;
mod pin;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use carlink_core::vehicle::{DataSource, Gear};
use carlink_core::{
    LockAbility, LockStep, LockUnit, LockUnitState, MayWrite, PedalLockCommand, PedalLockStatus,
    PedalPin, ServiceError, ServiceResult, ShellEvent, Shut, Shutdown, Stamp, UnitLock, VehicleBus,
    VehicleState,
};
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, MissedTickBehavior, timeout};

use crate::hub::Hub;
use kept::{Files, Held, Kept, KeptCurve, reset_file};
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
const LOOK_AT_CARD: Duration = Duration::from_secs(10);
/// While the card takes nothing, each wrong try costs at least this.
const NO_CARD: Duration = Duration::from_secs(30);

const NO_PIN: &str = "No PIN is set here. The button on the pedal unit is the way back";
const NO_WORD: &str = "The unit has not confirmed it. The pedal may be off";
const NO_ANSWER: &str =
    "The unit has not confirmed yet. Trying again. The button on it is the other way";
const NOT_YET: &str = "The unit did not confirm. The pedal may still be off: type the PIN again, \
     or use the button on the unit";
const NOT_SAVED: &str = "The Pi could not save that";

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
}

impl Wait {
    fn new(whole: Duration) -> Self {
        Self {
            until: Instant::now() + whole,
            whole,
        }
    }

    /// Seconds that are left, the begun one with them.
    fn left(self) -> Option<u32> {
        let left = self.until.saturating_duration_since(Instant::now());
        let seconds = left.as_millis().div_ceil(1_000) as u32;
        (seconds > 0).then_some(seconds)
    }
}

/// What is known at this moment.
#[derive(Debug, Default)]
struct Live {
    /// As on the card.
    kept: Kept,
    told: LockUnitState,
    step: LockStep,
    wait: Option<Wait>,
    /// When the button had been held to its end.
    asked: Option<Instant>,
    /// When the web page last touched the screen.
    remote: Option<Instant>,
    /// The PIN was right: the unit is told to work until then.
    trying: Option<Instant>,
    trouble: Option<String>,
    /// The card took nothing: no new try before this.
    card_rests: Option<Instant>,
}

impl Live {
    /// The unit that we keep locked is the one that talks.
    fn is_same_unit(&self) -> bool {
        let held = self.kept.held.and_then(|h| h.unit);
        held.is_none() || held == self.told.unit
    }

    /// See [`PedalLockStatus::shut`].
    fn shut(&self) -> bool {
        match self.told.lock {
            UnitLock::Locked => true,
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

    fn curve_proven(&self) -> bool {
        let curve = self.told.unit.and_then(|u| self.kept.curves.get(&u));
        curve.is_some_and(|c| c.proven && !c.open)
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
        if self.told.unit.is_none() || self.told.lock != UnitLock::Enabled {
            return no("The pedal unit has not said that the pedal works now");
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
    files: Files,
    reset: PathBuf,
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
}

impl PedalLock {
    /// Reads the small file and shows what it says, before anything else is shown. Without
    /// a unit ([`PedalLock::attach`]) nothing can be locked.
    pub fn load(hub: Arc<Hub>, vehicle: VehicleBus, folder: &Path) -> Arc<Self> {
        Self::load_as(hub, vehicle, folder, RESET_FILE.into(), pin::measure)
    }

    fn load_as(
        hub: Arc<Hub>,
        vehicle: VehicleBus,
        folder: &Path,
        reset: PathBuf,
        rounds: fn() -> u32,
    ) -> Arc<Self> {
        let files = Files::new(folder);
        let kept = files.read();
        let shut = kept.held.is_some();
        if shut {
            tracing::info!("the pedal is locked as far as we know: CruisePlay stays shut");
        }
        let live = Live {
            // Nobody knows how long the power was away: the wait begins again.
            wait: wait_after(kept.wrong).map(Wait::new),
            kept,
            ..Live::default()
        };
        let (switch, shut) = Shut::new(shut);
        let lock = Arc::new(Self {
            hub,
            vehicle,
            files,
            reset,
            rounds,
            unit: OnceLock::new(),
            live: Mutex::new(live),
            one: tokio::sync::Mutex::default(),
            card: tokio::sync::Mutex::default(),
            tries: Notify::new(),
            switch,
            shut,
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
            trouble: live.trouble.clone(),
        }
    }

    /// Tells everybody. The page is there before the rest is shut, and goes after it is
    /// open again.
    fn publish(&self) {
        let live = &mut *self.live();
        let shut = live.shut();
        let was = self.shut.is_shut();
        if was && !shut {
            tracing::info!("the pedal works again: CruisePlay is open");
            (live.trying, live.trouble) = (None, None);
        }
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
        let _turn = self.card.lock().await;
        let old = self.live().kept.clone();
        let mut new = old.clone();
        change(&mut new);
        if new == old {
            return Ok(());
        }
        let files = self.files.clone();
        let written = tokio::task::spawn_blocking(move || files.write(&mut new).map(|()| new));
        match written.await {
            Ok(Ok(new)) => {
                let mut live = self.live();
                (live.kept, live.card_rests) = (new, None);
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
                live.told = told.unwrap_or_default();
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
        if let PedalLockCommand::Disarm { pin } = command {
            return self.disarm(pin).await;
        }
        self.shut.check()?;
        match command {
            PedalLockCommand::SetPin { pin, again, old } => self.set_pin(pin, again, old).await,
            PedalLockCommand::RemovePin { old } => {
                self.verify(&old).await?;
                let gone = |kept: &mut Kept| (kept.pin, kept.wrong) = (None, 0);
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
            PedalLockCommand::Disarm { .. } | PedalLockCommand::StopTrying => Ok(()),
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
            (kept.pin, kept.wrong, kept.reset) = (Some(hash), 0, false);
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
        let count = |kept: &mut Kept| kept.wrong = kept.wrong.saturating_add(1);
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
        let wait = wait_after(live.kept.wrong);
        let least = (!on_card).then_some(NO_CARD);
        live.wait = wait.max(least).map(Wait::new);
        Err(ServiceError::denied("Wrong PIN"))
    }

    // ----- locking -----

    fn unit(&self) -> ServiceResult<&Arc<dyn LockUnit>> {
        let unit = self.unit.get();
        unit.ok_or_else(|| ServiceError::unavailable("There is no connection to the pedal unit"))
    }

    /// For one write: only in P, only for a moment, and not after `over` was called.
    fn may_write(&self) -> (MayWrite, impl FnOnce() + use<>) {
        let (vehicle, until) = (self.vehicle.clone(), Instant::now() + WRITE_WITHIN);
        let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let is_over = over.clone();
        let may = MayWrite::new(move || {
            if is_over.load(std::sync::atomic::Ordering::SeqCst) || Instant::now() >= until {
                return Err(ServiceError::timeout("The pedal unit was too slow"));
            }
            vehicle.read(|v| in_park(v, Stamp::now()))
        });
        let end = move || over.store(true, std::sync::atomic::Ordering::SeqCst);
        (may, end)
    }

    /// Whether it may be locked now. The live state is asked, not the last picture of it.
    fn check_arm(&self) -> ServiceResult<()> {
        let told = *self.unit()?.watch().borrow();
        self.live().told = told;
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
        // That took a moment.
        self.check_arm()?;
        let told = self.live().told;
        if told.ability == LockAbility::Curve {
            self.keep_curve(unit.as_ref(), told.unit).await?;
            self.check_arm()?;
        }
        self.live().step = LockStep::Locking;
        // First on the card: after a cut in the next moment the screen is shut until the
        // unit says that nothing has happened.
        let held = Held {
            unit: told.unit,
            confirmed: false,
        };
        self.save(|kept| kept.held = Some(held)).await?;
        self.publish();
        let (may, over) = self.may_write();
        let sent = timeout(ORDER, unit.lock(&may)).await;
        over();
        let sent = sent.unwrap_or_else(|_| Err(ServiceError::timeout("The unit was too slow")));
        if let Err(error) = &sent
            && !may.was_given()
        {
            // Nothing has gone out.
            self.let_go().await;
            return Err(error.clone());
        }
        let lock = said(unit.as_ref(), UnitLock::Locked, ANSWER).await;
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
            UnitLock::Enabled => {
                self.let_go().await;
                Err(ServiceError::unavailable(
                    "The unit did not lock. It says that the pedal works",
                ))
            }
            // It may be locked: it counts as that, and the page says that it is not known.
            UnitLock::Unknown => Err(ServiceError::unavailable(NO_WORD)),
        }
    }

    /// The pedal is not locked.
    async fn let_go(&self) {
        let done = |kept: &mut Kept| (kept.held, kept.reset) = (None, false);
        let _ = self.save(done).await;
    }

    /// Has the curve of today on the card, both copies, before another one replaces it.
    async fn keep_curve(&self, unit: &dyn LockUnit, id: Option<u32>) -> ServiceResult<()> {
        let id = id.ok_or_else(|| ServiceError::unavailable(NO_WORD))?;
        let curve = read_curve(unit).await?;
        let keep = move |kept: &mut Kept| {
            if let Some(old) = kept.curves.get_mut(&id) {
                old.curve = curve;
            }
        };
        self.save(keep).await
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
                return Err(ServiceError::unavailable(
                    "The pedal unit has not said that the pedal works now",
                ));
            }
            _ => return Err(ServiceError::not_supported("This unit needs no such trial")),
        };
        self.vehicle.read(|v| in_park(v, Stamp::now()))?;
        self.step(LockStep::Proving);
        let unit = unit.as_ref();
        let cut_off = self.live().kept.curves.get(&id).filter(|c| c.open).cloned();
        let own = match cut_off {
            Some(kept) => {
                self.put_back(unit, &kept.curve).await?;
                kept.curve
            }
            None => read_curve(unit).await?,
        };
        let softer = unit.softer(&own).filter(|s| *s != own && !s.gives_nothing);
        let softer = softer.ok_or_else(|| {
            ServiceError::not_supported("The curve of this unit cannot be tried out")
        })?;
        let mark = |proven, open| {
            let kept = KeptCurve {
                curve: own.clone(),
                proven,
                open,
            };
            move |all: &mut Kept| drop(all.curves.insert(id, kept))
        };
        self.save(mark(false, true)).await?;
        let (may, over) = self.may_write();
        let wrote = timeout(ORDER, unit.write_curve(&softer, &may)).await;
        over();
        if !may.was_given() {
            // Nothing has gone out, so there is nothing to put back.
            let _ = self.save(mark(false, false)).await;
            return wrote.unwrap_or_else(|_| Err(ServiceError::timeout("The unit was too slow")));
        }
        let took = read_curve(unit).await.is_ok_and(|now| now == softer);
        // In any gear: it is what the pedal always did, and it was changed a moment ago.
        self.put_back(unit, &own).await?;
        self.save(mark(took, false)).await?;
        if !took {
            return Err(ServiceError::unavailable(
                "The unit did not take the curve as it was sent. It has its own one again",
            ));
        }
        Ok(())
    }

    /// Writes the own curve and reads whether it is there.
    async fn put_back(
        &self,
        unit: &dyn LockUnit,
        own: &carlink_core::PedalCurve,
    ) -> ServiceResult<()> {
        let until = Instant::now() + ORDER;
        let may = MayWrite::new(move || {
            let late = Instant::now() >= until;
            let too_late = ServiceError::timeout("The unit was too slow");
            if late { Err(too_late) } else { Ok(()) }
        });
        let _ = timeout(ORDER, unit.write_curve(own, &may)).await;
        if read_curve(unit).await.is_ok_and(|now| now == *own) {
            return Ok(());
        }
        Err(ServiceError::unavailable(
            "The pedal has not got its own curve back yet. Try this again",
        ))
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
        self.live().trying = Some(Instant::now() + TRY_FOR);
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
                self.say(NOT_YET);
            }
            self.publish();
        }
    }

    async fn unlock_once(&self) {
        let unit = match self.unit() {
            Ok(unit) => unit,
            Err(e) => return self.say(e.message()),
        };
        let told = *unit.watch().borrow();
        let held = self.live().kept.held.and_then(|h| h.unit);
        if held.is_some() && told.unit.is_some() && held != told.unit {
            return self.say("Another pedal unit is connected. The locked one is not here");
        }
        let id = held.or(told.unit);
        let curve = id.and_then(|id| self.live().kept.curves.get(&id).map(|c| c.curve.clone()));
        let sent = timeout(ORDER, unit.unlock(curve.as_ref())).await;
        if let Ok(Err(error)) = &sent {
            tracing::info!(kind = error.kind(), "the pedal unit was not reached");
        }
        if matches!(sent, Ok(Ok(())))
            && said(unit.as_ref(), UnitLock::Enabled, ANSWER).await == UnitLock::Enabled
        {
            self.live().told = *unit.watch().borrow();
            self.agree().await;
            return self.publish();
        }
        self.say(NO_ANSWER);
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
                self.live().told = told;
            }
            self.agree().await;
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
                tokio::join!(self.follow(), self.unlock_when_asked(), self.follow_card())
            } => {}
        }
    }
}

/// What the unit says as soon as it says `wanted`, or after `time`.
async fn said(unit: &dyn LockUnit, wanted: UnitLock, time: Duration) -> UnitLock {
    let mut rx = unit.watch();
    let _ = timeout(time, rx.wait_for(|now| now.lock == wanted)).await;
    rx.borrow().lock
}

/// The present curve, unless it is the lock itself.
async fn read_curve(unit: &dyn LockUnit) -> ServiceResult<carlink_core::PedalCurve> {
    let read = timeout(ORDER, unit.read_curve()).await;
    let curve = read.unwrap_or_else(|_| Err(ServiceError::timeout("The unit was too slow")))?;
    if curve.gives_nothing || curve.bytes.is_empty() {
        return Err(ServiceError::unavailable(
            "The unit did not tell a curve that gives throttle",
        ));
    }
    Ok(curve)
}
