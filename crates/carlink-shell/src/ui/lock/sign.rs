//! The sign of the pedal lock: a padlock whose body is a gas pedal, and a ring of ticks
//! around it. Our own drawing, made once for each size and kept as two textures, so that
//! the shackle can open.

use egui::{Color32, ColorImage, Pos2, Rect, Stroke, TextureHandle, TextureOptions, pos2, vec2};

use crate::screen::grid::Pen;

/// Half the width and height of the pictures, in units of the sign. It is 1 : 1 in design
/// pixels at the scale 1.
const HALF: [f32; 2] = [100.0, 160.0];
/// The plate of the pedal: half its width at the top and at the foot, and where they are.
const PLATE: [f32; 4] = [74.0, 65.0, -46.0, 122.0];
const PLATE_ROUND: f32 = 28.0;
/// The treads: how far from the middle they go, their heights and half their thickness.
const TREAD: f32 = 43.0;
const TREADS: [f32; 4] = [-9.0, 22.0, 53.0, 84.0];
const TREAD_THICK: f32 = 6.5;
/// The hinge that the pedal stands on.
const HINGE: [f32; 3] = [62.0, 146.0, 7.5];
/// The shackle: half its width and the middle of its bow, half its thickness, and where
/// its two legs end.
const BOW: [f32; 2] = [42.0, -84.0];
const BOW_THICK: f32 = 12.5;
const LEGS: [f32; 2] = [20.0, -26.0];
/// How far it goes up when it opens.
const OPENS: f32 = 38.0;

/// The ticks of the ring, how far they are from the middle, and how long and thick.
pub(super) const TICKS: usize = 60;
const RING: [f32; 2] = [188.0, 206.0];
const TICK: f32 = 3.6;

/// What the ring says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Ring {
    /// Nothing: only its scale.
    Rest,
    /// So much of a wait is left.
    Left(f32),
    /// Something goes on. The brightest tick is at this share of the way round; `None` when
    /// nothing may move.
    Works(Option<f32>),
    /// It is done, from the top down both sides.
    Done(f32),
}

fn to_line(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (way, from) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let long = (way[0] * way[0] + way[1] * way[1]).max(1e-6);
    let t = ((from[0] * way[0] + from[1] * way[1]) / long).clamp(0.0, 1.0);
    (from[0] - way[0] * t).hypot(from[1] - way[1] * t)
}

/// How far a place is from the edge of the plate, below 0 inside.
fn plate(p: [f32; 2]) -> f32 {
    let [top, foot, y0, y1] = PLATE;
    let r = PLATE_ROUND;
    let corners = [
        [-top + r, y0 + r],
        [top - r, y0 + r],
        [foot - r, y1 - r],
        [-foot + r, y1 - r],
    ];
    let mut near = f32::MAX;
    let mut inside = true;
    for n in 0..4 {
        let (a, b) = (corners[n], corners[(n + 1) % 4]);
        near = near.min(to_line(p, a, b));
        inside &= (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) >= 0.0;
    }
    if inside { -near - r } else { near - r }
}

fn hinge([x, y]: [f32; 2]) -> f32 {
    let [half, at, thick] = HINGE;
    to_line([x, y], [-half, at], [half, at]) - thick
}

fn treads(p: [f32; 2]) -> f32 {
    let each = TREADS.map(|y| {
        // The plate gets narrower towards its foot, and they with it.
        let half = TREAD - (y - TREADS[0]) * 0.055;
        to_line(p, [-half, y], [half, y]) - TREAD_THICK
    });
    each.into_iter().fold(f32::MAX, f32::min)
}

fn shackle([x, y]: [f32; 2]) -> f32 {
    let [half, top] = BOW;
    let bow = if y <= top {
        (x.hypot(y - top) - half).abs()
    } else {
        f32::MAX
    };
    let left = to_line([x, y], [-half, top], [-half, LEGS[0]]);
    let right = to_line([x, y], [half, top], [half, LEGS[1]]);
    bow.min(left).min(right) - BOW_THICK
}

/// The colours of the sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Metal {
    /// Of the plate, at its top and at its foot.
    pub plate: [Color32; 2],
    /// Of the shackle, at its top and at its legs.
    pub shackle: [Color32; 2],
    pub treads: Color32,
}

