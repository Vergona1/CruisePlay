//! The cushion of the music that a phone plays over Bluetooth.
//!
//! It holds the sound back a little, so that a part that comes late is there before it is
//! needed. It has no clock: whoever plays it pulls frames at the rate of the sound.
//!
//! **Two kinds of late.** A block that our own programs deliver late is only missing here for
//! a while. A packet that comes late over the radio is worse: the receive buffer of the sound
//! server runs dry first, writes silence into the sound and goes on with the late part behind
//! it. That silence is a *hole*: the sound is cut off in the middle of a wave on both sides,
//! which a pause of a song that went through a codec is not. A hole that has not been played
//! yet is taken out, and what was torn apart is joined again.
//!
//! **Length.** It starts with the length of the setting, grows when a hole was heard, up to a
//! limit, and gets shorter again when nothing happened for minutes. Its fill level is brought
//! back by playing up to 0.3 % faster or slower, about a twentieth of a semitone, or at once
//! in a real pause. The same evens out two clocks that do not run alike.
//!
//! Sound is 48 kHz stereo ([`AudioFormat::MEDIA`](carlink_core::media::AudioFormat::MEDIA)).

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::sync::OnceLock;

type Frame = [i16; 2];

const SILENT: Frame = [0; 2];
const PER_MS: usize = 48;
const SECOND: usize = 1_000 * PER_MS;
/// It never gets longer than this by itself.
const LIMIT: usize = 500 * PER_MS;
/// So much above the limit is cut out at once.
const SURPLUS: usize = 100 * PER_MS;
/// What is left after a hole was taken out. Sound arrives in portions of about 21 ms.
const FLOOR: usize = 40 * PER_MS;
/// Length of a fade: 5 ms.
const FADE: usize = 5 * PER_MS;
/// Length of a joint.
const JOINT: usize = 2 * PER_MS;
/// Up to this a sample is silence: rounding.
const ZERO: u16 = 1;
/// Quieter than this nobody hears a hole.
const LOUD: u16 = 150;
/// The shortest and longest hole that is taken out.
const HOLE: (usize, usize) = (72, 450 * PER_MS);
/// Silence that is longer is no hole, but a pause or the end.
const PAUSE: usize = 2 * SECOND;
/// An edge is judged by the 0.7 ms next to the silence, against 3 ms of the sound there: it
/// is torn when they are not quieter than a fifth. Tried on made-up music with ffmpeg's SBC,
/// AAC and resampler: 98 of 100 holes were found, and none of 450 hard mutes of a song was
/// taken for one. Half a millisecond more, and most of those after SBC would be.
const EDGE: usize = 32;
const BESIDE: usize = 3 * PER_MS;
const TORN: u32 = 5;
/// Real silence of this length may be made shorter or longer.
const STILL: usize = 50 * PER_MS;
/// The level goes up and down by this much with every portion that arrives.
const ROOM: usize = 15 * PER_MS;
/// The level is corrected when it is off by more than the first, until it is off by less
/// than the second.
const OFF: (f64, f64) = (ROOM as f64, 2.0 * PER_MS as f64);
/// The most that the speed is changed by, and the time in which an error would be gone.
const BEND: f64 = 0.003;
const EVEN_OUT: f64 = 20.0 * SECOND as f64;
/// A longer cushion gets shorter after this many calm seconds, by [`SHRINK`] each time.
const CALM: u32 = 300;
const CALM_AGAIN: u32 = 30;
const SHRINK: usize = 10 * PER_MS;

/// Samples of the interpolation filter, and its steps between two samples.
const TAPS: usize = 16;
const STEPS: usize = 256;
/// Samples of the filter before the one that is played.
const BEFORE: usize = TAPS / 2 - 1;

/// What happened since the last look. Lengths in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CushionStats {
    /// Holes that were taken out, so that nobody heard them.
    pub mended: u32,
    pub mended_ms: u32,
    /// Holes that were heard.
    pub gaps: u32,
    pub gaps_ms: u32,
    pub longest_ms: u32,
    /// Sound that was cut out because far too much was waiting.
    pub cut_ms: u32,
    /// The least that was left while it played.
    pub lowest_ms: Option<u32>,
}

