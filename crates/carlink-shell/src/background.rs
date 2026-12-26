//! The still picture behind the home screen: large smooth curves on the
//! background colour. It is worked out once per size and colour set.
//!
//! In the start intro light draws it: a bright head runs along each curve and leaves the
//! line behind it, and the colour below fills up ([`Light`]). Without a light it is the
//! still picture, to the last pixel.

use egui::epaint::{Mesh, PathStroke};
use egui::{Color32, Painter, Pos2, Rect, Shape, Vec2, vec2};

use crate::theme::{Palette, luminance};

/// Steps along one curve.
const STEPS: usize = 72;

/// A curve with colour below it.
struct Curve {
    /// Ends and control points, as shares of the picture.
    path: [(f32, f32); 4],
    /// Which way the colour runs out and how far, in shares of the height.
    fade: (f32, f32),
    /// Its place in [`Palette::curves`].
    colour: usize,
}

/// From back to front.
const CURVES: [Curve; 4] = [
    Curve {
        path: [(-0.05, 0.62), (0.22, 0.02), (0.55, 0.42), (1.05, -0.12)],
        fade: (0.10, 0.62),
        colour: 0,
    },
    Curve {
        path: [(0.30, 1.05), (0.38, 0.30), (0.78, 0.62), (1.05, 0.10)],
        fade: (0.22, 0.52),
        colour: 1,
    },
    Curve {
        path: [(-0.05, 0.98), (0.18, 0.52), (0.42, 0.86), (0.62, 1.06)],
        fade: (-0.10, 0.46),
        colour: 2,
    },
    Curve {
        path: [(0.66, 1.05), (0.72, 0.62), (0.90, 0.72), (1.05, 0.50)],
        fade: (0.18, 0.42),
        colour: 1,
    },
];

/// How strong the colour is at a share of the way it runs out.
pub(crate) const FADE: [(f32, f32); 5] = [
    (0.0, 0.92),
    (0.2, 0.62),
    (0.45, 0.3),
    (0.7, 0.1),
    (1.0, 0.0),
];

/// When the light of each curve starts, and how long it takes to the end, ms.
const RUNS: [(f32, f32); 4] = [(0.0, 700.0), (100.0, 700.0), (33.0, 600.0), (267.0, 600.0)];
/// The curve whose light passes below the name.
pub(crate) const NAME_CURVE: usize = 1;
/// The head goes on past the end of its curve, so that its tail gets there too.
const PAST: f32 = 1.12;
/// The line begins this far behind the head, and the light is that long, as shares of
/// the curve. The soft tip is longer than the way of the head in one picture, so that it
/// runs and does not jump.
const TAPER: f32 = 0.08;
const TAIL: f32 = 0.20;
/// The colour below a curve comes this long after the head, and takes that long, ms.
const FILL_AFTER: f32 = 60.0;
const FILL_MS: f32 = 420.0;
/// From this share of its time on the light goes out, and how long that takes, ms.
const OUT_FROM: f32 = 0.80;
const OUT_MS: f32 = 300.0;
/// The bright core, px in a picture 882 px high.
const CORE: f32 = 3.6;
/// The shine around it: how far it reaches and how strong it is.
const HALOS: [(f32, f32); 2] = [(7.0, 0.42), (26.0, 0.15)];
/// Where the shine is worked out, from the middle outwards, px.
const ACROSS: [f32; 8] = [0.0, 4.0, 8.0, 13.0, 20.0, 29.0, 41.0, 58.0];
/// By day the shine is weaker, and violet: white light is not seen on a bright ground.
const BY_DAY: f32 = 0.7;
const VIOLET: Color32 = Color32::from_rgb(0x6A, 0x50, 0xE8);

