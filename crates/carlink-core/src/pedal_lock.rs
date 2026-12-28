//! The pedal lock: the throttle controller at the gas pedal gives nothing until the owner
//! types his PIN.
//!
//! The lock lives **in the unit**, so it also holds when the Pi is gone. Whether the
//! pedal is off is only known from the unit: nothing here may say so without its word.
//! [`LockUnit`] is what the unit has to offer; whoever speaks its language fills it in.
//! The rules (PIN, waits, Park) are in `carlinkd/src/lock/`.
//!
//! The PIN goes one way, from the keypad to the daemon. No state, error or log can say it.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::error::{ServiceError, ServiceResult};
use crate::pedal::PedalMode;

/// How this unit can be locked, if at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockAbility {
    /// It has a theft protection of its own.
    AntiTheft,
    /// It takes curves: one that stays at zero gives no throttle.
    Curve,
    /// It has neither.
    None,
    /// Nobody has found out yet. Counts as "no".
    #[default]
    Unknown,
}

/// What the unit itself says about its lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitLock {
    /// The pedal gives nothing.
    Locked,
    /// The pedal works.
    Enabled,
    /// It has not said it on this connection, or there is none.
    #[default]
    Unknown,
}

/// The unit in use, as far as it has told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LockUnitState {
    /// Our number of the unit, not one of its own. `None` without a unit.
    pub unit: Option<u32>,
    /// How it can be locked.
    pub ability: LockAbility,
    /// Its own word. An implementation goes back to [`UnitLock::Unknown`] when the
    /// connection ends, and never guesses it from what was sent.
    pub lock: UnitLock,
    /// Grows by one each time the unit tells its lock, also when it tells the same again,
    /// and never goes back, not with a new connection either. Only so can a word that came
    /// after a write be told from the one before it: an implementation asks the unit for
    /// its state after each write.
    pub word: u64,
    /// With [`LockAbility::Curve`]: [`LockUnit::unlock`] works without a saved curve too.
    /// Without this such a unit is never locked.
    pub plain: bool,
    /// With [`LockAbility::Curve`]: each mode has a curve of its own. The one that locks then
    /// stays behind in its mode when the button on the unit goes to the next one.
    pub by_mode: bool,
    /// The mode that is on, only with [`Self::by_mode`] and once the unit has told it.
    pub mode: Option<PedalMode>,
    /// It is the made-up one of the tests and the simulator.
    pub made_up: bool,
}

/// Which unit an order of the lock is for, and which of its curves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LockPlace {
    /// Our number of the unit. It is never sent to another one. `None` only when nobody
    /// knows which one was locked: then it is the one that is there.
    pub unit: Option<u32>,
    /// The mode that the curve belongs to, with [`LockUnitState::by_mode`].
    pub mode: Option<PedalMode>,
}

/// How the unit answers to the pedal, in its own bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedalCurve {
    /// As the unit gave them.
    pub bytes: Vec<u8>,
    /// It stays at zero: this is the lock itself, never something to go back to.
    #[serde(default)]
    pub gives_nothing: bool,
}

/// The permission for one write that changes what the pedal does. It has to be asked
/// **directly before** the bytes go out, after every wait for a connection, and it runs
/// out: so a wish is never sent late, or after the gear has left Park.
#[derive(Clone)]
pub struct MayWrite {
    check: Arc<dyn Fn() -> ServiceResult<()> + Send + Sync>,
    /// Held while it is asked, so that [`Self::was_given`] never says "no" too early.
    given: Arc<Mutex<bool>>,
}

impl MayWrite {
    /// One that `check` decides about each time.
    pub fn new(check: impl Fn() -> ServiceResult<()> + Send + Sync + 'static) -> Self {
        Self {
            check: Arc::new(check),
            given: Arc::default(),
        }
    }

    /// Whether the write may go out at this very moment.
    pub fn now(&self) -> ServiceResult<()> {
        let mut given = self.given.lock().unwrap_or_else(PoisonError::into_inner);
        (self.check)()?;
        *given = true;
        Ok(())
    }