impl CushionStats {
    /// Something happened that belongs into the log.
    pub fn trouble(&self) -> bool {
        self.mended > 0 || self.gaps > 0 || self.cut_ms > 0
    }
}

/// Silence in the sound that may be a hole.
#[derive(Debug, Clone, Copy)]
struct Hole {
    /// Its whole length so far.
    length: usize,
    /// Of that, what still waits here.
    waiting: usize,
    /// Frames that came after it; 0 while it goes on.
    after: usize,
    /// Loudest sample of the first [`EDGE`] and of all frames after it.
    near: u16,
    wide: u16,
}

/// See the module.
#[derive(Debug)]
pub struct Cushion {
    waiting: VecDeque<Frame>,
    start: usize,
    /// The length it has now.
    target: usize,
    playing: bool,
    /// Volume in steps of a fade, 0 to [`FADE`].
    volume: usize,

    /// The last frames that were played, for the filter.
    past: [Frame; BEFORE],
    /// How far the next frame lies between two samples, 0 to 1.
    between: f64,
    /// Added to `between` with each frame.
    bend: f64,
    correcting: bool,

    /// Loudness of the last sound that arrived, without the silence at its end.
    heard: VecDeque<u16>,
    /// Silent frames at the end of what arrived.
    zeros: usize,
    hole: Option<Hole>,

    /// Silent frames played in a row, and frames since the last loud one.
    still: usize,
    since_loud: usize,
    /// Frames of silence given while nothing was there, and while it gathered.
    missing: usize,
    gathered: usize,
    /// It ran dry in the middle of the sound.
    dry: bool,

    /// Fill level summed up over `measured` frames.
    level: u64,
    measured: usize,
    calm: u32,
    lowest: Option<usize>,
    stats: CushionStats,
}

impl Cushion {
    /// A cushion of `start_ms`, 50 to 500.
    pub fn new(start_ms: u32) -> Self {
        let start = (start_ms.clamp(50, 500) as usize) * PER_MS;
        Self {
            waiting: VecDeque::with_capacity(LIMIT + SURPLUS),
            start,
            target: start,
            playing: false,
            volume: 0,
            past: [SILENT; BEFORE],
            between: 0.0,
            bend: 0.0,
            correcting: false,
            heard: VecDeque::with_capacity(BESIDE + 1),
            zeros: 0,
            hole: None,
            still: 0,
            since_loud: usize::MAX,
            missing: 0,
            gathered: 0,
            dry: false,
            level: 0,
            measured: 0,
            calm: 0,
            lowest: None,
            stats: CushionStats::default(),
        }
    }

    /// `true` from the moment it has enough to play, until it runs dry.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// The length it has at the moment, ms.
    pub fn length_ms(&self) -> u32 {
        ms(self.target)
    }

    /// The sound that waits, ms.
    pub fn level_ms(&self) -> u32 {
        ms(self.waiting.len())
    }

    /// What happened since the last call.
    pub fn take_stats(&mut self) -> CushionStats {
        let mut stats = std::mem::take(&mut self.stats);
        stats.lowest_ms = self.lowest.take().map(ms);
        stats
    }

    /// Takes interleaved stereo in.
    pub fn push(&mut self, samples: &[i16]) {
        let (frames, _) = samples.as_chunks::<2>();
        for frame in frames {
            self.waiting.push_back(*frame);
            let loud = loudness(*frame);
            if loud <= ZERO {
                self.silent_arrived();
            } else {
                self.sound_arrived(loud);
            }
        }
        if self.waiting.len() > LIMIT + SURPLUS {
            let cut = self.waiting.len() - self.target;
            self.hole = None;
            self.cut_out(0, cut);
            self.stats.cut_ms += ms(cut);
        }
    }

    fn silent_arrived(&mut self) {
        self.zeros += 1;
        if let Some(hole) = &mut self.hole {
            if hole.after == 0 {
                hole.length += 1;
                hole.waiting += 1;
                if hole.length > PAUSE {
                    self.hole = None;
                }
                return;
            }
            self.after_hole(0);
        }
        if self.zeros == HOLE.0 && self.hole.is_none() && self.is_torn_off() {
            self.hole = Some(Hole {
                length: self.zeros,
                waiting: self.zeros.min(self.waiting.len()),
                after: 0,
                near: 0,
                wide: 0,
            });
        }
    }

