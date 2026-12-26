//! What the dish saw of the sky: what it means in words, and the picture of it for the
//! dome ([`super::dome`]).
//!
//! The picture has a quarter of a million texels. It is worked out once for each map and
//! each set of colours, beside the drawing, and the one before stays until it is there.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};

use carlink_core::{SkyFrame, StarlinkMap, StarlinkStatus};

use super::dome;

/// Texels of the picture for each cell of the map, and the most of them on a side.
const FINE: usize = 4;
const MOST: usize = 1024;
/// The angle at the edge when the dish does not tell it.
const EDGE_DEG: f32 = 80.0;
/// Fewer cells than one in so many: the map is still being made. A map that is ready has
/// about one in three.
const YOUNG: usize = 5;
/// With fewer blocked cells no direction is named.
const FEW: usize = 10;
/// This near to straight up a thing has no direction.
const ABOVE_DEG: f32 = 8.0;
/// The part of all that is blocked which one direction needs to be named.
const NAMED: f32 = 0.25;
/// Parts of the scale around the dome that can be marked as blocked.
pub(super) const PARTS: usize = 120;
/// This near to straight up nothing is marked there, degrees.
const INSIDE_DEG: f32 = 12.0;
/// So many blocked cells in one of the parts give its mark the full colour.
const FULL: f32 = 5.0;
/// From here on a place counts as blocked in the picture, see [`Seen::cell`].
pub(super) const SPOT: f32 = 0.16;
/// Up to so many cells in the colour of the blocked ones are a few small spots.
const SPOTS: usize = 60;

const TOWARDS: [&str; 8] = [
    "north",
    "northeast",
    "east",
    "southeast",
    "south",
    "southwest",
    "west",
    "northwest",
];

/// What to make of the map: a judgement, and where or why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Verdict {
    /// How much is blocked, when that is worth a number. The title goes on with it.
    pub share: Option<String>,
    pub title: String,
    pub place: String,
}

/// The last map, what follows from it, and its picture.
#[derive(Default)]
pub(super) struct Sky {
    map: StarlinkMap,
    /// Counts the maps.
    number: u64,
    known: bool,
    young: bool,
    /// The dish has not looked anywhere yet.
    empty: bool,
    blocked: String,
    /// How many of its cells the picture shows as blocked, fully or in part.
    spots: usize,
    picture: Option<Picture>,
    making: Option<Making>,
    /// No picture could be made of this one: it is not tried again with every drawing.
    failed: Option<Of>,
    /// How often a picture was made.
    #[cfg(test)]
    pub made: usize,
}

/// What a picture was made of: the number of the map, and whether it is day.
type Of = (u64, bool);

/// A picture that is ready to be drawn.
pub(super) struct Picture {
    pub of: Of,
    pub seen: Seen,
    pub image: TextureHandle,
    /// The one of the map before, for as long as it dissolves into this one.
    pub before: Option<TextureHandle>,
    /// When this one was drawn first, ms.
    pub since: Option<u64>,
}

/// One that is still worked out.
struct Making {
    of: Of,
    done: Receiver<(Seen, ColorImage)>,
}

impl std::fmt::Debug for Sky {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The map itself says something about the place of a dish.
        f.debug_struct("Sky").finish_non_exhaustive()
    }
}

