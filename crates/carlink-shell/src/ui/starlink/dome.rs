//! The dome of the sky over the dish, seen from the south and from above.
//!
//! It is no half ball: seen like this, a ball would hide what is low in the north, and a
//! tree there would not be in the picture. It is a flat lens over the round map, so low
//! that no place of the sky covers another one ([`lift`]).
//!
//! All of it is kept as a few meshes, which are made again only when something changes.

use egui::epaint::{Mesh, Vertex};
use egui::{Color32, ColorImage, TextureHandle, TextureId, TextureOptions, Vec2, pos2, vec2};

use carlink_core::StarlinkStatus;

use super::details::SURE;
use super::ink::{Form, HAZE, Kept, Page, Side, WORDS, on_circle, part};
use super::ink::{HEAD, Ink};
use super::sky::{PARTS, Picture, SPOT, Seen, Sky, soft};
use crate::motion::Motion;

/// The sine and the cosine of 60 degrees: so steep one looks down on it.
const STEEP: f32 = 0.866_025_4;
const SLANT: f32 = 0.5;
/// The height of the lens, as a share of its radius. From .86 on its north would be hidden.
const HIGH: f32 = 0.64;
/// The scale around it, as a share of its radius.
const SCALE: f32 = 1.13;
/// Steps of the surface around the dome and from its top to its rim.
const AROUND: usize = 72;
const DOWN: usize = 24;
/// A picture of a new map comes in this time, and the first points of light in that, ms.
const NEW_MS: f32 = 300.0;
const LIT_MS: f32 = 500.0;
/// The width of the soft front in which the points come, as a share of the radius.
const FRONT: f32 = 0.25;

/// Where a dome is, how large it is, and how many points of light it has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    pub c: [f32; 2],
    pub radius: f32,
    pub points: usize,
}

/// How long the way up from the surface is there: it stands square on it.
fn upright(north: f32, east: f32) -> f32 {
    (2.0 * HIGH * north).hypot(2.0 * HIGH * east).hypot(1.0)
}

/// How much a place of the dome is turned towards the eye, 0 to 1.
fn face(north: f32, east: f32) -> f32 {
    ((STEEP - 2.0 * HIGH * north * SLANT) / upright(north, east)).clamp(0.0, 1.0)
}

/// How much light falls on a place of the dome: the most a little north-west of its top.
pub(super) fn light(north: f32, east: f32) -> f32 {
    let from_above = 0.72 + 2.0 * HIGH * (0.50 * north - 0.40 * east);
    let share = (from_above / upright(north, east)).max(0.0);
    (0.08 + 0.95 * share.powf(2.6)).clamp(0.0, 1.0)
}

/// How much a place shines because one looks along the surface there.
pub(super) fn rim(north: f32, east: f32) -> f32 {
    0.8 * (1.0 - face(north, east)).powf(2.2)
}

/// Where a place of the map is on the dome, from its middle, for a radius of 1.
fn lift(north: f32, east: f32) -> [f32; 2] {
    let high = HIGH * (1.0 - north * north - east * east);
    [east, -(north * STEEP + high * SLANT)]
}

impl Place {
    /// On the dome, for a place of the map from -1 to 1 to the north and to the east.
    fn over(&self, north: f32, east: f32) -> [f32; 2] {
        let [x, y] = lift(north, east);
        [self.c[0] + x * self.radius, self.c[1] + y * self.radius]
    }

    /// The same for a direction and a share of the way from the top to the rim.
    fn towards(&self, deg: f32, away: f32) -> [f32; 2] {
        let (sin, cos) = deg.to_radians().sin_cos();
        self.over(cos * away, sin * away)
    }

    /// On the ground.
    fn below(&self, deg: f32, away: f32) -> [f32; 2] {
        let [x, y] = on_circle([0.0; 2], self.radius * away, deg);
        [self.c[0] + x, self.c[1] + y * STEEP]
    }

    /// The left edge of the scale around it at a height of the page.
    pub(super) fn scale_at(&self, y: f32) -> f32 {
        let far = self.radius * SCALE;
        let up = (y - self.c[1]) / (far * STEEP);
        self.c[0] - far * (1.0 - up * up).max(0.0).sqrt()
    }

