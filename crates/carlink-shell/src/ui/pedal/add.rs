//! Adding a unit in three calm steps: which one it is, its six digits, and its name. The
//! daemon forgets nothing that was typed while one goes back, and neither does the page.

use carlink_core::{PedalCommand, PedalFound, PedalSerial};
use egui::{Align2, Rect, vec2};

use super::{Adding, LOOK_MS, MAX_NAME, PedalPage, ask};
use crate::app::{ShellApp, UiAction};
use crate::icons::IconKind;
use crate::layout::Layout;
use crate::screen::grid::{Pen, area, around, letters};
use crate::sizes::phone::{DIGIT, PAD_KEY};
use crate::sizes::{CONTROL, MAIN_TOUCH, MIN_TEXT, frame, playing};
use crate::ui::dial_pad;
use crate::ui::ink::{Page, SAYING_SMALL, Side, WORDS};
use crate::ui::roll::Frame;
use crate::ui::search::rows;
use crate::ui::widgets::{self, Look};
use crate::ui::wifi::{FIELD_HIGH, field};

/// How many digits a serial number has.
const DIGITS: usize = 6;
/// What helps to find the unit.
const READY: [&str; 3] = [
    "Switch the vehicle on.",
    "Close the maker's app on your phone.",
    "Have the serial number ready: six digits on the back of the unit.",
];
/// Share of the page for these words.
const WORDS_SHARE: f32 = 0.42;
/// From one key to the next.
const PITCH: egui::Vec2 = vec2(170.0, 150.0);

impl ShellApp {
    /// The first step: what is needed, and the units that are heard.
    pub(super) fn draw_pedal_find(&mut self, page: &Page<'_>, a: &mut Vec<UiAction>, now_ms: u64) {
        let pen = &page.pen;
        self.pedal_head(page, "Add a device", self.pedal_step(page, 1), a);
        let left = frame::LEFT;
        let split = left + (page.end - left) * WORDS_SHARE;
        let mut y = 196.0;
        for words in READY {
            // No numbers: those are for the three steps.
            page.draw(|form| form.disc([left + 8.0, y - 9.0], 7.0, pen.p.accent));
            for line in page.lines(words, WORDS, split - left - 62.0) {
                page.put([left + 38.0, y], Side::Left, &line, WORDS, pen.p.text);
                y += 46.0;
            }
            y += 30.0;
        }
        let help = area(left, 744.0, 180.0, MAIN_TOUCH);
        let mut open = None;
        if pen.button(help, "Help", None, Look::Ghost, true) {
            open = Some(PedalPage::Help);
        }

        let view = &self.pedal_view;
        let begins = view
            .looks
            .is_none_or(|since| !view.looked && now_ms.saturating_sub(since) < LOOK_MS);
        let looking = self.state.pedal.looking || begins;
        if begins {
            self.motion.wake_in(LOOK_MS);
        }
        // Before the new search has begun they are those of the last one, and no unit can be
        // added with their numbers any more.
        let mut found = self.state.pedal.found.clone();
        found.retain(|_| !begins);
        let room = area(
            split,
            frame::TOP,
            page.end - split,
            pen.g.height - frame::TOP,
        );
        let c = room.center();
        let again = area(room.left(), 744.0, room.width(), MAIN_TOUCH);
        if found.is_empty() {
            let title = if looking {
                pen.waiting(c.x, 330.0, 72.0, self.motion.spoke());
                "Looking for units"
            } else {
                "No unit was heard"
            };
            let ink = pen.p.text;
            page.put([c.x, 450.0], Side::Middle, title, SAYING_SMALL, ink);
        } else {
            let end = if looking { 850.0 } else { again.top() - 20.0 };
            let frame = Frame::within(room.with_max_y(end)).of(112.0, found.len());
            let list = self.roll_page(pen, frame, false);
            let ink = &pen.clipped(list.seen);
            for (n, unit) in found.iter().enumerate() {
                let top = list.first() + 112.0 * n as f32;
                let r = area(room.left(), top, room.width(), 100.0);
                if found_row(ink, r, unit, list.reach(r)) {
                    self.pedal_view.chosen = Some((unit.id, unit.name.clone()));
                    open = Some(PedalPage::Digits);
                }
            }
        }
        if !looking && pen.button(again, "Look again", None, Look::Primary, true) {
            self.pedal_look(now_ms);
        }
        if let Some(open) = open {
            self.pedal_open(open);
        }
    }

