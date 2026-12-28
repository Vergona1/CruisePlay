//! What the pages of Starlink and of the pedal draw with: their own ground, colours and letters, and forms that
//! are worked out once and kept.
//!
//! They look like the screen of a control room: thin numbers, scales and light on a
//! black ground, without cards. Places are design pixels as everywhere, and `y` of a text
//! is the line that its letters stand on.

use std::sync::Arc;

use egui::epaint::{Mesh, TessellationOptions, Tessellator};
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2,
    vec2,
};

use crate::screen::grid::{Grid, Pen};
use crate::sizes::{BODY, CONTROL, MIN_TEXT, TITLE};
use crate::theme::Palette;
use crate::ui::widgets;

type Rgb = [u8; 3];

/// Night on this page. What is not named here is as everywhere.
pub(super) const NIGHT: Palette = Palette {
    background: Color32::from_rgb(0x04, 0x05, 0x0A),
    surface: Color32::from_rgb(0x12, 0x15, 0x1F),
    key: Color32::from_rgb(0x12, 0x15, 0x1F),
    raised: Color32::from_rgb(0x12, 0x15, 0x1F),
    surface_hi: Color32::from_rgb(0x34, 0x3A, 0x4C),
    text_dim: Color32::from_rgb(0xAE, 0xB5, 0xC6),
    warning: Color32::from_rgb(0xFF, 0xB0, 0x2E),
    ..Palette::DARK
};
/// Day.
pub(super) const DAY: Palette = Palette {
    background: Color32::from_rgb(0xEC, 0xEE, 0xF3),
    surface_hi: Color32::from_rgb(0xD6, 0xD9, 0xE2),
    text_dim: Color32::from_rgb(0x4B, 0x51, 0x62),
    warning: Color32::from_rgb(0xB0, 0x5A, 0x00),
    ..Palette::LIGHT
};
/// The ground at its top and at its foot, by night and by day.
pub(super) const GROUND: [[Color32; 2]; 2] = [
    [NIGHT.background; 2],
    [
        Color32::from_rgb(0xF4, 0xF5, 0xF9),
        Color32::from_rgb(0xE3, 0xE6, 0xEE),
    ],
];
/// Behind the words of the warnings, by night and by day.
pub(super) const ALARM: [Color32; 2] = [
    Color32::from_rgb(0x1D, 0x15, 0x08),
    Color32::from_rgb(0xFF, 0xF3, 0xDC),
];

/// Hairlines and scales, by night and by day.
const FAINT: [Rgb; 2] = [[190, 208, 255], [20, 28, 50]];
/// The colour of data.
const ICE: [Rgb; 2] = [[156, 196, 255], [30, 88, 214]];
/// What is blocked or lost.
const AMBER: [Rgb; 2] = [[255, 176, 46], [176, 90, 0]];
/// All is well.
const WELL: [Rgb; 2] = [[52, 199, 89], [24, 112, 52]];
/// The light of an instrument on the ground.
pub(super) const HAZE: Rgb = [62, 108, 230];
/// The light around something blocked.
pub(super) const EMBER: Rgb = [255, 130, 20];
/// The light around something white.
pub(super) const SHINE: Rgb = [190, 215, 255];

/// How far the colours are on the way from night to day.
fn day_share(p: &Palette) -> f32 {
    let at = |p: &Palette| f32::from(p.background.r());
    let (night, day) = (at(&Palette::DARK), at(&Palette::LIGHT));
    ((at(p) - night) / (day - night)).clamp(0.0, 1.0)
}

/// The colours of the page for those of the other pages.
pub(super) fn palette(p: &Palette) -> Palette {
    NIGHT.mix(&DAY, day_share(p))
}

/// The ground of the whole screen.
pub(super) fn ground(painter: &Painter, r: Rect, p: &Palette) {
    let share = day_share(p);
    let [top, foot] = [0, 1].map(|n| GROUND[0][n].lerp_to_gamma(GROUND[1][n], share));
    if top == foot {
        painter.rect_filled(r, 0.0, top);
    } else {
        let mut mesh = Mesh::default();
        quad(&mut mesh, r, [top, top, foot, foot]);
        painter.add(Shape::mesh(mesh));
    }
}