/// From 0 to 1 without a jerk at either end.
pub(crate) fn smooth(share: f32) -> f32 {
    let u = share.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// How far the head is after a share of its time: it starts and stops softly.
fn run(share: f32) -> f32 {
    let u = share.clamp(0.0, 1.0);
    PAST * (0.5 * u + 0.5 * smooth(u))
}

/// When the light of a curve passes a share of the way along it, ms.
pub(crate) fn passed(curve: usize, share: f32) -> f32 {
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..14 {
        let middle = (low + high) / 2.0;
        if run(middle) < share {
            low = middle;
        } else {
            high = middle;
        }
    }
    let (start, ms) = RUNS[curve];
    start + ms * high
}

/// Where a curve is seen, from left to right, as shares of the width. All of them go to
/// the right all the way.
fn seen(curve: &Curve) -> (f32, f32) {
    (curve.path[0].0.max(-0.02), curve.path[3].0.min(1.03))
}

/// How far along a curve something is that stands at `x`, a share of the width.
pub(crate) fn along_at(curve: usize, x: f32) -> f32 {
    let (left, right) = seen(&CURVES[curve]);
    (x - left) / (right - left)
}

/// Points along the line of a curve.
#[cfg(test)]
pub(crate) fn points(curve: usize, rect: Rect) -> Vec<Pos2> {
    (0..=STEPS * 4)
        .map(|i| i as f32 / (STEPS * 4) as f32)
        .map(|t| rect.min + along(&CURVES[curve].path, t) * rect.size())
        .collect()
}

/// The colours of the light: its core, and the shine around it.
pub(crate) fn light_colours(p: &Palette) -> (Color32, Color32) {
    if is_day(p) {
        (VIOLET, VIOLET)
    } else {
        (Color32::WHITE, p.curve_line)
    }
}

fn is_day(p: &Palette) -> bool {
    luminance(p.background) > 0.18
}

/// One moment of the light that draws the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Light {
    /// Since the first picture, ms.
    pub ms: f32,
    /// How much of the way to the still picture is gone that the light would not go:
    /// it ends early.
    pub settle: f32,
}

impl Light {
    fn to_end(self, share: f32) -> f32 {
        share + (1.0 - share) * self.settle
    }

    /// How much of the colour below a place of the curve is there.
    fn fill(self, curve: usize, along: f32) -> f32 {
        let since = self.ms - passed(curve, along) - FILL_AFTER;
        self.to_end(smooth(since / FILL_MS))
    }

    fn head(self, curve: usize) -> f32 {
        let (start, ms) = RUNS[curve];
        run((self.ms - start) / ms)
    }

    /// How much of the line is there.
    fn line(self, curve: usize, along: f32) -> f32 {
        self.to_end(smooth((self.head(curve) - along) / TAPER))
    }

    /// How bright the light is there.
    fn shine(self, curve: usize, along: f32) -> f32 {
        let (start, ms) = RUNS[curve];
        let out = smooth((self.ms - start - ms * OUT_FROM) / OUT_MS);
        let on = smooth((self.ms - start) / 100.0) * (1.0 - out) * (1.0 - self.settle);
        let behind = self.head(curve) - along;
        on * smooth(behind / TAPER) * (-behind.max(0.0) / TAIL).exp()
    }
}

/// The points of the coloured part of one curve. Tests know the picture by them.
#[cfg(test)]
pub(crate) const POINTS: usize = (STEPS + 1) * FADE.len();

/// The picture, once it is worked out.
#[derive(Default)]
pub struct Wallpaper {
    cache: Option<(Rect, Palette, Vec<Shape>)>,
    light: Option<Light>,
    /// The picture of that moment. The side bar and the page each show a part of it.
    lit: Option<(Rect, Palette, Light, Vec<Shape>)>,
}

impl std::fmt::Debug for Wallpaper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wallpaper").finish_non_exhaustive()
    }
}

impl Wallpaper {
    /// From now on light draws the picture, or it stands still again.
    pub(crate) fn set_light(&mut self, light: Option<Light>) {
        self.light = light;
        if light.is_none() {
            self.lit = None;
        }
    }

