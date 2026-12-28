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
    LockAbility, LockUnit, LockUnitState, MayWrite, PedalCurve, ServiceError, ServiceResult,
    UnitLock,
};
use tokio::sync::{oneshot, watch};
use tokio::time::timeout;

use crate::keeper::LockWish;
use crate::service::{Pedal, Request, STOPPED};
use crate::units::Units;
use crate::wire::{Packet, Wire, lock_ability};

/// So long one unlocking waits for a connection before it says that there is none. The
/// caller is still there then; it is a new order and not one that lay around.
const REACH: Duration = Duration::from_secs(4);

const NO_LOCK: &str = "it is not known how this pedal unit could be locked";
const NO_CURVES: &str = "this unit has no curves";
const NO_FIT: &str = "this curve does not fit the pedal unit";

/// One wish of the lock on its way to the unit.
pub(crate) struct LockOrder {
    pub(crate) wish: LockWish,
    pub(crate) packet: Packet,
    /// `None` for a question.
    pub(crate) may: Option<MayWrite>,
    pub(crate) reply: oneshot::Sender<ServiceResult<Option<PedalCurve>>>,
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

    async fn order(
        &self,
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

    async fn put(&self, curve: &PedalCurve, may: &MayWrite) -> ServiceResult<()> {
        let curves = self.wire()?.curves();
        let curves = curves.ok_or_else(|| ServiceError::not_supported(NO_CURVES))?;
        let packet = curves.write(curve);
        let packet = packet.ok_or_else(|| ServiceError::invalid(NO_FIT))?;
        self.order(LockWish::Write, packet, Some(may)).await?;
        Ok(())
    }

    async fn let_work(&self, curve: Option<&PedalCurve>) -> ServiceResult<()> {
        // In any gear and at any time, as long as somebody waits for it.
        let may = MayWrite::new(|| Ok(()));
        match self.ability()? {
            LockAbility::AntiTheft => self.bar(false, &may).await,
            LockAbility::Curve => {
                let plain = || self.wire.as_ref()?.curves()?.plain();
                let curve = curve.cloned().or_else(plain);
                let curve = curve.filter(|curve| !curve.gives_nothing);
                let curve = curve.ok_or_else(|| {
                    ServiceError::invalid("there is no curve to go back to for this unit")
                })?;
                self.put(&curve, &may).await
            }
            LockAbility::None | LockAbility::Unknown => Err(ServiceError::not_supported(NO_LOCK)),
        }
    }

    async fn bar(&self, locked: bool, may: &MayWrite) -> ServiceResult<()> {
        let bar = self.wire()?.anti_theft();
        let bar = bar.ok_or_else(|| ServiceError::not_supported(NO_LOCK))?;
        let packet = bar.set(locked);
        self.order(LockWish::Write, packet, Some(may)).await?;
        Ok(())
    }
}

#[async_trait]
impl LockUnit for Pedal {
    fn watch(&self) -> watch::Receiver<LockUnitState> {
        self.lock.clone()
    }

    async fn lock(&self, may: &MayWrite) -> ServiceResult<()> {
        match self.ability()? {
            LockAbility::AntiTheft => self.bar(true, may).await,
            LockAbility::Curve => {
                let nothing = self.wire()?.curves().map(|curves| curves.nothing());
                let nothing = nothing.filter(|curve| curve.gives_nothing);
                let nothing = nothing.ok_or_else(|| ServiceError::not_supported(NO_LOCK))?;
                self.put(&nothing, may).await
            }
            LockAbility::None | LockAbility::Unknown => Err(ServiceError::not_supported(NO_LOCK)),
        }
    }

    async fn unlock(&self, curve: Option<&PedalCurve>) -> ServiceResult<()> {
        let done = self.let_work(curve).await;
        let mut state = self.lock.clone();
        if done.is_ok() || state.borrow().unit.is_some() {
            return done;
        }
        // That has begun a search.
        let there = state.wait_for(|state| state.unit.is_some());
        if !matches!(timeout(REACH, there).await, Ok(Ok(_))) {
            return done;
        }
        self.let_work(curve).await
    }

    async fn read_curve(&self) -> ServiceResult<PedalCurve> {
        let curves = self.wire()?.curves();
        let packet = curves.ok_or_else(|| ServiceError::not_supported(NO_CURVES))?;
        let packet = packet.read();
        let curve = self.order(LockWish::Read, packet, None).await?;
        curve.ok_or_else(|| ServiceError::backend("the pedal unit did not tell its curve"))
    }

    async fn write_curve(&self, curve: &PedalCurve, may: &MayWrite) -> ServiceResult<()> {
        if curve.gives_nothing {
            return Err(ServiceError::invalid("this curve gives no throttle"));
        }
        self.put(curve, may).await
    }

    fn softer(&self, curve: &PedalCurve) -> Option<PedalCurve> {
        self.wire.as_ref()?.curves()?.softer(curve)
    }
}
