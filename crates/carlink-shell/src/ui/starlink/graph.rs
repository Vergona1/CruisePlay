//! A graph of the last 15 minutes: one column for each step of five seconds, or a line for
//! the delay, with marks where pings were lost.
//!
//! Nothing is smoothed and no steps are put together. Every step has a place with edges on
//! whole pixels, and a new step moves all of them on by exactly one place, so nothing
//! shimmers. On the screens of the car every place has the same width. The scale has
//! fixed steps, so a new peak seldom changes it, and then it glides.

use egui::{Color32, Pos2, Rect, pos2};

use carlink_core::{DishGraph, StarlinkHistory};

use super::ink::{EMBER, Form, Ink, Kept, Page, SHINE};
use crate::motion::Motion;

/// The steps that a graph shows, and the minutes they are.
pub(super) const STEPS: usize = 180;
const MINUTES: usize = 15;
/// Fewer lost pings than this in the worst second of a step are not marked, percent.
pub(super) const LOST: f32 = 15.0;
/// With more than this the internet was gone: a dropout, as the daemon counts them.
const GONE: f32 = 50.0;
/// How much paler the mark of a smaller loss is.
const PALE: f32 = 0.5;
/// A column is at least this high, px: a quiet time is a fine dotted line.
const LEAST: f32 = 2.0;
/// The oldest column has this part of its colour.
const OLD: f32 = 0.80;
/// A peak has this part of the colour of its mean, by night and by day. With the bursts of a
/// usual household the mean is a few pixels high, and the peaks are the whole picture.
const PEAK: [f32; 2] = [0.60, 0.55];
/// The light beside a dropout, px of the design. It takes a third of the free space at
/// most, and none where there is less than this: what lies between has to stay black.
const GLOW: f32 = 12.0;
/// The most points of a line in one area. A longer line goes on in the next.
const PIECE: usize = 100;
/// The point of now is brighter for this time after a new step, ms.
const NEW_MS: f32 = 400.0;

/// The next larger one of the fixed steps of a scale.
pub(super) fn scale_top(most: f32, least: f32) -> f32 {
    const STEPS: [f32; 10] = [1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 7.5, 10.0];
    let most = if most.is_finite() {
        most.max(least)
    } else {
        least
    };
    let ten = 10_f32.powf(most.max(0.001).log10().floor());
    let step = STEPS.iter().find(|step| *step * ten >= most * 0.999);
    step.unwrap_or(&10.0) * ten
}

/// The highest value in a graph.
pub(super) fn peak(graph: &DishGraph) -> Option<f32> {
    graph.iter().flatten().map(|p| p.peak).reduce(f32::max)
}

/// The colour of a mark for lost pings. A loss that was no dropout is paler.
pub(super) fn lost_ink(ink: Ink, gone: bool) -> Color32 {
    ink.amber(if gone { 1.0 } else { PALE })
}

/// The colour of a peak above its mean, which is paler the older it is.
fn peak_ink(ink: Ink, age: f32) -> Color32 {
    ink.ice(age * PEAK[usize::from(ink.day)])
}

/// How a graph shows its values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    Columns,
    /// A line, with lost pings as columns over it.
    Line,
}

/// What a graph is about.
pub(super) struct Plot<'a> {
    pub name: &'static str,
    pub look: Look,
    pub values: &'a DishGraph,
    /// The least upper end of its scale.
    pub least: f32,
    /// Dropouts are marked: in the graph of a line, else below the columns.
    pub lost: bool,
}

/// A graph and the form it had last.
#[derive(Debug, Default)]
pub(super) struct Graph {
    pub form: Kept<Shown>,
    /// The light of now: its place, how new it is, and its colours.
    point: Kept<([f32; 2], f32, Ink)>,
    /// The number of the newest step, and since when it is shown, ms.
    pub newest: Option<(u64, u64)>,
}

/// All that the form depends on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Shown {
    /// The box of the columns on the screen.
    place: Rect,
    look: Look,
    line: DishGraph,
    lost: DishGraph,
    top: f32,
    ink: Ink,
}

