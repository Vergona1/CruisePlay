//! The round instruments of the details: a gauge with a scale, a compass, and the height
//! that the dish looks to, seen from the side.

use egui::Color32;

use carlink_core::StarlinkStatus;

use super::NOTHING;
use super::graph::scale_top;
use crate::icons::IconKind;

use super::ink::{
    DEGREES, Form, GAUGE, HAZE, HEAD, Ink, Kept, Page, SHINE, Side, TIGHT, WORDS, on_circle,
};
use super::sky::compass_point;
use crate::motion::Motion;

/// A gauge begins and ends at the lower left and the lower right, degrees from up.
const FROM: f32 = -135.0;
const TO: f32 = 135.0;
const TICK: f32 = 4.5;
/// The letters of the compass stand this far inside of its ring.
const LETTERS: f32 = 17.0;
/// How far off a direction may be is shown up to here, to each side, degrees.
const WIDEST: f32 = 90.0;
/// The marks for the best aim, to each side, degrees.
const BEST_SIDE: f32 = 8.0;
const BEST_HIGH: f32 = 7.0;
/// The stem below the dish.
const STEM: f32 = 32.0;

/// The kept forms.
#[derive(Debug, Default)]
pub(super) struct Dials {
    power: Kept<GaugeOf>,
    signal: Kept<GaugeOf>,
    side: Kept<DialOf<(f32, Option<f32>)>>,
    high: Kept<DialOf<f32>>,
    pub all_well: Kept<([f32; 3], Ink)>,
}

/// What the form of a dial depends on: its place, where its needle is, and the best aim.
type DialOf<T> = ([f32; 3], Ink, Option<T>, Option<f32>);

/// What the form of a gauge depends on.
type GaugeOf = ([f32; 3], Ink, Option<f32>, Option<f32>, bool);

/// A number in a ring of ticks that are lit up to its share.
struct Gauge<'a> {
    /// Its middle and its radius.
    at: [f32; 3],
    share: Option<f32>,
    /// A mark outside of the ring.
    peak: Option<f32>,
    bad: bool,
    value: &'a str,
    caption: &'a str,
    /// What its scale ends with, when that is known.
    top: Option<f32>,
}

impl Dials {
    /// How often the power and the compass were worked out.
    #[cfg(test)]
    pub(super) fn made(&self) -> [usize; 2] {
        [self.power.made, self.side.made]
    }

    /// How much power it takes, and the most in the shown time.
    pub(super) fn power(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        at: [f32; 3],
        now: Option<f32>,
        peak: Option<f32>,
    ) {
        let top = scale_top(peak.unwrap_or(0.0).max(now.unwrap_or(0.0)), 50.0);
        let now = now.map(|watts| watts.max(0.0).round());
        let value = now.map_or(NOTHING.to_owned(), |watts| format!("{watts:.0}"));
        let gauge = Gauge {
            at,
            share: now.map(|watts| motion.needle("power now", watts / top)),
            peak: peak.map(|watts| motion.needle("power peak", watts / top)),
            bad: false,
            value: &value,
            caption: if now.is_some() { "W" } else { "" },
            top: now.or(peak).map(|_| top),
        };
        gauge.draw(page, &mut self.power);
    }

    /// How good the signal is, and a word for it.
    pub(super) fn signal(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        at: [f32; 3],
        share: Option<f32>,
        (word, bad): (&str, bool),
    ) {
        let share = share.map(|share| share.clamp(0.0, 100.0).round());
        let value = share.map_or(NOTHING.to_owned(), |share| format!("{share:.0}%"));
        let gauge = Gauge {
            at,
            share: share.map(|share| motion.needle("signal", share / 100.0)),
            peak: None,
            bad,
            value: &value,
            caption: word,
            top: share.map(|_| 100.0),
        };
        gauge.draw(page, &mut self.signal);
    }

