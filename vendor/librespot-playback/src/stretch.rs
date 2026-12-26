//! Plays speech faster or slower and keeps its pitch.
//!
//! The sound is cut into short pieces that are set closer together or further apart
//! (WSOLA). Each piece may begin a little later than planned, where it continues best what
//! was heard before it. Then both are faded into each other.

use crate::NUM_CHANNELS;

const CHANNELS: usize = NUM_CHANNELS as usize;

// frames, at 44.1 kHz
/// What each piece adds, 40 ms.
const PIECE: usize = 1764;
/// How long two pieces are heard together, 10 ms.
const FADE: usize = 441;
/// How much later than planned a piece may begin, 15 ms: a whole period of a deep voice.
const SEEK: usize = 660;
/// What a piece needs behind its planned beginning.
const NEED: usize = SEEK + PIECE + FADE;
/// The first look compares every fourth frame, at every fourth place.
const COARSE: usize = 4;

/// The unit is a frame: one sample for each channel.
#[derive(Default)]
pub struct Stretch {
    /// What was not used up yet.
    input: Vec<f64>,
    /// Where the next piece is planned in `input`.
    at: f64,
    /// What would have followed the last piece.
    tail: Vec<f64>,
}

impl Stretch {
    /// Forgets everything, because the sound goes on elsewhere.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether there is something that was not given back yet.
    pub fn is_empty(&self) -> bool {
        self.input.is_empty() && self.tail.is_empty()
    }

    /// Takes sound in, and gives back what is ready of it. At 100 per cent that is all.
    pub fn push(&mut self, samples: &[f64], percent: u16) -> Vec<f64> {
        if percent == 100 {
            let mut out = self.finish();
            out.extend_from_slice(samples);
            return out;
        }

        self.input.extend_from_slice(samples);
        let step = PIECE as f64 * f64::from(percent) / 100.0;
        let mut out = Vec::new();
        while self.at as usize + NEED <= self.input.len() / CHANNELS {
            let begin = self.at as usize + self.best_offset(self.at as usize);
            self.fade_in(begin, &mut out);
            let (from, to) = (begin + FADE, begin + PIECE);
            out.extend_from_slice(&self.input[from * CHANNELS..to * CHANNELS]);
            self.tail.clear();
            let tail = &self.input[to * CHANNELS..(to + FADE) * CHANNELS];
            self.tail.extend_from_slice(tail);
            self.at += step;
        }

        let used = (self.at as usize).min(self.input.len() / CHANNELS);
        self.input.drain(..used * CHANNELS);
        self.at -= used as f64;
        out
    }

    /// Gives back what is left, at its own speed.
    pub fn finish(&mut self) -> Vec<f64> {
        let mut out = Vec::new();
        let begin = self.at as usize;
        if self.input.len() / CHANNELS >= begin + FADE {
            self.fade_in(begin, &mut out);
            out.extend_from_slice(&self.input[(begin + FADE) * CHANNELS..]);
        } else if self.tail.is_empty() {
            out.append(&mut self.input);
        } else {
            out.append(&mut self.tail);
        }
        self.clear();
        out
    }

    /// The first part of a piece, over the end of the last one.
    fn fade_in(&self, begin: usize, out: &mut Vec<f64>) {
        let new = &self.input[begin * CHANNELS..(begin + FADE) * CHANNELS];
        if self.tail.is_empty() {
            out.extend_from_slice(new);
            return;
        }
        for (i, (new, old)) in new.iter().zip(&self.tail).enumerate() {
            let share = (i / CHANNELS) as f64 / FADE as f64;
            out.push(old + (new - old) * share);
        }
    }

    /// How much later than `begin` the sound goes on like the last piece.
    fn best_offset(&self, begin: usize) -> usize {
        if self.tail.is_empty() {
            return 0;
        }
        let coarse = self.closest(begin, (0..SEEK).step_by(COARSE), COARSE);
        let near = coarse.saturating_sub(COARSE - 1)..(coarse + COARSE).min(SEEK);
        self.closest(begin, near, 1)
    }