    /// An ellipse on the ground.
    fn round(&self, away: f32, every: usize) -> Vec<[f32; 2]> {
        let all = (0..360).step_by(every);
        all.map(|deg| self.below(deg as f32, away)).collect()
    }
}

/// What the kept parts depend on: the place, day or night, the number of the map, and
/// what of it is shown.
type Key = (Place, Ink, Option<u64>, [bool; 2], f32);

/// The kept parts of the picture.
#[derive(Default)]
pub(super) struct Dome {
    ground: Kept<Key>,
    surface: Kept<Key>,
    lines: Kept<Key>,
    points: Kept<Key>,
    /// The dish and where it looks to, or whether it is only an outline.
    dish: Kept<(Place, Ink, Option<[f32; 4]>, bool)>,
    dot: Option<TextureHandle>,
    /// The points of light are all there, or since when they come, ms.
    lit: bool,
    since: Option<u64>,
}

impl std::fmt::Debug for Dome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dome").finish_non_exhaustive()
    }
}

impl Dome {
    /// The page is opened: the points of light come once more.
    pub(super) fn begin(&mut self) {
        (self.lit, self.since) = (false, None);
    }

    /// There is no map any more: nothing that was made of one stays.
    pub(super) fn forget(&mut self) {
        for part in [&mut self.ground, &mut self.surface, &mut self.points] {
            part.forget();
        }
        self.dish.forget();
    }

    /// How often parts were worked out.
    #[cfg(test)]
    pub(super) fn made(&self) -> [usize; 4] {
        [&self.ground, &self.surface, &self.lines, &self.points].map(|part| part.made)
    }

    /// Draws the sky with the dish below it. `marks` says that something is blocked, so
    /// that the scale tells where. Returns whether the aim of the dish is in the picture.
    pub(super) fn draw(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        sky: &mut Sky,
        at: Place,
        status: &StarlinkStatus,
        marks: bool,
    ) -> bool {
        let (north, edge) = (sky.is_north(), sky.edge());
        let mut picture = sky.picture();
        let (ink, g) = (page.ink, page.pen.g);
        let of = picture.as_ref().map(|picture| picture.of.0);
        let day = picture.as_ref().map_or(ink.day, |picture| picture.of.1);

        let seen = picture.as_ref().map(|picture| &picture.seen);
        let marked = seen.filter(|_| marks).map(|seen| seen.parts.as_slice());
        let key = (at, ink, of, [north, marked.is_some()], edge);
        let form = self.ground.get(g, key, |form| {
            ground(form, at, ink, north, marked.unwrap_or_default());
        });
        page.show(&form);

        match &mut picture {
            Some(picture) => self.sky(
                page,
                motion,
                picture,
                at,
                (at, Ink { day }, of, [true; 2], edge),
            ),
            None => {
                let key = (at, ink, None, [false; 2], edge);
                let form = self.surface.get(g, key, |form| {
                    surface(form, at, TextureId::default(), |north, east| {
                        ([0.0; 2], bare(ink, rim(north, east)))
                    });
                });
                page.show(&form);
            }
        }

        let key = (at, ink, None, [false; 2], edge);
        let form = self.lines.get(g, key, |form| lines(form, at, ink, edge));
        self.points(page, motion, picture.as_deref().map(|p| &p.seen), at, of);
        page.show(&form);
        if north {
            letters(page, at);
        }
        self.dish(page, motion, at, status, north, picture.is_some(), edge)
    }

    /// The surface with what was seen, and for a moment what was there before.
    fn sky(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        picture: &mut Picture,
        at: Place,
        key: Key,
    ) {
        let now = motion.now();
        let since = *picture.since.get_or_insert(now);
        let gone = now.saturating_sub(since) as f32 / NEW_MS;
        let g = page.pen.g;
        let worn = |form: &mut Form, image: TextureId, seen: &Seen, share: f32| {
            let ink = Color32::WHITE.gamma_multiply(share);
            surface(form, at, image, |north, east| (seen.uv(north, east), ink));
        };
        match &picture.before {
            Some(before) if gone < 1.0 && !motion.rests() => {
                motion.moves();
                page.draw(|form| worn(form, before.id(), &picture.seen, 1.0 - gone));
                page.draw(|form| worn(form, picture.image.id(), &picture.seen, gone));
            }
            _ => {
                picture.before = None;
                let form = self.surface.get(g, key, |form| {
                    worn(form, picture.image.id(), &picture.seen, 1.0);
                });
                page.show(&form);
            }
        }
    }