/// Two triangles with a colour in each corner: the upper two, then the lower two.
fn quad(mesh: &mut Mesh, r: Rect, inks: [Color32; 4]) {
    let first = mesh.vertices.len() as u32;
    let corners = [
        r.left_top(),
        r.right_top(),
        r.left_bottom(),
        r.right_bottom(),
    ];
    for (at, ink) in corners.into_iter().zip(inks) {
        mesh.colored_vertex(at, ink);
    }
    mesh.add_triangle(first, first + 1, first + 2);
    mesh.add_triangle(first + 1, first + 3, first + 2);
}

/// A part of a colour.
pub(super) fn part([r, g, b]: Rgb, share: f32) -> Color32 {
    Color32::from_rgb(r, g, b).gamma_multiply(share.clamp(0.0, 1.0))
}

/// The colours of lines, scales and data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ink {
    pub day: bool,
}

impl Ink {
    fn of(self, both: [Rgb; 2], share: f32) -> Color32 {
        part(both[usize::from(self.day)], share)
    }

    /// One of two colours, each with its share.
    pub(super) fn either(self, night: (Rgb, f32), day: (Rgb, f32)) -> Color32 {
        let (rgb, share) = if self.day { day } else { night };
        part(rgb, share)
    }

    pub(super) fn faint(self, share: f32) -> Color32 {
        self.of(FAINT, share)
    }

    pub(super) fn ice(self, share: f32) -> Color32 {
        self.of(ICE, share)
    }

    pub(super) fn amber(self, share: f32) -> Color32 {
        self.of(AMBER, share)
    }

    pub(super) fn well(self, share: f32) -> Color32 {
        self.of(WELL, share)
    }

    /// A needle or a mark: the brightest there is by night.
    pub(super) fn needle(self) -> Color32 {
        self.either(([255; 3], 1.0), (ICE[1], 1.0))
    }
}

/// How thick letters are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Weight {
    Light,
    Medium,
    Bold,
}

/// Letters of one kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Font {
    pub size: f32,
    weight: Weight,
    /// How much closer they stand than usual.
    close: f32,
}

const fn font(size: f32, weight: Weight, close: f32) -> Font {
    Font {
        size,
        weight,
        close,
    }
}

/// The number of a graph.
pub(super) const READING: Font = font(92.0, Weight::Light, 2.5);
/// The share of the sky that is blocked.
pub(super) const SHARE: Font = font(92.0, Weight::Light, 3.0);
/// The number in a round gauge.
pub(super) const GAUGE: Font = font(76.0, Weight::Light, 2.0);
/// The mode of the pedal, and the same on a wide screen.
pub(super) const MODE: Font = font(92.0, Weight::Light, 2.0);
pub(super) const MODE_WIDE: Font = font(120.0, Weight::Light, 3.0);
/// A direction or a height.
pub(super) const DEGREES: Font = font(58.0, Weight::Light, 1.5);
/// What the page has to say, in words.
pub(super) const SAYING: Font = font(60.0, Weight::Light, 1.0);
/// The same in the small picture.
pub(super) const SAYING_SMALL: Font = font(52.0, Weight::Light, 1.0);
/// The state, and the name of the page.
pub(super) const STATE: Font = font(TITLE, Weight::Bold, 0.5);
/// Beside a large number.
pub(super) const STRONG: Font = font(CONTROL, Weight::Bold, 0.0);
/// The name of a column.
pub(super) const HEAD: Font = font(BODY, Weight::Bold, 0.0);
/// All other words.
pub(super) const WORDS: Font = font(BODY, Weight::Medium, 0.0);
/// Words that have no room otherwise.
pub(super) const TIGHT: Font = font(MIN_TEXT, Weight::Medium, 0.0);

/// The middle of a line lies this far above the line that the letters stand on, as a
/// share of their size.
const RISE: f32 = 0.364;

/// Which part of the words is at the given place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Middle,
    Right,
}

/// The pen of this page.
pub(super) struct Page<'a> {
    pub pen: Pen<'a>,
    pub ink: Ink,
    /// The wide form, with four instruments in a row.
    pub wide: bool,
    /// Where the content ends at the right.
    pub end: f32,
}

impl<'a> Page<'a> {
    pub(super) fn new(mut pen: Pen<'a>, p: &Palette, wide: bool, end: f32) -> Self {
        pen.p = palette(p);
        let day = pen.p.text == DAY.text;
        Self {
            pen,
            ink: Ink { day },
            wide,
            end,
        }
    }

    fn font_id(&self, font: Font) -> FontId {
        let (painter, size) = (&self.pen.painter, self.pen.g.text(font.size));
        match font.weight {
            Weight::Light => widgets::light_font(painter, size),
            Weight::Medium => FontId::proportional(size),
            Weight::Bold => widgets::bold_font(painter, size),
        }
    }

