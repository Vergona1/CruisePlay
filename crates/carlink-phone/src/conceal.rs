//! Mends holes in the voice of a caller.
//!
//! PipeWire 1.4.2 does not replace a sound packet that the radio loses. A single one is
//! mostly just left out, which cannot be seen here. When more are lost or late its buffer
//! runs dry, and it writes silence until enough has arrived again, 20 ms and more. That is
//! heard as chopped speech, and only that is mended. Here the last period of the voice goes on over such a hole
//! and gets quieter, as phones do it (the idea of ITU-T G.711, appendix I).
//!
//! **What is a hole.** Digital silence that begins while the voice is loud. A voice that
//! ends by itself gets quieter over many milliseconds first. PipeWire converts the rate
//! twice on the way, which smears each edge over 2 to 3 ms: so the voice right beside the
//! silence is replaced too.
//!
//! As many samples come out as went in, [`Concealer::delay`] later.

use std::collections::VecDeque;

/// Up to this a sample is silence: rounding.
const ZERO: u16 = 1;
/// Quieter than this nobody hears a hole.
const LOUD: u16 = 150;
/// The voice in the first of these times before a hole is at least this part (1/n) as loud
/// as in the second. The first covers the smeared edge and a period of a low voice.
const TORN: u32 = 2;
const NEAR_MS: usize = 12;
const WIDE_MS: usize = 30;
/// The voice goes on at full volume for this long, and is gone after the second time. A
/// longer repetition sounds like a machine.
const FULL_MS: usize = 10;
const GONE_MS: usize = 60;
/// Longest and shortest period of a voice, 62 and 400 Hz, in tenths of a millisecond.
const PERIOD: (usize, usize) = (25, 160);
/// What is compared to find the period.
const COMPARED_MS: usize = 8;
/// Voice that is kept: the longest period twice, and what is compared.
const KEPT_MS: usize = 40;

/// What was mended since the last look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mended {
    /// Holes after which the voice came back. A tone that just ends is none.
    pub holes: u32,
    /// Digital silence in them, ms.
    pub ms: u32,
}

/// The voice that is put into a hole.
#[derive(Debug)]
struct Fill {
    /// One period.
    period: Vec<f32>,
    /// Samples made so far.
    made: usize,
    /// How far it has gone over into the voice that is back, in samples.
    joined: usize,
    /// Digital silence that it stood in for.
    silent: usize,
}

/// See the module.
#[derive(Debug)]
pub struct Concealer {
    per_ms: usize,
    /// Smeared edge of a hole.
    edge: usize,
    /// So much silence has to be there before it can be a hole.
    least: usize,
    /// Not given out yet.
    line: VecDeque<i16>,
    /// The last samples that were given out.
    past: VecDeque<i16>,
    /// Loudness of what arrived last, without the silence at its end.
    heard: VecDeque<u16>,
    /// Silent samples at the end of what arrived.
    zeros: usize,
    fill: Option<Fill>,
    holes: u32,
    silent: usize,
}

impl Concealer {
    /// For mono sound with `rate` samples a second.
    pub fn new(rate: u32) -> Self {
        let per_ms = (rate as usize / 1000).max(1);
        let (edge, least) = (3 * per_ms, 3 * per_ms / 2);
        Self {
            per_ms,
            edge,
            least,
            line: std::iter::repeat_n(0, edge + least).collect(),
            past: VecDeque::with_capacity(KEPT_MS * per_ms + 1),
            heard: VecDeque::with_capacity(WIDE_MS * per_ms + 1),
            zeros: 0,
            fill: None,
            holes: 0,
            silent: 0,
        }
    }

    /// Samples by which the sound comes out later.
    pub fn delay(&self) -> usize {
        self.edge + self.least
    }

    /// What was mended since the last call.
    pub fn take_stats(&mut self) -> Mended {
        let ms = std::mem::take(&mut self.silent) / self.per_ms;
        Mended {
            holes: std::mem::take(&mut self.holes),
            ms: u32::try_from(ms).unwrap_or(u32::MAX),
        }
    }