    /// The points of light, even over the map. When the page has just come they appear
    /// from the top to the rim.
    fn points(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        seen: Option<&Seen>,
        at: Place,
        of: Option<u64>,
    ) {
        let ink = page.ink;
        let dot = self.dot.get_or_insert_with(|| {
            let ctx = page.pen.painter.ctx();
            ctx.load_texture("starlink dot", dot(), TextureOptions::LINEAR)
        });
        let image = dot.id();
        if seen.is_some() && !self.lit {
            let since = *self.since.get_or_insert(motion.now());
            let gone = motion.now().saturating_sub(since) as f32 / LIT_MS;
            if gone < 1.0 && !motion.rests() {
                motion.moves();
                let there =
                    move |away: f32| ((gone * (1.0 + FRONT) - away) / FRONT).clamp(0.0, 1.0);
                page.draw(|form| points(form, at, ink, image, seen, there));
                return;
            }
            self.lit = true;
        }
        let key = (at, ink, of, [false; 2], 0.0);
        let form = self.points.get(page.pen.g, key, |form| {
            points(form, at, ink, image, seen, |_| 1.0)
        });
        page.show(&form);
    }

    /// The dish in the middle, and its beam where that means something on this map.
    #[allow(clippy::too_many_arguments)]
    fn dish(
        &mut self,
        page: &Page<'_>,
        motion: &mut Motion,
        at: Place,
        status: &StarlinkStatus,
        north: bool,
        known: bool,
        edge: f32,
    ) -> bool {
        let side = at.radius * 0.115;
        let aim = &status.aim;
        // How far it may be off, when that is too much to call it an aim.
        let off = aim.uncertainty.filter(|off| *off > SURE);
        let off = off.map_or(0.0, |off| off.round().min(45.0));
        let aim = aim.azimuth.zip(aim.elevation).filter(|_| north && known);
        let away = |high: f32| (90.0 - high) / edge;
        let Some((deg, high)) = aim.filter(|(_, high)| (0.0..=1.0).contains(&away(*high))) else {
            let key = (at, page.ink, None, known);
            let form = self.dish.get(page.pen.g, key, |form| {
                plate(form, at.c, side, [180.0, 90.0], page.ink, !known);
            });
            page.show(&form);
            return false;
        };
        let deg = motion.bearing("dome side", deg.round());
        let high = motion.needle("dome high", high.round());
        let to = at.towards(deg, away(high));
        let key = (at, page.ink, Some([deg, high, edge, off]), true);
        let form = self.dish.get(page.pen.g, key, |form| {
            beam(form, at, to, off, page.ink);
            plate(form, at.c, side, [deg, high], page.ink, false);
            aim_sign(form, to, (at.radius * 0.045).max(13.0), off > 0.0, page.ink);
        });
        page.show(&form);
        true
    }
}