    /// The words, set in one line.
    fn set(&self, words: &str, font: Font, ink: Color32) -> Arc<Galley> {
        let format = TextFormat {
            extra_letter_spacing: -self.pen.g.px(font.close),
            ..TextFormat::simple(self.font_id(font), ink)
        };
        let job = LayoutJob::simple_format(words.to_owned(), format);
        self.pen.painter.layout_job(job)
    }

    /// The width of a line in design pixels.
    pub(super) fn width(&self, words: &str, font: Font) -> f32 {
        self.set(words, font, Color32::PLACEHOLDER).size().x / self.pen.g.px(1.0)
    }

    /// The middle of a line whose letters stand on `y`.
    fn middle(&self, y: f32, font: Font) -> f32 {
        y - self.pen.g.text(font.size) / self.pen.g.px(1.0) * RISE
    }

    /// Writes a line, and returns its width.
    pub(super) fn put(
        &self,
        [x, y]: [f32; 2],
        side: Side,
        words: &str,
        font: Font,
        ink: Color32,
    ) -> f32 {
        if words.is_empty() {
            return 0.0;
        }
        let line = self.set(words, font, ink);
        let wide = line.size().x / self.pen.g.px(1.0);
        let left = match side {
            Side::Left => x,
            Side::Middle => x - wide / 2.0,
            Side::Right => x - wide,
        };
        let at = self.pen.g.at(left, self.middle(y, font)) - vec2(0.0, line.size().y / 2.0);
        self.pen.painter.galley(at, line, ink);
        wide
    }

    /// Writes a line of medium letters, cut where it would be wider than `room`.
    pub(super) fn cut(&self, [x, y]: [f32; 2], side: Side, words: &str, ink: Color32, room: f32) {
        let align = match side {
            Side::Left => Align2::LEFT_CENTER,
            Side::Middle => Align2::CENTER_CENTER,
            Side::Right => Align2::RIGHT_CENTER,
        };
        let cy = self.middle(y, WORDS);
        self.pen.text(x, cy, align, words, BODY, ink, room);
    }

    /// Writes a number with its figures in cells of one width, so that a new one does not
    /// shiver.
    pub(super) fn figures(
        &self,
        [x, y]: [f32; 2],
        side: Side,
        value: &str,
        font: Font,
        ink: Color32,
    ) {
        let align = match side {
            Side::Left => Align2::LEFT_CENTER,
            Side::Middle => Align2::CENTER_CENTER,
            Side::Right => Align2::RIGHT_CENTER,
        };
        let at = self.pen.g.at(x, self.middle(y, font));
        let close = self.pen.g.px(font.close);
        let id = self.font_id(font);
        widgets::figures_close(&self.pen.painter, at, align, value, &id, ink, close);
    }

    /// Writes an amount with its unit that ends at `right`, with its figures in cells of one
    /// width too.
    pub(super) fn amount(&self, right: f32, y: f32, words: &str, ink: Color32) {
        self.figures([right, y], Side::Right, words, WORDS, ink);
    }

    /// The width of such an amount.
    pub(super) fn amount_width(&self, words: &str) -> f32 {
        let (painter, font) = (&self.pen.painter, self.font_id(WORDS));
        widgets::figures_width(painter, words, &font) / self.pen.g.px(1.0)
    }

