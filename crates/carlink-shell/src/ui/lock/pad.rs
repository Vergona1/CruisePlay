//! The number pad for the PIN: round keys, and dots in place of the digits.
//!
//! What is typed is only here until it goes to the daemon. `Debug` hides it, its memory is
//! wiped, no log has it, and the keys have no label that something could read out.

use carlink_core::PedalPin;
use egui::{Color32, Pos2, Rect, Ui, vec2};

use crate::icons::IconKind;
use crate::motion::Motion;
use crate::screen::grid::{Pen, around};
use crate::ui::widgets;

/// A round key, and from one to the next.
pub(super) const KEY: f32 = 128.0;
const PITCH: f32 = 156.0;
/// Middles of the dots and of the first row of keys.
const FIELD_CY: f32 = 112.0;
const FIRST_CY: f32 = 240.0;
/// The digits, and the dots that stand for them.
const DIGIT: f32 = 58.0;
const DOT: f32 = 24.0;
const DOT_PITCH: f32 = 48.0;
/// A new dot comes in this time, and the others make room for it, ms.
const DOT_MS: f32 = 133.0;
/// The shake after a wrong PIN: how long, how far at first, and how often to and fro.
const SHAKE_MS: f32 = 433.0;
const SHAKE_WAY: f32 = 20.0;
const SHAKE_TIMES: f32 = 3.0;

/// The digits that were typed.
#[derive(Default)]
pub(crate) struct Typed {
    digits: [u8; PedalPin::MAX],
    len: usize,
}

impl Typed {
    /// Takes one more. One too many does nothing.
    pub(super) fn push(&mut self, digit: u8) {
        if let Some(place) = self.digits.get_mut(self.len) {
            *place = b'0' + digit % 10;
            self.len += 1;
        }
    }

    fn pop(&mut self) {
        if self.len > 0 {
            self.len -= 1;
            self.digits[self.len] = 0;
        }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    fn could_be_one(&self) -> bool {
        self.len >= PedalPin::MIN
    }

    /// What goes to the daemon.
    pub(super) fn pin(&self) -> PedalPin {
        let digits = &self.digits[..self.len];
        PedalPin::new(digits.iter().copied().map(char::from).collect::<String>())
    }

    /// Hands it over and is empty after that.
    pub(super) fn take(&mut self) -> Typed {
        std::mem::take(self)
    }

    pub(super) fn is_same(&self, other: &Typed) -> bool {
        self.len == other.len && self.digits == other.digits
    }
}

impl Drop for Typed {
    fn drop(&mut self) {
        self.digits.fill(0);
        // Keep the optimiser from dropping the fill of memory that is given back.
        std::hint::black_box(&self.digits);
    }
}

impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Typed([REDACTED])")
    }
}

/// How the pad is there.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shown {
    /// It takes taps.
    pub live: bool,
    /// How much one sees of it.
    pub share: f32,
}

/// The pad, and what moves on it.
#[derive(Debug, Default)]
pub(crate) struct Pad {
    pub(super) typed: Typed,
    /// When the last digit came or went, and how many there were before.
    changed: Option<(u64, usize)>,
    /// So many dots stay while the daemon looks at the PIN.
    pub(super) sent: Option<usize>,
    /// The dots of a wrong PIN, and since when they shake.
    wrong: Option<(u64, usize)>,
}

impl Pad {
    /// Nothing that was typed stays.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Takes the digits away; `shakes` when they were not right.
    pub(super) fn refuse(&mut self, dots: usize, shakes: bool, now: u64) {
        self.clear();
        self.wrong = shakes.then_some((now, dots));
    }

    fn change(&mut self, now: u64, by: impl FnOnce(&mut Typed)) {
        let before = self.typed.len();
        by(&mut self.typed);
        (self.wrong, self.sent) = (None, None);
        if self.typed.len() != before {
            self.changed = Some((now, before));
        }
    }