    /// Draws the picture, which fills `rect`; `painter` may show only a part of it.
    pub fn paint(&mut self, painter: &Painter, rect: Rect, p: &Palette) {
        if let Some(light) = self.light {
            let known = |(at, colours, of, _): &(Rect, Palette, Light, _)| {
                *at == rect && colours == p && *of == light
            };
            if !self.lit.as_ref().is_some_and(known) {
                self.lit = Some((rect, *p, light, build(rect, p, Some(light))));
            }
            if let Some((.., shapes)) = &self.lit {
                painter.extend(shapes.iter().cloned());
            }
            return;
        }
        let known = |(at, colours, _): &(Rect, Palette, Vec<Shape>)| *at == rect && colours == p;
        if !self.cache.as_ref().is_some_and(known) {
            self.cache = Some((rect, *p, build(rect, p, None)));
        }
        if let Some((_, _, shapes)) = &self.cache {
            painter.extend(shapes.iter().cloned());
        }
    }
}

/// How much of the home picture is seen behind a page with text.
pub const PAGE: f32 = 0.20;
/// The same behind a call, where the words are large.
pub const CALL: f32 = 0.5;

/// The colours of the picture behind a page: its curves, near the ground.
#[must_use]
pub fn quiet(p: &Palette, share: f32) -> Palette {
    let near = |c: egui::Color32| p.background.lerp_to_gamma(c, share);
    Palette {
        curves: p.curves.map(near),
        curve_line: near(p.curve_line),
        ..*p
    }
}

/// A point of the curve, `t` in `0.0..=1.0`.
fn along(path: &[(f32, f32); 4], t: f32) -> Vec2 {
    let u = 1.0 - t;
    let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    path.iter()
        .zip(weights)
        .fold(Vec2::ZERO, |sum, ((x, y), w)| sum + vec2(*x, *y) * w)
}

/// Two rows of `across` points for each step make a band.
fn band(mesh: &mut Mesh, across: u32) {
    for i in 0..STEPS as u32 {
        for j in 0..across - 1 {
            let k = i * across + j;
            mesh.add_triangle(k, k + 1, k + across);
            mesh.add_triangle(k + 1, k + across + 1, k + across);
        }
    }
}

/// The still picture, or one moment of the light that draws it.
fn build(rect: Rect, p: &Palette, light: Option<Light>) -> Vec<Shape> {
    let mut shapes = vec![Shape::rect_filled(rect, 0.0, p.background)];
    for (n, curve) in CURVES.iter().enumerate() {
        let colour = p.curves[curve.colour];
        let edge: Vec<Pos2> = (0..=STEPS)
            .map(|i| rect.min + along(&curve.path, i as f32 / STEPS as f32) * rect.size())
            .collect();
        let place = move |at: Pos2| along_at(n, (at.x - rect.left()) / rect.width());
        let away = vec2(curve.fade.0, curve.fade.1) * rect.height();
        let mut mesh = Mesh::default();
        for point in &edge {
            let there = light.map_or(1.0, |light| light.fill(n, place(*point)));
            for (far, strength) in FADE {
                let colour = colour.gamma_multiply(strength * there);
                mesh.colored_vertex(*point + away * far, colour);
            }
        }
        band(&mut mesh, FADE.len() as u32);
        shapes.push(Shape::mesh(mesh));
        // A line is smoothed at its sides, the edge of a mesh is not.
        let width = (rect.height() * 0.0028).max(1.5);
        let line = p.curve_line.gamma_multiply(0.75);
        let Some(light) = light else {
            shapes.push(Shape::line(edge, PathStroke::new(width, line)));
            continue;
        };
        let stroke = PathStroke::new_uv(width, move |_, at| {
            line.gamma_multiply(light.line(n, place(at)))
        });
        shapes.push(Shape::line(edge.clone(), stroke));
        if edge.iter().all(|at| light.shine(n, place(*at)) < 0.004) {
            continue;
        }
        let (core, shine) = light_colours(p);
        shapes.push(Shape::mesh(halo(rect, p, &edge, shine, |at| {
            light.shine(n, place(at))
        })));
        let width = rect.height() * CORE / 882.0;
        let stroke = PathStroke::new_uv(width, move |_, at| {
            core.gamma_multiply(light.shine(n, place(at)))
        });
        shapes.push(Shape::line(edge, stroke));
    }
    shapes
}

