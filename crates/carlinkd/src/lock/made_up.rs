//! A made-up unit for the simulator and the tests. It is no pedal: it only keeps a few
//! values and answers like something that could be one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::{
    LockAbility, LockPlace, LockUnit, LockUnitState, MayWrite, PedalCurve, ServiceError,
    ServiceResult, UnitLock,
};
use tokio::sync::watch;

pub struct MadeUpUnit {
    state: watch::Sender<LockUnitState>,
    curve: std::sync::Mutex<PedalCurve>,
    /// How long it takes before something goes out, as a connection that comes up.
    delay: Duration,
    /// It gets everything and says nothing about it.
    pub silent: AtomicBool,
    /// It answers nothing at all.
    pub gone: AtomicBool,
    /// It gets everything and does nothing.
    pub stubborn: AtomicBool,
    /// It takes a curve and changes it.
    pub bends: AtomicBool,
    /// What it was told, in order.
    pub told: std::sync::Mutex<Vec<&'static str>>,
}

/// The curve it has at first: throttle in even steps.
fn usual() -> PedalCurve {
    PedalCurve {
        bytes: vec![0, 25, 50, 75, 100],
        gives_nothing: false,
    }
}

impl MadeUpUnit {
    pub fn new(ability: LockAbility, delay: Duration) -> Self {
        Self {
            state: watch::Sender::new(LockUnitState {
                unit: Some(1),
                ability,
                lock: UnitLock::Enabled,
                word: 1,
                plain: ability == LockAbility::Curve,
                by_mode: false,
                mode: None,
                made_up: true,
            }),
            curve: std::sync::Mutex::new(usual()),
            delay,
            silent: AtomicBool::new(false),
            gone: AtomicBool::new(false),
            stubborn: AtomicBool::new(false),
            bends: AtomicBool::new(false),
            told: std::sync::Mutex::default(),
        }
    }

    fn curve(&self) -> std::sync::MutexGuard<'_, PedalCurve> {
        let lock = self.curve.lock();
        lock.unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn note(&self, what: &'static str) {
        let told = self.told.lock();
        told.unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(what);
    }

    /// Changes what it says, as its own button would. It is a new word in any case.
    pub fn say(&self, change: impl FnOnce(&mut LockUnitState)) {
        self.state.send_modify(|state| {
            let word = state.word + 1;
            change(state);
            state.word = word;
        });
    }

    async fn reach(&self) -> ServiceResult<()> {
        tokio::time::sleep(self.delay).await;
        if self.gone.load(Ordering::SeqCst) {
            return Err(ServiceError::unavailable("The unit does not answer"));
        }
        Ok(())
    }

    fn becomes(&self, lock: UnitLock) {
        if self.silent.load(Ordering::SeqCst) {
            return;
        }
        let stays = self.stubborn.load(Ordering::SeqCst);
        self.say(|s| {
            if !stays {
                s.lock = lock;
            }
        });
    }

    fn takes(&self, curve: PedalCurve) {
        let nothing = curve.gives_nothing;
        if !self.stubborn.load(Ordering::SeqCst) {
            *self.curve() = curve;
        }
        self.becomes(if nothing {
            UnitLock::Locked
        } else {
            UnitLock::Enabled
        });
    }
}

#[async_trait]
impl LockUnit for MadeUpUnit {
    fn watch(&self) -> watch::Receiver<LockUnitState> {
        self.state.subscribe()
    }

    async fn keep(&self) -> ServiceResult<()> {
        Ok(())
    }

    async fn lock(&self, _place: LockPlace, may: &MayWrite) -> ServiceResult<()> {
        self.reach().await?;
        may.now()?;
        self.note("lock");
        self.takes(PedalCurve {
            bytes: vec![0; 5],
            gives_nothing: true,
        });
        Ok(())
    }

    async fn unlock(&self, _place: LockPlace, curve: Option<&PedalCurve>) -> ServiceResult<()> {
        self.reach().await?;
        self.note("unlock");
        let state = *self.state.borrow();
        match curve {
            Some(curve) => self.takes(curve.clone()),
            None if state.ability == LockAbility::Curve && !state.plain => {
                return Err(ServiceError::invalid("no curve to go back to"));
            }
            None => self.takes(usual()),
        }
        Ok(())
    }

    async fn read_curve(&self, _place: LockPlace) -> ServiceResult<PedalCurve> {
        self.reach().await?;
        Ok(self.curve().clone())
    }

    async fn write_curve(
        &self,
        _place: LockPlace,
        curve: &PedalCurve,
        may: &MayWrite,
    ) -> ServiceResult<()> {
        self.reach().await?;
        may.now()?;
        self.note("curve");
        let mut curve = curve.clone();
        if self.bends.load(Ordering::SeqCst) {
            curve.bytes.push(1);
        }
        self.takes(curve);
        Ok(())
    }

    fn softer(&self, curve: &PedalCurve) -> Option<PedalCurve> {
        Some(PedalCurve {
            bytes: curve.bytes.iter().map(|b| b - b / 10).collect(),
            gives_nothing: false,
        })
    }
}
