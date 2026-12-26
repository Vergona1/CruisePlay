//! The map of the sky on the Starlink page: a round picture of what the dish saw, and
//! what it means in words.
//!
//! The picture is worked out once for each map, as two masks that are dyed when they are
//! drawn. So neither a new number nor day and night cost anything.

use egui::{
    Align2, Color32, ColorImage, Context, Rect, Stroke, TextureHandle, TextureOptions, pos2, vec2,
};

use carlink_core::{SkyFrame, StarlinkMap, StarlinkStatus};

use crate::screen::grid::{Pen, around};
use crate::sizes::BODY;
use crate::theme::{Palette, luminance};

/// Texels of the picture for each cell of the map.
const FINE: usize = 3;
/// The angle at the edge when the dish does not tell it.
const EDGE_DEG: f32 = 80.0;
/// The rings on the map: so many degrees away from straight up.
const RINGS: [f32; 2] = [30.0, 60.0];
/// Where the letters of the compass stand, as a share of the way to the edge. The dish
/// never looks that low, so nothing is behind them.
const LETTERS: f32 = 0.905;
/// Fewer cells than one in so many: the map is still being made. A map that is ready has
/// about one in three.
const YOUNG: usize = 5;
/// With fewer blocked cells no direction is named.
const FEW: usize = 10;
/// This near to straight up a thing has no direction.
const ABOVE_DEG: f32 = 8.0;
/// The part of all that is blocked which one direction needs to be named.
const NAMED: f32 = 0.25;

/// How much paler the clear sky is at the horizon than straight up.
const LOW: f32 = 0.45;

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
    pub title: String,
    pub place: String,
}

/// The picture of the last map, and what follows from it.
#[derive(Default)]
pub(super) struct Sky {
    map: StarlinkMap,
    /// What was seen, and what of it is blocked.
    masks: Option<[TextureHandle; 2]>,
    young: bool,
    /// The dish has not looked anywhere yet.
    empty: bool,
    blocked: String,
    /// How often a picture was made.
    #[cfg(test)]
    pub made: usize,
}

impl std::fmt::Debug for Sky {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The map itself says something about the place of a dish.
        f.debug_struct("Sky").finish_non_exhaustive()
    }
}

impl Sky {
    /// Takes over a map, if it is another one than before.
    pub(super) fn follow(&mut self, ctx: &Context, map: &StarlinkMap) {
        if self.map == *map {
            return;
        }
        self.map = map.clone();
        self.masks = None;
        (self.young, self.empty, self.blocked) = (false, false, String::new());
        if !map.is_known() {
            return;
        }
        self.masks = Some(
            masks(map).map(|image| ctx.load_texture("starlink sky", image, TextureOptions::LINEAR)),
        );
        self.young = is_young(map);
        self.empty = map.cells.iter().all(|cell| *cell == 0);
        self.blocked = blocked_towards(map);
        #[cfg(test)]
        {
            self.made += 1;
        }
    }

    pub(super) fn verdict(&self, status: &StarlinkStatus) -> Verdict {
        let known = self.masks.is_some();
        let share = share_told(status, status.obstructed_pct);
        let now = status.obstructed == Some(true);
        // Nobody has looked yet: that is no reason to praise it.
        let unseen = self.empty || share.is_none() && (self.young || !known);
        let title = match share {
            Some(share) if now && share >= 0.5 => format!("Blocked now, {}", percent(share)),
            _ if now => "Blocked now".to_owned(),
            Some(share) if share >= 0.5 => format!("{} blocked", percent(share)),
            _ if unseen => "Sky view".to_owned(),
            _ if self.young => "Clear so far".to_owned(),
            Some(share) if share > 0.05 => "Almost clear".to_owned(),
            Some(_) => "Clear view".to_owned(),
            None if status.obstructed.is_some() => "Clear now".to_owned(),
            None => "Sky view".to_owned(),
        };
        let some = share.is_some_and(|share| share > 0.05) || now;
        let place = if !known {
            "No map yet"
        } else if self.young {
            "The map is still being made"
        } else if some && !self.blocked.is_empty() {
            &self.blocked
        } else if self.map.frame == SkyFrame::Dish {
            "The map turns with the dish"
        } else if some {
            "By something small"
        } else {
            "Nothing in the way"
        };
        Verdict {
            title,
            place: place.to_owned(),
        }
    }