impl Graph {
    /// Draws the values into `r`, whose lower edge is 0.
    pub(super) fn draw(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        r: Rect,
        history: &StarlinkHistory,
        plot: &Plot<'_>,
    ) {
        let g = &page.pen.g;
        let most = peak(plot.values);
        let lost = plot.lost.then_some(&history.drop_pct);
        let top = motion.level(plot.name, scale_top(most.unwrap_or(0.0), plot.least));
        let on = g.rect(r);
        let (right, foot) = (on.right().round(), on.bottom().round());
        let from = pos2(on.left().round(), on.top().round());
        let shown = Shown {
            place: Rect::from_min_max(from, pos2(right, foot)),
            look: plot.look,
            line: newest(plot.values),
            lost: lost.map(newest).unwrap_or_default(),
            top,
            ink: page.ink,
        };
        let end = shown.now();
        let form = shown.clone();
        let form = self.form.get(*g, shown, |to| form.draw(to));
        page.show(&form);
        let Some(end) = end else {
            self.newest = None;
            return;
        };

        // The light of now, a moment brighter when a step is new.
        let seconds = history.first + u64::from(history.seconds);
        let step = seconds.div_ceil(u64::from(history.step_s.max(1)));
        let since = match self.newest {
            Some((last, since)) if last == step => since,
            Some(_) => motion.now(),
            None => 0,
        };
        self.newest = Some((step, since));
        let gone = motion.now().saturating_sub(since) as f32 / NEW_MS;
        let fresh = if gone < 1.0 && since > 0 && !motion.rests() {
            motion.moves();
            1.0 - gone
        } else {
            0.0
        };
        let at = g.back(Rect::from_pos(end)).min;
        let at = [at.x - 1.0, at.y];
        let ink = page.ink;
        let form = self.point.get(*g, (at, fresh, ink), |form| {
            if !ink.day {
                form.glow(at, 16.0 + 10.0 * fresh, SHINE, 0.7 + 0.3 * fresh);
            }
            let ink = ink.either(([255; 3], 1.0), ([0; 3], 1.0));
            form.disc(at, 4.5 + 1.5 * fresh, ink);
        });
        page.show(&form);
    }

    /// It leaves the picture: when it comes again nothing about it is new.
    pub(super) fn begin(&mut self) {
        self.newest = None;
    }
}

/// The steps that have room.
fn newest(all: &DishGraph) -> DishGraph {
    all[all.len().saturating_sub(STEPS)..].to_vec()
}

impl Shown {
    /// The left edge of a step: the newest one has the last place.
    fn x(&self, steps: usize, n: usize) -> f32 {
        self.place.right() - ((steps - n) as f32 * self.pitch()).round()
    }

    /// The width of a place.
    fn pitch(&self) -> f32 {
        self.place.width() / STEPS as f32
    }