    /// The words on as many lines as they need. Two of them have a sentence each where that
    /// fits, and are as equal as can be otherwise.
    pub(super) fn lines(&self, words: &str, font: Font, room: f32) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for word in words.split(' ') {
            match lines.last_mut() {
                Some(line) if self.width(&format!("{line} {word}"), font) <= room => {
                    line.push(' ');
                    line.push_str(word);
                }
                _ => lines.push(word.to_owned()),
            }
        }
        if lines.len() != 2 {
            return lines;
        }
        let ends = words.match_indices(". ");
        let mut both = ends.map(|(at, _)| [words[..=at].to_owned(), words[at + 2..].to_owned()]);
        let fits = |both: &[String; 2]| both.iter().all(|line| self.width(line, font) <= room);
        both.find(fits)
            .unwrap_or_else(|| self.halves(words, font))
            .into()
    }

    /// The words on two lines that are as equal as can be; the second is empty when there
    /// is only one word.
    pub(super) fn halves(&self, words: &str, font: Font) -> [String; 2] {
        let all: Vec<&str> = words.split(' ').collect();
        let both = (1..all.len()).map(|n| [all[..n].join(" "), all[n..].join(" ")]);
        let widest = |both: &[String; 2]| {
            let [a, b] = both.each_ref().map(|line| self.width(line, font));
            a.max(b)
        };
        let best = both.min_by(|a, b| widest(a).total_cmp(&widest(b)));
        best.unwrap_or([words.to_owned(), String::new()])
    }

    /// Draws a form that was kept.
    pub(super) fn show(&self, form: &Arc<Mesh>) {
        self.pen.painter.add(Shape::Mesh(Arc::clone(form)));
    }

    /// Draws a small form that is made for this picture only.
    pub(super) fn draw(&self, make: impl FnOnce(&mut Form)) {
        let mut form = Form::new(self.pen.g);
        make(&mut form);
        self.show(&form.finish());
    }

    /// A thin line from side to side.
    pub(super) fn hairline(&self, left: f32, right: f32, y: f32) {
        let ink = self.ink.faint(0.22);
        self.draw(|form| form.hairline(left, right, y, ink));
    }

    /// The small sign that something leads on.
    pub(super) fn chevron(&self, x: f32, cy: f32) {
        let ink = self.pen.p.text_dim;
        self.draw(|form| {
            form.path(
                &[[x - 6.0, cy - 12.0], [x + 6.0, cy], [x - 6.0, cy + 12.0]],
                4.0,
                ink,
            );
        });
    }
}

/// Where the design is on the screen, and how large.
type Place = (Pos2, f32);

/// A form that was worked out, and what it depends on.
#[derive(Debug)]
pub(super) struct Kept<K> {
    last: Option<(Place, K, Arc<Mesh>)>,
    /// How often it was worked out.
    #[cfg(test)]
    pub made: usize,
}

impl<K> Default for Kept<K> {
    fn default() -> Self {
        Self {
            last: None,
            #[cfg(test)]
            made: 0,
        }
    }
}

impl<K> Kept<K> {
    /// Drops the form.
    pub(super) fn forget(&mut self) {
        self.last = None;
    }
}

impl<K: PartialEq> Kept<K> {
    /// The form for `key`, worked out only when it is another one than before.
    pub(super) fn get(&mut self, g: Grid, key: K, make: impl FnOnce(&mut Form)) -> Arc<Mesh> {
        let place = (g.at(0.0, 0.0), g.px(1.0));
        if let Some((there, last, form)) = &self.last
            && *there == place
            && *last == key
        {
            return Arc::clone(form);
        }
        let mut form = Form::new(g);
        make(&mut form);
        let form = form.finish();
        self.last = Some((place, key, Arc::clone(&form)));
        #[cfg(test)]
        {
            self.made += 1;
        }
        form
    }
}

/// Lines and areas that become one mesh: drawn again it costs next to nothing.
pub(super) struct Form {
    g: Grid,
    mesh: Mesh,
    lines: Tessellator,
}

/// From up, clockwise: the place at `deg` on a circle.
pub(super) fn on_circle([cx, cy]: [f32; 2], radius: f32, deg: f32) -> [f32; 2] {
    let (sin, cos) = deg.to_radians().sin_cos();
    [cx + sin * radius, cy - cos * radius]
}

/// The light of [`Form::glow`] at a share of the way from its middle.
fn falloff(share: f32) -> f32 {
    (1.0 - share).powi(2)
}

impl Form {
    pub(super) fn new(g: Grid) -> Self {
        // One point is one pixel, and there is no text here.
        let lines = Tessellator::new(1.0, TessellationOptions::default(), [1, 1], Vec::new());
        Self {
            g,
            mesh: Mesh::default(),
            lines,
        }
    }

    pub(super) fn finish(self) -> Arc<Mesh> {
        Arc::new(self.mesh)
    }

    fn at(&self, [x, y]: [f32; 2]) -> Pos2 {
        self.g.at(x, y)
    }

    fn stroke(&self, wide: f32, ink: Color32) -> Stroke {
        Stroke::new(self.g.px(wide).max(1.0), ink)
    }

    fn add(&mut self, shape: Shape) {
        self.lines.tessellate_shape(shape, &mut self.mesh);
    }

    /// A straight line.
    pub(super) fn line(&mut self, from: [f32; 2], to: [f32; 2], wide: f32, ink: Color32) {
        let (ends, stroke) = ([self.at(from), self.at(to)], self.stroke(wide, ink));
        self.add(Shape::line_segment(ends, stroke));
    }