    /// The second step: the six digits, on keys as large as those of the phone.
    pub(super) fn draw_pedal_digits(&mut self, page: &Page<'_>, a: &mut Vec<UiAction>) {
        self.pedal_head(page, "Serial number", self.pedal_step(page, 2), a);
        let (pen, view) = (&page.pen, &mut self.pedal_view);
        let p = &pen.p;
        let typed = view.serial.expose().len();
        let (left, cy) = (frame::LEFT, 480.0);
        let middle = (left + page.end) / 2.0;
        let apart = ((page.end - left) * 0.25).min(360.0);
        let cx = middle - apart;
        let mut key = None;
        for n in 0..10 {
            let digit = (n + 1) % 10;
            let (column, line) = if digit == 0 { (1, 3) } else { (n % 3, n / 3) };
            let x = cx + PITCH.x * (column as f32 - 1.0);
            let y = cy + PITCH.y * (line as f32 - 1.5);
            if dial_pad::key(pen, [x, y], &digit.to_string(), "").clicked() {
                key = Some(Some(digit));
            }
        }
        if typed > 0 {
            let at = [cx + PITCH.x, cy + PITCH.y * 1.5];
            let r = around(at[0], at[1], PAD_KEY, PAD_KEY);
            let response = pen.hit(r, "pedal-delete");
            dial_pad::key_ground(pen, r, Some(&response));
            pen.icon(IconKind::Backspace, at[0] - 3.0, at[1], 58.0, p.text);
            if response.clicked() {
                key = Some(None);
            }
        }

        let cx = middle + apart;
        let (cell, gap) = (74.0, 12.0);
        let wide = cell * DIGITS as f32 + gap * (DIGITS as f32 - 1.0);
        let row = around(cx, 330.0, wide, 100.0);
        for n in 0..DIGITS {
            let r = area(
                row.left() + (cell + gap) * n as f32,
                row.top(),
                cell,
                row.height(),
            );
            pen.fill(r, 18.0, p.key);
            if n == typed {
                pen.edge_in(r, 18.0, p.accent);
            } else {
                pen.edge(r, 18.0);
            }
            let digit = view.serial.expose().get(n..=n).unwrap_or("");
            let c = r.center();
            pen.text(c.x, c.y, Align2::CENTER_CENTER, digit, DIGIT, p.text, cell);
        }
        let name = view.chosen.as_ref().map_or("", |(_, name)| name.as_str());
        page.cut([cx, 236.0], Side::Middle, name, p.text_dim, wide);
        let missing = DIGITS.saturating_sub(typed);
        let (words, ink) = match missing {
            0 => ("All six digits are there".to_owned(), p.text_dim),
            DIGITS if !view.short => ("On the back of the unit".to_owned(), p.text_dim),
            1 => ("One digit is missing".to_owned(), p.text_dim),
            n => (format!("{n} digits are missing"), p.text_dim),
        };
        let ink = if view.short && missing > 0 {
            p.warning
        } else {
            ink
        };
        page.put([cx, 432.0], Side::Middle, &words, WORDS, ink);
        let next = area(row.left(), 512.0, wide, MAIN_TOUCH);
        let look = if missing == 0 {
            Look::Primary
        } else {
            Look::Ghost
        };
        let tapped = pen.button(next, "Next", None, look, true);

        if let Some(key) = key {
            // The old one is wiped when it goes.
            let old = view.serial.expose();
            let new = match key {
                Some(digit) if old.len() < DIGITS => PedalSerial::new(format!("{old}{digit}")),
                Some(_) => view.serial.clone(),
                None => PedalSerial::new(&old[..old.len().saturating_sub(1)]),
            };
            view.serial = new;
            view.short = false;
        }
        if tapped {
            if view.serial.is_possible() {
                self.pedal_open(PedalPage::Name);
            } else {
                view.short = true;
            }
        }
    }