    /// The same permission, and only as long as `also` allows it too. Asking it also counts
    /// for [`Self::was_given`] of this one.
    pub fn and(&self, also: impl Fn() -> ServiceResult<()> + Send + Sync + 'static) -> Self {
        let first = self.clone();
        Self::new(move || {
            also()?;
            first.now()
        })
    }

    /// Whether it was given at some time. While it was not, nothing has gone out.
    pub fn was_given(&self) -> bool {
        *self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The very same one, not one that would answer the same.
impl PartialEq for MayWrite {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.given, &other.given)
    }
}

impl Eq for MayWrite {}

impl fmt::Debug for MayWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MayWrite")
            .field("was_given", &self.was_given())
            .finish_non_exhaustive()
    }
}

/// What the lock wants from whoever holds the connection to the unit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LockHold {
    /// CruisePlay is shut: no other wish is taken, and the locked unit is searched for by
    /// itself, also beside the music of the phone. Else the right PIN could not unlock it.
    pub shut: bool,
    /// The lock is at work. No other wish may come between.
    pub busy: bool,
    /// The PIN was right and somebody waits: nothing goes before the search.
    pub urgent: bool,
    /// The units that are locked, or may be. They cannot be removed. The one that keeps
    /// CruisePlay shut comes first.
    pub locked: Vec<u32>,
    /// The units that may still have a curve of ours: that of a trial, or that of the lock.
    pub trials: Vec<u32>,
    /// The modes that may still have the curve of the lock. No wish leads there: the pedal
    /// would give nothing. Without a mode it is the only curve of that unit.
    pub zeros: Vec<(u32, Option<PedalMode>)>,
    /// The highest number that something is kept for. A new unit gets a higher one, so that
    /// it is never taken for one from before.
    pub last: u32,
}

impl LockHold {
    /// Whether another wish for the unit is refused, and with which words.
    pub fn check(&self) -> ServiceResult<()> {
        if self.shut {
            return Err(ServiceError::denied(SHUT));
        }
        if self.busy {
            return Err(ServiceError::denied(
                "the pedal lock is at work; try again in a moment",
            ));
        }
        Ok(())
    }

    /// Whether this unit may be told to go to this mode.
    pub fn may_go(&self, unit: Option<u32>, mode: PedalMode) -> ServiceResult<()> {
        let is_zero = |(of, at): &(u32, Option<PedalMode>)| {
            Some(*of) == unit && at.is_none_or(|at| at == mode)
        };
        if self.zeros.iter().any(is_zero) {
            return Err(ServiceError::denied(
                "this mode still gives no throttle; it gets its own curve back first",
            ));
        }
        Ok(())
    }

    /// Whether this unit may be taken out of the list.
    pub fn may_remove(&self, unit: u32, with_trial: bool) -> ServiceResult<()> {
        if self.locked.contains(&unit) {
            return Err(ServiceError::denied(
                "this pedal unit is locked, or may be; unlock it before you remove it",
            ));
        }
        if self.trials.contains(&unit) && !with_trial {
            return Err(ServiceError::denied(
                "this pedal unit may still have the curve of a trial or of the lock; put its own \
                 one back first",
            ));
        }
        Ok(())
    }
}

/// A unit that can perhaps be locked. `Ok` means that the unit has got the message, not
/// that it obeys: that is told by [`LockUnit::watch`] alone. A dropped future must not
/// send anything any more. Nothing here may get around a licence of the maker: what the
/// unit does not allow is an ability it does not have.
#[async_trait]
pub trait LockUnit: Send + Sync {
    /// What is known of the unit in use, with every change.
    fn watch(&self) -> watch::Receiver<LockUnitState>;

    /// Has everything on the card that it takes to find the unit in use again after a power
    /// cut. An error: it is not there, and the unit must not be locked.
    async fn keep(&self) -> ServiceResult<()>;

    /// Tells the unit to give no throttle. Asks `may` directly before each write.
    async fn lock(&self, place: LockPlace, may: &MayWrite) -> ServiceResult<()>;

    /// Tells it to work again. `curve` is the one to go back to with
    /// [`LockAbility::Curve`]. When that one is lost, `None` gives a plain curve or the
    /// unit's own normal mode, if it has one ([`LockUnitState::plain`]).
    async fn unlock(&self, place: LockPlace, curve: Option<&PedalCurve>) -> ServiceResult<()>;