/// The shine around the light on a curve.
fn halo(
    rect: Rect,
    p: &Palette,
    edge: &[Pos2],
    colour: Color32,
    bright: impl Fn(Pos2) -> f32,
) -> Mesh {
    let scale = rect.height() / 882.0;
    let most = if is_day(p) { BY_DAY } else { 1.0 };
    let strength = |far: f32| {
        let all = HALOS.iter();
        all.map(|(reach, most)| most * (-(far / reach).powi(2)).exp())
            .sum::<f32>()
    };
    let rows = ACROSS.iter().rev().map(|far| -far);
    let rows: Vec<f32> = rows.chain(ACROSS.iter().skip(1).copied()).collect();
    let mut mesh = Mesh::default();
    for (i, at) in edge.iter().enumerate() {
        let next = edge[(i + 1).min(edge.len() - 1)];
        let across = (next - edge[i.saturating_sub(1)]).normalized().rot90();
        let bright = bright(*at) * most;
        for far in &rows {
            // The last row is the edge of the band: nothing is seen there.
            let end = far.abs() >= ACROSS[ACROSS.len() - 1];
            let share = if end { 0.0 } else { strength(*far) * bright };
            mesh.colored_vertex(*at + across * *far * scale, colour.gamma_multiply(share));
        }
    }
    band(&mut mesh, rows.len() as u32);
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_passes_every_place_once_and_ends_in_the_still_picture() {
        for (n, curve) in CURVES.iter().enumerate() {
            let xs: Vec<f32> = (0..=STEPS)
                .map(|i| along(&curve.path, i as f32 / STEPS as f32).x)
                .collect();
            assert!(xs.windows(2).all(|x| x[0] < x[1]), "curve {n} turns back");
            assert!((run(1.0) - PAST).abs() < 1e-6);
            for ms in (0..1_000).map(|ms| ms as f32) {
                let head = |ms| Light { ms, settle: 0.0 }.head(n);
                assert!(head(ms + 100.0 / 3.0) - head(ms) < TAPER, "curve {n} jumps");
            }
            let mut last = 0.0;
            for i in 0..=20 {
                let along = i as f32 / 20.0;
                let at = passed(n, along);
                assert!(at >= last, "curve {n}");
                last = at;
                let light = |ms| Light { ms, settle: 0.0 };
                assert!(light(at - 20.0).line(n, along) < 0.01);
                assert!(light(at + FILL_AFTER).fill(n, along) < 0.01);
                // All of it is there before the shortest course ends.
                let end = light(1_400.0);
                assert!(end.fill(n, along) == 1.0 && end.line(n, along) == 1.0);
                assert!(end.shine(n, along) == 0.0);
                let early = Light {
                    ms: 200.0,
                    settle: 1.0,
                };
                assert!(early.fill(n, along) == 1.0 && early.shine(n, along) == 0.0);
            }
        }
    }

    #[test]
    fn the_picture_is_worked_out_once_and_again_for_another_size() {
        let ctx = egui::Context::default();
        let mut wallpaper = Wallpaper::default();
        let small = Rect::from_min_size(Pos2::ZERO, vec2(1334.0, 882.0));
        let wide = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 882.0));
        let mut meshes = Vec::new();
        let mut full = ctx.run_ui(egui::RawInput::default(), |ui| {
            for rect in [small, small, wide] {
                wallpaper.paint(ui.painter(), rect, &Palette::DARK);
                let (_, _, shapes) = wallpaper.cache.as_ref().expect("the picture");
                meshes.push(shapes.iter().find_map(|s| match s {
                    Shape::Mesh(mesh) => Some(mesh.clone()),
                    _ => None,
                }));
            }
        });
        full.textures_delta.clear();
        let [Some(a), Some(b), Some(c)] = meshes.as_slice() else {
            panic!("a mesh in each");
        };
        assert!(std::sync::Arc::ptr_eq(a, b), "not worked out again");
        assert!(c.calc_bounds().width() > a.calc_bounds().width() * 1.4);
    }
}
