//! The large curve: how the engine answers the foot. It is a picture of the idea and
//! nobody measured it, so it has no numbers.

use carlink_core::{PedalLevel, PedalMode};
use egui::{Rect, pos2};

use super::mode_place;
use crate::motion::Motion;
use crate::ui::ink::{Kept, Page, part};

type Rgb = [u8; 3];

/// The colours of the modes from the softest to the sharpest, by night and by day. Green,
/// red and amber are taken: they mean something in every app.
const MODES: [[Rgb; 4]; 2] = [
    [
        [70, 208, 200],
        [104, 166, 255],
        [176, 140, 255],
        [255, 112, 178],
    ],
    [[0, 106, 104], [18, 84, 204], [100, 54, 200], [178, 18, 100]],
];
/// The line of a unit that says nothing.
const REST: [Rgb; 2] = [[120, 132, 160], [120, 128, 148]];
/// How sharp each mode answers in the middle of its levels, and by how much a level
/// changes that. 1 is a straight line.
const SHARP: [f32; 4] = [1.55, 2.2, 3.15, 4.5];
const LEVEL: f32 = 1.10;
/// Points along the curve.
const POINTS: usize = 90;

/// The colour of a place between the modes.
pub(super) fn rgb(at: f32, day: bool) -> Rgb {
    let inks = &MODES[usize::from(day)];
    let at = at.clamp(0.0, 3.0);
    let n = (at.floor() as usize).min(2);
    mix(inks[n], inks[n + 1], at - n as f32)
}

fn mix(a: Rgb, b: Rgb, share: f32) -> Rgb {
    std::array::from_fn(|c| (f32::from(a[c]) + (f32::from(b[c]) - f32::from(a[c])) * share) as u8)
}

/// How sharp a mode with a level answers.
fn sharpness(mode: usize, level: i8) -> f32 {
    SHARP[mode.min(3)] * LEVEL.powi(i32::from(level))
}

/// The answer, 0 to 1, to a foot that is down by `foot`.
fn answer(foot: f32, sharp: f32) -> f32 {
    1.0 - (1.0 - foot).max(0.0).powf(sharp)
}

/// What the curve shows in this picture, on its way to what is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shown {
    /// Where it is between the modes, for the colour.
    mode: f32,
    sharp: f32,
    /// 0: it lies on its foot, for the unit says nothing. 1: it stands.
    lift: f32,
    /// 0: only asked. 1: the unit has said so.
    sure: f32,
}

impl Shown {
    pub(super) fn follow(
        motion: &mut Motion,
        mode: Option<PedalMode>,
        level: Option<PedalLevel>,
        sure: bool,
    ) -> Self {
        let place = mode.map_or(1, mode_place);
        let sharp = sharpness(place, level.map_or(0, PedalLevel::get));
        let up = f32::from(u8::from(mode.is_some()));
        Self {
            mode: motion.needle("pedal-mode", place as f32),
            // Every step of it looks alike: a sharp curve moves less for the same amount.
            sharp: motion.needle("pedal-sharp", sharp.ln()).exp(),
            lift: motion.needle("pedal-lift", up),
            sure: motion.level("pedal-sure", f32::from(u8::from(sure))),
        }
    }

    pub(super) fn rgb(&self, day: bool) -> Rgb {
        rgb(self.mode, day)
    }

    /// Small enough steps that no eye sees them.
    fn key(&self) -> [i32; 4] {
        [self.mode, self.sharp, self.lift, self.sure].map(|v| (v * 1000.0).round() as i32)
    }
}

/// The form of the curve, kept while nothing changes.
#[derive(Debug, Default)]
pub(super) struct Curve {
    form: Kept<([i32; 4], bool, [i32; 4])>,
}

impl Curve {
    /// How often it was worked out.
    #[cfg(test)]
    pub(super) fn made(&self) -> usize {
        self.form.made
    }

