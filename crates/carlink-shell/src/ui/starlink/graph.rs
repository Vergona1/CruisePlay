//! A graph of the last 15 minutes: a line with its area, the peaks behind it in a paler
//! colour, and marks where pings were lost.
//!
//! The forms are worked out again only when what they show has changed. They move to the
//! left by whole pixels, so a line that is there already keeps its form and does not
//! shimmer. The scale has fixed steps, so a new peak seldom changes it, and then it glides.

use egui::epaint::Mesh;
use egui::{Color32, Pos2, Rect, Shape, Stroke, pos2};

use carlink_core::{DishGraph, StarlinkHistory};

use crate::motion::Motion;
use crate::screen::grid::Pen;

/// The time that a graph shows, seconds.
pub(super) const SPAN_S: f32 = 900.0;
/// A thin line in the ground of a graph every so many seconds.
const EVERY_S: f32 = 300.0;
/// Fewer lost pings than this in the worst second of a step are not marked, percent.
pub(super) const LOST: f32 = 15.0;
/// With more than this the internet was gone: a dropout, as the daemon counts them.
const GONE: f32 = 50.0;
/// How much paler the mark of a smaller loss is.
const PALE: f32 = 0.45;
/// The most points of a line in one area. A longer line goes on in the next.
const PIECE: usize = 100;

/// What a graph shows, and the forms it had last.
#[derive(Debug, Default)]
pub(super) struct Graph {
    shown: Option<Shown>,
    shapes: Vec<Shape>,
    /// How often the forms were worked out.
    #[cfg(test)]
    pub made: usize,
}

/// All that the forms depend on.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    place: Rect,
    end: u64,
    first: u64,
    step_s: u32,
    line: DishGraph,
    lost: DishGraph,
    top: f32,
    inks: [Color32; 3],
    thick: f32,
}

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
pub(super) fn lost_ink(warning: Color32, gone: bool) -> Color32 {
    if gone {
        warning
    } else {
        warning.gamma_multiply(PALE)
    }
}

impl Graph {
    /// Draws the values into `r`, whose lower edge is 0. `lost` marks lost pings.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &mut self,
        pen: &Pen<'_>,
        motion: &mut Motion,
        name: &'static str,
        r: Rect,
        history: &StarlinkHistory,
        line: &DishGraph,
        lost: Option<&DishGraph>,
        least: f32,
    ) {
        grid_lines(pen, r);
        // With no answer at all there is no line, and still much to mark.
        let most = match (peak(line), lost.and_then(peak)) {
            (Some(most), _) => most,
            (None, Some(_)) => 0.0,
            (None, None) => return,
        };
        let top = motion.level(name, scale_top(most, least));
        let place = pen.g.rect(r);
        let p = &pen.p;
        let end = history.first + u64::from(history.seconds);
        let same = self.shown.as_ref().is_some_and(|s| {
            s.place == place
                && (s.first, s.end, s.step_s) == (history.first, end, history.step_s)
                && s.top == top
                && s.inks == [p.accent, p.surface, p.warning]
                && s.line == *line
                && lost.map_or(s.lost.is_empty(), |lost| s.lost == *lost)
        });
        if !same {
            let shown = Shown {
                place,
                end,
                first: history.first,
                step_s: history.step_s,
                line: line.clone(),
                lost: lost.cloned().unwrap_or_default(),
                top,
                inks: [p.accent, p.surface, p.warning],
                thick: pen.g.px(3.0).max(1.5),
            };
            self.shapes = shown.shapes();
            self.shown = Some(shown);
            #[cfg(test)]
            {
                self.made += 1;
            }
        }
        pen.painter.extend(self.shapes.iter().cloned());
    }
}

/// The ground line, and a thin line for every five minutes.
fn grid_lines(pen: &Pen<'_>, r: Rect) {
    let line = Stroke::new(1.0, pen.p.edge);
    let straight = |a: Pos2, b: Pos2| {
        // On whole pixels, so that all of them look the same.
        let on = |p: Pos2| pos2(p.x.round() + 0.5, p.y.round() + 0.5);
        pen.painter.line_segment([on(a), on(b)], line);
    };
    let place = pen.g.rect(r);
    straight(place.left_bottom(), place.right_bottom());
    let mut back = EVERY_S;
    while back <= SPAN_S {
        let x = place.right() - place.width() * back / SPAN_S;
        straight(pos2(x, place.top()), pos2(x, place.bottom()));
        back += EVERY_S;
    }
}