    /// The present curve, read from the unit and not from memory.
    async fn read_curve(&self, _place: LockPlace) -> ServiceResult<PedalCurve> {
        Err(ServiceError::not_supported("this unit has no curves"))
    }

    /// Writes a curve that gives throttle. Asks `may` directly before each write.
    async fn write_curve(
        &self,
        _place: LockPlace,
        _curve: &PedalCurve,
        _may: &MayWrite,
    ) -> ServiceResult<()> {
        Err(ServiceError::not_supported("this unit has no curves"))
    }

    /// A harmless other curve, a little softer than `curve`, to try out that `curve` can be
    /// put back.
    fn softer(&self, _curve: &PedalCurve) -> Option<PedalCurve> {
        None
    }
}

/// The digits typed on the keypad. They have no way into a log: `Debug` hides them, and
/// their memory is wiped.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PedalPin(String);

impl PedalPin {
    /// Fewest digits.
    pub const MIN: usize = 4;
    /// Most digits.
    pub const MAX: usize = 8;

    /// Takes over what was typed.
    pub fn new(typed: impl Into<String>) -> Self {
        Self(typed.into())
    }

    /// Whether it is 4 to 8 digits.
    pub fn is_possible(&self) -> bool {
        (Self::MIN..=Self::MAX).contains(&self.0.len())
            && self.0.bytes().all(|b| b.is_ascii_digit())
    }

    /// The digits. Only for the check in the daemon.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PedalPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PedalPin([REDACTED])")
    }
}

impl Drop for PedalPin {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        // Keep the optimiser from dropping the fill of a buffer about to be freed.
        std::hint::black_box(&bytes);
    }
}

/// What the screen may ask for. While CruisePlay is shut only [`Self::Disarm`],
/// [`Self::StopTrying`] and [`Self::OpenAlone`] are heard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PedalLockCommand {
    /// Set the first PIN, or another one.
    SetPin {
        /// The new one ...
        pin: PedalPin,
        /// ... and once more.
        again: PedalPin,
        /// The one that counts until now, if there is one.
        #[serde(default)]
        old: Option<PedalPin>,
    },
    /// Go without a PIN. The pedal can then not be locked.
    RemovePin {
        /// The one that counts until now.
        old: PedalPin,
    },
    /// The button was held down to its end. Only after this the PIN locks anything.
    BeginArm,
    /// Leave that page again.
    CancelArm,
    /// Lock the pedal.
    Arm {
        /// The PIN.
        pin: PedalPin,
    },
    /// Let the pedal work again.
    Disarm {
        /// `None` only after the PIN was reset with the card
        /// ([`PedalLockStatus::reset_by_card`]).
        #[serde(default)]
        pin: Option<PedalPin>,
    },
    /// The page is left: the unit is not tried any more.
    StopTrying,
    /// The PIN was right, but the locked unit is not here: open CruisePlay without it.
    /// Only with [`PedalLockStatus::can_open_alone`].
    OpenAlone,
    /// Only with [`LockAbility::Curve`]: try out, in Park, that the present curve can be
    /// put back. The lock wants this once for each unit.
    ProveCurve,
    /// Put the own curve back: after a trial that broke off, in Park, and into a mode that
    /// still has the curve of the lock ([`LockNote::NoThrottle`]), in any gear.
    RestoreCurve,
}

/// What is going on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockStep {
    /// Nothing.
    #[default]
    Idle,
    /// The PIN is checked.
    Checking,
    /// The unit was told to lock.
    Locking,
    /// The unit is told to work again, until it says so.
    Unlocking,
    /// A curve is tried out.
    Proving,
    /// The own curve is put back after a trial that broke off, or after the lock.
    Restoring,
}

/// Something that the owner has to know while CruisePlay is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockNote {
    /// The unit says that it is locked, and it was not CruisePlay: it has no PIN.
    LockedElsewhere,
    /// CruisePlay was opened without the unit that it had locked.
    OpenedAlone,
    /// A trial broke off, and its softer curve may still be in the unit.
    TrialCurve,
    /// The saved curve was lost, so the unit got a plain one.
    PlainCurve,
    /// The lock was left with the button on the unit, which went to another mode. The one
    /// from before still gives nothing.
    NoThrottle,
}

