//! The pedal lock of the demo. There is no unit and no pedal behind it: the status says
//! that it is made up, and the page shows that.

use carlink_core::{
    LockAbility, LockNote, LockStep, PedalLockCommand, PedalLockStatus, PedalPin, UnitLock,
};

/// Wrong tries before the first wait, and that wait, s.
const FREE: u32 = 5;
const WAIT_S: u32 = 30;

/// The unit works, nothing is set up, and the made-up truck stands in P.
pub fn status() -> PedalLockStatus {
    PedalLockStatus {
        ability: LockAbility::AntiTheft,
        unit: UnitLock::Enabled,
        made_up: true,
        tries_left: FREE,
        cannot_arm: Some("Set a PIN first".into()),
        ..PedalLockStatus::default()
    }
}

/// The states of the lock that the tool for pictures and the tests know by a name.
pub(crate) fn special(name: &str) -> Option<PedalLockStatus> {
    let ready = PedalLockStatus {
        has_pin: true,
        cannot_arm: None,
        ..status()
    };
    let shut = PedalLockStatus {
        shut: true,
        unit: UnitLock::Locked,
        confirmed: true,
        // The pages as they are with a real unit.
        made_up: false,
        ..ready.clone()
    };
    let wait = |left, whole| PedalLockStatus {
        tries_left: 0,
        wait_s: Some(left),
        wait_of_s: Some(whole),
        ..shut.clone()
    };
    let unlocks = PedalLockStatus {
        step: LockStep::Unlocking,
        ..shut.clone()
    };
    let cannot = |why: &str, ability| PedalLockStatus {
        ability,
        cannot_arm: Some(why.into()),
        ..ready.clone()
    };
    Some(match name {
        "lock" | "lock-typed" | "lock-alone" => shut,
        "lock-wrong" => PedalLockStatus {
            tries_left: 2,
            trouble: Some(PedalLockStatus::WRONG_PIN.into()),
            ..shut
        },
        "lock-wait" => wait(19, 30),
        "lock-wait-long" => wait(41 * 60, 3_600),
        "lock-unlocks" => unlocks,
        "lock-silent" => PedalLockStatus {
            unit: UnitLock::Unknown,
            trouble: Some(
                "The pedal unit has not confirmed yet. Trying again. You can try the button on it too"
                    .into(),
            ),
            ..unlocks
        },
        "lock-other" | "lock-other-open" => PedalLockStatus {
            unit: UnitLock::Unknown,
            trouble: Some("Another pedal unit is connected. The locked one is not here".into()),
            can_open_alone: name == "lock-other-open",
            ..unlocks
        },
        "lock-curve-lost" => PedalLockStatus {
            curve_lost: true,
            ..shut
        },
        "lock-gave-up" => PedalLockStatus {
            unit: UnitLock::Unknown,
            // It was told to work, and may have done so.
            confirmed: false,
            trouble: Some(
                "The unit did not confirm. Type the PIN again, or try the button on the unit"
                    .into(),
            ),
            ..shut
        },
        "lock-unsure" => PedalLockStatus {
            unit: UnitLock::Unknown,
            confirmed: false,
            ..shut
        },
        "lock-no-pin" => PedalLockStatus {
            has_pin: false,
            ..shut
        },
        "lock-reset" => PedalLockStatus {
            has_pin: false,
            reset_by_card: true,
            ..shut
        },
        "lock-made-up" => PedalLockStatus {
            made_up: true,
            ..shut
        },
        "pedal-lock-new" => status(),
        "pedal-lock" | "pedal-lock-pin" | "pedal-lock-again" | "pedal-lock-arm" => {
            PedalLockStatus {
                arming: name == "pedal-lock-arm",
                ..ready
            }
        }
        "pedal-lock-drives" => cannot(
            "The pedal can only be locked in Park. Move the lever to P",
            LockAbility::AntiTheft,
        ),
        "pedal-lock-curve" | "pedal-lock-trial" => PedalLockStatus {
            step: match name {
                "pedal-lock-trial" => LockStep::Proving,
                _ => LockStep::Idle,
            },
            ..cannot(
                "First try out that the pedal gets its own curve back",
                LockAbility::Curve,
            )
        },
        "pedal-lock-cut" => PedalLockStatus {
            note: Some(LockNote::TrialCurve),
            ..cannot(LockNote::TrialCurve.words(), LockAbility::Curve)
        },
        "pedal-lock-left" => PedalLockStatus {
            note: Some(LockNote::NoThrottle),
            curve_proven: true,
            ..cannot(LockNote::NoThrottle.words(), LockAbility::Curve)
        },
        "pedal-lock-elsewhere" => PedalLockStatus {
            unit: UnitLock::Locked,
            has_pin: false,
            note: Some(LockNote::LockedElsewhere),
            ..cannot("Set a PIN first", LockAbility::AntiTheft)
        },
        "pedal-lock-never" => cannot("This pedal unit cannot be locked", LockAbility::None),
        "pedal-lock-unknown" => PedalLockStatus {
            unit: UnitLock::Unknown,
            ..cannot(
                "It is not known yet whether this pedal unit can be locked",
                LockAbility::Unknown,
            )
        },
        _ => return None,
    })
}

/// What the demo answers with.
#[derive(Debug)]
pub(super) struct Lock {
    pub status: PedalLockStatus,
    pin: Option<PedalPin>,
    /// The first wait, s.
    wait_s: u32,
}

