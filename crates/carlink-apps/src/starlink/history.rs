//! The last 15 minutes of the dish, reduced to graphs.
//!
//! The dish keeps one sample a second in a ring for each number. `current` counts all
//! samples since its start, so sample `n` lies at `n % length` and the newest is
//! `current - 1`. Seen at a real dish: 900 samples in every list.

use carlink_core::{DishGraph, DishPoint, StarlinkHistory};

use super::dish::{Message, Value, number};

/// So many samples become one step of a graph.
const STEP: u64 = 5;

/// The most steps: 15 minutes, as long as the ring of a real dish.
const STEPS: u64 = 180;

/// A list of floats as it lies in the message. Nothing is copied.
#[derive(Debug, Clone, Copy)]
pub(super) struct Floats<'a>(&'a [[u8; 4]]);

impl<'a> Floats<'a> {
    /// `None` when it is no list of floats.
    pub fn of(message: Message<'a>, number: u32) -> Option<Self> {
        let Value::Bytes(bytes) = message.field(number)? else {
            return None;
        };
        let (floats, rest) = bytes.as_chunks::<4>();
        (rest.is_empty() && !floats.is_empty()).then_some(Self(floats))
    }

    pub fn len(self) -> usize {
        self.0.len()
    }

    pub fn iter(self) -> impl Iterator<Item = f32> + 'a {
        self.0.iter().map(|b| f32::from_le_bytes(*b))
    }
}

/// The samples of one number.
struct Ring<'a> {
    list: Option<Floats<'a>>,
    /// How many samples there were since the start.
    current: u64,
    /// More than this is no sensible value.
    most: f32,
}

impl Ring<'_> {
    /// Sample `n`, if it is still in the ring and makes sense.
    fn at(&self, n: u64) -> Option<f32> {
        let list = self.list?;
        let long = list.len() as u64;
        if n >= self.current || self.current - n > long {
            return None;
        }
        let value = f32::from_le_bytes(list.0[(n % long) as usize]);
        // Also not when it is no number.
        (0.0..=self.most).contains(&value).then_some(value)
    }
}

/// The time that is shown.
struct Span {
    first: u64,
    end: u64,
}

impl Span {
    /// The whole steps of the ring and the newest one, which is still being filled.
    fn new(current: u64) -> Self {
        let steps = current.div_ceil(STEP);
        Self {
            first: steps.saturating_sub(STEPS) * STEP,
            end: current,
        }
    }

    fn seconds(&self) -> std::ops::Range<u64> {
        self.first..self.end
    }

    /// The graph of `value`, times `factor`, with so many `digits` behind the point.
    fn graph(&self, value: impl Fn(u64) -> Option<f32>, factor: f64, digits: i32) -> DishGraph {
        let ten = 10_f64.powi(digits);
        let tidy = |value: f64| ((value * factor * ten).round() / ten) as f32;
        let step = |from: u64| {
            let samples = (from..self.end.min(from + STEP)).filter_map(&value);
            let (mut sum, mut peak, mut count) = (0.0, 0.0_f64, 0);
            for sample in samples.map(f64::from) {
                (sum, peak, count) = (sum + sample, peak.max(sample), count + 1);
            }
            (count > 0).then(|| DishPoint {
                mean: tidy(sum / f64::from(count)),
                peak: tidy(peak),
            })
        };
        let from = (self.first..self.end).step_by(STEP as usize);
        from.map(step).collect()
    }

    /// All samples together. `None` when there is none.
    fn sum(&self, value: impl Fn(u64) -> Option<f32>) -> Option<f64> {
        let samples = self.seconds().filter_map(value).map(f64::from);
        samples.fold(None, |sum, sample| Some(sum.unwrap_or(0.0) + sample))
    }
}