    fn sound_arrived(&mut self, loud: u16) {
        if self.zeros >= HOLE.0 {
            self.heard.clear();
        } else {
            // A wave goes through zero.
            for _ in 0..self.zeros {
                note(&mut self.heard, 0);
            }
        }
        self.zeros = 0;
        note(&mut self.heard, loud);
        self.after_hole(loud);
    }

    /// The sound that arrived last ends in the middle of a wave.
    fn is_torn_off(&self) -> bool {
        let loudest = |frames: usize| self.heard.iter().rev().take(frames).copied().max();
        torn(
            loudest(EDGE).unwrap_or(0),
            loudest(BESIDE).unwrap_or(u16::MAX),
        )
    }

    /// Another frame after a hole. When there are enough, it is decided whether it was one.
    fn after_hole(&mut self, loud: u16) {
        let Some(hole) = &mut self.hole else {
            return;
        };
        hole.after += 1;
        if hole.after <= EDGE {
            hole.near = hole.near.max(loud);
        }
        hole.wide = hole.wide.max(loud);
        if hole.after < BESIDE {
            return;
        }
        let hole = *hole;
        self.hole = None;
        if torn(hole.near, hole.wide) {
            self.mend(hole);
        }
    }

    /// Takes out what is left of a hole. Without a pause in between, the sound after it goes
    /// on where the sound before it ended.
    fn mend(&mut self, hole: Hole) {
        let waits = self.waiting.len();
        // What is left for the next late packet: more when this one was heard already.
        let whole = hole.waiting == hole.length;
        let floor = if whole { FLOOR } else { self.target / 2 };
        let cut = if hole.length > HOLE.1 {
            0
        } else {
            hole.waiting.min(waits.saturating_sub(floor))
        };
        let at = waits.saturating_sub(hole.after + hole.waiting);
        if cut > 0 {
            if cut == hole.waiting {
                self.cut_out(at, cut);
            } else {
                self.waiting.drain(at..at + cut);
            }
        }
        if cut < hole.waiting {
            self.soften(at, hole.waiting - cut);
        }
        let rest = hole.length - cut;
        if rest == 0 {
            self.stats.mended += 1;
            self.stats.mended_ms += ms(hole.length).max(1);
        } else {
            self.gap(rest, hole.length + FLOOR);
        }
        self.measure_anew();
    }

    /// Fades the sound on both sides of the silence at `at`, as far as it still waits.
    fn soften(&mut self, at: usize, silent: usize) {
        let (before, after) = (at.min(FADE), at + silent);
        let behind = (self.waiting.len() - after).min(FADE);
        let quieter = |frame: &mut Frame, i: usize, length: usize| {
            let part = (i + 1) as f32 / (length + 1) as f32;
            *frame = frame.map(|s| (f32::from(s) * part) as i16);
        };
        let ends = self.waiting.range_mut(at - before..at).rev();
        ends.enumerate().for_each(|(i, f)| quieter(f, i, before));
        let begins = self.waiting.range_mut(after..after + behind);
        begins.enumerate().for_each(|(i, f)| quieter(f, i, behind));
    }

    /// Removes `cut` frames at `at`, with a short cross-fade over the joint.
    fn cut_out(&mut self, at: usize, cut: usize) {
        let joint = JOINT.min(at).min(self.waiting.len() - at - cut);
        let faded: Vec<Frame> = (0..joint)
            .map(|i| {
                let part = (i + 1) as f32 / (joint + 1) as f32;
                let (from, to) = (self.waiting[at - joint + i], self.waiting[at + cut + i]);
                [0, 1].map(|c| {
                    (f32::from(from[c]) * (1.0 - part) + f32::from(to[c]) * part).round() as i16
                })
            })
            .collect();
        self.waiting.drain(at - joint..at + cut);
        for (i, frame) in faded.into_iter().enumerate() {
            self.waiting[at - joint + i] = frame;
        }
        if joint == 0 {
            self.volume = 0;
        }
    }

    /// `heard` frames of silence were heard; `needed` would have covered them.
    fn gap(&mut self, heard: usize, needed: usize) {
        let heard = ms(heard).max(1);
        self.stats.gaps += 1;
        self.stats.gaps_ms += heard;
        self.stats.longest_ms = self.stats.longest_ms.max(heard);
        self.target = self.target.max(needed.min(LIMIT));
        self.calm = 0;
    }