/// The ground below the dome: light, a scale with the marks of what is blocked, and rays.
fn ground(form: &mut Form, at: Place, ink: Ink, north: bool, parts: &[f32]) {
    let ([cx, cy], r) = (at.c, at.radius);
    let (haze, share) = if ink.day {
        ([255; 3], 0.9)
    } else {
        (HAZE, 0.30)
    };
    form.glow([cx, cy - 0.1 * r], 1.75 * r, haze, share);
    let stops = if ink.day {
        [
            ([120, 150, 215], 0.30),
            ([138, 162, 215], 0.22),
            ([150, 170, 215], 0.16),
        ]
    } else {
        [
            ([40, 66, 140], 0.55),
            ([14, 22, 50], 0.75),
            ([8, 12, 28], 0.85),
        ]
    };
    let far = SCALE * r;
    let [middle, half, end] = stops.map(|(rgb, share)| part(rgb, share));
    let all = [
        (0.0, middle),
        (0.6 * far, half),
        (far, end),
        (far + 1.0, Color32::TRANSPARENT),
    ];
    form.radial(at.c, [0.0, 360.0], STEEP, &all);

    form.ring_path(&at.round(SCALE, 3), 1.0, ink.faint(0.20));
    for deg in (0..360).step_by(5) {
        let main = north && deg % 30 == 0;
        let (long, wide, share) = match (main, north) {
            (true, _) => (0.075, 2.0, 0.85),
            (_, true) => (0.04, 1.2, 0.38),
            // Nobody knows where north is: no tick is more than another.
            (_, false) => (0.04, 1.2, 0.45),
        };
        let place = |away: f32| at.below(deg as f32, away);
        form.line(place(SCALE), place(SCALE - long), wide, ink.faint(share));
    }

    let least = 0.25;
    let each = 360.0 / PARTS as f32;
    for (n, share) in parts
        .iter()
        .enumerate()
        .filter(|(_, share)| **share >= least)
    {
        let there = |n: usize| parts[n % PARTS] >= least;
        let from = n as f32 * each;
        // A free end is soft, and one beside another part has no seam.
        let ends = [there(n + PARTS - 1), there(n + 1)].map(|on| if on { 0.0 } else { 0.25 });
        let turns = [
            (0.0, ends[0] == 0.0),
            (ends[0], true),
            (each / 2.0, true),
            (each - ends[1], true),
            (each, ends[1] == 0.0),
        ];
        let mut band = |wide: f32, colour: Color32| {
            let along = turns.map(|(turn, on)| {
                let ink = if on { colour } else { Color32::TRANSPARENT };
                (at.below(from + turn, SCALE - 0.025), wide * r, ink)
            });
            form.ribbon(&along);
        };
        if !ink.day {
            band(0.075, part([255, 120, 20], 0.16 * share));
        }
        band(0.028, ink.amber(*share));
    }

    for deg in (0..180).step_by(30) {
        let ends = [deg, deg + 180].map(|deg| at.below(deg as f32, 1.0));
        form.line(ends[0], ends[1], 1.0, ink.faint(0.07));
    }
}

/// The colour of the sky that nobody has looked at, before there is a map.
fn bare(ink: Ink, rim: f32) -> Color32 {
    let night = ([52, 84, 170], 0.07 + 0.55 * rim);
    ink.either(night, ([196, 212, 246], 0.22 + 0.5 * rim))
}

/// The surface of the dome. `wears` tells the part of the texture and the colour at a place.
fn surface(
    form: &mut Form,
    at: Place,
    image: TextureId,
    wears: impl Fn(f32, f32) -> ([f32; 2], Color32),
) {
    let mut mesh = Mesh::with_texture(image);
    for down in 0..=DOWN {
        let away = down as f32 / DOWN as f32;
        for turn in 0..=AROUND {
            let deg = 360.0 * turn as f32 / AROUND as f32;
            let (east, north) = deg.to_radians().sin_cos();
            let (north, east) = (north * away, east * away);
            let ([u, v], color) = wears(north, east);
            mesh.vertices.push(Vertex {
                pos: form.place(at.over(north, east)),
                uv: pos2(u, v),
                color,
            });
        }
    }
    let each = AROUND as u32 + 1;
    for down in 0..DOWN as u32 {
        for turn in 0..AROUND as u32 {
            let k = down * each + turn;
            mesh.add_triangle(k, k + 1, k + each);
            mesh.add_triangle(k + 1, k + each + 1, k + each);
        }
    }
    *form.mesh() = mesh;
}