    /// The direction on a compass. `best` is where it should look to.
    pub(super) fn compass(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        at: [f32; 3],
        status: &StarlinkStatus,
        best: Option<f32>,
    ) {
        let (p, [cx, cy, radius]) = (&page.pen.p, at);
        let aim = &status.aim;
        let deg = aim.azimuth.map(whole_turn);
        let off = aim.uncertainty.map(|off| off.round().clamp(0.0, WIDEST));
        let needle = deg.map(|deg| (motion.bearing("aim side", deg), off));
        let key = (at, page.ink, needle, best);
        let form = self.side.get(page.pen.g, key, |form| {
            compass(form, at, page.ink, p.background, needle, best);
        });
        page.show(&form);
        for (letter, turn) in [("N", 0.0), ("E", 90.0), ("S", 180.0), ("W", 270.0)] {
            let [x, y] = on_circle([cx, cy], radius - LETTERS, turn);
            let (font, ink) = if turn == 0.0 {
                (HEAD, p.text)
            } else {
                (WORDS, p.text_dim)
            };
            page.put([x, y + 12.0], Side::Middle, letter, font, ink);
        }
        let Some(deg) = deg else {
            page.put([cx, cy + 12.0], Side::Middle, NOTHING, DEGREES, p.text_dim);
            return;
        };
        // The sign for degrees stands beside the middle.
        let words = format!("{deg:.0}°");
        page.put([cx + 4.0, cy + 12.0], Side::Middle, &words, DEGREES, p.text);
        let words = compass_point(deg);
        page.put([cx, cy + 49.0], Side::Middle, words, WORDS, p.text_dim);
    }

    /// The height above the horizon: the dish from the side, on the ground at `at`, with
    /// the number at `number`.
    pub(super) fn height(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        at: [f32; 3],
        number: [f32; 2],
        status: &StarlinkStatus,
        best: Option<f32>,
    ) {
        let p = &page.pen.p;
        let deg = status.aim.elevation.map(f32::round);
        let needle = deg.map(|deg| motion.needle("aim high", deg.clamp(-90.0, 90.0)));
        let key = (at, page.ink, needle, best);
        let form = self.high.get(page.pen.g, key, |form| {
            height(form, at, page.ink, p.text_dim, needle, best);
        });
        page.show(&form);
        let Some(deg) = deg else {
            page.put(number, Side::Middle, NOTHING, DEGREES, p.text_dim);
            return;
        };
        let words = format!("{deg:.0}°");
        let wide = page.put(number, Side::Middle, &words, DEGREES, p.text);
        let beside = [number[0] + wide / 2.0 + 8.0, number[1]];
        page.put(beside, Side::Left, "up", WORDS, p.text_dim);
    }
}

/// So that no 360 is written.
pub(super) fn whole_turn(deg: f32) -> f32 {
    deg.round().rem_euclid(360.0)
}

/// A tick inwards from a circle.
fn tick(form: &mut Form, c: [f32; 2], radius: f32, deg: f32, long: f32, wide: f32, ink: Color32) {
    let ends = [radius, radius - long].map(|radius| on_circle(c, radius, deg));
    form.line(ends[0], ends[1], wide, ink);
}

/// How far below the middle of a gauge its number and its caption stand.
fn under(radius: f32) -> [f32; 2] {
    if radius < 120.0 {
        [20.0, 56.0]
    } else {
        [26.0, 66.0]
    }
}