impl Sky {
    /// Takes over a map, if it is another one than before, and sees to its picture.
    /// `at_once` waits for it.
    pub(super) fn follow(&mut self, ctx: &Context, map: &StarlinkMap, day: bool, at_once: bool) {
        if self.map != *map {
            self.map = map.clone();
            self.number += 1;
            self.known = map.is_known();
            (self.young, self.empty, self.blocked) = (false, false, String::new());
            self.spots = 0;
            if self.known {
                self.young = is_young(map);
                self.empty = map.cells.iter().all(|cell| *cell == 0);
                self.blocked = blocked_towards(map);
                self.spots = spots(map);
            } else {
                self.forget();
            }
        }
        if !self.known {
            return;
        }
        let of = (self.number, day);
        if let Some(making) = &self.making {
            match making.done.try_recv() {
                Ok(made) => {
                    let of = making.of;
                    self.making = None;
                    self.show(ctx, of, made);
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.give_up(making.of, "it broke off"),
            }
        }
        if self.failed == Some(of) {
            return;
        }
        if self
            .picture
            .as_ref()
            .is_some_and(|picture| picture.of == of)
        {
            return;
        }
        let map = self.map.clone();
        let make = move || {
            let seen = Seen::of(&map);
            let image = seen.picture(day);
            (seen, image)
        };
        if at_once {
            return self.show(ctx, of, make());
        }
        let (tell, done) = channel();
        let ready = ctx.clone();
        let beside = std::thread::Builder::new().name("sky-picture".to_owned());
        let begun = beside.spawn(move || {
            // Nobody waits for it any more when the page was left.
            if tell.send(make()).is_ok() {
                ready.request_repaint();
            }
        });
        match begun {
            Ok(_) => self.making = Some(Making { of, done }),
            Err(e) => self.give_up(of, &e.to_string()),
        }
    }

    /// The picture before stays until the next map, or until the colours change.
    fn give_up(&mut self, of: Of, why: &str) {
        tracing::warn!("no picture of the sky: {why}");
        (self.making, self.failed) = (None, Some(of));
    }

    /// Drops the map and all that was made of it. `false` when there was none.
    pub(super) fn forget(&mut self) -> bool {
        let had = self.known || self.picture.is_some() || self.making.is_some();
        if had {
            // Counted on: what is kept elsewhere belongs to a number.
            let number = self.number + 1;
            #[cfg(test)]
            let made = self.made;
            *self = Self {
                number,
                #[cfg(test)]
                made,
                ..Self::default()
            };
        }
        had
    }

    fn show(&mut self, ctx: &Context, of: Of, (seen, image): (Seen, ColorImage)) {
        let image = ctx.load_texture("starlink sky", image, TextureOptions::LINEAR);
        let before = self.picture.take();
        // Day and night change at once, as everything that is written does.
        let before = before.filter(|before| before.of.0 != of.0);
        self.picture = Some(Picture {
            of,
            seen,
            image,
            before: before.map(|before| before.image),
            since: None,
        });
        #[cfg(test)]
        {
            self.made += 1;
        }
    }

    pub(super) fn picture(&mut self) -> Option<&mut Picture> {
        self.picture.as_mut()
    }

    /// The top of the map is north.
    pub(super) fn is_north(&self) -> bool {
        self.known && self.map.frame == SkyFrame::North
    }

    /// The angle at the edge of the map.
    pub(super) fn edge(&self) -> f32 {
        edge_of(&self.map)
    }

    pub(super) fn verdict(&self, status: &StarlinkStatus) -> Verdict {
        let known = self.known;
        let share = share_told(status, status.obstructed_pct);
        let now = status.obstructed == Some(true);
        // Nobody has looked yet: that is no reason to praise it.
        let unseen = self.empty || share.is_none() && (self.young || !known);
        let number = share.filter(|share| *share >= 0.5).map(percent);
        let title = match share {
            _ if number.is_some() && now => "blocked now",
            _ if number.is_some() => "blocked",
            _ if now => "Blocked now",
            _ if unseen => "Sky view",
            _ if self.young => "Clear so far",
            Some(share) if share > 0.05 => "Almost clear",
            Some(_) => "Clear view",
            None if status.obstructed.is_some() => "Clear now",
            None => "Sky view",
        };
        let some = share.is_some_and(|share| share > 0.05) || now;
        // The words may not deny what the picture shows.
        let spots = self.spots;
        let place = if !known {
            "No map yet"
        } else if self.young {
            "The map is still being made"
        } else if some && !self.blocked.is_empty() {
            &self.blocked
        } else if self.map.frame == SkyFrame::Dish {
            "The map turns with the dish"
        } else if spots > SPOTS {
            "Partly blocked in places"
        } else if some {
            "By something small"
        } else if spots > 0 {
            "Only a few small spots"
        } else {
            "Nothing in the way"
        };
        Verdict {
            share: number,
            title: title.to_owned(),
            place: place.to_owned(),
        }
    }
}

fn edge_of(map: &StarlinkMap) -> f32 {
    map.edge_deg.filter(|deg| *deg > 1.0).unwrap_or(EDGE_DEG)
}

/// A share of the view or of the time that is blocked. A 0 only counts when the dish has
/// watched the sky for a while: before that it says 0 because it knows nothing.
pub(super) fn share_told(status: &StarlinkStatus, share: Option<f32>) -> Option<f32> {
    let watched = status.watched_s.is_some_and(|seconds| seconds > 0);
    share.filter(|share| watched || *share > 0.0)
}

/// A share in percent, short.
pub(super) fn percent(share: f32) -> String {
    let share = share.clamp(0.0, 100.0);
    if (0.05..9.95).contains(&share) {
        format!("{share:.1}%")
    } else {
        format!("{share:.0}%")
    }
}

/// The direction of the compass for an azimuth, as one of eight.
fn eighth(azimuth: f32) -> usize {
    (azimuth.rem_euclid(360.0) / 45.0).round() as usize % 8
}

/// Two letters at most for an azimuth.
pub(super) fn compass_point(azimuth: f32) -> &'static str {
    ["N", "NE", "E", "SE", "S", "SW", "W", "NW"][eighth(azimuth)]
}

fn is_young(map: &StarlinkMap) -> bool {
    let seen = map.cells.iter().filter(|cell| **cell > 0).count();
    seen * YOUNG < map.cells.len()
}