    /// A line through points.
    pub(super) fn path(&mut self, points: &[[f32; 2]], wide: f32, ink: Color32) {
        let stroke = self.stroke(wide, ink);
        let points = points.iter().map(|at| self.at(*at)).collect();
        self.add(Shape::line(points, stroke));
    }

    /// The same, back to its begin.
    pub(super) fn ring_path(&mut self, points: &[[f32; 2]], wide: f32, ink: Color32) {
        let stroke = self.stroke(wide, ink);
        let points = points.iter().map(|at| self.at(*at)).collect();
        self.add(Shape::closed_line(points, stroke));
    }

    /// A part of a circle, clockwise from up.
    pub(super) fn arc(
        &mut self,
        c: [f32; 2],
        radius: f32,
        [from, to]: [f32; 2],
        wide: f32,
        ink: Color32,
    ) {
        let steps = ((to - from).abs() / 3.0).ceil().max(1.0) as usize;
        let at = |n: usize| on_circle(c, radius, from + (to - from) * n as f32 / steps as f32);
        let points: Vec<_> = (0..=steps).map(at).collect();
        self.path(&points, wide, ink);
    }

    /// A ring.
    pub(super) fn ring(&mut self, c: [f32; 2], radius: f32, wide: f32, ink: Color32) {
        let (at, stroke) = (self.at(c), self.stroke(wide, ink));
        self.add(Shape::circle_stroke(at, self.g.px(radius), stroke));
    }

    /// A round spot.
    pub(super) fn disc(&mut self, c: [f32; 2], radius: f32, ink: Color32) {
        let at = self.at(c);
        self.add(Shape::circle_filled(at, self.g.px(radius), ink));
    }

    /// A box, on whole pixels.
    pub(super) fn slab(&mut self, r: Rect, radius: f32, ink: Color32) {
        let r = self.g.rect(r);
        let r = Rect::from_min_size(r.min.round(), r.size().round().max(Vec2::splat(1.0)));
        let corner = CornerRadius::same(self.g.px(radius).clamp(0.0, 255.0) as u8);
        self.add(Shape::rect_filled(r, corner, ink));
    }

    /// A line of one pixel from side to side.
    pub(super) fn hairline(&mut self, left: f32, right: f32, y: f32, ink: Color32) {
        let (from, to) = (self.g.at(left, y).round(), self.g.at(right, y).round());
        self.quad_px(Rect::from_min_max(from, pos2(to.x, from.y + 1.0)), [ink; 4]);
    }

    /// Four corners of a box in pixels of the screen: the upper two, then the lower two.
    pub(super) fn quad_px(&mut self, r: Rect, inks: [Color32; 4]) {
        quad(&mut self.mesh, r, inks);
    }

    /// A line through pixels of the screen.
    pub(super) fn path_px(&mut self, points: Vec<Pos2>, wide: f32, ink: Color32) {
        let stroke = self.stroke(wide, ink);
        self.add(Shape::line(points, stroke));
    }

    /// The area between a line and the height `foot`, all in pixels of the screen.
    /// `ink` tells the colour at a height.
    pub(super) fn area_px(&mut self, line: &[Pos2], foot: f32, ink: impl Fn(f32) -> Color32) {
        let first = self.mesh.vertices.len() as u32;
        for at in line {
            self.mesh.colored_vertex(*at, ink(at.y));
            self.mesh.colored_vertex(pos2(at.x, foot), ink(foot));
        }
        for k in (0..line.len().saturating_sub(1) as u32 * 2).map(|k| first + k) {
            self.mesh.add_triangle(k, k + 1, k + 2);
        }
    }

    /// An outline that is filled, with an edge.
    pub(super) fn plate(&mut self, corners: &[[f32; 2]], fill: Color32, edge: (f32, Color32)) {
        let stroke = if edge.0 > 0.0 {
            self.stroke(edge.0, edge.1)
        } else {
            Stroke::NONE
        };
        let points = corners.iter().map(|at| self.at(*at)).collect();
        self.add(Shape::convex_polygon(points, fill, stroke));
    }

