//! How the PIN is kept, and how long a wrong one makes wait. No clock and no file here.
//!
//! Four to eight digits cannot stand up to somebody who has the card in his hands and
//! tries them all elsewhere: at most a hundred million. The slow hash only makes that
//! take longer. What protects in the truck are the waits.

use std::fmt;
use std::time::{Duration, Instant};

use carlink_core::PedalPin;
use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// How long one check should take on the computer that sets the PIN.
const TARGET: Duration = Duration::from_millis(300);
/// The speed is measured with so many rounds.
const SAMPLE: u32 = 20_000;
/// Limits of what is chosen. The upper one also holds for what a file says, so that a
/// damaged number cannot keep a thread busy for ever.
const ROUNDS: std::ops::RangeInclusive<u32> = 100_000..=20_000_000;

/// So many wrong tries cost nothing.
pub const FREE: u32 = 5;
/// The waits after the last free one and each one after it. The last stays.
const WAITS: [u64; 5] = [30, 60, 5 * 60, 15 * 60, 60 * 60];

/// The wait after so many wrong tries in a row.
pub fn wait_after(wrong: u32) -> Option<Duration> {
    let nth = wrong.checked_sub(FREE)? as usize;
    let seconds = WAITS.get(nth).or(WAITS.last())?;
    Some(Duration::from_secs(*seconds))
}

/// The hash of a PIN, as it is in the file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinHash {
    salt: [u8; 16],
    rounds: u32,
    hash: [u8; 32],
}

impl fmt::Debug for PinHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PinHash([REDACTED])")
    }
}

fn hash(pin: &PedalPin, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut out = [0; 32];
    pbkdf2_hmac::<Sha256>(pin.expose().as_bytes(), salt, rounds, &mut out);
    out
}

/// So many rounds take [`TARGET`] here. Blocks for a moment.
pub fn measure() -> u32 {
    let start = Instant::now();
    std::hint::black_box(hash(&PedalPin::default(), &[0; 16], SAMPLE));
    rounds_for(start.elapsed())
}

fn rounds_for(sample: Duration) -> u32 {
    let one = (sample.as_secs_f64() / f64::from(SAMPLE)).max(1e-9);
    // `as` stops at the ends of the number.
    let rounds = (TARGET.as_secs_f64() / one) as u32;
    rounds.clamp(*ROUNDS.start(), *ROUNDS.end())
}

impl PinHash {
    /// Blocks for as long as `rounds` take.
    pub fn new(pin: &PedalPin, rounds: u32) -> Self {
        // 122 bits of it are random, and a salt only has to be another one each time.
        let salt = uuid::Uuid::new_v4().into_bytes();
        Self {
            salt,
            rounds,
            hash: hash(pin, &salt, rounds),
        }
    }

    /// Whether this is the PIN. Blocks as long as setting it did.
    pub fn is(&self, pin: &PedalPin) -> bool {
        let rounds = self.rounds.min(*ROUNDS.end());
        hash(pin, &self.salt, rounds).ct_eq(&self.hash).into()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_waits_grow_and_the_last_one_stays() {
        let waits: Vec<_> = (0..=11)
            .map(|n| wait_after(n).map_or(0, |w| w.as_secs()))
            .collect();
        let expected = [0, 0, 0, 0, 0, 30, 60, 300, 900, 3_600, 3_600, 3_600];
        assert_eq!(waits, expected);
        assert_eq!(wait_after(u32::MAX).unwrap().as_secs(), 3_600);
    }

    #[test]
    fn only_the_same_digits_fit_and_nothing_of_them_is_kept() {
        let (pin, other) = (PedalPin::new("4711"), PedalPin::new("4712"));
        let first = PinHash::new(&pin, 10);
        assert!(first.is(&pin) && !first.is(&other));
        assert!(!first.is(&PedalPin::new("04711")));
        assert_ne!(first, PinHash::new(&pin, 10), "another salt");
        let text = serde_json::to_string(&first).unwrap();
        assert!(!text.contains("4711"));
        assert!(serde_json::from_str::<PinHash>(&text).unwrap().is(&pin));
        assert_eq!(format!("{first:?}"), "PinHash([REDACTED])");
    }

    #[test]
    fn a_check_takes_about_the_same_on_a_slow_and_a_fast_computer() {
        // 20 000 rounds in 10 ms: 300 ms are 600 000.
        assert_eq!(rounds_for(Duration::from_millis(10)), 600_000);
        assert_eq!(rounds_for(Duration::from_secs(60)), 100_000);
        assert_eq!(rounds_for(Duration::ZERO), 20_000_000);
    }
}