impl Gauge<'_> {
    fn draw(&self, page: &Page<'_>, kept: &mut Kept<GaugeOf>) {
        let (p, [cx, cy, radius]) = (&page.pen.p, self.at);
        let key = (self.at, page.ink, self.share, self.peak, self.bad);
        let form = kept.get(page.pen.g, key, |form| self.form(form, page.ink));
        page.show(&form);
        // The caption stands on the same line whatever it says: between the ticks there is
        // less and less room below the middle.
        let [number, down] = under(radius);
        let at = [cx, cy + number];
        if self.value == NOTHING {
            page.put(at, Side::Middle, self.value, GAUGE, p.text_dim);
        } else if self.value.ends_with('%') {
            page.put(at, Side::Middle, self.value, GAUGE, p.text);
        } else {
            page.figures(at, Side::Middle, self.value, GAUGE, p.text);
        }
        let room = 2.0 * ((radius - 14.0).powi(2) - down * down).max(0.0).sqrt() - 24.0;
        let tight = page.width(self.caption, WORDS) > room;
        let font = if tight { TIGHT } else { WORDS };
        let ink = if self.bad { p.text } else { p.text_dim };
        page.put([cx, cy + down], Side::Middle, self.caption, font, ink);
        if self.bad {
            // Above the number: beside the word there is no room.
            let y = cy + number - 87.0;
            page.pen.icon(IconKind::Warning, cx, y, 38.0, p.warning);
        }
        if let Some(top) = self.top {
            let [x, y] = on_circle([0.0; 2], radius, TO);
            for (at, end) in [(cx - x, 0.0), (cx + x, top)] {
                let at = [at, cy + y + 43.0];
                page.put(at, Side::Middle, &format!("{end:.0}"), TIGHT, p.text_dim);
            }
        }
    }

    fn form(&self, form: &mut Form, ink: Ink) {
        let ([cx, cy, radius], c) = (self.at, [self.at[0], self.at[1]]);
        let turn = |share: f32| FROM + (TO - FROM) * share.clamp(0.0, 1.0);
        let to = self.share.map(turn);
        let colour = |share| {
            if self.bad {
                ink.amber(share)
            } else {
                ink.ice(share)
            }
        };
        if !ink.day {
            form.glow([cx, cy], radius * 1.25, HAZE, 0.16);
        }
        let outer = radius + 9.0;
        form.arc(c, outer, [FROM, TO], 1.0, ink.faint(0.18));
        let ticks = ((TO - FROM) / TICK).round() as usize;
        for n in 0..=ticks {
            let deg = FROM + TICK * n as f32;
            let main = n % 6 == 0;
            let long = if main { 20.0 } else { 14.0 };
            let lit = to.filter(|to| deg <= to + 0.1);
            let (wide, ink) = match lit {
                Some(to) => (3.0, colour(0.45 + 0.55 * (deg - FROM) / (to - FROM + 1.0))),
                None if main => (2.2, ink.faint(0.42)),
                None => (1.6, ink.faint(0.22)),
            };
            tick(form, c, radius, deg, long, wide, ink);
        }
        if let Some(to) = to {
            if to > FROM {
                if !ink.day {
                    form.arc(c, outer, [FROM, to], 10.0, colour(0.18));
                }
                form.arc(c, outer, [FROM, to], 3.0, colour(1.0));
            }
            let end = on_circle(c, outer, to);
            if ink.day {
                form.disc(end, 5.5, colour(1.0));
            } else {
                let light = if self.bad {
                    [255, 176, 46]
                } else {
                    [156, 196, 255]
                };
                form.glow(end, 18.0, light, 0.70);
                form.disc(end, 5.5, Color32::WHITE);
            }
        }
        if let Some(peak) = self.peak {
            let ends = [4.0, 22.0].map(|by| on_circle(c, radius + by, turn(peak)));
            let ink = ink.either(([255; 3], 1.0), ([0; 3], 1.0));
            form.line(ends[0], ends[1], 3.0, ink);
        }
    }
}

fn compass(
    form: &mut Form,
    [cx, cy, radius]: [f32; 3],
    ink: Ink,
    ground: Color32,
    needle: Option<(f32, Option<f32>)>,
    best: Option<f32>,
) {
    let c = [cx, cy];
    if !ink.day {
        form.glow(c, radius * 1.25, HAZE, 0.16);
    }
    for deg in (0..360).step_by(5) {
        let deg = deg as f32;
        // The letters have the places of the quarters.
        if (deg % 90.0).min(90.0 - deg % 90.0) < 8.0 {
            continue;
        }
        let main = deg % 30.0 == 0.0;
        let (wide, ink) = if main {
            (2.2, ink.faint(0.75))
        } else {
            (1.6, ink.faint(0.30))
        };
        tick(
            form,
            c,
            radius,
            deg,
            if main { 20.0 } else { 14.0 },
            wide,
            ink,
        );
    }
    form.ring(c, radius + 7.0, 1.0, ink.faint(0.18));
    if let Some(best) = best {
        let ends = [best - BEST_SIDE, best + BEST_SIDE];
        form.arc(c, radius + 8.0, ends, 8.0, ink.well(1.0));
    }
    if let Some((to, off)) = needle {
        // How far off it may be: the arc goes on behind the letters. Nothing is said when
        // the dish did not tell it.
        if let Some(off) = off.filter(|off| *off > 0.0) {
            form.arc(c, radius + 3.5, [to - off, to + off], 5.0, ink.needle());
        }
        if !ink.day {
            form.glow(on_circle(c, radius + 16.0, to), 30.0, SHINE, 0.50);
        }
        let corners = [(3.0, 0.0), (27.0, -4.6), (27.0, 4.6)];
        let corners = corners.map(|(by, turn)| on_circle(c, radius + by, to + turn));
        // An edge in the colour of the ground parts it from the marks below it.
        form.plate(&corners, ground, (3.0, ground));
        form.plate(&corners, ink.needle(), (0.0, ground));
    }
}