/// Circles of the same height, lines of the same direction, and the light along the edge.
fn lines(form: &mut Form, at: Place, ink: Ink, edge: f32) {
    let line = |night: f32, day: f32| ink.either(([220, 234, 255], night), ([20, 50, 130], day));
    let circle = |away: f32| -> Vec<[f32; 2]> {
        (0..360)
            .step_by(3)
            .map(|deg| at.towards(deg as f32, away))
            .collect()
    };
    for (high, main) in [
        (15, false),
        (30, true),
        (45, false),
        (60, true),
        (75, false),
    ] {
        let away = (90 - high) as f32 / edge;
        if away < 1.0 {
            let colour = if main {
                line(0.26, 0.22)
            } else {
                line(0.10, 0.10)
            };
            form.ring_path(&circle(away), 1.0, colour);
        }
    }
    for deg in (0..360).step_by(30) {
        // Only the four main ones meet at the top.
        let top = if deg % 90 == 0 { 90 } else { 75 };
        let along = (10..=top).step_by(2).map(|high| (90 - high) as f32 / edge);
        let points: Vec<_> = along
            .filter(|away| *away <= 1.0)
            .map(|away| at.towards(deg as f32, away))
            .collect();
        if points.len() > 1 {
            form.path(&points, 1.0, line(0.10, 0.10));
        }
    }

    let passes: &[(f32, f32)] = if ink.day {
        &[(1.5, 0.35)]
    } else {
        &[(14.0, 0.05), (7.0, 0.09), (3.0, 0.20), (1.3, 0.75)]
    };
    for (wide, most) in passes {
        let along: Vec<_> = (0..=90)
            .map(|n| {
                let turn = n as f32 / 90.0;
                let share = 0.25 + 0.75 * (turn * std::f32::consts::PI).sin().max(0.0).powf(1.2);
                let colour = ink.either(
                    ([170, 205, 255], most * share),
                    ([40, 80, 190], most * share),
                );
                (at.below(turn * 180.0 - 90.0, 1.0), *wide, colour)
            })
            .collect();
        form.ribbon(&along);
    }
    form.ring_path(
        &at.round(1.0, 3),
        1.2,
        ink.faint(if ink.day { 0.30 } else { 0.32 }),
    );
}

/// A round spot with a soft edge, for the points: of 1.2 pixels in a box of 5.
fn dot() -> ColorImage {
    const SIDE: usize = 8;
    let away = |n: usize| ((n % SIDE) as f32 + 0.5) / SIDE as f32 * 5.0 - 2.5;
    let pixels = (0..SIDE * SIDE).map(|n| {
        let far = away(n).hypot(away(n / SIDE));
        Color32::WHITE.gamma_multiply((1.7 - far).clamp(0.0, 1.0))
    });
    ColorImage::new([SIDE; 2], pixels.collect())
}

/// Puts the points on the dome. `there` tells how much of one is seen at a share of the
/// way from the top to the rim.
fn points(
    form: &mut Form,
    at: Place,
    ink: Ink,
    image: TextureId,
    seen: Option<&Seen>,
    there: impl Fn(f32) -> f32,
) {
    // Each a turn of the golden angle after the one before: no rows, and no holes.
    let turn = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    let mut mesh = Mesh::with_texture(image);
    mesh.reserve_vertices(at.points * 4);
    mesh.reserve_triangles(at.points * 2);
    for n in 0..at.points {
        let away = ((n as f32 + 0.5) / at.points as f32).sqrt() * 0.985;
        let (sin, cos) = (n as f32 * turn).sin_cos();
        let (north, east) = (cos * away, sin * away);
        let turned = 0.35 + 0.65 * soft(0.2, 0.7, face(north, east));
        let from_above = 0.80 + 2.0 * HIGH * (0.34 * north - 0.28 * east);
        let lit = (from_above / upright(north, east))
            .clamp(0.0, 1.0)
            .powf(1.3);
        let (known, blocked) = seen.map_or((false, 0.0), |seen| seen.cell(north, east));
        let (radius, colour) = if blocked > SPOT {
            let colour = ink.either(([255, 226, 160], 0.85), ([255, 226, 170], 0.75));
            (1.5, colour.gamma_multiply(there(away)))
        } else if known {
            let colour = ink.either(([232, 242, 255], 0.30 + 0.62 * lit), ([24, 60, 160], 0.42));
            (0.9 + 0.5 * lit, colour.gamma_multiply(there(away)))
        } else {
            (
                0.8,
                ink.either(([150, 180, 255], 0.20), ([40, 60, 120], 0.16)),
            )
        };
        let colour = colour.gamma_multiply(turned);
        if colour.a() == 0 {
            continue;
        }
        let middle = form.place(at.over(north, east));
        let box_half = Vec2::splat(2.5 * (form.px(radius) / 1.2).max(0.6));
        let first = mesh.vertices.len() as u32;
        for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            mesh.vertices.push(Vertex {
                pos: middle + box_half * vec2(x * 2.0 - 1.0, y * 2.0 - 1.0),
                uv: pos2(x, y),
                color: colour,
            });
        }
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 3, first + 2);
    }
    *form.mesh() = mesh;
}