    /// The third step, and every other name that is typed: a field and the keyboard.
    pub(super) fn draw_pedal_name(
        &mut self,
        page: &Page<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        let pen = &page.pen;
        if pen.back_circle() {
            a.push(UiAction::Back);
        }
        let mut right = page.end;
        if self.pedal_close(page) {
            return self.pedal_open(PedalPage::Main);
        }
        if !self.state.pedal.units.is_empty() {
            right -= MAIN_TOUCH + 20.0;
        }
        let which = self.pedal_view.page;
        let (hint, words) = match which {
            PedalPage::Name => (
                "My truck",
                "Step 3 of 3. Give it a name, or leave it empty.".to_owned(),
            ),
            PedalPage::ModeName(mode) => (
                mode.name(),
                format!(
                    "Another name for {}. Empty brings the usual one back.",
                    mode.name()
                ),
            ),
            _ => ("My truck", "The name of this unit.".to_owned()),
        };
        let geometry = rows::field_screen(l);
        let left = playing::BACK_C.x + playing::BACK / 2.0 + 24.0;
        let bar = area(
            left,
            playing::BACK_C.y - FIELD_HIGH / 2.0,
            right - left,
            FIELD_HIGH,
        );
        let adds = which == PedalPage::Name;
        let waits = self.pedal_view.adding.is_some();
        let view = &mut self.pedal_view;
        let text = if adds { &mut view.name } else { &mut view.text };
        field(pen, bar, text, hint, true);
        let keyboard = pen.g.back(geometry.keyboard);
        if keyboard.top() - frame::TOP >= 50.0 {
            let words = if waits {
                "Adding the unit"
            } else {
                words.as_str()
            };
            page.put(
                [left, frame::TOP + 44.0],
                Side::Left,
                words,
                WORDS,
                pen.p.text_dim,
            );
        }
        self.keyboard.confirm = if adds { "Add" } else { "Save" };
        self.keyboard.ready =
            !waits && !(matches!(which, PedalPage::Rename(_)) && text.trim().is_empty());
        let had = text.clone();
        let keys = self.state.gates.keyboard_allowed;
        let out = widgets::gated_keyboard(
            pen.ui,
            geometry.keyboard,
            &letters(l),
            &pen.p,
            keys,
            &mut self.keyboard,
            &mut self.repeat,
            text,
            now_ms,
        );
        if text.chars().count() > MAX_NAME {
            *text = had;
        }
        if !out.submit {
            return;
        }
        let name = text.trim().to_owned();
        match which {
            PedalPage::Name => self.pedal_add(name, now_ms, a),
            PedalPage::Rename(id) => {
                a.push(ask(PedalCommand::Rename { id, name }));
                self.pedal_open(PedalPage::Devices);
            }
            PedalPage::ModeName(mode) => {
                let name = Some(name).filter(|name| !name.is_empty());
                a.push(ask(PedalCommand::NameMode { mode, name }));
                self.pedal_open(PedalPage::ModeNames);
            }
            _ => {}
        }
    }

    /// Hands the new unit to the daemon. The page stays until it is there.
    fn pedal_add(&mut self, name: String, now_ms: u64, a: &mut Vec<UiAction>) {
        let Some((found, _)) = self.pedal_view.chosen else {
            return self.pedal_open(PedalPage::Find);
        };
        let serial = self.pedal_view.serial.clone();
        self.pedal_view.adding = Some(Adding {
            units: self.state.pedal.units.len(),
            failures: self.state.pedal_failures,
            since: now_ms,
        });
        a.push(ask(PedalCommand::Add {
            found,
            serial,
            name,
        }));
    }

    /// Says which of the three steps it is, and where that begins.
    fn pedal_step(&self, page: &Page<'_>, step: u8) -> f32 {
        let close = !self.state.pedal.units.is_empty();
        let right = page.end - if close { MAIN_TOUCH + 28.0 } else { 0.0 };
        let words = format!("Step {step} of 3");
        let wide = page.put(
            [right, 76.0],
            Side::Right,
            &words,
            WORDS,
            page.pen.p.text_dim,
        );
        right - wide - 24.0
    }
}

/// A unit that is heard. `true` when it was tapped.
fn found_row(pen: &Pen<'_>, r: Rect, unit: &PedalFound, reach: Option<Rect>) -> bool {
    let (p, cy, radius) = (&pen.p, r.center().y, 28.0);
    let response = reach.map(|part| pen.hit(part, ("pedal-found", unit.id)));
    pen.fill(r, radius, p.key);
    pen.edge(r, radius);
    if let Some(response) = &response {
        pen.press_on(r, radius, response, p.key);
    }
    let end = r.right() - 34.0;
    pen.leads_on(end, cy, p.text_dim);
    // How well it is heard: the nearest one is the one in this vehicle.
    for n in 0..4u8 {
        let high = 14.0 + 9.0 * f32::from(n);
        let x = end - 104.0 + 15.0 * f32::from(n);
        let bar = area(x, cy + 21.0 - high, 9.0, high);
        let ink = if n < unit.bars { p.text } else { p.surface_hi };
        pen.fill(bar, 3.0, ink);
    }
    let (x, left) = (r.left() + 30.0, Align2::LEFT_CENTER);
    let room = end - 124.0 - x;
    let name = if unit.name.is_empty() {
        "Without a name"
    } else {
        unit.name.as_str()
    };
    if unit.added {
        pen.text(x, cy - 19.0, left, name, CONTROL, p.text, room);
        pen.text(
            x,
            cy + 23.0,
            left,
            "Added already",
            MIN_TEXT,
            p.text_dim,
            room,
        );
    } else {
        pen.text(x, cy, left, name, CONTROL, p.text, room);
    }
    response.is_some_and(|r| r.clicked())
}