fn height(
    form: &mut Form,
    [left, foot, radius]: [f32; 3],
    ink: Ink,
    dim: Color32,
    needle: Option<f32>,
    best: Option<f32>,
) {
    let c = [left, foot];
    let near = ink.either(([60, 104, 230], 0.34), ([90, 130, 230], 0.20));
    let far = ink.either(([40, 70, 170], 0.05), ([90, 130, 230], 0.04));
    form.radial(c, [0.0, 90.0], 1.0, &[(0.0, near), (radius, far)]);
    let to = needle.map(|deg| 90.0 - deg);
    for n in 0..=18 {
        let deg = n as f32 * 5.0;
        let main = n % 3 == 0;
        let (wide, ink) = match to {
            Some(to) if (deg - to).abs() <= 4.0 => (3.4, ink.needle()),
            _ if main => (2.2, ink.faint(0.75)),
            _ => (1.6, ink.faint(0.30)),
        };
        tick(
            form,
            c,
            radius,
            deg,
            if main { 20.0 } else { 14.0 },
            wide,
            ink,
        );
    }
    form.arc(c, radius + 7.0, [0.0, 90.0], 1.0, ink.faint(0.18));
    if let Some(best) = best {
        let mid = 90.0 - best.clamp(0.0, 90.0);
        let ends = [(mid - BEST_HIGH).max(0.0), (mid + BEST_HIGH).min(90.0)];
        form.arc(c, radius + 7.0, ends, 8.0, ink.well(1.0));
    }
    // It stands on its stem and looks along the beam.
    let head = [left, foot - STEM];
    if let Some(to) = to {
        let end = on_circle(c, radius - 24.0, to);
        let long = (end[0] - head[0]).hypot(end[1] - head[1]);
        let wide = 2.0 * long * 5.0_f32.to_radians().tan();
        let from = ink.either(([255; 3], 0.04), ([30, 88, 214], 0.05));
        let far = ink.either(([255; 3], 0.42), ([30, 88, 214], 0.45));
        form.ribbon(&[(head, 0.0, from), (end, wide, far)]);
        form.line(head, end, 2.0, ink.needle());
    }
    form.line(c, head, 5.0, dim);
    let lean = to.unwrap_or(0.0);
    let ends = [-90.0, 90.0].map(|turn| on_circle(head, 33.0, lean + turn));
    let colour = match to {
        Some(_) => ink.either(([255; 3], 1.0), ([48, 64, 110], 1.0)),
        None => ink.faint(0.45),
    };
    if to.is_some() {
        for end in ends {
            form.disc(end, 4.0, colour);
        }
    }
    form.line(ends[0], ends[1], 8.0, colour);
    form.line(
        [left - 44.0, foot + 1.0],
        [left + radius + 16.0, foot + 1.0],
        2.4,
        dim,
    );
}

/// A check in a ring of ticks: nothing is wrong. `at` is its middle and its radius.
pub(super) fn all_well(form: &mut Form, at: [f32; 3], ink: Ink, every: usize) {
    let ([cx, cy, radius], c) = (at, [at[0], at[1]]);
    if !ink.day {
        form.glow(c, radius * 1.75, [52, 199, 89], 0.22);
    }
    for (n, deg) in (0..360).step_by(every).enumerate() {
        let long = if n % 3 == 0 { 20.0 } else { 14.0 };
        tick(form, c, radius, deg as f32, long, 2.3, ink.well(0.90));
    }
    let side = radius;
    let check = [(-0.30, 0.02), (-0.08, 0.24), (0.32, -0.22)];
    let check = check.map(|(x, y)| [cx + x * side, cy + y * side]);
    form.path(&check, side * 0.1, ink.well(1.0));
}