    /// A band along points, with a width and a colour at each of them.
    pub(super) fn ribbon(&mut self, along: &[([f32; 2], f32, Color32)]) {
        if along.len() < 2 {
            return;
        }
        let points: Vec<Pos2> = along.iter().map(|(at, ..)| self.at(*at)).collect();
        let first = self.mesh.vertices.len() as u32;
        let last = along.len() - 1;
        for (n, (_, wide, ink)) in along.iter().enumerate() {
            let way = (points[(n + 1).min(last)] - points[n.saturating_sub(1)]).normalized();
            let half = self.g.px(*wide) / 2.0;
            // One narrower than a pixel is paler.
            let (inner, ink) = if half < 0.5 {
                (0.0, ink.gamma_multiply(half * 2.0))
            } else {
                (half - 0.5, *ink)
            };
            for (by, ink) in [
                (-half - 0.5, Color32::TRANSPARENT),
                (-inner, ink),
                (inner, ink),
                (half + 0.5, Color32::TRANSPARENT),
            ] {
                self.mesh.colored_vertex(points[n] + way.rot90() * by, ink);
            }
        }
        self.weave(first, along.len() as u32, 4);
    }

    /// Light along a line that fades to both sides, and grows from nothing at its begin.
    /// `share` is its strength at the middle.
    pub(super) fn halo(&mut self, along: &[[f32; 2]], reach: f32, rgb: Rgb, share: f32) {
        const SIDE: usize = 6;
        let points: Vec<Pos2> = along.iter().map(|at| self.at(*at)).collect();
        let first = self.mesh.vertices.len() as u32;
        let (last, reach) = (points.len().saturating_sub(1), self.g.px(reach));
        let mut gone = 0.0;
        for (n, at) in points.iter().enumerate() {
            let before = points[n.saturating_sub(1)];
            let way = (points[(n + 1).min(last)] - before).normalized();
            gone += at.distance(before);
            let share = share * (gone / reach).min(1.0);
            for k in 0..=SIDE * 2 {
                let off = k as f32 / SIDE as f32 - 1.0;
                let ink = part(rgb, share * falloff(off.abs()));
                self.mesh
                    .colored_vertex(*at + way.rot90() * (off * reach), ink);
            }
        }
        self.weave(first, points.len() as u32, SIDE as u32 * 2 + 1);
    }

    /// Joins `rows` rows of `each` points that were added from `first` on.
    fn weave(&mut self, first: u32, rows: u32, each: u32) {
        for row in 0..rows.saturating_sub(1) {
            for n in 0..each - 1 {
                let k = first + row * each + n;
                self.mesh.add_triangle(k, k + 1, k + each);
                self.mesh.add_triangle(k + 1, k + each + 1, k + each);
            }
        }
    }

    /// Colour that runs outwards from a middle, as a part of a circle that is `flat` times
    /// as high as wide. Each stop is a radius and the colour there.
    pub(super) fn radial(
        &mut self,
        c: [f32; 2],
        [from, to]: [f32; 2],
        flat: f32,
        stops: &[(f32, Color32)],
    ) {
        let first = self.mesh.vertices.len() as u32;
        // A small one is round with fewer corners.
        let far = stops.last().map_or(0.0, |(radius, _)| *radius);
        let each = if far > 60.0 { 5.0 } else { 15.0 };
        let steps = ((to - from).abs() / each).ceil().max(1.0) as usize;
        let ways: Vec<[f32; 2]> = (0..=steps)
            .map(|n| on_circle([0.0; 2], 1.0, from + (to - from) * n as f32 / steps as f32))
            .collect();
        for (radius, ink) in stops {
            for [x, y] in &ways {
                let at = self.at([c[0] + x * radius, c[1] + y * radius * flat]);
                self.mesh.colored_vertex(at, *ink);
            }
        }
        self.weave(first, stops.len() as u32, steps as u32 + 1);
    }

    /// Soft light around a place.
    pub(super) fn glow(&mut self, c: [f32; 2], radius: f32, rgb: Rgb, share: f32) {
        const RINGS: usize = 8;
        let stops: [(f32, Color32); RINGS + 1] = std::array::from_fn(|n| {
            let t = n as f32 / RINGS as f32;
            (radius * t, part(rgb, share * falloff(t)))
        });
        self.radial(c, [0.0, 360.0], 1.0, &stops);
    }

    /// A mesh made elsewhere, in pixels of the screen.
    pub(super) fn mesh(&mut self) -> &mut Mesh {
        &mut self.mesh
    }

    /// Where a design place is on the screen.
    pub(super) fn place(&self, at: [f32; 2]) -> Pos2 {
        self.at(at)
    }

    /// A length on the screen.
    pub(super) fn px(&self, v: f32) -> f32 {
        self.g.px(v)
    }
}