    /// Draws the map in the circle around `cx`, `cy`.
    pub(super) fn draw(&self, pen: &Pen<'_>, cx: f32, cy: f32, across: f32, seen: &SkyInk) {
        let p = &pen.p;
        let radius = across / 2.0;
        let place = around(cx, cy, across, across);
        pen.painter
            .circle_filled(pen.g.at(cx, cy), pen.g.px(radius), seen.ground);
        if let Some(masks) = &self.masks {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            for (mask, ink) in masks.iter().zip([seen.clear, seen.blocked]) {
                pen.painter.image(mask.id(), pen.g.rect(place), uv, ink);
            }
        }
        let c = pen.g.at(cx, cy);
        let line = Stroke::new(1.0, p.text.gamma_multiply(0.22));
        let edge = self.map.edge_deg.filter(|deg| *deg > 1.0);
        let edge = edge.unwrap_or(EDGE_DEG);
        for deg in RINGS.into_iter().filter(|deg| *deg < edge) {
            let r = pen.g.px(radius * deg / edge);
            pen.painter.circle_stroke(c, r, line);
        }
        let low = pen.g.px(radius * (RINGS[1] / edge).min(1.0));
        for way in [vec2(low, 0.0), vec2(0.0, low)] {
            pen.painter.line_segment([c - way, c + way], line);
        }
        pen.painter
            .circle_stroke(c, pen.g.px(radius), Stroke::new(1.0, p.edge));
        if self.map.frame == SkyFrame::North && self.masks.is_some() {
            letters(pen, cx, cy, radius * LETTERS, p.text_dim);
        }
    }

    /// Marks where the dish looks to. Only on a map that lies as the compass does.
    pub(super) fn mark_aim(
        &self,
        pen: &Pen<'_>,
        cx: f32,
        cy: f32,
        across: f32,
        status: &StarlinkStatus,
    ) -> bool {
        let (Some(azimuth), Some(elevation)) = (status.aim.azimuth, status.aim.elevation) else {
            return false;
        };
        let edge = self.map.edge_deg.unwrap_or(EDGE_DEG).max(1.0);
        let away = (90.0 - elevation) / edge;
        if self.map.frame != SkyFrame::North || !(0.0..=1.0).contains(&away) {
            return false;
        }
        let (sin, cos) = azimuth.to_radians().sin_cos();
        let away = away * across / 2.0;
        aim_sign(pen, cx + sin * away, cy - cos * away);
        true
    }
}

/// The small sign for the direction of the dish.
pub(super) fn aim_sign(pen: &Pen<'_>, cx: f32, cy: f32) {
    let at = pen.g.at(cx, cy);
    let dark = Color32::from_black_alpha(150);
    pen.painter.circle_filled(at, pen.g.px(14.0), dark);
    let line = Stroke::new(pen.g.px(3.5).max(1.5), Color32::WHITE);
    pen.painter.circle_stroke(at, pen.g.px(10.0), line);
}

/// N, E, S and W at `radius` around a place.
pub(super) fn letters(pen: &Pen<'_>, cx: f32, cy: f32, radius: f32, ink: Color32) {
    for (letter, x, y) in [
        ("N", 0.0, -1.0),
        ("E", 1.0, 0.0),
        ("S", 0.0, 1.0),
        ("W", -1.0, 0.0),
    ] {
        let (x, y) = (cx + x * radius, cy + y * radius);
        pen.text(x, y, Align2::CENTER_CENTER, letter, BODY, ink, 60.0);
    }
}

/// The colours of the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SkyInk {
    pub ground: Color32,
    pub clear: Color32,
    pub blocked: Color32,
}