impl LockNote {
    /// As a sentence for the screen.
    pub fn words(self) -> &'static str {
        match self {
            Self::LockedElsewhere => {
                "The pedal unit says that the pedal is disabled. CruisePlay did not do that"
            }
            Self::OpenedAlone => "The locked pedal unit was not reached. The pedal may be disabled",
            Self::TrialCurve => {
                "The pedal may still have the curve of the trial. Put its own one back"
            }
            Self::PlainCurve => {
                "The saved curve was lost. The pedal has a plain one: choose yours again"
            }
            Self::NoThrottle => {
                "One mode of the pedal unit still gives no throttle. Put its own curve back"
            }
        }
    }
}

/// All that the screen gets to know. It holds nothing personal: it is shown to whoever
/// stands in front of it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PedalLockStatus {
    /// The lock page covers everything, and the daemon takes no other command.
    pub shut: bool,
    /// How the unit can be locked.
    pub ability: LockAbility,
    /// What the unit says at this moment. Only this may be shown as the state of the pedal.
    pub unit: UnitLock,
    /// While it says nothing: whether it had confirmed the lock. `false` with
    /// [`Self::shut`] is "the pedal may be off".
    pub confirmed: bool,
    /// The unit is the made-up one of the simulator.
    pub made_up: bool,
    /// A PIN is set.
    pub has_pin: bool,
    /// The PIN was reset with the card: [`PedalLockCommand::Disarm`] needs none.
    pub reset_by_card: bool,
    /// What is going on.
    pub step: LockStep,
    /// Wrong tries that are left before the first wait.
    pub tries_left: u32,
    /// Seconds until the PIN can be typed again ...
    pub wait_s: Option<u32>,
    /// ... and how long this wait is in all, for the ring.
    pub wait_of_s: Option<u32>,
    /// The button was held, and the PIN is waited for.
    pub arming: bool,
    /// Why it cannot be locked now, as a sentence. `None`: it can.
    pub cannot_arm: Option<String>,
    /// With [`LockAbility::Curve`]: it was tried out that the curve can be put back.
    pub curve_proven: bool,
    /// While it is shut: the curve to go back to is lost. The pedal gets a plain one.
    pub curve_lost: bool,
    /// The PIN was right and the locked unit is not here: [`PedalLockCommand::OpenAlone`]
    /// is heard.
    pub can_open_alone: bool,
    /// Why the last wish failed, as a sentence for the screen.
    pub trouble: Option<String>,
    /// What the owner has to know while it is open.
    pub note: Option<LockNote>,
    /// See [`LockHold::locked`].
    pub locked_units: Vec<u32>,
    /// See [`LockHold::trials`].
    pub trials: Vec<u32>,
}

impl PedalLockStatus {
    /// [`Self::trouble`] after a PIN that was not the right one.
    pub const WRONG_PIN: &str = "Wrong PIN";
}

/// Said to everybody who wants something while it is shut.
const SHUT: &str = "CruisePlay is locked";

/// Whether CruisePlay is shut for people. Everything that takes a wish asks it.
#[derive(Debug, Clone)]
pub struct Shut(watch::Receiver<bool>);

impl Default for Shut {
    /// Never shut.
    fn default() -> Self {
        Self::new(false).1
    }
}

impl Shut {
    /// A new one and the switch for it.
    pub fn new(shut: bool) -> (watch::Sender<bool>, Self) {
        let (tx, rx) = watch::channel(shut);
        (tx, Self(rx))
    }

    /// Whether it is shut now.
    pub fn is_shut(&self) -> bool {
        *self.0.borrow()
    }

    /// An error while it is shut.
    pub fn check(&self) -> ServiceResult<()> {
        if self.is_shut() {
            return Err(ServiceError::denied(SHUT));
        }
        Ok(())
    }