/// What the answer says. `None` when there is no history of a dish in it.
pub(super) fn history_of(response: &[u8]) -> Option<StarlinkHistory> {
    let history = Message(response).message(number::DISH_HISTORY)?;
    let current = history.field(number::CURRENT)?.whole()?;
    let ring = |field, most| Ring {
        list: Floats::of(history, field),
        current,
        most,
    };
    let drop_rate = ring(number::HISTORY_DROP_RATE, 1.0);
    let latency = ring(number::HISTORY_LATENCY_MS, 1e5);
    let down = ring(number::HISTORY_DOWN_BPS, 1e11);
    let up = ring(number::HISTORY_UP_BPS, 1e11);
    let mut watts = ring(number::HISTORY_POWER_IN_W, 1e4);
    if watts.list.is_none() {
        watts = ring(number::HISTORY_POWER_USED_W, 1e4);
    }
    let rings = [&drop_rate, &latency, &down, &up, &watts];
    if current == 0 || rings.iter().all(|ring| ring.list.is_none()) {
        return None;
    }
    let span = Span::new(current);
    let bytes = |ring: &Ring<'_>| span.sum(|n| ring.at(n)).map(|bits| (bits / 8.0) as u64);
    let answered = |n| {
        let lost = drop_rate.at(n).is_some_and(|rate| rate >= 1.0);
        latency.at(n).filter(|ms| *ms > 0.0 && !lost)
    };
    let gone = |n| drop_rate.at(n).is_some_and(|rate| rate > 0.5);
    let starts = |n: &u64| gone(*n) && (*n == span.first || !gone(*n - 1));
    let lost = span.sum(|n| drop_rate.at(n));
    Some(StarlinkHistory {
        step_s: STEP as u32,
        first: span.first,
        seconds: (span.end - span.first) as u32,
        down_mbps: span.graph(|n| down.at(n), 1e-6, 3),
        up_mbps: span.graph(|n| up.at(n), 1e-6, 3),
        latency_ms: span.graph(answered, 1.0, 1),
        drop_pct: span.graph(|n| drop_rate.at(n), 100.0, 1),
        watts: span.graph(|n| watts.at(n), 1.0, 1),
        watts_now: watts.at(current - 1),
        down_bytes: bytes(&down),
        up_bytes: bytes(&up),
        energy_wh: span.sum(|n| watts.at(n)).map(|ws| (ws / 3600.0) as f32),
        lost_s: lost.map(|seconds| seconds as f32),
        breaks: lost.map(|_| span.seconds().filter(starts).count() as u32),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::dish::testing::{message, put_floats, put_whole};
    use super::super::dish::{put_bytes, put_varint};
    use super::*;

    const RING: usize = 900;

    /// A dish that started `current` seconds ago, with made-up values for its samples.
    fn answer(current: u64, lists: &[(u32, &dyn Fn(u64) -> f32)]) -> Vec<u8> {
        let history = message(|out| {
            put_whole(out, number::CURRENT, current);
            for (field, value) in lists {
                let mut ring = vec![0.0; RING];
                for n in current.saturating_sub(RING as u64)..current {
                    ring[(n % RING as u64) as usize] = value(n);
                }
                put_floats(out, *field, &ring);
            }
        });
        message(|out| put_bytes(out, number::DISH_HISTORY, &history))
    }

    fn point(mean: f32, peak: f32) -> Option<DishPoint> {
        Some(DishPoint { mean, peak })
    }

    #[test]
    fn a_ring_is_unrolled_from_the_oldest_to_the_newest_sample() {
        // 12 345 seconds: the newest sample lies in the middle of the ring.
        let watts = |n: u64| (n - 11_000) as f32;
        let history = history_of(&answer(12_345, &[(number::HISTORY_POWER_IN_W, &watts)])).unwrap();
        assert_eq!((history.step_s, history.first), (5, 11_445));
        assert_eq!((history.seconds, history.steps()), (900, 180));
        assert_eq!(history.watts[0], point(447.0, 449.0));
        assert_eq!(history.watts[179], point(1_342.0, 1_344.0));
        let steps = history.watts.windows(2);
        assert!(
            steps
                .into_iter()
                .all(|w| w[0].unwrap().peak < w[1].unwrap().mean)
        );
        assert_eq!(history.watts_now, Some(1_344.0));
        let sum: f64 = (445..1_345).map(f64::from).sum();
        assert!((f64::from(history.energy_wh.unwrap()) - sum / 3_600.0).abs() < 0.01);
        // The others were not told.
        assert_eq!(history.down_mbps, vec![None; 180]);
        assert_eq!((history.down_bytes, history.lost_s), (None, None));
    }

    #[test]
    fn steps_keep_their_samples_while_time_goes_on() {
        let watts = |n: u64| (n * 7 % 90) as f32;
        let at = |current| {
            let lists: [(u32, &dyn Fn(u64) -> f32); 1] = [(number::HISTORY_POWER_IN_W, &watts)];
            history_of(&answer(current, &lists)).unwrap()
        };
        let old = at(12_345);
        for later in 1..=5 {
            let new = at(12_345 + later);
            // The oldest step leaves as a whole, and a new one begins.
            assert_eq!(new.first, old.first + 5);
            assert_eq!(new.seconds, 895 + later as u32);
            assert_eq!(new.watts[..179], old.watts[1..]);
        }
    }

    #[test]
    fn soon_after_a_start_there_are_only_the_samples_so_far() {
        let down = |n: u64| (n + 1) as f32 * 1e6;
        let full = answer(7, &[(number::HISTORY_DOWN_BPS, &down)]);
        let history = history_of(&full).unwrap();
        assert_eq!((history.first, history.seconds), (0, 7));
        assert_eq!(history.down_mbps, [point(3.0, 5.0), point(6.5, 7.0)]);
        assert_eq!(history.down_bytes, Some(28_000_000 / 8));
        // The same when the dish sends a list that is as short as its time.
        let short = message(|out| {
            put_whole(out, number::CURRENT, 7);
            put_floats(
                out,
                number::HISTORY_DOWN_BPS,
                &Vec::from_iter((0..7).map(down)),
            );
        });
        let short = message(|out| put_bytes(out, number::DISH_HISTORY, &short));
        assert_eq!(history_of(&short).unwrap(), history);
        assert_eq!(
            history_of(&answer(0, &[(number::HISTORY_DOWN_BPS, &down)])),
            None
        );
    }

    #[test]
    fn a_short_peak_and_a_short_break_are_still_seen() {
        let down = |n: u64| if n == 1_502 { 200e6 } else { 0.0 };
        let drop = |n: u64| match n {
            1_600..1_603 | 1_700 => 1.0,
            1_800 => 0.05,
            _ => 0.0,
        };
        let latency = |n: u64| if drop(n) == 1.0 { 0.0 } else { 30.0 };
        let history = history_of(&answer(
            2_000,
            &[
                (number::HISTORY_DOWN_BPS, &down),
                (number::HISTORY_DROP_RATE, &drop),
                (number::HISTORY_LATENCY_MS, &latency),
            ],
        ))
        .unwrap();
        let step = |n: u64| ((n - history.first) / 5) as usize;
        assert_eq!(history.down_mbps[step(1_502)], point(40.0, 200.0));
        assert_eq!(history.drop_pct[step(1_600)], point(60.0, 100.0));
        assert_eq!(history.drop_pct[step(1_800)], point(1.0, 5.0));
        // Lost pings have no time, and do not pull the line down.
        assert_eq!(history.latency_ms[step(1_600)], point(30.0, 30.0));
        assert_eq!(history.breaks, Some(2));
        assert!((history.lost_s.unwrap() - 4.05).abs() < 0.001);
    }

    #[test]
    fn a_time_without_any_answer_is_a_gap_in_the_delay() {
        let drop = |n: u64| if n < 10 { 1.0 } else { 0.0 };
        let latency = |_| 25.0;
        let lists: [(u32, &dyn Fn(u64) -> f32); 2] = [
            (number::HISTORY_DROP_RATE, &drop),
            (number::HISTORY_LATENCY_MS, &latency),
        ];
        let history = history_of(&answer(15, &lists)).unwrap();
        assert_eq!(history.latency_ms, [None, None, point(25.0, 25.0)]);
        assert_eq!(history.breaks, Some(1));
    }

    #[test]
    fn strange_lists_cost_only_themselves() {
        let odd = [f32::NAN, f32::INFINITY, -3.0, f32::MAX, 40.0];
        let watts = |n: u64| odd[(n % 5) as usize];
        let mut history = message(|out| put_whole(out, number::CURRENT, 900));
        put_floats(
            &mut history,
            number::HISTORY_POWER_IN_W,
            &Vec::from_iter((0..900).map(watts)),
        );
        put_floats(&mut history, number::HISTORY_DOWN_BPS, &[8e6; 900]);
        // Not a whole number of floats, a number in place of a list, a list that is
        // shorter than the others.
        put_bytes(&mut history, number::HISTORY_UP_BPS, &[1; 3_601]);
        put_whole(&mut history, number::HISTORY_LATENCY_MS, 30);
        put_floats(&mut history, number::HISTORY_DROP_RATE, &[1.0; 10]);
        let whole = message(|out| put_bytes(out, number::DISH_HISTORY, &history));
        let read = history_of(&whole).unwrap();
        assert_eq!(read.watts, vec![point(40.0, 40.0); 180]);
        assert_eq!(read.down_bytes, Some(900_000_000));
        assert_eq!(read.up_mbps, vec![None; 180]);
        assert_eq!(read.latency_ms, vec![None; 180]);
        assert_eq!(read.drop_pct[..178], vec![None; 178]);
        assert_eq!((read.lost_s, read.breaks), (Some(10.0), Some(1)));
        // What the screen gets can be read there.
        let line = serde_json::to_string(&read).unwrap();
        assert_eq!(
            serde_json::from_str::<StarlinkHistory>(&line).unwrap(),
            read
        );

        // Cut anywhere, and with changed bytes: never a panic.
        for end in (0..whole.len()).step_by(7) {
            let _ = history_of(&whole[..end]);
            let mut changed = whole.clone();
            changed[end] ^= 0xFF;
            let _ = history_of(&changed);
        }
        // A counter without any sense does not make long graphs.
        let huge = message(|out| {
            put_whole(out, number::CURRENT, u64::MAX);
            put_floats(out, number::HISTORY_DOWN_BPS, &[1e6; 900]);
        });
        let huge = message(|out| put_bytes(out, number::DISH_HISTORY, &huge));
        assert_eq!(history_of(&huge).unwrap().steps(), 180);
        // A list that says it is much longer than the message.
        let liar = message(|out| {
            put_varint(out, u64::from(number::DISH_HISTORY) << 3 | 2);
            put_varint(out, u64::MAX);
        });
        assert_eq!(history_of(&liar), None);
        assert_eq!(history_of(&[]), None);
    }

    #[test]
    fn a_full_history_is_a_small_message() {
        let busy = |n: u64| (n % 97) as f32 * 1_234_567.8;
        let part = |n: u64| (n % 97) as f32 / 97.0;
        let some = |n: u64| (n % 97) as f32 * 1.37;
        let history = history_of(&answer(
            77_777,
            &[
                (number::HISTORY_DOWN_BPS, &busy),
                (number::HISTORY_UP_BPS, &busy),
                (number::HISTORY_LATENCY_MS, &some),
                (number::HISTORY_DROP_RATE, &part),
                (number::HISTORY_POWER_IN_W, &some),
            ],
        ))
        .unwrap();
        let event = carlink_core::ShellEvent::StarlinkHistory(history);
        let line = carlink_core::ipc::encode_line(&event).unwrap();
        assert!(line.len() < 16 * 1024, "{}", line.len());
    }
}