impl Shown {
    /// Where a second lies. All move by whole pixels when time goes on.
    fn x(&self, second: f64) -> f32 {
        let each = f64::from(self.place.width()) / f64::from(SPAN_S);
        let back = (self.end as f64 * each).round() - second * each;
        (self.place.right() - back as f32).clamp(self.place.left(), self.place.right())
    }

    fn y(&self, value: f32) -> f32 {
        let share = (value / self.top.max(f32::EPSILON)).clamp(0.0, 1.0);
        self.place.bottom() - self.place.height() * share
    }

    /// Begin and end of a step.
    fn step(&self, i: usize) -> [f32; 2] {
        let begin = self.first + i as u64 * u64::from(self.step_s);
        let end = (begin + u64::from(self.step_s)).min(self.end).max(begin);
        [self.x(begin as f64), self.x(end as f64)]
    }

    fn shapes(&self) -> Vec<Shape> {
        let mut shapes = Vec::new();
        let [ink, ground, bad] = self.inks;
        // Lines without a gap: each step has its value where it ends.
        let steps: Vec<_> = self.line.iter().enumerate().collect();
        let mut means = Vec::new();
        for run in steps.chunk_by(|a, b| a.1.is_some() == b.1.is_some()) {
            let mut mean = Vec::with_capacity(run.len() + 1);
            let mut most = Vec::with_capacity(run.len() + 1);
            for (i, point) in run {
                let Some(point) = point else { continue };
                let [begin, end] = self.step(*i);
                if mean.is_empty() {
                    mean.push(pos2(begin, self.y(point.mean)));
                    most.push(pos2(begin, self.y(point.peak)));
                }
                mean.push(pos2(end, self.y(point.mean)));
                most.push(pos2(end, self.y(point.peak)));
            }
            if mean.len() < 2 {
                continue;
            }
            self.area(&mut shapes, &most, ink, [0.20, 0.10]);
            self.area(&mut shapes, &mean, ink, [0.45, 0.08]);
            means.push(mean);
        }
        for mean in means {
            shapes.push(Shape::line(mean, Stroke::new(self.thick, ink)));
        }
        let bars = self.bars();
        // A dark edge parts them from the line, and not from each other.
        let edges = bars.iter().map(|(bar, _)| bar.expand2([1.5, 0.0].into()));
        shapes.extend(edges.map(|bar| Shape::rect_filled(bar, 0.0, ground)));
        let inked = bars.iter().map(|(bar, gone)| (*bar, lost_ink(bad, *gone)));
        shapes.extend(inked.map(|(bar, ink)| Shape::rect_filled(bar, 0.0, ink)));
        shapes
    }

    /// Marks for lost pings, as high as the part of them that got lost in the worst second
    /// of a step, and whether that was a dropout. Steps beside each other with the same loss
    /// have one together.
    fn bars(&self) -> Vec<(Rect, bool)> {
        let mut bars: Vec<(Rect, bool)> = Vec::new();
        for (i, point) in self.lost.iter().enumerate() {
            let Some(point) = point.filter(|point| point.peak >= LOST) else {
                continue;
            };
            let [begin, end] = self.step(i);
            let wide = (end - begin).max(self.thick * 1.4);
            let high = self.place.height() * (point.peak / 100.0).clamp(0.0, 1.0);
            let foot = self.place.bottom();
            let left = (end - wide).max(self.place.left());
            let bar = Rect::from_min_max(pos2(left, foot - high), pos2(end, foot));
            match bars.last_mut() {
                Some((last, _)) if last.right() >= bar.left() - 0.5 && last.top() == bar.top() => {
                    last.max.x = bar.right();
                }
                _ => bars.push((bar, point.peak > GONE)),
            }
        }
        bars
    }

