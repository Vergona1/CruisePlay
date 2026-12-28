//! When the radio is left to the phone.
//!
//! The Pi has one radio for the iPhone and the unit. Searching for a unit takes radio time
//! from a call and from a phone that is just connecting, so neither is disturbed: no search
//! and no new connection then. A unit that is connected stays connected.

use std::time::{Duration, Instant};

/// So long a phone that is not there has the radio for itself: after Bluetooth came on, and
/// after it went away. One that is not in the vehicle must not hold up the unit for ever.
const PHONE_FIRST: Duration = Duration::from_secs(30);
/// And so long after it has connected: calls, music and the phone book come up.
const SETTLES: Duration = Duration::from_secs(10);

/// What the phone does, as the daemon sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhoneNow {
    /// A call exists in any form.
    pub in_call: bool,
    /// It is connected for calls.
    pub connected: bool,
    /// A phone is paired, so one may come.
    pub expected: bool,
    /// A phone is being paired.
    pub pairing: bool,
    /// It sends music over the same radio. That is no reason to be [`Calm::is_busy`]: a
    /// search that the owner starts may run, one of our own may not.
    pub music: bool,
}

/// Follows the phone. The time is passed in.
#[derive(Debug, Default)]
pub struct Calm {
    /// `connected`, and since when it is so.
    since: Option<(bool, Instant)>,
}

impl Calm {
    /// Whether the radio belongs to the phone now.
    pub fn is_busy(&mut self, bluetooth: bool, phone: PhoneNow, now: Instant) -> bool {
        if !bluetooth {
            self.since = None;
            return true;
        }
        let since = match self.since {
            Some((connected, since)) if connected == phone.connected => since,
            _ => {
                self.since = Some((phone.connected, now));
                now
            }
        };
        let quiet = if phone.connected {
            SETTLES
        } else {
            PHONE_FIRST
        };
        phone.in_call
            || phone.pairing
            || ((phone.expected || phone.connected) && now < since + quiet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOBODY: PhoneNow = PhoneNow {
        in_call: false,
        connected: false,
        expected: false,
        pairing: false,
        music: false,
    };
    const AWAY: PhoneNow = PhoneNow {
        expected: true,
        ..NOBODY
    };
    const HERE: PhoneNow = PhoneNow {
        connected: true,
        ..AWAY
    };

    #[test]
    fn a_phone_that_connects_goes_first() {
        let start = Instant::now();
        let s = |s| start + Duration::from_secs(s);
        let mut calm = Calm::default();
        assert!(calm.is_busy(false, AWAY, s(0)), "Bluetooth is off");
        assert!(calm.is_busy(true, AWAY, s(100)), "it may come any moment");
        assert!(calm.is_busy(true, AWAY, s(129)));
        assert!(!calm.is_busy(true, AWAY, s(130)), "it is not here today");
        assert!(calm.is_busy(true, HERE, s(200)), "it came after all");
        assert!(!calm.is_busy(true, HERE, s(210)));
        assert!(calm.is_busy(true, AWAY, s(300)), "it is called back");
        assert!(!calm.is_busy(true, AWAY, s(330)));
    }

    #[test]
    fn a_call_and_a_pairing_are_never_disturbed() {
        let now = Instant::now() + Duration::from_secs(1_000);
        let mut calm = Calm::default();
        assert!(!calm.is_busy(true, NOBODY, now), "no phone to wait for");
        for phone in [
            PhoneNow {
                in_call: true,
                ..NOBODY
            },
            PhoneNow {
                pairing: true,
                ..NOBODY
            },
        ] {
            for later in [0, 60, 3_600] {
                assert!(calm.is_busy(true, phone, now + Duration::from_secs(later)));
            }
        }
    }
}