impl Metal {
    pub(super) const NIGHT: Self = Self {
        plate: [Color32::WHITE, Color32::from_rgb(0xC4, 0xCE, 0xE4)],
        shackle: [
            Color32::from_rgb(0xD5, 0xDC, 0xEC),
            Color32::from_rgb(0x8B, 0x96, 0xB2),
        ],
        treads: Color32::from_rgb(0x0E, 0x12, 0x20),
    };
    pub(super) const DAY: Self = Self {
        plate: [
            Color32::from_rgb(0x34, 0x3B, 0x52),
            Color32::from_rgb(0x14, 0x18, 0x26),
        ],
        shackle: [
            Color32::from_rgb(0x4A, 0x52, 0x6B),
            Color32::from_rgb(0x7B, 0x84, 0x9C),
        ],
        treads: Color32::from_rgb(0xEC, 0xEE, 0xF5),
    };
}

/// One picture of the sign, `unit` pixels for each of its units. `ink` tells the colour at
/// a height and how much of it there is.
fn picture(unit: f32, ink: impl Fn([f32; 2], f32) -> Color32) -> ColorImage {
    let size = HALF.map(|half| (half * 2.0 * unit).ceil() as usize);
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let place = |v: usize, n: usize| (v as f32 + 0.5 - size[n] as f32 / 2.0) / unit;
            pixels.push(ink([place(x, 0), place(y, 1)], unit));
        }
    }
    ColorImage::new(size, pixels)
}

fn cover(distance: f32, unit: f32) -> f32 {
    (0.5 - distance * unit).clamp(0.0, 1.0)
}

fn between([a, b]: [Color32; 2], share: f32) -> Color32 {
    a.lerp_to_gamma(b, share.clamp(0.0, 1.0))
}

fn body_picture(unit: f32, metal: Metal) -> ColorImage {
    picture(unit, |p, unit| {
        let share = (p[1] - PLATE[2]) / (HINGE[1] - PLATE[2]);
        let all = cover(plate(p).min(hinge(p)), unit);
        let ink = between(metal.plate, share);
        let ink = ink.lerp_to_gamma(metal.treads, cover(treads(p), unit));
        ink.gamma_multiply(all)
    })
}

fn shackle_picture(unit: f32, metal: Metal) -> ColorImage {
    let top = BOW[1] - BOW[0] - BOW_THICK;
    picture(unit, |p, unit| {
        let share = (p[1] - top) / (PLATE[2] - top);
        between(metal.shackle, share).gamma_multiply(cover(shackle(p), unit))
    })
}

struct Made {
    /// Pixels for a unit, in thousandths.
    unit: u32,
    metal: Metal,
    body: TextureHandle,
    shackle: TextureHandle,
}

/// The pictures of the sign made so far: one for each page that shows it.
#[derive(Default)]
pub(crate) struct Signs(Vec<Made>);

impl std::fmt::Debug for Signs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Signs({})", self.0.len())
    }
}

impl Signs {
    /// Most sizes and colours that are kept.
    const MOST: usize = 4;

    fn get(&mut self, ctx: &egui::Context, unit: f32, metal: Metal) -> &Made {
        let key = (unit * 1_000.0).round() as u32;
        let known = |m: &Made| m.unit == key && m.metal == metal;
        let at = self.0.iter().position(known).unwrap_or_else(|| {
            if self.0.len() >= Self::MOST {
                self.0.remove(0);
            }
            let load = |image| ctx.load_texture("pedal lock", image, TextureOptions::LINEAR);
            self.0.push(Made {
                unit: key,
                metal,
                body: load(body_picture(unit, metal)),
                shackle: load(shackle_picture(unit, metal)),
            });
            self.0.len() - 1
        });
        &self.0[at]
    }