    /// Fills what is below `line`, paler towards the ground.
    fn area(&self, shapes: &mut Vec<Shape>, line: &[Pos2], ink: Color32, [top, foot]: [f32; 2]) {
        let (high, low) = (self.place.height().max(1.0), self.place.bottom());
        let mut from = 0;
        while from + 1 < line.len() {
            let to = (from + PIECE).min(line.len() - 1);
            let mut mesh = Mesh::default();
            for at in &line[from..=to] {
                let share = foot + (top - foot) * (low - at.y) / high;
                mesh.colored_vertex(*at, ink.gamma_multiply(share));
                mesh.colored_vertex(pos2(at.x, low), ink.gamma_multiply(foot));
            }
            for k in (0..(to - from) as u32 * 2).step_by(2) {
                mesh.add_triangle(k, k + 1, k + 2);
                mesh.add_triangle(k + 1, k + 3, k + 2);
            }
            shapes.push(Shape::mesh(mesh));
            from = to;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carlink_core::DishPoint;

    fn shown(first: u64, seconds: u32, line: DishGraph) -> Shown {
        Shown {
            place: Rect::from_min_max(pos2(100.0, 50.0), pos2(433.0, 150.0)),
            end: first + u64::from(seconds),
            first,
            step_s: 5,
            line,
            lost: Vec::new(),
            top: 100.0,
            inks: [Color32::WHITE; 3],
            thick: 3.0,
        }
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
    fn what_is_drawn_moves_on_by_whole_pixels_only() {
        let point = |mean: f32| Some(DishPoint { mean, peak: mean });
        // Long after the start, where a small number has no digits left for a part.
        let first = 40_000_000;
        let before = shown(first, 898, vec![point(10.0); 180]);
        for later in 1..60_u64 {
            let steps = later.div_ceil(5);
            let seconds = (898 + later - steps * 5) as u32;
            let after = shown(first + steps * 5, seconds, vec![point(10.0); 180]);
            // The same second in both.
            let way = before.x(first as f64 + 500.0) - after.x(first as f64 + 500.0);
            assert!(way >= 0.0 && (way - way.round()).abs() < 1e-3, "{way}");
        }
        assert_eq!(before.x((first + 898) as f64), 433.0, "now is at the right");
    }

    #[test]
    fn a_gap_parts_the_line_and_nothing_leaves_its_place() {
        let point = |mean: f32| Some(DishPoint { mean, peak: 400.0 });
        let mut line = vec![point(30.0); 180];
        line[60] = None;
        let mut graph = shown(1000, 900, line);
        graph.lost = vec![point(100.0); 180];
        let shapes = graph.shapes();
        let lines: Vec<_> = shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Path(path) => Some(path.points.len()),
                _ => None,
            })
            .collect();
        assert_eq!(lines, [61, 120]);
        assert_eq!(graph.bars().len(), 1, "one long time without internet");
        // Now without a line: the mark is still there, from edge to edge.
        graph.line = vec![None; 180];
        assert_eq!(graph.bars(), [(graph.place, true)]);
        assert_eq!(graph.shapes().len(), 2);
        for shape in &shapes {
            let r = shape.visual_bounding_rect();
            let place = graph.place.expand(6.0);
            assert!(r.is_negative() || place.contains_rect(r), "{r:?}");
        }
    }

    #[test]
    fn only_a_dropout_has_the_full_colour() {
        let mut graph = shown(1000, 900, vec![None; 180]);
        let lost = |i: usize| match i {
            20 => 10.0,
            40 => 40.0,
            60 => 50.0,
            80 => 51.0,
            _ => 0.0,
        };
        let point = |peak: f32| Some(DishPoint { mean: peak, peak });
        graph.lost = (0..180).map(|i| point(lost(i))).collect();
        let gone: Vec<bool> = graph.bars().iter().map(|(_, gone)| *gone).collect();
        assert_eq!(gone, [false, false, true]);
        let ink = Color32::from_rgb(255, 180, 40);
        assert_eq!(lost_ink(ink, true), ink);
        assert!(lost_ink(ink, false).a() < 128);
    }
}