    fn y(&self, value: f32) -> f32 {
        let share = value / self.top.max(f32::EPSILON);
        let share = if share.is_finite() {
            share.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.place.bottom() - (self.place.height() * share).round().max(LEAST)
    }

    /// Where a column ends. A pixel parts it from the next where there is room for that.
    fn end(&self, steps: usize, n: usize) -> f32 {
        let pitch = (self.pitch() + 0.01).floor();
        if pitch < 3.0 {
            self.x(steps, n + 1)
        } else {
            self.x(steps, n) + pitch - 1.0
        }
    }

    /// Where the last value ends.
    fn now(&self) -> Option<Pos2> {
        let last = self.line.last().copied().flatten()?;
        Some(pos2(self.place.right(), self.y(last.mean)))
    }

    fn draw(&self, form: &mut Form) {
        self.scale(form);
        match self.look {
            Look::Columns => {
                self.columns(form);
                for mark in self.marks() {
                    form.quad_px(mark, [lost_ink(self.ink, true); 4]);
                }
            }
            Look::Line => {
                // The light of the dropouts is behind the line, which stays white.
                let bars = self.bars();
                self.glows(form, &bars);
                self.line(form);
                for (bar, gone) in bars {
                    form.quad_px(bar, [lost_ink(self.ink, gone); 4]);
                }
            }
        }
    }

    /// Thin lines at the top and in the middle, and a ruler with a tick for each minute.
    fn scale(&self, form: &mut Form) {
        let r = self.place;
        for (down, share) in [(0.0, 0.16), (0.5, 0.10)] {
            let y = (r.top() + r.height() * down).round();
            let line = Rect::from_min_max(pos2(r.left(), y), pos2(r.right(), y + 1.0));
            form.quad_px(line, [self.ink.faint(share); 4]);
        }
        let size = form.px(1.0);
        for minute in 0..=MINUTES {
            let x = (r.right() - r.width() * minute as f32 / MINUTES as f32).round();
            let (wide, high, share) = if minute % 5 == 0 {
                (2.0, 10.0, 0.70)
            } else {
                (1.0, 5.0, 0.35)
            };
            let x = (x - wide / 2.0).round().clamp(r.left(), r.right() - wide);
            let from = pos2(x, r.bottom() + 2.0);
            let tick = Rect::from_min_max(from, from + egui::vec2(wide, (high * size).round()));
            form.quad_px(tick, [self.ink.faint(share); 4]);
        }
    }

    /// Each step has its mean with a bright cap, and above it, paler, its peak.
    fn columns(&self, form: &mut Form) {
        let (ink, foot) = (self.ink, self.place.bottom());
        for (n, step) in self.line.iter().enumerate() {
            let Some(step) = step else { continue };
            let x = self.x(self.line.len(), n);
            let place = STEPS - self.line.len() + n;
            let age = OLD + (1.0 - OLD) * place as f32 / (STEPS - 1) as f32;
            let (mean, most) = (self.y(step.mean), self.y(step.peak.max(step.mean)));
            let end = self.end(self.line.len(), n);
            let slab = |top: f32, foot: f32| Rect::from_min_max(pos2(x, top), pos2(end, foot));
            if most < mean {
                form.quad_px(slab(most, mean), [peak_ink(ink, age); 4]);
            }
            let high = ink.ice(age);
            let low = ink.either(([70, 120, 240], 0.42 * age), ([30, 88, 214], 0.40 * age));
            form.quad_px(slab(mean, foot), [high, high, low, low]);
            let cap = ink.either(([255; 3], 0.95 * age), ([10, 50, 170], age));
            form.quad_px(slab(mean, mean + LEAST), [cap; 4]);
        }
    }

    /// The width of a mark for lost pings.
    fn wide(&self) -> f32 {
        self.pitch().round().max(4.0)
    }

    /// The dropouts, on the ruler below the columns.
    fn marks(&self) -> Vec<Rect> {
        let steps = self.lost.iter().enumerate();
        let gone = steps.filter(|(_, step)| step.is_some_and(|step| step.peak > GONE));
        gone.map(|(n, _)| {
            let last = self.place.right() - self.wide();
            let left = self.x(self.lost.len(), n).min(last);
            let from = pos2(left, self.place.bottom() + 2.0);
            let high = (self.place.height() * 0.1).round();
            Rect::from_min_size(from, egui::vec2(self.wide(), high))
        })
        .collect()
    }

    /// The means as a line that breaks where nothing answered, and the peaks behind it.
    fn line(&self, form: &mut Form) {
        let (ink, r) = (self.ink, self.place);
        let steps = self.line.len();
        let mut runs: Vec<Vec<Pos2>> = Vec::new();
        let mut goes_on = false;
        for (n, step) in self.line.iter().enumerate() {
            let Some(step) = step else {
                goes_on = false;
                continue;
            };
            let (x, mean) = (self.x(steps, n), self.y(step.mean));
            let most = self.y(step.peak.max(step.mean));
            if most < mean {
                let above = Rect::from_min_max(pos2(x, most), pos2(self.end(steps, n), mean));
                form.quad_px(above, [ink.ice(0.20); 4]);
            }
            if !goes_on {
                runs.push(vec![pos2(x, mean)]);
                goes_on = true;
            }
            if let Some(run) = runs.last_mut() {
                run.push(pos2(self.x(steps, n + 1), mean));
            }
        }
        let colour = |y: f32| {
            let down = ((y - r.top()) / r.height().max(1.0)).clamp(0.0, 1.0);
            let share = 0.60 + (0.10 - 0.60) * down;
            let between = |a: f32, b: f32| (a + (b - a) * down) as u8;
            let rgb = [
                between(90.0, 60.0),
                between(145.0, 110.0),
                between(255.0, 240.0),
            ];
            ink.either((rgb, share), ([30, 88, 214], share))
        };
        for run in runs {
            let mut from = 0;
            while from + 1 < run.len() {
                let to = (from + PIECE).min(run.len() - 1);
                form.area_px(&run[from..=to], r.bottom(), colour);
                from = to;
            }
            if !ink.day {
                form.path_px(run.clone(), 9.0, ink.ice(0.18));
            }
            let line = ink.either(([228, 239, 255], 1.0), ([30, 88, 214], 1.0));
            form.path_px(run, 2.6, line);
        }
    }

    /// Columns for lost pings, as high as the part of them that got lost in the worst
    /// second of a step, and whether that was a dropout. Steps beside each other with the
    /// same loss have one together.
    fn bars(&self) -> Vec<(Rect, bool)> {
        let mut bars: Vec<(Rect, bool)> = Vec::new();
        let foot = self.place.bottom();
        for (n, step) in self.lost.iter().enumerate() {
            let Some(step) = step.filter(|step| step.peak >= LOST) else {
                continue;
            };
            let left = self.x(self.lost.len(), n);
            let high = self.place.height() * (step.peak / 100.0).clamp(0.0, 1.0);
            let right = (left + self.wide()).min(self.place.right());
            let from = pos2(left.min(right - self.wide()), foot - high);
            let bar = Rect::from_min_max(from, pos2(right, foot));
            match bars.last_mut() {
                Some((last, _)) if last.right() >= bar.left() - 0.5 && last.top() == bar.top() => {
                    last.max.x = bar.right();
                }
                _ => bars.push((bar, step.peak > GONE)),
            }
        }
        bars
    }

    /// Light at both sides of each dropout, by night.
    fn glows(&self, form: &mut Form, bars: &[(Rect, bool)]) {
        if self.ink.day {
            return;
        }
        let most = form.px(GLOW);
        let (none, ink) = (Color32::TRANSPARENT, super::ink::part(EMBER, 0.32));
        let wide = |free: f32| {
            if free < most {
                0.0
            } else {
                most.min(free / 3.0)
            }
        };
        for (n, (bar, _)) in bars.iter().enumerate().filter(|(_, (_, gone))| *gone) {
            let before = n.checked_sub(1).map(|n| bars[n].0.right());
            let after = bars.get(n + 1).map(|(next, _)| next.left());
            let left = before.map_or(most, |end| wide(bar.left() - end));
            let right = after.map_or(most, |next| wide(next - bar.right()));
            let beside = |from: f32, to: f32| {
                Rect::from_min_max(
                    pos2(from.max(self.place.left()), bar.top()),
                    pos2(to.min(self.place.right()), bar.bottom()),
                )
            };
            for (r, inks) in [
                (
                    beside(bar.left() - left, bar.left()),
                    [none, ink, none, ink],
                ),
                (
                    beside(bar.right(), bar.right() + right),
                    [ink, none, ink, none],
                ),
            ] {
                if r.is_positive() {
                    form.quad_px(r, inks);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carlink_core::DishPoint;
    use egui::epaint::Mesh;

    use crate::layout::Layout;
    use crate::screen::grid::Grid;

    fn point(mean: f32, peak: f32) -> Option<DishPoint> {
        Some(DishPoint { mean, peak })
    }

    fn shown(look: Look, wide: f32, line: DishGraph) -> Shown {
        Shown {
            place: Rect::from_min_max(pos2(100.0, 50.0), pos2(100.0 + wide, 150.0)),
            look,
            line,
            lost: Vec::new(),
            top: 100.0,
            ink: Ink { day: false },
        }
    }

    fn grid() -> Grid {
        Grid::new(&Layout::new(1920, 882, 0, 14.0, None))
    }

    /// The boxes that are in the colour of `ink` or of a part of it.
    fn boxes(mesh: &Mesh, is: impl Fn(Color32) -> bool) -> Vec<Rect> {
        let fours = mesh.vertices.as_chunks::<4>().0.iter();
        let fours = fours.filter(|four| four.iter().all(|v| is(v.color)));
        fours
            .map(|four| Rect::from_min_max(four[0].pos, four[3].pos))
            .collect()
    }

    fn columns(graph: &Shown) -> Vec<Rect> {
        let mut form = Form::new(grid());
        graph.columns(&mut form);
        // The caps are nearly white.
        boxes(&form.finish(), |ink| {
            ink.r() == ink.g() && ink.g() == ink.b()
        })
    }

    #[test]
    fn a_scale_has_fixed_steps_and_room_for_all() {
        for (most, top) in [
            (0.0, 10.0),
            (9.0, 10.0),
            (10.0, 10.0),
            (10.4, 12.5),
            (72.0, 75.0),
            (212.0, 250.0),
            (1240.0, 1250.0),
            (f32::NAN, 10.0),
            (f32::INFINITY, 10.0),
        ] {
            let got = scale_top(most, 10.0);
            assert!((got - top).abs() < top * 1e-4, "{most}: {got}");
        }
    }

    #[test]
    fn every_step_has_its_own_column_on_whole_pixels() {
        // The widths of the graphs in the car, and two of other screens.
        for (wide, each) in [
            (720.0, 4.0),
            (540.0, 3.0),
            (360.0, 2.0),
            (294.0, 0.0),
            (588.0, 0.0),
        ] {
            let line: DishGraph = (0..STEPS)
                .map(|n| point(10.0 + (n % 7) as f32, 0.0))
                .collect();
            let graph = shown(Look::Columns, wide, line);
            let caps = columns(&graph);
            assert_eq!(caps.len(), STEPS, "none is put together with another");
            for (n, cap) in caps.iter().enumerate() {
                for edge in [cap.left(), cap.right(), cap.top(), cap.bottom()] {
                    assert_eq!(edge.fract(), 0.0, "{wide}: {cap:?}");
                }
                assert!(cap.width() >= 1.0 && cap.right() <= graph.place.right());
                assert_eq!(cap.top(), graph.place.bottom() - (10.0 + (n % 7) as f32));
            }
            for pair in caps.windows(2) {
                let step = pair[1].left() - pair[0].left();
                assert!(
                    step >= 1.0 && (each == 0.0 || step == each),
                    "{wide}: {step}"
                );
                assert!(
                    pair[0].right() <= pair[1].left(),
                    "{wide}: one is over another"
                );
            }
            assert_eq!(caps[0].left(), graph.place.left());
        }
    }

    #[test]
    fn a_new_step_moves_all_by_one_place() {
        let line: DishGraph = (0..STEPS)
            .map(|n| point((n % 90) as f32 + 5.0, 0.0))
            .collect();
        let before = columns(&shown(Look::Columns, 540.0, line.clone()));
        let mut next = line;
        next.remove(0);
        next.push(point(50.0, 0.0));
        let after = columns(&shown(Look::Columns, 540.0, next));
        for (old, new) in before[1..].iter().zip(&after) {
            assert_eq!(old.translate(egui::vec2(-3.0, 0.0)), *new);
        }
    }

    #[test]
    fn a_short_time_ends_now_and_a_gap_stays_one() {
        let mut line = vec![point(30.0, 0.0); 20];
        line[7] = None;
        let caps = columns(&shown(Look::Columns, 720.0, line));
        assert_eq!(caps.len(), 19);
        assert_eq!(caps[0].left(), 820.0 - 80.0);
        assert_eq!(caps[7].left() - caps[6].left(), 8.0);
        assert_eq!(caps[18].left(), 820.0 - 4.0);
    }

    #[test]
    fn a_peak_of_one_step_has_its_true_height() {
        let mut line = vec![point(10.0, 10.0); STEPS];
        line[90] = point(20.0, 95.0);
        let graph = shown(Look::Columns, 720.0, line);
        let mut form = Form::new(grid());
        graph.columns(&mut form);
        let mesh = form.finish();
        let top = mesh
            .vertices
            .iter()
            .map(|v| v.pos.y)
            .fold(f32::MAX, f32::min);
        assert_eq!(top, 150.0 - 95.0);
        let high = mesh.vertices.iter().filter(|v| v.pos.y == top);
        let (left, right) = high.fold((f32::MAX, f32::MIN), |(left, right), v| {
            (left.min(v.pos.x), right.max(v.pos.x))
        });
        assert_eq!((left, right), (460.0, 463.0), "one column of three pixels");
    }

    #[test]
    fn a_gap_parts_the_line_and_nothing_leaves_its_place() {
        let mut line = vec![point(30.0, 400.0); STEPS];
        line[60] = None;
        let mut graph = shown(Look::Line, 720.0, line);
        graph.lost = vec![point(100.0, 100.0); STEPS];
        assert_eq!(
            graph.bars(),
            [(graph.place, true)],
            "one long time without internet"
        );
        let mut form = Form::new(grid());
        graph.line(&mut form);
        let mesh = form.finish();
        // The gap has the place from 340 to 344. The soft edge of the line goes a little on.
        let mut across = mesh.indices.as_chunks::<3>().0.iter().filter(|three| {
            let x = three.map(|n| mesh.vertices[n as usize].pos.x);
            x.iter().any(|x| *x < 341.0) && x.iter().any(|x| *x > 343.0)
        });
        assert!(across.next().is_none(), "nothing leads over the gap");
        let place = graph.place.expand(8.0);
        for v in &mesh.vertices {
            assert!(place.contains(v.pos), "{:?}", v.pos);
        }
        // Now without a line: the mark is still there, from edge to edge.
        graph.line = vec![None; STEPS];
        assert_eq!(graph.bars(), [(graph.place, true)]);
        assert_eq!(graph.now(), None);
    }

    /// Bursts are the usual case: a mean of nothing, and all that is seen are the peaks.
    #[test]
    fn peaks_stand_out_from_the_ground_and_from_their_means() {
        use crate::theme::contrast;
        use crate::ui::starlink::ink::{DAY, NIGHT};
        for (day, ground, seen, apart) in [
            (false, NIGHT.background, 3.0, 2.0),
            (true, DAY.background, 1.9, 1.8),
        ] {
            let ink = Ink { day };
            for age in [OLD, 1.0] {
                let peak = ground.blend(peak_ink(ink, age));
                let mean = ground.blend(ink.ice(age));
                let (on, beside) = (contrast(peak, ground), contrast(peak, mean));
                assert!(on >= seen, "{day} {age}: on the ground {on}");
                assert!(beside >= apart, "{day} {age}: beside the mean {beside}");
            }
        }
    }

    #[test]
    fn the_light_of_dropouts_leaves_the_good_time_between_them_black() {
        // One alone, two with little between them, and two a little further away.
        let gone = [20, 60, 63, 100, 108];
        let mut graph = shown(Look::Line, 720.0, vec![None; STEPS]);
        graph.lost = (0..STEPS)
            .map(|n| gone.contains(&n).then(|| [100.0, 100.0].into()))
            .collect();
        let mut form = Form::new(grid());
        graph.glows(&mut form, &graph.bars());
        let glows: Vec<Rect> = form
            .finish()
            .vertices
            .as_chunks::<4>()
            .0
            .iter()
            .map(|four| Rect::from_min_max(four[0].pos, four[3].pos))
            .collect();
        let bars: Vec<Rect> = graph.bars().iter().map(|(bar, _)| *bar).collect();
        assert_eq!(glows.len(), 8, "none between the two that are near");
        for pair in bars.windows(2) {
            let (from, to) = (pair[0].right(), pair[1].left());
            let lit = glows.iter().filter(|r| r.left() >= from && r.right() <= to);
            let lit: f32 = lit.map(|r| r.width()).sum();
            assert!(lit <= (to - from) * 0.67, "{lit} of {}", to - from);
        }
        assert_eq!(glows[0].width(), grid().px(GLOW));
    }

    #[test]
    fn only_a_dropout_has_the_full_colour() {
        let lost = |i: usize| match i {
            20 => 10.0,
            40 => 40.0,
            60 => 50.0,
            80 => 51.0,
            179 => 100.0,
            _ => 0.0,
        };
        let mut graph = shown(Look::Line, 540.0, vec![None; STEPS]);
        graph.lost = (0..STEPS).map(|i| point(lost(i), lost(i))).collect();
        let gone: Vec<bool> = graph.bars().iter().map(|(_, gone)| *gone).collect();
        assert_eq!(gone, [false, false, true, true]);
        for (bar, _) in graph.bars() {
            assert!(
                bar.width() >= 4.0 && graph.place.contains_rect(bar),
                "{bar:?}"
            );
        }
        // Below the columns of the other graphs only the dropouts are marked.
        let marks = graph.marks();
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].left(), graph.bars()[2].0.left());
        assert!(marks.iter().all(|mark| mark.right() <= graph.place.right()));
        let ink = Ink { day: false };
        assert_eq!(lost_ink(ink, true), ink.amber(1.0));
        assert!(lost_ink(ink, false).a() <= 128);
    }
}