impl SkyInk {
    pub(super) fn of(p: &Palette) -> Self {
        // By day the clear sky is paler: the dark brown of a warning has to stand out.
        let share = 0.4 - 0.32 * luminance(p.background) as f32;
        Self {
            ground: p.background,
            clear: p.curves[1].lerp_to_gamma(p.accent, share),
            blocked: p.warning,
        }
    }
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
    let edge = map.edge_deg.unwrap_or(EDGE_DEG);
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
fn soft(from: f32, to: f32, v: f32) -> f32 {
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

/// What was seen, and what of it is blocked, as white pictures with a soft edge. The cells
/// run into each other: one alone is a round spot and no box. What was seen gets a little
/// darker towards the horizon.
fn masks(map: &StarlinkMap) -> [ColorImage; 2] {
    let (rows, cols) = (usize::from(map.rows), usize::from(map.cols));
    let most = f32::from(StarlinkMap::CLEAR - 1);
    let level = |cell: &u8| cell.min(&StarlinkMap::CLEAR).checked_sub(1);
    let seen = |cell| f32::from(u8::from(level(cell).is_some()));
    let blocked = |cell| level(cell).map_or(0.0, |level| 1.0 - f32::from(level) / most);
    let seen: Vec<f32> = map.cells.iter().map(seen).collect();
    let blocked: Vec<f32> = map.cells.iter().map(blocked).collect();
    // What is in the way may be thin, and has to stay.
    let seen = blend(&seen, rows, cols, 1.6);
    let blocked = blend(&blocked, rows, cols, 5.0);

    let size = [cols * FINE, rows * FINE];
    let mut images = [0, 1].map(|_| Vec::with_capacity(size[0] * size[1]));
    // The two cells beside a texel, and how far it is from the first to the second.
    let between = |at: usize, n: usize| {
        let at = ((at as f32 + 0.5) / FINE as f32 - 0.5).clamp(0.0, n as f32 - 1.0);
        let low = at as usize;
        (low, (low + 1).min(n - 1), at.fract())
    };
    let across: Vec<_> = (0..size[0]).map(|x| between(x, cols)).collect();
    let white = |share: f32| Color32::from_white_alpha((share * 255.0).round() as u8);
    let middle = |at: usize, n: usize| (at as f32 + 0.5) / n as f32 * 2.0 - 1.0;
    for y in 0..size[1] {
        let (top, foot, down) = between(y, rows);
        for (x, &(left, right, along)) in across.iter().enumerate() {
            let at = |cells: &[f32]| {
                let row = |row: usize| {
                    cells[row * cols + left] * (1.0 - along) + cells[row * cols + right] * along
                };
                row(top) * (1.0 - down) + row(foot) * down
            };
            let far = middle(x, size[0]).hypot(middle(y, size[1])).min(1.0);
            images[0].push(white(soft(0.3, 0.7, at(&seen)) * (1.0 - LOW * far * far)));
            images[1].push(white(soft(0.08, 0.5, at(&blocked))));
        }
    }
    images.map(|pixels| ColorImage::new(size, pixels))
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
            format!("{}. {}", said.title, said.place)
        };
        assert_eq!(said(&sky, &status), "Sky view. No map yet");
        status.obstructed = Some(false);
        status.obstructed_pct = Some(0.0);
        assert_eq!(said(&sky, &status), "Sky view. No map yet");
        status.watched_s = Some(600);
        assert_eq!(said(&sky, &status), "Clear view. No map yet");

        sky.follow(&ctx, &map(SkyFrame::North, |_, _| false));
        assert_eq!(said(&sky, &status), "Clear view. Nothing in the way");
        status.obstructed_pct = Some(0.2);
        assert_eq!(said(&sky, &status), "Almost clear. By something small");

        let west = |azimuth: f32, far: f32| (250.0..290.0).contains(&azimuth) && far > 50.0;
        sky.follow(&ctx, &map(SkyFrame::North, west));
        status.obstructed_pct = Some(4.23);
        assert_eq!(said(&sky, &status), "4.2% blocked. To the west");
        status.obstructed = Some(true);
        assert_eq!(said(&sky, &status), "Blocked now, 4.2%. To the west");
        sky.follow(&ctx, &map(SkyFrame::Dish, west));
        assert_eq!(
            said(&sky, &status),
            "Blocked now, 4.2%. The map turns with the dish"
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
        sky.follow(&ctx, &young);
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
        sky.follow(&ctx, &young);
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
        let [seen, blocked] = masks(&one);
        let at = |image: &ColorImage, row: usize, col: usize| {
            let middle = FINE / 2;
            let y = row * FINE + middle;
            image.pixels()[y * image.width() + col * FINE + middle].a()
        };
        assert_eq!(seen.resolution(), [usize::from(SIDE) * FINE; 2]);
        assert!(at(&blocked, row, col) > 200, "a thin mast is not lost");
        assert_eq!(at(&blocked, row + 4, col), 0);
        assert!(at(&seen, 61, 61) > 250 && at(&seen, 61, 20) > 130);
        assert_eq!((at(&seen, 0, 61), at(&seen, 5, 5)), (0, 0));

        let mut sky = Sky::default();
        for _ in 0..5 {
            sky.follow(&ctx, &one);
        }
        assert_eq!(sky.made, 1);
        one.cells[0] = 1;
        sky.follow(&ctx, &one);
        assert_eq!(sky.made, 2);
        // A map with another number of cells than it says is none.
        one.rows += 1;
        sky.follow(&ctx, &one);
        assert!(sky.masks.is_none() && sky.made == 2);
    }

    #[test]
    fn what_is_blocked_stands_out_by_day_and_by_night() {
        for p in [Palette::DARK, Palette::LIGHT] {
            let ink = SkyInk::of(&p);
            let clear = contrast(ink.blocked, ink.clear);
            assert!(clear >= 2.5, "blocked on clear: {clear}");
            let ground = contrast(ink.blocked, ink.ground);
            assert!(ground >= 3.0, "blocked on the ground: {ground}");
            let seen = contrast(ink.clear, ink.ground);
            assert!(seen >= 1.7, "clear on the ground: {seen}");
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
