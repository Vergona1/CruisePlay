//! The unit as the pedal lock sees it: [`LockUnit`] for [`Pedal`].
//!
//! The rules of the lock (PIN, Park, waits) are in `carlinkd/src/lock/`. Here is only what
//! the connection has to keep:
//!
//! * How a unit is locked is an open place of the wire format ([`crate::wire::AntiTheft`],
//!   [`crate::wire::Curves`]). Without one the ability is "not known", and nothing is sent.
//! * An order of the lock goes out within [`crate::keeper::BEGIN`] over the connection of
//!   that moment, or not at all. The permission is asked directly before, by the radio.
//! * After each write the unit is asked whether it is locked. Only its answer changes what
//!   [`LockUnit::watch`] says, and that is unknown again when the connection ends.
//! * When the caller goes away nothing goes out any more. What may lie in the radio still is
//!   taken back by ending the connection.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::{
    LockAbility, LockPlace, LockUnit, LockUnitState, MayWrite, PedalCurve, ServiceError,
    ServiceResult, UnitLock,
};
use tokio::sync::{oneshot, watch};
use tokio::time::timeout;

use crate::keeper::LockWish;
use crate::service::{Pedal, Request, STOPPED};
use crate::units::Units;
use crate::wire::{Curves, Packet, Wire, lock_ability};

/// So long one unlocking waits for a connection before it says that there is none. The
/// caller is still there then; it is a new order and not one that lay around.
const REACH: Duration = Duration::from_secs(4);

const NO_LOCK: &str = "it is not known how this pedal unit could be locked";
const NO_CURVES: &str = "this unit has no curves";
const NO_FIT: &str = "this curve does not fit the pedal unit";
const NO_MODE: &str = "it is not known which mode of the pedal unit this is for";
pub(crate) const OTHER_UNIT: &str = "another pedal unit is in use, and nothing was sent";

/// One wish of the lock on its way to the unit.
pub(crate) struct LockOrder {
    /// The only unit that it is for.
    pub(crate) unit: Option<u32>,
    pub(crate) wish: LockWish,
    pub(crate) packet: Packet,
    /// `None` for a question.
    pub(crate) may: Option<MayWrite>,
    pub(crate) reply: oneshot::Sender<ServiceResult<Option<PedalCurve>>>,
}

/// Whether the lock is a curve that belongs to a mode.
pub(crate) fn is_by_mode(wire: &dyn Wire) -> bool {
    lock_ability(wire) == LockAbility::Curve && wire.curves().is_some_and(|c| c.by_mode())
}

/// What is known of the unit in use before it tells anything.
pub(crate) fn state_of(wire: Option<&dyn Wire>, units: &Units) -> LockUnitState {
    // Without a unit there is nothing that could be locked.
    let wire = wire.filter(|_| units.in_use().is_some());
    let ability = wire.map_or(LockAbility::Unknown, lock_ability);
    let curves = wire.and_then(|wire| wire.curves());
    LockUnitState {
        unit: None,
        ability,
        lock: UnitLock::Unknown,
        word: 0,
        plain: ability == LockAbility::Curve && curves.is_some_and(|c| c.plain().is_some()),
        by_mode: wire.is_some_and(is_by_mode),
        mode: None,
        made_up: wire.is_some_and(|wire| wire.is_made_up()),
    }
}

impl Pedal {
    fn wire(&self) -> ServiceResult<&dyn Wire> {
        let wire = self.wire.as_deref();
        wire.ok_or_else(|| ServiceError::unavailable(crate::keeper::NOT_SET_UP))
    }

    /// How it can be locked, without what cannot be asked for.
    fn ability(&self) -> ServiceResult<LockAbility> {
        Ok(lock_ability(self.wire()?))
    }

    /// The curves of the unit, if `place` says which of them.
    fn curves(&self, place: LockPlace) -> ServiceResult<&dyn Curves> {
        let curves = self.wire()?.curves();
        let curves = curves.ok_or_else(|| ServiceError::not_supported(NO_CURVES))?;
        if curves.by_mode() != place.mode.is_some() {
            return Err(ServiceError::unavailable(NO_MODE));
        }
        Ok(curves)
    }