    /// Draws it around `cx` and takes the taps. `true` when the last key was tapped and a
    /// PIN can be that long.
    pub(super) fn draw(&mut self, pen: &Pen<'_>, cx: f32, how: Shown, motion: &mut Motion) -> bool {
        let now = motion.now();
        self.draw_field(pen, cx, how.share, motion);
        let mut done = false;
        for n in 0..12_u8 {
            let (column, row) = (f32::from(n % 3), f32::from(n / 3));
            let at = [cx + (column - 1.0) * PITCH, FIRST_CY + row * PITCH];
            match n {
                9 => {
                    if self.delete_key(pen, at, how) {
                        self.change(now, Typed::pop);
                    }
                }
                11 => done = self.done_key(pen, at, how),
                _ => {
                    let digit = if n == 10 { 0 } else { n + 1 };
                    if digit_key(pen, at, digit, how) {
                        self.change(now, |typed| typed.push(digit));
                    }
                }
            }
        }
        done
    }

    /// The dots, and only those that were typed: nothing says how many there have to be.
    fn draw_field(&mut self, pen: &Pen<'_>, cx: f32, share: f32, motion: &mut Motion) {
        let now = motion.now();
        let since = |at: u64| now.saturating_sub(at) as f32;
        self.wrong = self.wrong.filter(|(at, _)| since(*at) < SHAKE_MS);
        let (mut cx, mut share) = (cx, share);
        let mut left = 1.0;
        if let Some((at, _)) = self.wrong {
            let t = since(at) / SHAKE_MS;
            motion.moves();
            if !motion.rests() {
                let turn = (t * SHAKE_TIMES * std::f32::consts::TAU).sin();
                cx += turn * SHAKE_WAY * (1.0 - t).powi(2);
            }
            // Bright also when the keys go dark for a wait, and gone when it stands still.
            share = 1.0;
            left = ((1.0 - t) / 0.35).min(1.0);
        }
        let (count, ink) = match self.wrong {
            Some((_, dots)) => (dots, pen.p.danger),
            None => (self.sent.unwrap_or(self.typed.len()), pen.p.text),
        };
        // The last one grows, and all of them move by half a place.
        let mut there = 1.0;
        let mut middle = count as f32;
        if let Some((at, before)) = self.changed.filter(|_| self.wrong.is_none()) {
            let t = (since(at) / DOT_MS).min(1.0);
            if t < 1.0 && !motion.rests() {
                motion.moves();
                let eased = 1.0 - (1.0 - t).powi(3);
                middle = before as f32 + (count as f32 - before as f32) * eased;
                if count > before {
                    there = eased;
                }
            }
        }
        for n in 0..count {
            let x = cx + (n as f32 - (middle - 1.0) / 2.0) * DOT_PITCH;
            let grown = if n + 1 == count { there } else { 1.0 };
            let radius = pen.g.px(DOT / 2.0 * (0.5 + 0.5 * grown));
            let ink = ink.gamma_multiply(share * left * grown);
            let at = pen.g.at(x, FIELD_CY);
            pen.painter.circle_filled(at, radius, ink);
        }
    }

    fn delete_key(&self, pen: &Pen<'_>, [x, y]: [f32; 2], how: Shown) -> bool {
        let there = self.typed.len() > 0;
        let response = pen.hit(cell(x, y), "pad-delete");
        if there && how.live {
            pen.press_sign(x, y, &response);
        }
        let share = how.share * if there { 1.0 } else { 0.34 };
        let ink = pen.p.text.gamma_multiply(share);
        pen.icon(IconKind::Backspace, x - 3.0, y, 58.0, ink);
        there && how.live && response.clicked()
    }