    /// Appends the mended sound to `out`.
    pub fn process(&mut self, input: &[i16], out: &mut Vec<i16>) {
        for &sample in input {
            let silent = sample.unsigned_abs() <= ZERO;
            let sample = self.filled(sample, silent);
            self.line.push_back(sample);
            if silent {
                self.zeros += 1;
                if self.zeros == self.least && self.fill.is_none() && self.is_torn_off() {
                    self.begin();
                }
            } else {
                // A wave goes through zero.
                for _ in 0..self.zeros.min(WIDE_MS * self.per_ms) {
                    self.note(0);
                }
                self.zeros = 0;
                self.note(sample.unsigned_abs());
            }
            if let Some(ready) = self.line.pop_front() {
                keep(&mut self.past, ready, KEPT_MS * self.per_ms);
                out.push(ready);
            }
        }
    }

    fn note(&mut self, loud: u16) {
        keep(&mut self.heard, loud, WIDE_MS * self.per_ms);
    }

    /// The voice that arrived last did not end by itself.
    fn is_torn_off(&self) -> bool {
        let loudest = |n: usize| self.heard.iter().rev().take(n).copied().max().unwrap_or(0);
        let (near, wide) = (loudest(NEAR_MS * self.per_ms), loudest(usize::MAX));
        near > LOUD && u32::from(near) * TORN >= u32::from(wide)
    }

    /// `sample` as it arrived, or what stands in its place in a hole.
    fn filled(&mut self, sample: i16, silent: bool) -> i16 {
        let Some(fill) = &mut self.fill else {
            return sample;
        };
        let made = fill.next(self.per_ms);
        // Silence again: it was only a scrap of the voice.
        if silent {
            fill.joined = fill.joined.saturating_sub(1);
            fill.silent += 1;
        } else {
            fill.joined += 1;
        }
        let part = fill.joined as f32 / (self.edge + 1) as f32;
        if fill.joined == self.edge {
            self.holes += 1;
            self.silent += fill.silent;
            self.fill = None;
        } else if fill.joined == 0 && fill.made >= GONE_MS * self.per_ms {
            self.fill = None;
        }
        round(made * (1.0 - part) + f32::from(sample) * part)
    }

    /// A hole has begun: its silence and its edge still wait in the line.
    fn begin(&mut self) {
        let Some(period) = self.period() else {
            return;
        };
        let mut fill = Fill {
            period,
            made: 0,
            joined: 0,
            silent: self.least,
        };
        for (i, sample) in self
            .line
            .iter_mut()
            .rev()
            .take(self.edge + self.least)
            .rev()
            .enumerate()
        {
            let part = ((i + 1) as f32 / (self.edge + 1) as f32).min(1.0);
            let made = fill.next(self.per_ms);
            *sample = round(f32::from(*sample) * (1.0 - part) + made * part);
        }
        self.fill = Some(fill);
    }

    /// The last period of the voice, made so that it can be repeated without a step.
    fn period(&self) -> Option<Vec<f32>> {
        let past: Vec<f32> = self.past.iter().map(|s| f32::from(*s)).collect();
        // The line is one sample longer than its delay while a sample is taken in.
        let past = [
            past,
            self.line
                .iter()
                .take(self.line.len() - self.delay())
                .map(|s| f32::from(*s))
                .collect(),
        ]
        .concat();
        let (shortest, longest) = (PERIOD.0 * self.per_ms / 10, PERIOD.1 * self.per_ms / 10);
        let compared = COMPARED_MS * self.per_ms;
        let end = past.len();
        if end < 2 * longest.max(compared) {
            return None;
        }
        let last = &past[end - compared..];
        let mut best = (f32::MIN, longest);
        for lag in shortest..=longest {
            let before = &past[end - compared - lag..end - lag];
            let (mut both, mut power) = (0.0f32, 1.0f32);
            for (a, b) in last.iter().zip(before) {
                both += a * b;
                power += b * b;
            }
            let alike = both / power.sqrt();
            if alike > best.0 {
                best = (alike, lag);
            }
        }
        let length = best.1;
        let mut period = past[end - length..].to_vec();
        // Its end goes over into what came before its beginning.
        let joint = length / 4;
        for i in 0..joint {
            let part = (i + 1) as f32 / joint as f32;
            let at = length - joint + i;
            period[at] = period[at] * (1.0 - part) + past[end - length - joint + i] * part;
        }
        Some(period)
    }
}

impl Fill {
    fn next(&mut self, per_ms: usize) -> f32 {
        let (full, gone) = (FULL_MS * per_ms, GONE_MS * per_ms);
        let volume = gone.saturating_sub(self.made.max(full)) as f32 / (gone - full) as f32;
        let sample = self.period[self.made % self.period.len()];
        self.made += 1;
        sample * volume
    }
}