    async fn order(
        &self,
        unit: Option<u32>,
        wish: LockWish,
        packet: Packet,
        may: Option<&MayWrite>,
    ) -> ServiceResult<Option<PedalCurve>> {
        if !packet.answered {
            return Err(ServiceError::not_supported(NO_LOCK));
        }
        // It ends with this future: after that the radio gets a "no".
        let here = Arc::new(());
        let alive = Arc::downgrade(&here);
        let why = Arc::new(Mutex::new(None));
        let gate = may.map(|may| {
            let (may, why) = (may.clone(), why.clone());
            MayWrite::new(move || {
                if alive.upgrade().is_none() {
                    return Err(ServiceError::timeout("nobody waits for it any more"));
                }
                may.now().inspect_err(|error| {
                    *why.lock().unwrap_or_else(PoisonError::into_inner) = Some(error.clone());
                })
            })
        });
        let stopped = || ServiceError::unavailable(STOPPED);
        let (reply, answer) = oneshot::channel();
        let order = LockOrder {
            unit,
            wish,
            packet,
            may: gate,
            reply,
        };
        let sent = self.requests.send(Request::Lock(order)).await;
        sent.map_err(|_| stopped())?;
        let done = answer.await.map_err(|_| stopped())?;
        let refused = why.lock().unwrap_or_else(PoisonError::into_inner).take();
        match (done, refused) {
            // What the owner can do about it says more than "not taken".
            (Err(_), Some(why)) => Err(why),
            (done, _) => done,
        }
    }

    async fn put(&self, place: LockPlace, curve: &PedalCurve, may: &MayWrite) -> ServiceResult<()> {
        let packet = self.curves(place)?.write(place.mode, curve);
        let packet = packet.ok_or_else(|| ServiceError::invalid(NO_FIT))?;
        self.order(place.unit, LockWish::Write, packet, Some(may))
            .await?;
        Ok(())
    }

    async fn let_work(&self, place: LockPlace, curve: Option<&PedalCurve>) -> ServiceResult<()> {
        // In any gear and at any time, as long as somebody waits for it.
        let may = MayWrite::new(|| Ok(()));
        match self.ability()? {
            LockAbility::AntiTheft => self.bar(place.unit, false, &may).await,
            LockAbility::Curve => {
                let plain = || self.wire.as_ref()?.curves()?.plain();
                let curve = curve.cloned().or_else(plain);
                let curve = curve.filter(|curve| !curve.gives_nothing);
                let curve = curve.ok_or_else(|| {
                    ServiceError::invalid("there is no curve to go back to for this unit")
                })?;
                self.put(place, &curve, &may).await
            }
            LockAbility::None | LockAbility::Unknown => Err(ServiceError::not_supported(NO_LOCK)),
        }
    }

    async fn bar(&self, unit: Option<u32>, locked: bool, may: &MayWrite) -> ServiceResult<()> {
        let bar = self.wire()?.anti_theft();
        let bar = bar.ok_or_else(|| ServiceError::not_supported(NO_LOCK))?;
        let packet = bar.set(locked);
        self.order(unit, LockWish::Write, packet, Some(may)).await?;
        Ok(())
    }
}

#[async_trait]
impl LockUnit for Pedal {
    fn watch(&self) -> watch::Receiver<LockUnitState> {
        self.lock.clone()
    }

    async fn keep(&self) -> ServiceResult<()> {
        self.request(Request::Keep).await
    }

    async fn lock(&self, place: LockPlace, may: &MayWrite) -> ServiceResult<()> {
        match self.ability()? {
            LockAbility::AntiTheft => self.bar(place.unit, true, may).await,
            LockAbility::Curve => {
                let nothing = self.wire()?.curves().map(|curves| curves.nothing());
                let nothing = nothing.filter(|curve| curve.gives_nothing);
                let nothing = nothing.ok_or_else(|| ServiceError::not_supported(NO_LOCK))?;
                self.put(place, &nothing, may).await
            }
            LockAbility::None | LockAbility::Unknown => Err(ServiceError::not_supported(NO_LOCK)),
        }
    }

    async fn unlock(&self, place: LockPlace, curve: Option<&PedalCurve>) -> ServiceResult<()> {
        let done = self.let_work(place, curve).await;
        let mut state = self.lock.clone();
        if done.is_ok() || state.borrow().unit.is_some() {
            return done;
        }
        // That has begun a search.
        let there = state.wait_for(|state| state.unit.is_some());
        if !matches!(timeout(REACH, there).await, Ok(Ok(_))) {
            return done;
        }
        self.let_work(place, curve).await
    }

    async fn read_curve(&self, place: LockPlace) -> ServiceResult<PedalCurve> {
        let packet = self.curves(place)?.read(place.mode);
        let wish = LockWish::Read(place.mode);
        let curve = self.order(place.unit, wish, packet, None).await?;
        curve.ok_or_else(|| ServiceError::backend("the pedal unit did not tell its curve"))
    }

    async fn write_curve(
        &self,
        place: LockPlace,
        curve: &PedalCurve,
        may: &MayWrite,
    ) -> ServiceResult<()> {
        if curve.gives_nothing {
            return Err(ServiceError::invalid("this curve gives no throttle"));
        }
        self.put(place, curve, may).await
    }

    fn softer(&self, curve: &PedalCurve) -> Option<PedalCurve> {
        self.wire.as_ref()?.curves()?.softer(curve)
    }
}