    fn closest(&self, begin: usize, offsets: impl Iterator<Item = usize>, stride: usize) -> usize {
        let mono = |samples: &[f64], frame: usize| {
            samples[frame * CHANNELS] + samples[frame * CHANNELS + 1]
        };
        let mut best = (f64::MIN, 0);
        for offset in offsets {
            let (mut same, mut energy) = (0.0, 1e-9);
            for frame in (0..FADE).step_by(stride) {
                let new = mono(&self.input, begin + offset + frame);
                same += new * mono(&self.tail, frame);
                energy += new * new;
            }
            let fit = same / energy.sqrt();
            if fit > best.0 {
                best = (fit, offset);
            }
        }
        best.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SAMPLE_RATE;

    /// Seconds of a voice-like tone: a deep one with a few higher ones.
    fn tone(seconds: usize, hertz: f64) -> Vec<f64> {
        let frames = seconds * SAMPLE_RATE as usize;
        let mut samples = Vec::with_capacity(frames * CHANNELS);
        for frame in 0..frames {
            let at = frame as f64 / f64::from(SAMPLE_RATE) * std::f64::consts::TAU * hertz;
            let sample = 0.5 * at.sin() + 0.2 * (3.0 * at).sin();
            samples.extend([sample, sample * 0.5]);
        }
        samples
    }

    fn stretched(samples: &[f64], percent: u16) -> Vec<f64> {
        let mut stretch = Stretch::default();
        let mut out = Vec::new();
        // as the packets of a decoder
        for packet in samples.chunks(1024 * CHANNELS) {
            out.extend(stretch.push(packet, percent));
        }
        out.extend(stretch.finish());
        assert!(stretch.is_empty());
        out
    }

    /// The left channel crosses zero upwards this often in a second.
    fn pitch(samples: &[f64]) -> f64 {
        let left: Vec<f64> = samples.iter().step_by(CHANNELS).copied().collect();
        let ups = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
        ups.count() as f64 * f64::from(SAMPLE_RATE) / left.len() as f64
    }

    #[test]
    fn the_length_changes_and_the_pitch_does_not() {
        for hertz in [90.0, 220.0, 700.0] {
            let samples = tone(10, hertz);
            for percent in [80, 120, 150, 180, 200] {
                let out = stretched(&samples, percent);
                assert_eq!(out.len() % CHANNELS, 0);
                let seconds = out.len() as f64 / CHANNELS as f64 / f64::from(SAMPLE_RATE);
                let wanted = 10.0 * 100.0 / f64::from(percent);
                assert!((seconds - wanted).abs() < 0.08, "{percent}: {seconds} s");
                let heard = pitch(&out);
                assert!((heard / hertz - 1.0).abs() < 0.02, "{percent}: {heard} Hz");
            }
        }
    }

    #[test]
    fn nothing_clicks_and_the_channels_stay_apart() {
        let samples = tone(5, 220.0);
        let steepest = |samples: &[f64]| {
            let left = samples.iter().step_by(CHANNELS).collect::<Vec<_>>();
            left.windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f64::max)
        };
        for percent in [80, 150, 200] {
            let out = stretched(&samples, percent);
            assert!(steepest(&out) < steepest(&samples) * 1.2, "{percent}");
            for frame in out.chunks(CHANNELS) {
                assert!((frame[0] * 0.5 - frame[1]).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn at_its_own_speed_the_sound_is_untouched() {
        let samples = tone(1, 220.0);
        assert_eq!(stretched(&samples, 100), samples);
        // also after it was faster, without a gap and without a click
        let mut stretch = Stretch::default();
        let mut out = stretch.push(&samples, 150);
        let before = out.len();
        out.extend(stretch.push(&samples, 100));
        assert!(stretch.is_empty());
        assert_eq!(out[out.len() - samples.len()..], samples[..]);
        assert!(out.len() > before + samples.len());
    }

    #[test]
    fn silence_and_short_sounds_are_no_problem() {
        let silence = vec![0.0; SAMPLE_RATE as usize * CHANNELS];
        assert!(stretched(&silence, 150).iter().all(|s| *s == 0.0));
        for frames in [0, 1, 100, FADE, NEED - 1] {
            let short = vec![0.1; frames * CHANNELS];
            assert_eq!(stretched(&short, 200).len(), short.len());
        }
    }

    /// What it costs: `cargo test --release ... -- --ignored --nocapture an_hour`.
    #[test]
    #[ignore = "a measurement"]
    fn an_hour_of_speech() {
        let samples = tone(360, 120.0);
        let began = std::time::Instant::now();
        let out = stretched(&samples, 150);
        assert!(!out.is_empty());
        println!("six minutes took {:?}", began.elapsed());
    }
}