    /// Resolves when it is `shut`, at once when it is already. Safe to cancel.
    pub async fn until(&self, shut: bool) {
        let mut rx = self.0.clone();
        let seen = rx.wait_for(|now| *now == shut).await.is_ok();
        if !seen {
            // The switch is gone: it stays as it is.
            std::future::pending::<()>().await;
        }
    }

    /// Does `work` while it is open. When it is shut in the middle, `work` is dropped, so
    /// that its answer cannot come late.
    pub async fn open_for<T>(
        &self,
        work: impl Future<Output = ServiceResult<T>>,
    ) -> ServiceResult<T> {
        tokio::select! {
            biased;
            () = self.until(true) => Err(ServiceError::denied(SHUT)),
            done = work => done,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_four_to_eight_digits_and_never_printed() {
        for good in ["0000", "12345678"] {
            assert!(PedalPin::new(good).is_possible());
        }
        for bad in ["", "123", "123456789", "12a4", "12 4", "١٢٣٤"] {
            assert!(!PedalPin::new(bad).is_possible(), "{bad}");
        }
        let command = PedalLockCommand::SetPin {
            pin: PedalPin::new("4711"),
            again: PedalPin::new("4711"),
            old: Some(PedalPin::new("0815")),
        };
        let shown = format!("{command:?}");
        assert!(!shown.contains("4711") && !shown.contains("0815"));
    }

    #[test]
    fn the_permission_remembers_that_it_was_given() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let open = Arc::new(AtomicBool::new(false));
        let look = open.clone();
        let may = MayWrite::new(move || {
            let open = look.load(Ordering::SeqCst);
            open.then_some(()).ok_or(ServiceError::denied("no"))
        });
        assert!(may.now().is_err() && !may.was_given());
        open.store(true, Ordering::SeqCst);
        assert!(may.now().is_ok() && may.was_given());
    }

    #[test]
    fn a_permission_with_a_second_condition_wants_both() {
        let may = MayWrite::new(|| Ok(()));
        let no = may.and(|| Err(ServiceError::timeout("late")));
        assert!(no.now().is_err() && !may.was_given(), "nothing went out");
        assert!(may.and(|| Ok(())).now().is_ok() && may.was_given());
        assert!(may == may.clone() && may != no);
    }

    #[test]
    fn a_locked_unit_stays_in_the_list_and_an_open_trial_is_said() {
        let mut hold = LockHold::default();
        assert!(hold.check().is_ok() && hold.may_remove(1, false).is_ok());
        hold.busy = true;
        assert!(hold.check().is_err());
        (hold.locked, hold.trials) = (vec![1], vec![1, 2]);
        assert!(hold.may_remove(1, true).is_err());
        assert!(hold.may_remove(2, false).is_err());
        assert!(hold.may_remove(2, true).is_ok() && hold.may_remove(3, false).is_ok());
    }

    #[test]
    fn no_wish_leads_to_a_mode_without_throttle() {
        let hold = LockHold {
            zeros: vec![(1, Some(PedalMode::City)), (3, None)],
            ..LockHold::default()
        };
        assert!(hold.may_go(Some(1), PedalMode::City).is_err());
        assert!(hold.may_go(Some(1), PedalMode::Eco).is_ok());
        assert!(hold.may_go(Some(2), PedalMode::City).is_ok());
        assert!(hold.may_go(Some(3), PedalMode::Eco).is_err());
        assert!(hold.may_go(None, PedalMode::City).is_ok());
    }

    #[tokio::test]
    async fn work_ends_when_it_is_shut_and_does_not_begin_after_that() {
        let (switch, shut) = Shut::new(false);
        assert_eq!(shut.open_for(async { Ok(1) }).await, Ok(1));
        let slow = shut.open_for(std::future::pending::<ServiceResult<()>>());
        let close = async {
            tokio::task::yield_now().await;
            switch.send_replace(true);
        };
        let (slow, ()) = tokio::join!(slow, close);
        assert!(slow.is_err());
        assert!(shut.open_for(async { Ok(1) }).await.is_err());
        switch.send_replace(false);
        shut.until(false).await;
        assert!(shut.check().is_ok());
        assert!(!Shut::default().is_shut());
    }
}