    /// The key that ends the PIN. It lights as soon as any PIN can be that long, which says
    /// nothing about this one.
    fn done_key(&self, pen: &Pen<'_>, [x, y]: [f32; 2], how: Shown) -> bool {
        let ready = self.typed.could_be_one();
        let response = pen.hit(cell(x, y), "pad-done");
        let (r, radius) = (around(x, y, KEY, KEY), KEY / 2.0);
        let ink = if ready {
            pen.fill(r, radius, pen.p.text.gamma_multiply(how.share));
            if how.live {
                pen.press_on(r, radius, &response, pen.p.text);
            }
            pen.p.background.gamma_multiply(how.share)
        } else {
            pen.edge_in(r, radius, pen.p.edge.gamma_multiply(how.share));
            pen.p.text.gamma_multiply(0.34 * how.share)
        };
        pen.icon(IconKind::Check, x, y, 66.0, ink);
        ready && how.live && response.clicked()
    }
}

/// The whole cell takes the tap: no dead strip between two keys.
fn cell(x: f32, y: f32) -> Rect {
    around(x, y, PITCH, PITCH)
}

fn digit_key(pen: &Pen<'_>, [x, y]: [f32; 2], digit: u8, how: Shown) -> bool {
    let response = pen.hit(cell(x, y), ("pad", digit));
    let (r, radius) = (around(x, y, KEY, KEY), KEY / 2.0);
    pen.fill(r, radius, pen.p.key.gamma_multiply(how.share));
    pen.edge_in(r, radius, pen.p.edge.gamma_multiply(how.share));
    if how.live {
        pen.press_on(r, radius, &response, pen.p.key);
    }
    let ink = pen.p.text.gamma_multiply(how.share);
    let word = char::from(b'0' + digit).to_string();
    let font = widgets::light_font(&pen.painter, pen.g.text(DIGIT));
    let line = pen.painter.layout_no_wrap(word, font, ink);
    let at = pen.g.at(x, y) - line.size() / 2.0;
    pen.painter.galley(at, line, ink);
    how.live && response.clicked()
}

/// Lines of like length in the middle around `x`, from `top` down, at most `rows`. Returns their
/// height in design pixels.
pub(super) fn centred(
    pen: &Pen<'_>,
    [x, top]: [f32; 2],
    words: &str,
    (size, bold): (f32, bool),
    ink: Color32,
    (room, rows): (f32, usize),
) -> f32 {
    if words.is_empty() {
        return 0.0;
    }
    let size = pen.g.text(size);
    let font = match bold {
        true => widgets::bold_font(&pen.painter, size),
        false => egui::FontId::proportional(size),
    };
    let lay = |room: f32| {
        let mut job = egui::text::LayoutJob::simple(words.to_owned(), font.clone(), ink, room);
        job.halign = egui::Align::Center;
        job.wrap.max_rows = rows;
        pen.painter.layout_job(job)
    };
    let mut room = pen.g.px(room);
    let mut galley = lay(room);
    // No single word on the last line: as narrow as the same number of lines allows.
    while galley.rows.len() > 1 && !galley.elided {
        room *= 0.96;
        let narrower = lay(room);
        if narrower.elided || narrower.rows.len() != galley.rows.len() {
            break;
        }
        galley = narrower;
    }
    let high = galley.size().y;
    pen.painter.galley(pen.g.at(x, top), galley, ink);
    high / pen.g.px(1.0)
}

/// Light that runs out softly around a place of the screen.
pub(super) fn glow(ui: &Ui, at: Pos2, radius: f32, ink: Color32) {
    const RINGS: u32 = 10;
    const STEPS: u32 = 60;
    let mut mesh = egui::Mesh::default();
    for ring in 0..=RINGS {
        let t = ring as f32 / RINGS as f32;
        let ink = ink.gamma_multiply((1.0 - t).powi(2));
        for step in 0..=STEPS {
            let (sin, cos) = (step as f32 / STEPS as f32 * std::f32::consts::TAU).sin_cos();
            mesh.colored_vertex(at + vec2(sin, cos) * radius * t, ink);
        }
    }
    let each = STEPS + 1;
    for k in (0..RINGS).flat_map(|ring| (0..STEPS).map(move |step| ring * each + step)) {
        mesh.add_triangle(k, k + 1, k + each);
        mesh.add_triangle(k + 1, k + each + 1, k + each);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}