fn keep<T>(last: &mut VecDeque<T>, new: T, most: usize) {
    if last.len() >= most {
        last.pop_front();
    }
    last.push_back(new);
}

fn round(sample: f32) -> i16 {
    sample.round().clamp(-32_768.0, 32_767.0) as i16
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    /// A made-up vowel: some harmonics of a voice, a little unsteady.
    fn vowel(rate: u32, ms: usize) -> Vec<f64> {
        let mut turn = 0.0;
        (0..ms * rate as usize / 1000)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                turn += (130.0 + 6.0 * (TAU * 3.0 * t).sin()) / f64::from(rate);
                let volume = 5_000.0 * (1.0 + 0.2 * (TAU * 5.0 * t).sin());
                let wave = |n: f64, part: f64| part * (TAU * n * turn).sin();
                volume * (wave(1.0, 1.0) + wave(2.0, 0.6) + wave(5.0, 0.4) + wave(9.0, 0.2))
            })
            .collect()
    }

    fn round_all(sound: &[f64]) -> Vec<i16> {
        sound.iter().map(|s| s.round() as i16).collect()
    }

    /// `from` to `to` with a sinc of 64 samples, about what PipeWire does.
    fn convert(sound: &[f64], from: u32, to: u32) -> Vec<f64> {
        let ratio = f64::from(from) / f64::from(to);
        let cut = 0.9 * (1.0 / ratio).min(1.0);
        let half = 32.0 * ratio.max(1.0);
        (0..(sound.len() as f64 / ratio) as usize)
            .map(|n| {
                let at = n as f64 * ratio;
                let first = (at - half).ceil().max(0.0) as usize;
                let last = ((at + half) as usize).min(sound.len() - 1);
                (first..=last)
                    .map(|i| {
                        let x = at - i as f64;
                        let y = PI * cut * x;
                        let sinc = if x.abs() < 1e-9 { 1.0 } else { y.sin() / y };
                        let w = PI * x / half;
                        let window = 0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                        sound[i] * cut * sinc * window
                    })
                    .sum()
            })
            .collect()
    }

    /// The sound with holes of `ms` every 200 ms, as it comes out of PipeWire.
    fn holed(sound: &[f64], rate: u32, ms: usize) -> Vec<i16> {
        let per_ms = rate as usize / 1000;
        let mut sound = sound.to_vec();
        for (i, s) in sound.iter_mut().enumerate() {
            if i > 100 * per_ms && (i / per_ms) % 200 < ms {
                *s = 0.0;
            }
        }
        round_all(&convert(&convert(&sound, rate, 48_000), 48_000, rate))
    }

    fn mend(sound: &[i16], rate: u32) -> (Vec<i16>, Mended) {
        let mut it = Concealer::new(rate);
        let mut out = Vec::new();
        for block in sound.chunks(rate as usize / 100) {
            it.process(block, &mut out);
        }
        assert_eq!(out.len(), sound.len());
        let delay = it.delay();
        out.drain(..delay);
        (out, it.take_stats())
    }

    /// Loudness of the quietest 5 ms.
    fn quietest(sound: &[i16], rate: u32) -> f64 {
        sound
            .chunks_exact(rate as usize / 200)
            .map(|c| (c.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / c.len() as f64).sqrt())
            .fold(f64::MAX, f64::min)
    }

    fn error(a: &[i16], b: &[i16]) -> f64 {
        let sum: f64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
            .sum();
        (sum / a.len().min(b.len()) as f64).sqrt()
    }

    #[test]
    fn a_voice_goes_on_over_the_holes() {
        for rate in [16_000, 32_000] {
            let voice = vowel(rate, 2_000);
            let whole = holed(&voice, rate, 0);
            let holes = holed(&voice, rate, 20);
            let (heard, stats) = mend(&holes, rate);
            assert_eq!(stats.holes, 9, "{rate}: {stats:?}");
            // Without the beginning and the end.
            let middle = |s: &[i16]| s[rate as usize / 10..rate as usize * 19 / 10].to_vec();
            assert!(quietest(&middle(&holes), rate) < 5.0);
            let left = quietest(&middle(&heard), rate);
            assert!(left > 1_000.0, "{rate}: a hole is left, {left}");
            let (before, after) = (
                error(&middle(&holes), &middle(&whole)),
                error(&middle(&heard), &middle(&whole)),
            );
            assert!(after < before * 0.6, "{rate}: {before} to {after}");
        }
    }

    #[test]
    fn a_whole_voice_is_not_touched() {
        let voice = holed(&vowel(16_000, 1_000), 16_000, 0);
        let (heard, stats) = mend(&voice, 16_000);
        assert_eq!(heard[..], voice[..heard.len()]);
        assert_eq!(stats, Mended::default());
    }

    #[test]
    fn a_voice_that_ends_by_itself_stays_silent() {
        // Fades within 30 ms, which is fast for speech.
        let mut voice = vowel(16_000, 1_000);
        for (i, s) in voice.iter_mut().enumerate().skip(8_000) {
            *s *= (1.0 - (i - 8_000) as f64 / 480.0).max(0.0);
        }
        let voice = round_all(&voice);
        let (heard, stats) = mend(&voice, 16_000);
        assert_eq!(stats.holes, 0);
        assert_eq!(heard[..], voice[..heard.len()]);
    }

    /// A voice whose sound dies away within each period, as that of low voices does.
    fn low_voice(rate: u32, ms: usize, pitch: f64) -> Vec<f64> {
        (0..ms * rate as usize / 1000)
            .map(|i| {
                let t = (i as f64 / f64::from(rate)) % (1.0 / pitch);
                let wave = (TAU * 600.0 * t).sin() + 0.5 * (TAU * 1_400.0 * t).sin();
                8_000.0 * (-t * 350.0).exp() * wave
            })
            .collect()
    }

    #[test]
    fn holes_are_found_wherever_they_begin() {
        // From the rate of the codec to that of the bridge.
        for (codec, rate) in [(8_000, 16_000), (16_000, 16_000), (32_000, 32_000)] {
            let per_ms = codec as usize / 1000;
            let voices = [90.0, 130.0, 200.0].map(|pitch| low_voice(codec, 160, pitch));
            for (voice, sound) in voices.into_iter().chain([vowel(codec, 160)]).enumerate() {
                for at in 0..12 {
                    let mut sound = sound.clone();
                    let begin = 70 * per_ms + at * per_ms;
                    sound[begin..begin + 20 * per_ms].fill(0.0);
                    let heard = round_all(&convert(&convert(&sound, codec, 48_000), 48_000, rate));
                    let (_, stats) = mend(&heard, rate);
                    assert_eq!(stats.holes, 1, "{codec} to {rate}, voice {voice}, at {at}");
                }
            }
        }
    }

    #[test]
    fn a_scrap_of_the_voice_does_not_end_a_hole() {
        let mut voice = round_all(&vowel(16_000, 400));
        voice[3_200..3_840].fill(0);
        voice[3_360..3_376].fill(2_000);
        let (heard, stats) = mend(&voice, 16_000);
        assert_eq!(stats.holes, 1);
        assert!(quietest(&heard[3_200..3_760], 16_000) > 500.0);
    }

    #[test]
    fn a_tone_that_ends_is_not_told_as_a_hole() {
        let mut tone: Vec<i16> = (0..8_000)
            .map(|i| (8_000.0 * (TAU * 440.0 * f64::from(i) / 16_000.0).sin()) as i16)
            .collect();
        tone[4_000..].fill(0);
        assert_eq!(mend(&tone, 16_000).1, Mended::default());
    }

    #[test]
    fn a_long_hole_ends_in_silence_and_not_in_a_hum() {
        let mut voice = round_all(&vowel(16_000, 1_000));
        voice[8_000..12_800].fill(0);
        let (heard, _) = mend(&voice, 16_000);
        assert!(heard[8_000..8_160].iter().any(|s| s.unsigned_abs() > 1_000));
        assert!(heard[8_000 + 60 * 16..12_700].iter().all(|s| *s == 0));
        assert_eq!(
            heard[12_900..],
            voice[12_900..12_900 + heard.len() - 12_900]
        );
    }

    #[test]
    fn silence_and_a_hole_right_at_the_start_do_no_harm() {
        let (heard, stats) = mend(&[0; 4_000], 16_000);
        assert!(heard.iter().all(|s| *s == 0));
        assert_eq!(stats.holes, 0);
        let mut early = vec![9_000; 50];
        early.extend([0; 500]);
        early.extend([-32_768; 500]);
        mend(&early, 16_000);
        mend(&early, 8_000);
    }
}