impl Default for Lock {
    fn default() -> Self {
        Self {
            status: status(),
            pin: None,
            wait_s: WAIT_S,
        }
    }
}

impl Lock {
    /// Locked with `pin`, and one try is left before a wait of three seconds: for the film.
    pub(super) fn for_film(pin: PedalPin) -> Self {
        let status = PedalLockStatus {
            tries_left: 1,
            made_up: true,
            ..special("lock").unwrap_or_default()
        };
        Self {
            status,
            pin: Some(pin),
            wait_s: 3,
        }
    }

    /// Whether it is the PIN. A wrong one counts.
    fn is_right(&mut self, pin: &PedalPin) -> bool {
        let status = &mut self.status;
        if status.wait_s.is_some() {
            return false;
        }
        if self.pin.as_ref() == Some(pin) {
            status.tries_left = FREE;
            return true;
        }
        status.trouble = Some(PedalLockStatus::WRONG_PIN.into());
        status.tries_left = status.tries_left.saturating_sub(1);
        if status.tries_left == 0 {
            (status.wait_s, status.wait_of_s) = (Some(self.wait_s), Some(self.wait_s));
        }
        false
    }

    /// Does what the screen asks for. Each state that the screen is told, in order.
    pub(super) fn perform(&mut self, command: PedalLockCommand) -> Vec<PedalLockStatus> {
        if command == PedalLockCommand::StopTrying {
            return Vec::new();
        }
        self.status.trouble = None;
        self.status.step = LockStep::Checking;
        let checks = self.status.clone();
        self.status.step = LockStep::Idle;
        match command {
            PedalLockCommand::SetPin { pin, again, old } => {
                let known = self.pin.is_none() || old.is_some_and(|old| self.is_right(&old));
                if known && pin.is_possible() && pin == again {
                    self.pin = Some(pin);
                }
            }
            PedalLockCommand::RemovePin { old } => {
                if self.is_right(&old) {
                    self.pin = None;
                }
            }
            PedalLockCommand::BeginArm => self.status.arming = self.pin.is_some(),
            PedalLockCommand::CancelArm => self.status.arming = false,
            PedalLockCommand::Arm { pin } => {
                let held = std::mem::take(&mut self.status.arming);
                if held && self.is_right(&pin) {
                    self.status.step = LockStep::Locking;
                }
            }
            PedalLockCommand::Disarm { pin } => {
                if pin.is_some_and(|pin| self.is_right(&pin)) {
                    self.status.step = LockStep::Unlocking;
                }
            }
            PedalLockCommand::StopTrying
            | PedalLockCommand::OpenAlone
            | PedalLockCommand::ProveCurve
            | PedalLockCommand::RestoreCurve => {}
        }
        self.settle();
        vec![checks, self.status.clone()]
    }

    fn settle(&mut self) {
        let status = &mut self.status;
        status.has_pin = self.pin.is_some();
        let why = if !status.has_pin {
            Some("Set a PIN first")
        } else if status.wait_s.is_some() {
            Some("Too many wrong PINs. Wait first")
        } else {
            None
        };
        status.cannot_arm = why.filter(|_| !status.shut).map(str::to_owned);
    }

    /// A second goes by. The state, if that changed it.
    pub(super) fn tick(&mut self) -> Option<PedalLockStatus> {
        let before = self.status.clone();
        let status = &mut self.status;
        match std::mem::take(&mut status.step) {
            LockStep::Locking => {
                (status.shut, status.unit, status.confirmed) = (true, UnitLock::Locked, true);
            }
            LockStep::Unlocking => {
                (status.shut, status.unit, status.confirmed) = (false, UnitLock::Enabled, false);
            }
            other => status.step = other,
        }
        if let Some(left) = status.wait_s {
            status.wait_s = left.checked_sub(1).filter(|left| *left > 0);
            if status.wait_s.is_none() {
                (status.wait_of_s, status.trouble) = (None, None);
            }
        }
        self.settle();
        (self.status != before).then(|| self.status.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_made_up_lock_is_set_locked_and_opened() {
        let pin = || PedalPin::new("0000");
        let mut lock = Lock::default();
        assert!(lock.status.made_up && lock.status.cannot_arm.is_some());
        lock.perform(PedalLockCommand::SetPin {
            pin: pin(),
            again: pin(),
            old: None,
        });
        assert_eq!(lock.status.cannot_arm, None);
        lock.perform(PedalLockCommand::Arm { pin: pin() });
        assert_eq!(lock.status.step, LockStep::Idle, "the button was not held");
        lock.perform(PedalLockCommand::BeginArm);
        lock.perform(PedalLockCommand::Arm { pin: pin() });
        assert!(lock.tick().is_some_and(|s| s.shut));
        for _ in 0..FREE {
            let pin = Some(PedalPin::new("1111"));
            lock.perform(PedalLockCommand::Disarm { pin });
        }
        assert_eq!(lock.status.wait_s, Some(WAIT_S));
        for _ in 0..WAIT_S {
            lock.tick();
        }
        assert!(lock.status.shut && lock.status.wait_s.is_none());
        lock.perform(PedalLockCommand::Disarm { pin: Some(pin()) });
        assert!(lock.tick().is_some_and(|s| !s.shut));
    }
}