/// Where most of what is blocked lies, in words. Empty when that cannot be said: the map
/// does not lie as the compass does, or too little of it is blocked.
fn blocked_towards(map: &StarlinkMap) -> String {
    if map.frame != SkyFrame::North {
        return String::new();
    }
    let middle = |n: u16| f32::from(n.saturating_sub(1)) / 2.0;
    let (cy, cx) = (middle(map.rows), middle(map.cols));
    let edge = edge_of(map);
    let (mut parts, mut above, mut count) = ([0.0_f32; 8], 0.0_f32, 0);
    for row in 0..map.rows {
        for col in 0..map.cols {
            let Some(clear) = map.clear(row, col).filter(|clear| *clear < 0.5) else {
                continue;
            };
            let (north, east) = (cy - f32::from(row), f32::from(col) - cx);
            count += 1;
            if north.hypot(east) / cy.max(1.0) * edge < ABOVE_DEG {
                above += 1.0 - clear;
            } else {
                parts[eighth(east.atan2(north).to_degrees())] += 1.0 - clear;
            }
        }
    }
    let all = above + parts.iter().sum::<f32>();
    if count < FEW || all <= 0.0 {
        return String::new();
    }
    if above > all / 2.0 {
        return "Right above the dish".to_owned();
    }
    let mut order: Vec<usize> = (0..8).filter(|n| parts[*n] >= all * NAMED).collect();
    order.sort_by(|a, b| parts[*b].total_cmp(&parts[*a]));
    order.truncate(2);
    let named: f32 = order.iter().map(|n| parts[*n]).sum();
    match order.as_slice() {
        [one] if named >= all / 2.0 => format!("To the {}", TOWARDS[*one]),
        [one, two] => format!("To the {} and {}", TOWARDS[*one], TOWARDS[*two]),
        _ => "In several directions".to_owned(),
    }
}