/// N, E, S and W around the scale. North stands behind the dome and is the brightest.
fn letters(page: &Page<'_>, at: Place) {
    let p = &page.pen.p;
    let ([cx, cy], far) = (at.c, at.radius * SCALE);
    let up = far * STEEP;
    page.put([cx, cy - up - 14.0], Side::Middle, "N", HEAD, p.text);
    for (letter, x, y) in [
        ("E", far + 26.0, 12.0),
        ("W", -far - 26.0, 12.0),
        ("S", 0.0, up + 38.0),
    ] {
        page.put([cx + x, cy + y], Side::Middle, letter, WORDS, p.text_dim);
    }
}

/// The light from the dish to the place that it looks to. While its direction is hardly
/// known, up to `off` degrees to each side, it is as wide as that and has no line.
fn beam(form: &mut Form, at: Place, to: [f32; 2], off: f32, ink: Ink) {
    let colour = |night: f32, day: f32| ink.either(([255; 3], night), ([0, 20, 80], day));
    if off > 0.0 {
        let (x, y) = (to[0] - at.c[0], to[1] - at.c[1]);
        let (long, mid) = (x.hypot(y), x.atan2(-y).to_degrees());
        // Brightest at the aim, and soft on all sides.
        for share in [1.0, 0.8, 0.6, 0.4] {
            let ends = [mid - off * share, mid + off * share];
            let stops = [
                (0.0, colour(0.02, 0.02)),
                (long * 0.9, colour(0.09, 0.07)),
                (long * 1.3, Color32::TRANSPARENT),
            ];
            form.radial(at.c, ends, 1.0, &stops);
        }
        return;
    }
    form.ribbon(&[
        (at.c, 0.0, colour(0.0, 0.05)),
        (to, 0.09 * at.radius, colour(0.38, 0.30)),
    ]);
    form.line(at.c, to, 1.6, colour(0.90, 0.85));
}

/// The sign for the aim of the dish. Its ring is broken while the aim is hardly known.
fn aim_sign(form: &mut Form, at: [f32; 2], radius: f32, broken: bool, ink: Ink) {
    let white = ink.either(([255; 3], 1.0), ([10, 18, 48], 1.0));
    let behind = ink.either(([4, 8, 24], 0.55), ([255; 3], 0.65));
    form.disc(at, radius + 2.0, behind);
    if broken {
        for n in 0..6 {
            let from = 60.0 * n as f32 - 17.0;
            form.arc(at, radius, [from, from + 34.0], 3.0, white);
        }
        form.disc(at, 3.2, white);
        return;
    }
    form.ring(at, radius, 3.0, white);
    form.disc(at, 3.2, white);
    for (x, y) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] {
        let place = |by: f32| [at[0] + x * by, at[1] + y * by];
        form.line(place(radius + 1.0), place(radius + 8.0), 2.4, white);
    }
}