    /// The next `frames` frames, interleaved. Silence while it gathers.
    pub fn pull(&mut self, frames: usize) -> Vec<i16> {
        let mut out = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            out.extend(self.next());
        }
        out
    }

    /// The sound stops at once: one fade, and what waits is forgotten.
    pub fn finish(&mut self) -> Vec<i16> {
        let mut out = Vec::with_capacity(FADE * 2);
        if self.playing {
            // Its end lies where the fade ends.
            self.hole = None;
            self.waiting.truncate(FADE);
            out = self.pull(self.waiting.len());
        }
        self.waiting.clear();
        self.playing = false;
        out
    }

    fn next(&mut self) -> Frame {
        if !self.playing && !self.gathers_enough() {
            return SILENT;
        }
        if self.waiting.is_empty() {
            self.playing = false;
            self.volume = 0;
            (self.missing, self.gathered) = (1, 0);
            self.dry = self.since_loud < BESIDE;
            (self.between, self.bend) = (0.0, 0.0);
            return SILENT;
        }
        self.watch_level();
        // A fade ends where the sound does.
        if self.distance_to_silence() <= self.volume {
            self.volume = self.volume.saturating_sub(1);
        } else {
            self.volume = (self.volume + 1).min(FADE);
        }
        let frame = self.play();
        if self.volume == FADE {
            return frame;
        }
        let part = self.volume as f32 / FADE as f32;
        frame.map(|s| (f32::from(s) * part) as i16)
    }

    /// Whether it may begin. After a hole half of the cushion will do: the sound comes back
    /// sooner, and the rest is made up for later.
    fn gathers_enough(&mut self) -> bool {
        let needed = if self.dry {
            self.target / 2
        } else {
            self.target
        };
        if self.waiting.is_empty() {
            self.missing = self.missing.saturating_add(1);
        } else {
            self.gathered += 1;
        }
        let gone = self.missing.saturating_add(self.gathered);
        // Not a hole any more.
        self.dry &= gone <= PAUSE;
        // What stays shorter than that is played too, a little later.
        if self.waiting.len() < needed && self.gathered <= 2 * self.target {
            return false;
        }
        if std::mem::take(&mut self.dry) {
            self.gap(gone, self.target + self.missing);
        }
        (self.missing, self.gathered) = (0, 0);
        self.playing = true;
        self.measure_anew();
        true
    }

    /// Frames until the sound stops: at a hole, or where nothing more is there.
    fn distance_to_silence(&self) -> usize {
        let waits = self.waiting.len();
        match &self.hole {
            Some(hole) if hole.waiting > 0 => waits.saturating_sub(hole.after + hole.waiting),
            _ => waits,
        }
    }

    /// The next frame with the speed of the moment.
    fn play(&mut self) -> Frame {
        let front = self.waiting[0];
        let still = self.still >= STILL && self.hole.is_none() && loudness(front) <= ZERO;
        if still && self.waiting.len() + ROOM < self.target {
            // A real pause gets a little longer.
            return SILENT;
        }
        if still && self.waiting.len() > self.target + 2 * ROOM {
            let more = self.waiting.get(1).is_some_and(|f| loudness(*f) <= ZERO);
            if more {
                self.step();
            }
        }
        if self.between == 0.0 && !self.correcting {
            self.bend = 0.0;
            self.step();
            return front;
        }
        let frame = self.filtered();
        let on = self.between + self.bend;
        if !self.correcting && (on >= 1.0 || on <= 0.0) {
            // On a sample again: from here on nothing is computed.
            self.step();
            if on >= 1.0 && !self.waiting.is_empty() {
                self.step();
            }
            (self.between, self.bend) = (0.0, 0.0);
            return frame;
        }
        if on >= 1.0 {
            self.step();
            if !self.waiting.is_empty() {
                self.step();
            }
            self.between = on - 1.0;
        } else if on < 0.0 {
            self.between = on + 1.0;
        } else {
            self.step();
            self.between = on;
        }
        frame
    }

    /// Goes one sample on.
    fn step(&mut self) {
        let waits = self.waiting.len();
        let Some(frame) = self.waiting.pop_front() else {
            return;
        };
        if let Some(hole) = &mut self.hole
            && hole.waiting > 0
            && waits <= hole.after + hole.waiting
        {
            hole.waiting -= 1;
        }
        let loud = loudness(frame);
        self.still = if loud <= ZERO { self.still + 1 } else { 0 };
        self.since_loud = if loud > LOUD {
            0
        } else {
            self.since_loud.saturating_add(1)
        };
        self.past.rotate_left(1);
        self.past[BEFORE - 1] = frame;
    }

    /// The value between two samples.
    fn filtered(&self) -> Frame {
        let place = self.between * STEPS as f64;
        let row = (place as usize).min(STEPS - 1);
        let part = (place - row as f64) as f32;
        let (a, b) = (&filter()[row], &filter()[row + 1]);
        let last = self.waiting.back().copied().unwrap_or(SILENT);
        let mut sum = [0.0f32; 2];
        for i in 0..TAPS {
            let frame = if i < BEFORE {
                self.past[i]
            } else {
                self.waiting.get(i - BEFORE).copied().unwrap_or(last)
            };
            let weight = a[i] + (b[i] - a[i]) * part;
            sum[0] += f32::from(frame[0]) * weight;
            sum[1] += f32::from(frame[1]) * weight;
        }
        sum.map(|s| s.round() as i16)
    }

    /// Looks at the fill level, and once a second chooses the speed.
    fn watch_level(&mut self) {
        let waits = self.waiting.len();
        self.lowest = Some(self.lowest.map_or(waits, |l| l.min(waits)));
        self.level += waits as u64;
        self.measured += 1;
        if self.measured < SECOND {
            return;
        }
        let off = self.level as f64 / self.measured as f64 - self.target as f64;
        self.measure_anew();
        self.correcting = off.abs() > if self.correcting { OFF.1 } else { OFF.0 };
        if self.correcting {
            self.bend = (off / EVEN_OUT).clamp(-BEND, BEND);
        }
        self.calm = self.calm.saturating_add(1);
        if self.calm >= CALM && self.target > self.start {
            self.target = (self.target - SHRINK).max(self.start);
            self.calm = CALM - CALM_AGAIN;
        }
    }

    fn measure_anew(&mut self) {
        (self.level, self.measured) = (0, 0);
    }
}