/// From 0 to 1 with a soft begin and end.
pub(super) fn soft(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Mixes each cell with those around it: `own` parts of itself and one of each neighbour,
/// first along the rows and then along the columns.
fn blend(cells: &[f32], rows: usize, cols: usize, own: f32) -> Vec<f32> {
    let along = |from: &[f32], step: usize, place: fn(usize, usize) -> usize, n: usize| {
        let mixed = from.iter().enumerate().map(|(i, cell)| {
            let at = place(i, cols);
            let before = if at > 0 { from[i - step] } else { 0.0 };
            let after = if at + 1 < n { from[i + step] } else { 0.0 };
            (before + cell * own + after) / (own + 2.0)
        });
        mixed.collect::<Vec<f32>>()
    };
    let across = along(cells, 1, |i, cols| i % cols, cols);
    along(&across, cols, |i, cols| i / cols, rows)
}

/// How much of each cell is blocked, 0 to 1.
fn blocked_cells(map: &StarlinkMap) -> Vec<f32> {
    let most = f32::from(StarlinkMap::CLEAR - 1);
    let level = |cell: &u8| cell.min(&StarlinkMap::CLEAR).checked_sub(1);
    let blocked = |cell| level(cell).map_or(0.0, |level| 1.0 - f32::from(level) / most);
    map.cells.iter().map(blocked).collect()
}

/// The same with cells that run into each other. What is in the way may be thin, and has to
/// stay: one cell alone is a spot.
fn run_together(blocked: &[f32], rows: usize, cols: usize) -> Vec<f32> {
    let once = blend(blocked, rows, cols, 5.0);
    let twice = blend(&once, rows, cols, 3.0);
    let both = once.iter().zip(twice);
    both.map(|(once, twice)| twice.max(once * 0.85)).collect()
}

/// How many cells the picture shows as blocked.
fn spots(map: &StarlinkMap) -> usize {
    let (rows, cols) = (usize::from(map.rows), usize::from(map.cols));
    let near = run_together(&blocked_cells(map), rows, cols);
    near.iter().filter(|near| **near > SPOT).count()
}

/// For each cell the largest value of it and of those around it.
fn most_around(cells: &[f32], rows: usize, cols: usize) -> Vec<f32> {
    let around = |at: usize, n: usize| at.saturating_sub(1)..(at + 2).min(n);
    let most = |i: usize| {
        let (row, col) = (i / cols, i % cols);
        let near = around(row, rows).flat_map(|row| around(col, cols).map(move |col| (row, col)));
        near.fold(0.0, |most: f32, (row, col)| {
            most.max(cells[row * cols + col])
        })
    };
    (0..cells.len()).map(most).collect()
}

/// From one end of a colour to the other.
fn mix<const N: usize>(from: [f32; N], to: [f32; N], share: f32) -> [f32; N] {
    std::array::from_fn(|n| from[n] + (to[n] - from[n]) * share)
}

/// A map made ready for a picture: cells that run into each other, so that one alone is a
/// round spot and no box.
pub(super) struct Seen {
    rows: usize,
    cols: usize,
    /// How much a cell was seen, and how much of it is blocked.
    seen: Vec<f32>,
    blocked: Vec<f32>,
    /// How much the worst cell there is blocked: the picture may not show more than that.
    level: Vec<f32>,
    /// The light around what is blocked.
    halo: Vec<f32>,
    /// The same as `seen` with a wide soft edge.
    wide: Vec<f32>,
    /// How much is blocked in each direction, in [`PARTS`] from the top of the map on,
    /// clockwise: 0 to 1.
    pub parts: Vec<f32>,
}

impl Seen {
    pub(super) fn of(map: &StarlinkMap) -> Self {
        let (rows, cols) = (usize::from(map.rows), usize::from(map.cols));
        let seen = |cell: &u8| f32::from(u8::from(*cell > 0));
        let seen: Vec<f32> = map.cells.iter().map(seen).collect();
        let blocked = blocked_cells(map);
        let often = |cells: &[f32], own: &[f32]| {
            let first = cells.to_vec();
            let each = own.iter();
            each.fold(first, |cells, own| blend(&cells, rows, cols, *own))
        };
        Self {
            rows,
            cols,
            wide: often(&seen, &[1.0; 9]),
            // The first tracks are one cell wide: without more weight they would be dashed.
            seen: if is_young(map) {
                let thin = often(&seen, &[5.0, 3.0]);
                thin.iter().map(|share| (share * 2.0).min(1.0)).collect()
            } else {
                often(&seen, &[1.6; 2])
            },
            halo: often(&blocked, &[1.2; 7]),
            level: most_around(&blocked, rows, cols),
            blocked: run_together(&blocked, rows, cols),
            parts: blocked_parts(map),
        }
    }

    /// A value of `cells` at a place of the map, from -1 to 1 to the top and to the right.
    fn at(&self, cells: &[f32], top: f32, right: f32) -> f32 {
        let (y, foot, down) = between((1.0 - top) / 2.0 * (self.rows as f32 - 1.0), self.rows);
        let (x, end, along) = between((1.0 + right) / 2.0 * (self.cols as f32 - 1.0), self.cols);
        let row = |row: usize| {
            cells[row * self.cols + x] * (1.0 - along) + cells[row * self.cols + end] * along
        };
        row(y) * (1.0 - down) + row(foot) * down
    }

    /// Whether a place of the map was seen, and how much of it is blocked.
    pub(super) fn cell(&self, top: f32, right: f32) -> (bool, f32) {
        let seen = self.at(&self.seen, top, right) > 0.5;
        (seen, self.at(&self.blocked, top, right))
    }

    /// The part of the texture that a place of the map has.
    pub(super) fn uv(&self, top: f32, right: f32) -> [f32; 2] {
        let along = |share: f32, n: usize| (share * (n as f32 - 1.0) + 0.5) / n as f32;
        [
            along((1.0 + right) / 2.0, self.cols),
            along((1.0 - top) / 2.0, self.rows),
        ]
    }

    /// The picture, flat, as the dome wears it: the light of the dome is in it already.
    fn picture(&self, day: bool) -> ColorImage {
        let fine = (MOST / self.rows.max(self.cols).max(1)).clamp(1, FINE);
        let size = [self.cols * fine, self.rows * fine];
        let place = |at: usize, n: usize| (at as f32 + 0.5) / fine as f32 - 0.5 - half(n);
        let half_way = half(self.cols).max(1.0) * fine as f32;
        // The two cells beside a texel, and how far it is from the first to the second.
        let across: Vec<_> = (0..size[0])
            .map(|x| between(place(x, self.cols) + half(self.cols), self.cols))
            .collect();
        let mut pixels = Vec::with_capacity(size[0] * size[1]);
        for y in 0..size[1] {
            let top = -place(y, self.rows) / half(self.rows).max(1.0);
            let (above, foot, down) = between(place(y, self.rows) + half(self.rows), self.rows);
            for (x, &(left, right, along)) in across.iter().enumerate() {
                let side = place(x, self.cols) / half(self.cols).max(1.0);
                let edge = ((1.0 - top.hypot(side)) * half_way).clamp(0.0, 1.0);
                if edge <= 0.0 {
                    pixels.push(Color32::TRANSPARENT);
                    continue;
                }
                let at = |cells: &[f32]| {
                    let row = |row: usize| {
                        let row = row * self.cols;
                        cells[row + left] * (1.0 - along) + cells[row + right] * along
                    };
                    row(above) * (1.0 - down) + row(foot) * down
                };
                let texel = Texel {
                    seen: soft(0.42, 0.60, at(&self.seen)),
                    near: at(&self.blocked),
                    level: at(&self.level),
                    halo: at(&self.halo),
                    wide: at(&self.wide),
                    lit: dome::light(top, side),
                    rim: dome::rim(top, side),
                };
                pixels.push(texel.colour(day, edge));
            }
        }
        ColorImage::new(size, pixels)
    }
}

/// The middle of `n` cells.
fn half(n: usize) -> f32 {
    (n as f32 - 1.0) / 2.0
}

/// The two of `n` cells beside a place, and how far it is from the first to the second.
fn between(at: f32, n: usize) -> (usize, usize, f32) {
    let at = at.clamp(0.0, (n as f32 - 1.0).max(0.0));
    let low = at as usize;
    (low, (low + 1).min(n.saturating_sub(1)), at.fract())
}

/// What a texel of the picture is made of.
struct Texel {
    seen: f32,
    /// How much of the cells around it is blocked, and how much of the worst one.
    near: f32,
    level: f32,
    halo: f32,
    wide: f32,
    /// How much light falls on the dome there, and how much it shines at its rim.
    lit: f32,
    rim: f32,
}

impl Texel {
    /// Clear is blue and blocked is amber. A thin line in the colour of the ground parts
    /// them: the brightest blue and the amber have nearly the same light. What is blocked
    /// in part only is a paler amber, and never one with blue in it, which would be mud.
    fn colour(&self, day: bool, edge: f32) -> Color32 {
        let blocked = soft(SPOT - 0.04, SPOT + 0.04, self.near);
        // The words and the scale count a cell from the half on.
        let full = soft(0.20, 0.50, self.level);
        // Not around a cell that is blocked in part only: that would be a dark spot.
        let gap = self.seen
            * (1.0 - blocked)
            * soft(0.015, 0.07, self.near)
            * soft(0.05, 0.14, self.halo);
        let core = soft(0.30, 0.92, self.halo);
        let lit = self.lit;
        let (ink, share) = if day {
            let clear = mix([96.0, 140.0, 232.0], [206.0, 226.0, 255.0], lit);
            let ink = mix([196.0, 212.0, 246.0], clear, 0.96 * self.seen);
            let share = mix([0.22 + 0.5 * self.rim], [0.97], 0.96 * self.seen)[0];
            let border = 0.35 * self.seen * (1.0 - soft(0.6, 0.92, self.wide));
            let ink = mix(ink, [60.0, 110.0, 220.0], border);
            let glow = (1.1 * self.halo).min(0.5) * self.seen;
            let ink = mix(ink, [255.0, 206.0, 140.0], glow);
            let ink = mix(ink, [255.0, 252.0, 244.0], 0.85 * gap);
            let brown = mix([188.0, 98.0, 0.0], [166.0, 80.0, 0.0], core);
            let brown = mix([226.0, 168.0, 98.0], brown, full);
            (mix(ink, brown, blocked), share)
        } else {
            let clear = if lit < 0.5 {
                mix([9.0, 24.0, 84.0], [40.0, 94.0, 208.0], lit * 2.0)
            } else {
                mix([40.0, 94.0, 208.0], [124.0, 184.0, 250.0], lit * 2.0 - 1.0)
            };
            let ink = mix([52.0, 84.0, 170.0], clear, 0.95 * self.seen);
            let share = mix([0.07 + 0.55 * self.rim], [0.90], 0.95 * self.seen)[0];
            let border = 0.55 * self.seen * (1.0 - soft(0.6, 0.95, self.wide));
            let ink = mix(ink, [150.0, 200.0, 255.0], border);
            let glow = (1.25 * self.halo).min(0.75);
            let ink = mix(ink, [255.0, 116.0, 30.0], glow);
            let share = (share + 0.5 * glow).min(1.0);
            let ink = mix(ink, [5.0, 12.0, 40.0], 0.80 * gap);
            let shade = 0.90 + 0.18 * lit;
            let [green, blue] = mix([210.0, 104.0], [150.0, 26.0], core);
            let amber = [255.0, (green * shade).min(255.0), blue * shade];
            let amber = mix([255.0, 224.0, 160.0], amber, full);
            (mix(ink, amber, blocked), share)
        };
        let share = mix([share], [1.0], blocked)[0] * edge;
        let [r, g, b] = ink.map(|v| (v * share).round() as u8);
        let whole = (share * 255.0).round() as u8;
        Color32::from_rgba_premultiplied(r.min(whole), g.min(whole), b.min(whole), whole)
    }
}

/// How much is blocked in each direction, see [`Seen::parts`].
fn blocked_parts(map: &StarlinkMap) -> Vec<f32> {
    let (cy, cx) = (half(usize::from(map.rows)), half(usize::from(map.cols)));
    let edge = edge_of(map);
    let mut parts = vec![0.0_f32; PARTS];
    for row in 0..map.rows {
        for col in 0..map.cols {
            let Some(clear) = map.clear(row, col).filter(|clear| *clear < 0.5) else {
                continue;
            };
            let (top, side) = (cy - f32::from(row), f32::from(col) - cx);
            if top.hypot(side) / cy.max(1.0) * edge > INSIDE_DEG {
                let turn = side.atan2(top).rem_euclid(std::f32::consts::TAU);
                let part = (turn / std::f32::consts::TAU * PARTS as f32) as usize;
                parts[part % PARTS] += 1.0 - clear;
            }
        }
    }
    for part in &mut parts {
        *part = (*part / FULL).min(1.0);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast;

    const SIDE: u16 = 123;

    /// A map with everything seen up to 65 degrees, blocked where `blocked` says so for an
    /// azimuth and the way from straight up.
    fn map(frame: SkyFrame, blocked: impl Fn(f32, f32) -> bool) -> StarlinkMap {
        let middle = f32::from(SIDE - 1) / 2.0;
        let cells = (0..SIDE).flat_map(|row| (0..SIDE).map(move |col| (row, col)));
        let cells = cells.map(|(row, col)| {
            let (north, east) = (middle - f32::from(row), f32::from(col) - middle);
            let from_top = north.hypot(east) / middle * EDGE_DEG;
            let azimuth = east.atan2(north).to_degrees().rem_euclid(360.0);
            match from_top {
                far if far > 65.0 => 0,
                _ if blocked(azimuth, from_top) => 1,
                _ => StarlinkMap::CLEAR,
            }
        });
        StarlinkMap {
            frame,
            rows: SIDE,
            cols: SIDE,
            edge_deg: Some(EDGE_DEG),
            cells: cells.collect(),
        }
    }

    #[test]
    fn a_direction_is_named_only_when_it_is_known() {
        let near = |to: f32| {
            move |azimuth: f32, far: f32| {
                let off = (azimuth - to + 180.0).rem_euclid(360.0) - 180.0;
                off.abs() < 15.0 && far > 40.0
            }
        };
        let north =
            |blocked: &dyn Fn(f32, f32) -> bool| blocked_towards(&map(SkyFrame::North, blocked));
        for (n, name) in TOWARDS.iter().enumerate() {
            let words = north(&near(n as f32 * 45.0));
            assert_eq!(words, format!("To the {name}"));
        }
        // Two of them, the larger one first.
        let two = |azimuth: f32, far: f32| {
            near(180.0)(azimuth, far) && far > 47.0 || near(315.0)(azimuth, far)
        };
        assert_eq!(north(&two), "To the northwest and south");
        assert_eq!(north(&|_, far| far > 50.0), "In several directions");
        assert_eq!(north(&|_, far| far < 7.0), "Right above the dish");
        assert_eq!(north(&|_, _| false), "");
        assert_eq!(
            north(&|azimuth, far| azimuth < 1.5 && far > 60.0),
            "",
            "a speck"
        );
        // The map lies otherwise, or nobody knows how.
        for frame in [SkyFrame::Dish, SkyFrame::Unknown] {
            assert_eq!(blocked_towards(&map(frame, near(90.0))), "");
        }
    }

    #[test]
    fn the_verdict_goes_with_what_is_known() {
        let ctx = Context::default();
        let mut sky = Sky::default();
        let mut status = StarlinkStatus::default();
        let said = |sky: &Sky, status: &StarlinkStatus| {
            let said = sky.verdict(status);
            let share = said.share.map_or(String::new(), |share| share + " ");
            format!("{share}{}. {}", said.title, said.place)
        };
        assert_eq!(said(&sky, &status), "Sky view. No map yet");
        status.obstructed = Some(false);
        status.obstructed_pct = Some(0.0);
        assert_eq!(said(&sky, &status), "Sky view. No map yet");
        status.watched_s = Some(600);
        assert_eq!(said(&sky, &status), "Clear view. No map yet");

        sky.follow(&ctx, &map(SkyFrame::North, |_, _| false), false, true);
        assert_eq!(said(&sky, &status), "Clear view. Nothing in the way");
        status.obstructed_pct = Some(0.2);
        assert_eq!(said(&sky, &status), "Almost clear. By something small");

        let west = |azimuth: f32, far: f32| (250.0..290.0).contains(&azimuth) && far > 50.0;
        sky.follow(&ctx, &map(SkyFrame::North, west), false, true);
        status.obstructed_pct = Some(4.23);
        assert_eq!(said(&sky, &status), "4.2% blocked. To the west");
        status.obstructed = Some(true);
        assert_eq!(said(&sky, &status), "4.2% blocked now. To the west");
        sky.follow(&ctx, &map(SkyFrame::Dish, west), false, true);
        assert_eq!(
            said(&sky, &status),
            "4.2% blocked now. The map turns with the dish"
        );
        status.obstructed_pct = Some(0.2);
        assert_eq!(
            said(&sky, &status),
            "Blocked now. The map turns with the dish"
        );

        // Too little of the sky was seen to praise it, or to name a direction.
        let mut young = map(SkyFrame::North, west);
        young.cells[..usize::from(SIDE) * 60].fill(0);
        young.cells[usize::from(SIDE) * 75..].fill(0);
        sky.follow(&ctx, &young, false, true);
        (status.obstructed, status.obstructed_pct) = (Some(false), Some(0.0));
        assert_eq!(
            said(&sky, &status),
            "Clear so far. The map is still being made"
        );
        let nothing_yet = "Sky view. The map is still being made";
        status.obstructed_pct = None;
        assert_eq!(said(&sky, &status), nothing_yet);
        // Right after a start: a map in which nothing was seen, and a 0 without any worth.
        status.obstructed_pct = Some(0.0);
        young.cells.fill(0);
        sky.follow(&ctx, &young, false, true);
        assert_eq!(said(&sky, &status), nothing_yet);
        status.watched_s = Some(0);
        assert_eq!(said(&sky, &status), nothing_yet);
    }

    #[test]
    fn the_picture_shows_the_map_and_is_made_once() {
        let ctx = Context::default();
        let mut one = map(SkyFrame::North, |_, _| false);
        // One blocked cell in the northwest.
        let (row, col) = (40, 50);
        one.cells[row * usize::from(SIDE) + col] = 1;
        for day in [false, true] {
            let image = Seen::of(&one).picture(day);
            assert_eq!(image.resolution(), [usize::from(SIDE) * FINE; 2]);
            let at = |row: usize, col: usize| {
                let middle = FINE / 2;
                image.pixels()[(row * FINE + middle) * image.width() + col * FINE + middle]
            };
            let is_amber = |ink: Color32| ink.r() > 150 && ink.b() < 130;
            assert!(
                is_amber(at(row, col)),
                "a thin mast is not lost: {:?}",
                at(row, col)
            );
            assert_eq!(at(row, col).a(), 255);
            let beside = at(row + 5, col);
            assert!(!is_amber(beside) && beside.b() > beside.r(), "{beside:?}");
            assert!(at(61, 61).a() > 200, "seen: {:?}", at(61, 61));
            assert_eq!(at(3, 3).a(), 0, "outside of the round map");
        }

        let mut sky = Sky::default();
        for _ in 0..5 {
            sky.follow(&ctx, &one, false, true);
        }
        assert_eq!(sky.made, 1);
        one.cells[0] = 1;
        sky.follow(&ctx, &one, false, true);
        assert_eq!(sky.made, 2);
        // One that cannot be made is not tried again until there is another map.
        let ctx = &ctx;
        one.cells[1] = 1;
        sky.follow(ctx, &one, false, false);
        sky.give_up((sky.number, false), "a test");
        for _ in 0..3 {
            sky.follow(ctx, &one, false, false);
            assert!(sky.making.is_none() && sky.picture().is_some());
        }
        one.cells[2] = 1;
        sky.follow(ctx, &one, false, true);
        assert_eq!(sky.made, 3);
        // A map with another number of cells than it says is none.
        one.rows += 1;
        sky.follow(ctx, &one, false, true);
        assert!(sky.picture().is_none() && sky.made == 3);
    }

    /// The words may not say that nothing is in the way beside a picture with amber in it.
    #[test]
    fn small_spots_and_thin_things_have_their_words() {
        let ctx = Context::default();
        let status = StarlinkStatus {
            obstructed: Some(false),
            obstructed_pct: Some(0.0),
            watched_s: Some(600),
            ..StarlinkStatus::default()
        };
        let clear = map(SkyFrame::North, |_, _| false);
        let place = |cells: &[(usize, usize)], level: u8| {
            let mut map = clear.clone();
            for (row, col) in cells {
                map.cells[row * usize::from(SIDE) + col] = level;
            }
            let mut sky = Sky::default();
            sky.follow(&ctx, &map, false, true);
            let is_amber = |ink: &Color32| ink.r() > 200 && ink.b() < 190;
            let amber = Seen::of(&map).picture(false);
            let amber = amber.pixels().iter().any(is_amber);
            (sky.verdict(&status).place, amber)
        };
        assert_eq!(place(&[], 1), ("Nothing in the way".to_owned(), false));
        let spots = ("Only a few small spots".to_owned(), true);
        assert_eq!(place(&[(40, 50)], 1), spots);
        assert_eq!(place(&[(40, 50), (70, 44)], 1), spots);
        // Hardly blocked at all: no spot, and no word.
        let nothing = ("Nothing in the way".to_owned(), false);
        assert_eq!(place(&[(40, 50)], StarlinkMap::CLEAR - 2), nothing);
        let area: Vec<_> = (30..45)
            .flat_map(|row| (40..55).map(move |col| (row, col)))
            .collect();
        let part = StarlinkMap::level(0.7);
        let thin = ("Partly blocked in places".to_owned(), true);
        assert_eq!(place(&area, part), thin);
    }

    /// The words and the scale count a cell from the half on: what is blocked in part only
    /// may not look like a wall.
    #[test]
    fn what_is_blocked_in_part_is_paler() {
        let side = usize::from(SIDE);
        let clear = map(SkyFrame::North, |_, _| false);
        let middle = |level: u8, wide: usize, day: bool| {
            let mut map = clear.clone();
            for row in 40 - wide..=40 + wide {
                for col in 50 - wide..=50 + wide {
                    map.cells[row * side + col] = level;
                }
            }
            let image = Seen::of(&map).picture(day);
            image.pixels()[(40 * FINE + FINE / 2) * image.width() + 50 * FINE + FINE / 2]
        };
        // How far a colour is from a grey, as a share of its light.
        let strength = |ink: Color32| 1.0 - f32::from(ink.b()) / f32::from(ink.r());
        for day in [false, true] {
            let (part, whole) = (middle(StarlinkMap::level(0.7), 8, day), middle(1, 8, day));
            let (pale, full) = (strength(part), strength(whole));
            assert!(pale > 0.25, "{day}: amber, not mud: {part:?}");
            assert!(full - pale > 0.3, "{day}: {part:?} {whole:?}");
            let alone = strength(middle(1, 0, day));
            assert!(alone > pale + 0.1, "{day}: one full cell: {alone} {pale}");
        }
    }

    /// In the car the picture is worked out beside the drawing.
    #[test]
    fn the_picture_before_stays_until_the_next_is_ready() {
        let ctx = Context::default();
        let mut one = map(SkyFrame::North, |_, _| false);
        let mut sky = Sky::default();
        let wait = |sky: &mut Sky, one: &StarlinkMap, day: bool, made: usize| {
            for _ in 0..2000 {
                sky.follow(&ctx, one, day, false);
                if sky.made == made {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("no picture");
        };
        sky.follow(&ctx, &one, false, false);
        assert!(
            sky.picture().is_none() && sky.is_north(),
            "the words do not wait"
        );
        wait(&mut sky, &one, false, 1);
        one.cells[0] = 1;
        sky.follow(&ctx, &one, false, false);
        assert_eq!(sky.picture().map(|picture| picture.of), Some((1, false)));
        wait(&mut sky, &one, false, 2);
        let picture = sky.picture().expect("the second");
        assert!(picture.of == (2, false) && picture.before.is_some());
        // By day it is another one, which does not dissolve.
        wait(&mut sky, &one, true, 3);
        let picture = sky.picture().expect("the third");
        assert!(picture.of == (2, true) && picture.before.is_none());
        // Without a map nothing of the last one is left.
        sky.follow(&ctx, &StarlinkMap::default(), true, false);
        assert!(sky.picture().is_none() && !sky.is_north());
    }

    #[test]
    fn the_scale_tells_where_something_is_blocked() {
        let west = |azimuth: f32, far: f32| (250.0..290.0).contains(&azimuth) && far > 50.0;
        let parts = blocked_parts(&map(SkyFrame::North, west));
        assert_eq!(parts.len(), PARTS);
        for (n, share) in parts.iter().enumerate() {
            let deg = (n as f32 + 0.5) * 360.0 / PARTS as f32;
            if (252.0..288.0).contains(&deg) {
                assert_eq!(*share, 1.0, "{deg}");
            } else if !(247.0..293.0).contains(&deg) {
                assert_eq!(*share, 0.0, "{deg}");
            }
        }
        // What is above the dish has no direction.
        let above = blocked_parts(&map(SkyFrame::North, |_, far| far < 11.0));
        assert!(above.iter().all(|share| *share == 0.0));
    }

    /// Young maps are thin tracks, which have to be seen from end to end.
    #[test]
    fn a_first_track_is_not_dashed() {
        let mut young = map(SkyFrame::North, |_, _| false);
        young.cells.fill(0);
        let side = usize::from(SIDE);
        for n in 0..40 {
            young.cells[(30 + n) * side + 40 + n / 2] = StarlinkMap::CLEAR;
        }
        assert!(is_young(&young));
        let seen = Seen::of(&young);
        for n in 2..38 {
            let share = seen.seen[(30 + n) * side + 40 + n / 2];
            assert!(soft(0.42, 0.60, share) > 0.9, "{n}: {share}");
        }
    }

    #[test]
    fn what_is_blocked_stands_out_by_day_and_by_night() {
        // In the middle of something blocked, beside it, and far from it. The line
        // between them parts the amber from a blue of nearly the same light.
        let texel = |near: f32, halo: f32, lit: f32| Texel {
            seen: 1.0,
            near,
            level: near,
            halo,
            wide: 1.0,
            lit,
            rim: 0.0,
        };
        for (day, on_gap, on_clear) in [(false, 6.0, 1.2), (true, 3.5, 1.8)] {
            for lit in [0.1, 0.5, 0.9] {
                let ink = |near, halo| texel(near, halo, lit).colour(day, 1.0).to_opaque();
                let (blocked, gap, clear) = (ink(1.0, 1.0), ink(0.08, 0.2), ink(0.0, 0.0));
                let beside = contrast(blocked, gap);
                assert!(beside >= on_gap, "{day} {lit}: beside the gap {beside}");
                let far = contrast(blocked, clear);
                assert!(far >= on_clear, "{day} {lit}: on clear {far}");
            }
        }
    }

    #[test]
    fn a_share_is_short_and_never_a_blocked_zero() {
        let said = [0.04, 0.3, 0.5, 1.84, 9.96, 27.4, 140.0].map(percent);
        assert_eq!(said, ["0%", "0.3%", "0.5%", "1.8%", "10%", "27%", "100%"]);
        let points = [0.0, 22.0, 23.0, 91.0, 338.0, 359.0, -45.0].map(compass_point);
        assert_eq!(points, ["N", "N", "NE", "E", "N", "N", "NW"]);
    }
}