    pub(super) fn draw(&mut self, page: &Page<'_>, plot: Rect, shown: &Shown) {
        let day = page.ink.day;
        let place = [plot.left(), plot.top(), plot.right(), plot.bottom()].map(|v| v as i32);
        let form = self
            .form
            .get(page.pen.g, (shown.key(), day, place), |form| {
                let faint = page.ink.faint(0.28);
                let (lift, rgb) = (shown.lift, shown.rgb(day));
                let rgb = mix(REST[usize::from(day)], rgb, lift);
                let at = |foot: f32, sharp: f32| {
                    let high = plot.height() * lift * answer(foot, sharp);
                    [plot.left() + plot.width() * foot, plot.bottom() - high]
                };
                // More points where it bends most.
                let line: Vec<[f32; 2]> = (0..=POINTS)
                    .map(|n| at((n as f32 / POINTS as f32).powf(1.7), shown.sharp))
                    .collect();
                let solid = 0.45 + 0.55 * shown.sure;
                if lift > 0.0 {
                    let high = form.px(plot.height());
                    let foot = form.place([0.0, plot.bottom()]).y;
                    let most = if day { 0.20 } else { 0.30 } * lift * solid;
                    let points: Vec<_> = line.iter().map(|at| form.place(*at)).collect();
                    // It ends in the light at the end of the line, without an edge.
                    let (from, to) = (
                        form.place([plot.left(), 0.0]).x,
                        form.place([plot.right(), 0.0]).x,
                    );
                    let mesh = form.mesh();
                    let first = mesh.vertices.len() as u32;
                    for at in &points {
                        let t = ((to - at.x) / (to - from) / 0.22).clamp(0.0, 1.0);
                        let fade = t * t * (3.0 - 2.0 * t);
                        let share = most * ((foot - at.y) / high).clamp(0.0, 1.0).powf(1.4) * fade;
                        mesh.colored_vertex(*at, part(rgb, share));
                        mesh.colored_vertex(pos2(at.x, foot), part(rgb, 0.0));
                    }
                    for k in (0..POINTS as u32 * 2).map(|k| first + k) {
                        mesh.add_triangle(k, k + 1, k + 2);
                    }
                    // The answer without the unit: as far as the foot, so far the engine.
                    let dash = |n: usize| {
                        let from = n as f32 / 44.0;
                        [from, from + 0.5 / 44.0].map(|foot| at(foot, 1.0))
                    };
                    let ink = page.ink.faint(0.42 * lift);
                    for [from, to] in (0..44).map(dash) {
                        form.line(from, to, 2.0, ink);
                    }
                }
                let glow = if day { 0.5 } else { 1.0 } * solid * (0.25 + 0.75 * lift);
                form.halo(&line, 44.0, rgb, 0.34 * glow);
                let core = 3.0 + 3.5 * shown.sure * lift;
                let ink = part(rgb, 0.65 + 0.35 * solid);
                form.ribbon(&line.iter().map(|at| (*at, core, ink)).collect::<Vec<_>>());
                form.hairline(plot.left(), plot.right(), plot.bottom(), faint);
                if lift > 0.0 {
                    let end = at(1.0, shown.sharp);
                    form.glow(end, 40.0, rgb, 0.7 * glow);
                    let white = page.ink.either(([255; 3], lift), (rgb, lift));
                    form.disc(end, 5.0 + 3.0 * shown.sure, white);
                }
            });
        page.show(&form);
    }
}

/// The curve of one mode, small, beside its words.
pub(super) fn small(page: &Page<'_>, r: Rect, mode: PedalMode) {
    let place = mode_place(mode);
    let (rgb, sharp) = (rgb(place as f32, page.ink.day), sharpness(place, 0));
    page.draw(|form| {
        let at = |n: usize| {
            let foot = (n as f32 / 30.0).powf(1.7);
            pos2(
                r.left() + r.width() * foot,
                r.bottom() - r.height() * answer(foot, sharp),
            )
        };
        let line: Vec<_> = (0..=30).map(at).collect();
        let (points, foot) = (
            line.iter()
                .map(|at| form.place([at.x, at.y]))
                .collect::<Vec<_>>(),
            form.place([0.0, r.bottom()]).y,
        );
        let high = form.px(r.height());
        form.area_px(&points, foot, |y| {
            part(rgb, 0.34 * ((foot - y) / high).clamp(0.0, 1.0))
        });
        // The pedal without the unit, as on the first page.
        let plain = |foot: f32| [r.left() + r.width() * foot, r.bottom() - r.height() * foot];
        for n in 0..14 {
            let from = n as f32 / 14.0;
            let ink = page.ink.faint(0.42);
            form.line(plain(from), plain(from + 0.5 / 14.0), 2.0, ink);
        }
        for (wide, share) in [(14.0, 0.14), (5.0, 1.0)] {
            let band = |at: &egui::Pos2| ([at.x, at.y], wide, part(rgb, share));
            form.ribbon(&line.iter().map(band).collect::<Vec<_>>());
        }
        form.hairline(r.left(), r.right(), r.bottom(), page.ink.faint(0.28));
    });
}

/// The corners of a star around a place.
pub(super) fn star([cx, cy]: [f32; 2], radius: f32) -> [[f32; 2]; 10] {
    std::array::from_fn(|n| {
        let turn = (n as f32 * 36.0).to_radians();
        let r = if n % 2 == 0 { radius } else { radius * 0.47 };
        [cx + r * turn.sin(), cy - r * turn.cos()]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far apart two curves are at their widest, of the height.
    fn apart(a: f32, b: f32) -> f32 {
        (0..=100)
            .map(|n| (answer(n as f32 / 100.0, a) - answer(n as f32 / 100.0, b)).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn every_step_bends_the_curve_a_little_more() {
        for mode in 0..4 {
            for level in PedalLevel::MIN.get()..PedalLevel::MAX.get() {
                let [now, next] = [level, level + 1].map(|l| sharpness(mode, l));
                assert!(now >= 1.0, "never softer than without the unit");
                assert!(apart(now, next) >= 0.03, "mode {mode}, {level}");
            }
            if mode < 3 {
                assert!(apart(sharpness(mode, 0), sharpness(mode + 1, 0)) >= 0.12);
            }
        }
    }

    #[test]
    fn a_curve_begins_and_ends_like_the_foot() {
        for sharp in [1.0, 2.0, 6.0] {
            assert_eq!([answer(0.0, sharp), answer(1.0, sharp)], [0.0, 1.0]);
        }
        assert!((answer(0.4, 1.0) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn a_colour_between_two_modes_is_between_theirs() {
        for day in [false, true] {
            for (n, mode) in MODES[usize::from(day)].into_iter().enumerate() {
                assert_eq!(rgb(n as f32, day), mode);
            }
            let half = rgb(0.5, day);
            let [a, b] = [MODES[usize::from(day)][0], MODES[usize::from(day)][1]];
            for c in 0..3 {
                assert!((a[c].min(b[c])..=a[c].max(b[c])).contains(&half[c]));
            }
        }
    }
}