/// The dish: a flat plate that lies square to where it looks, `[azimuth, elevation]`.
/// Only its outline while nobody has heard of it (`bare`).
fn plate(form: &mut Form, c: [f32; 2], side: f32, [deg, high]: [f32; 2], ink: Ink, bare: bool) {
    let ((sin, cos), (up, flat)) = (deg.to_radians().sin_cos(), high.to_radians().sin_cos());
    // To the north, to the east and up: across the plate, along it and out of it.
    let (right, top, out) = (
        [-sin, cos, 0.0],
        [-up * cos, -up * sin, flat],
        [flat * cos, flat * sin, up],
    );
    let corners = |wide: f32, tall: f32, by: f32| {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(u, v): (f32, f32)| {
            let at = |n: usize| right[n] * u * wide + top[n] * v * tall + out[n] * by;
            [
                c[0] + at(1) * side,
                c[1] - (at(0) * STEEP + at(2) * SLANT) * side,
            ]
        })
    };
    for (away, share) in [(1.35, 0.50), (1.9, 0.22)] {
        let around: Vec<_> = (0..360)
            .step_by(5)
            .map(|deg| {
                let [x, y] = on_circle([0.0; 2], side * away, deg as f32);
                [c[0] + x, c[1] + y * STEEP]
            })
            .collect();
        let colour = ink.either(([255; 3], share), ([10, 30, 90], share));
        form.ring_path(&around, 1.2, colour);
    }
    let whole = corners(1.0, 0.62, 0.0);
    if bare {
        let fill = ink.either(([170, 205, 255], 0.10), ([255; 3], 0.35));
        let line = ink.either(([220, 234, 255], 0.75), ([10, 30, 90], 0.60));
        form.plate(&whole, fill, (1.2, line));
        return;
    }
    let behind = ink.either(([92, 104, 134], 1.0), ([124, 136, 168], 1.0));
    form.plate(&corners(1.0, 0.62, -0.12), behind, (0.0, behind));
    let fill = ink.either(([237, 243, 255], 1.0), ([255; 3], 1.0));
    let line = ink.either(([255; 3], 1.0), ([48, 64, 110], 1.0));
    form.plate(&whole, fill, (1.2, line));
    let inner = ink.either(([70, 90, 140], 0.45), ([48, 64, 110], 0.35));
    form.ring_path(&corners(0.84, 0.47, 0.0), 1.2, inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Places all over the map, up to its edge.
    fn places() -> impl Iterator<Item = (f32, f32)> {
        let steps = -50..=50_i32;
        let all = steps
            .clone()
            .flat_map(move |n| steps.clone().map(move |e| (n, e)));
        all.map(|(n, e)| (n as f32 / 50.0, e as f32 / 50.0))
            .filter(|(n, e)| n.hypot(*e) <= 1.0)
    }

    #[test]
    fn no_place_of_the_sky_hides_another_one() {
        // From south to north each place is higher in the picture than the one before, at
        // every step and for every way to the side.
        for (north, east) in places() {
            let next = north + 0.01;
            if next.hypot(east) <= 1.0 {
                let ([x, y], [on_x, on_y]) = (lift(north, east), lift(next, east));
                assert!(on_y < y - 1e-4 && on_x == x, "{north} {east}: {y} {on_y}");
            }
            assert!(face(north, east) > 0.0, "{north} {east} is turned away");
        }
        // The far north is seen well.
        const { assert!(STEEP - 2.0 * HIGH * SLANT > 0.2) };
    }

    #[test]
    fn every_place_of_the_sky_is_inside_the_rim() {
        for (north, east) in places() {
            let [x, y] = lift(north, east);
            assert!(x.hypot(y / STEEP) <= 1.0 + 1e-5, "{north} {east}: {x} {y}");
        }
        // And the rim is where the ground ends.
        let at = Place {
            c: [100.0, 200.0],
            radius: 50.0,
            points: 0,
        };
        for deg in 0..360 {
            let (on, below) = (at.towards(deg as f32, 1.0), at.below(deg as f32, 1.0));
            assert!((on[0] - below[0]).hypot(on[1] - below[1]) < 1e-3, "{deg}");
        }
        assert!(
            at.towards(0.0, 1.0)[1] < at.towards(180.0, 1.0)[1],
            "north is up"
        );
        assert!(
            at.towards(90.0, 1.0)[0] > at.towards(270.0, 1.0)[0],
            "east is right"
        );
    }

    #[test]
    fn light_and_rim_stay_colours() {
        for (north, east) in places() {
            for share in [light(north, east), rim(north, east), face(north, east)] {
                assert!((0.0..=1.0).contains(&share), "{north} {east}: {share}");
            }
        }
        assert!(
            light(0.5, -0.4) > light(-0.5, 0.4),
            "it comes from the north-west"
        );
    }
}