    /// Draws it around a place, `scale` times its size and `open` from 0 to 1. A `share` of
    /// it is seen.
    pub(super) fn draw(
        &mut self,
        pen: &Pen<'_>,
        [x, y]: [f32; 2],
        (scale, open): (f32, f32),
        metal: Metal,
        share: f32,
    ) {
        let unit = pen.g.px(scale);
        let made = self.get(pen.painter.ctx(), unit, metal);
        let tint = Color32::WHITE.gamma_multiply(share);
        let show = |texture: &TextureHandle, up: f32| {
            let size = texture.resolution_vec2();
            let at = pen.g.at(x, y) - size / 2.0 - vec2(0.0, up * unit);
            let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            let place = Rect::from_min_size(at.round(), size);
            pen.painter.image(texture.id(), place, whole, tint);
        };
        show(&made.shackle, OPENS * open);
        show(&made.body, 0.0);
    }
}

/// How bright tick `n` is, from 0 (the scale alone) to 1.
fn tick(n: usize, ring: Ring) -> f32 {
    let all = TICKS as f32;
    let n = n as f32;
    match ring {
        Ring::Rest => 0.0,
        Ring::Left(share) => (share * all - n).clamp(0.0, 1.0),
        Ring::Works(None) => 0.45,
        Ring::Works(Some(head)) => {
            // A tail of a third of the ring.
            let behind = (head * all - n).rem_euclid(all);
            (1.0 - behind / (all / 3.0)).max(0.0).powi(2)
        }
        Ring::Done(share) => {
            let from_top = n.min(all - n) / (all / 2.0);
            ((share * 1.15 - from_top) * 7.0).clamp(0.0, 1.0)
        }
    }
}

/// Draws the ring around a place.
pub(super) fn ring(pen: &Pen<'_>, [x, y]: [f32; 2], scale: f32, ring: Ring, share: f32) {
    let lit = match ring {
        Ring::Done(_) => pen.p.ok,
        _ => pen.p.text,
    };
    let middle = pen.g.at(x, y);
    let faint = pen.p.text_dim.gamma_multiply(0.30);
    for n in 0..TICKS {
        let (sin, cos) = (n as f32 / TICKS as f32 * std::f32::consts::TAU).sin_cos();
        let way = vec2(sin, -cos);
        let ends = RING.map(|r| middle + way * pen.g.px(r * scale));
        let ink = faint
            .lerp_to_gamma(lit, tick(n, ring))
            .gamma_multiply(share);
        let line = Stroke::new(pen.g.px(TICK * scale).max(1.0), ink);
        pen.painter.line_segment(ends, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shackle_stands_in_the_pedal_and_one_leg_leaves_it() {
        let [half, _] = BOW;
        // Closed, both legs end inside the plate, behind it.
        for (x, end) in [(-half, LEGS[0]), (half, LEGS[1])] {
            assert!(plate([x, end + BOW_THICK]) < -2.0, "{x}");
        }
        // Open, one is still in it, and the other is clear of it.
        assert!(plate([-half, LEGS[0] - OPENS]) < -BOW_THICK);
        assert!(plate([half, LEGS[1] + BOW_THICK - OPENS]) > 4.0);
        // All of it is inside its picture, and inside the ring when it is open.
        let far = |x: f32, y: f32| x.abs() < HALF[0] && y.abs() < HALF[1] && y.abs() < RING[0];
        assert!(far(PLATE[0], HINGE[1] + HINGE[2]));
        assert!(far(half, BOW[1] - half - BOW_THICK));
        let open = shackle([0.0, OPENS - RING[0]]);
        assert!(open > 0.0);
    }

    #[test]
    fn the_ring_runs_out_and_fills_up() {
        let lit = |r| (0..TICKS).map(|n| tick(n, r)).sum::<f32>();
        assert_eq!(lit(Ring::Rest), 0.0);
        assert_eq!(lit(Ring::Left(1.0)), 60.0);
        assert_eq!(lit(Ring::Left(0.5)), 30.0);
        assert!(lit(Ring::Left(0.51)) > 30.5, "also between two ticks");
        assert_eq!(lit(Ring::Left(0.0)), 0.0);
        assert_eq!(lit(Ring::Done(1.0)), 60.0);
        assert_eq!(lit(Ring::Done(0.0)), 0.0);
        let half = Ring::Works(Some(0.5));
        assert!(tick(29, half) > tick(20, half) && tick(31, half) == 0.0);
    }
}