fn ms(frames: usize) -> u32 {
    u32::try_from(frames / PER_MS).unwrap_or(u32::MAX)
}

fn loudness(frame: Frame) -> u16 {
    frame[0].unsigned_abs().max(frame[1].unsigned_abs())
}

/// Right beside the silence the sound is about as loud as it is a little further away. A
/// codec spreads the end of a sound, so in a song it gets quieter first.
fn torn(near: u16, wide: u16) -> bool {
    near > LOUD && u32::from(near) * TORN >= u32::from(wide)
}

fn note(heard: &mut VecDeque<u16>, loud: u16) {
    if heard.len() == BESIDE {
        heard.pop_front();
    }
    heard.push_back(loud);
}

/// A sinc with a Blackman window for each step between two samples. The first row and the
/// last one are the samples themselves.
fn filter() -> &'static [[f32; TAPS]; STEPS + 1] {
    static FILTER: OnceLock<Box<[[f32; TAPS]; STEPS + 1]>> = OnceLock::new();
    FILTER.get_or_init(|| {
        let mut rows = Box::new([[0.0f32; TAPS]; STEPS + 1]);
        for (step, row) in rows.iter_mut().enumerate() {
            let between = step as f64 / STEPS as f64;
            let weights: [f64; TAPS] = std::array::from_fn(|i| {
                let x = i as f64 - BEFORE as f64 - between;
                let half = TAPS as f64 / 2.0;
                if x.abs() >= half {
                    return 0.0;
                }
                let sinc = if x == 0.0 {
                    1.0
                } else {
                    (PI * x).sin() / (PI * x)
                };
                let window =
                    0.42 + 0.5 * (PI * x / half).cos() + 0.08 * (2.0 * PI * x / half).cos();
                sinc * window
            });
            let all: f64 = weights.iter().sum();
            for (to, from) in row.iter_mut().zip(weights) {
                *to = (from / all) as f32;
            }
        }
        rows
    })
}

#[cfg(test)]
#[path = "cushion_tests.rs"]
mod tests;
