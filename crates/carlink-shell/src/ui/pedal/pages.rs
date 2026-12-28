//! Around the main page: the options with the lights and the control lock, the units, the
//! names of the modes, what the modes do, and help.

use carlink_core::{PedalCommand, PedalLink, PedalLockStatus, PedalMode, PedalStatus, PedalUnit};
use egui::{Align2, Rect};

use super::{PedalPage, ask, curve, is_ready, mode_name};
use crate::app::{ShellApp, UiAction};
use crate::icons::IconKind;
use crate::screen::grid::{Pen, area, around};
use crate::sizes::settings::{LEFT, ROW};
use crate::sizes::{BODY, CONTROL, MAIN_TOUCH, MIN_TEXT, frame};
use crate::ui::ink::{Page, STRONG, Side, WORDS};
use crate::ui::roll::{Frame, TOP_BAR};
use crate::ui::settings::{End, Group, INSET, column};
use crate::ui::widgets::Look;

/// Height of a unit in the list, and its two buttons.
const UNIT: f32 = 124.0;
const PILL: [f32; 2] = [200.0, 80.0];
const PILLS_APART: f32 = 16.0;
/// The button that adds a unit.
const ADD: f32 = 270.0;
/// Height of a mode on the page about them.
const ABOUT: f32 = 142.0;

/// What the modes do, in our own words. Nobody measured them.
const MODES: [(PedalMode, &str, &str); 4] = [
    (
        PedalMode::Eco,
        "The softest answer.",
        "Calm on snow and gravel, easy on fuel.",
    ),
    (
        PedalMode::City,
        "A little more awake.",
        "Even and easy, for every day.",
    ),
    (
        PedalMode::Sport,
        "Quick off the mark.",
        "For open roads and for passing.",
    ),
    (
        PedalMode::SportPlus,
        "The sharpest answer.",
        "A light push already does a lot.",
    ),
];
const ABOUT_WORDS: &str = "Each mode has nine steps from \u{2212}4 to +4. The engine gets no \
                           stronger or weaker, only how it follows your foot changes. The \
                           curves are pictures of that and nobody measured them.";

/// Everything that helps, one line each.
const HELP: [&str; 5] = [
    "The unit is on only while the vehicle is.",
    "It talks to one device at a time. Close the maker's app on your phone.",
    "The six digits are on the back of the unit, under its bracket.",
    "The buttons on the unit work as before.",
    "Still not there? Add it again under My devices.",
];

/// How a unit in the list is.
fn unit_words(status: &PedalStatus, lock: &PedalLockStatus, unit: &PedalUnit) -> &'static str {
    if lock.locked_units.contains(&unit.id) {
        return "Locked, or may be. It stays here";
    }
    if lock.trials.contains(&unit.id) {
        return "May not have its own curve now";
    }
    if !unit.in_use {
        return "Tap to use it";
    }
    match status.link {
        _ if !status.commands_known => "In use, not ready yet",
        PedalLink::Ready if status.on == Some(false) => "In use, switched off",
        PedalLink::Ready => "In use, ready",
        PedalLink::Searching => "In use, looking for it",
        PedalLink::Connecting => "In use, connecting",
        PedalLink::Off => "In use, Bluetooth is off",
        PedalLink::Gone | PedalLink::UnknownDevice => "In use, out of reach",
    }
}

pub(super) fn removal(id: u32) -> String {
    format!("pedal unit {id}")
}

impl ShellApp {
    /// The way to the other pages, and what the unit can do beyond modes and levels.
    pub(super) fn draw_pedal_options(&mut self, page: &Page<'_>, a: &mut Vec<UiAction>) {
        self.pedal_head(page, "Options", page.end - MAIN_TOUCH - 24.0, a);
        let (pen, status) = (&page.pen, &self.state.pedal);
        let ready = is_ready(status);
        let (steps, lock) = (
            status.abilities.brightness_steps,
            status.abilities.control_lock,
        );
        let known = status.commands_known;
        let (lights, lock) = (known && steps > 0, known && lock);
        let count = 5 + usize::from(lights) + usize::from(lock);
        let mut open = None;
        let mut group = Group::new(pen, frame::TOP, count);
        let name = status.unit().map_or("", |unit| unit.name.as_str());
        if group.row(pen, "My devices", None, End::Leads(name), true) {
            open = Some(PedalPage::Devices);
        }
        if lights {
            let r = group.place();
            let step = status.brightness.filter(|_| ready);
            if let Some(step) = brightness(page, r, step, steps, status.asked.brightness) {
                a.push(ask(PedalCommand::SetBrightness { step }));
            }
        }
        if lock {
            let on = status.control_lock.filter(|_| ready);
            let hint = match on {
                None => "The unit has not said how it is",
                Some(_) if status.asked.control_lock => "Asking the unit",
                Some(true) => "The buttons on the unit do nothing",
                Some(false) => "The buttons on the unit work",
            };
            let end = End::Switch(on == Some(true));
            if group.row(pen, "Control lock", Some(hint), end, on.is_some()) {
                let locked = on != Some(true);
                a.push(ask(PedalCommand::SetControlLock { locked }));
            }
        }
        let says = End::Leads(self.pedal_lock_says());
        let to_lock = group.row(pen, "Pedal lock", None, says, true);
        for (name, page) in [
            ("Names of the modes", PedalPage::ModeNames),
            ("About the modes", PedalPage::About),
            ("Help", PedalPage::Help),
        ] {
            if group.row(pen, name, None, End::Leads(""), true) {
                open = Some(page);
            }
        }
        if to_lock {
            // Back leads here again.
            self.open_pedal_lock();
        } else if let Some(open) = open {
            self.pedal_open(open);
        }
    }

    /// The units: a tap uses one, and each can get another name or be removed.
    pub(super) fn draw_pedal_devices(&mut self, page: &Page<'_>, a: &mut Vec<UiAction>) {
        let pen = &page.pen;
        let add = area(page.end - MAIN_TOUCH - 20.0 - ADD, 12.0, ADD, MAIN_TOUCH);
        self.pedal_head(page, "My devices", add.left() - 24.0, a);
        let mut open = None;
        if pen.button(add, "Add", Some(IconKind::Plus), Look::Ghost, true) {
            open = Some(PedalPage::Find);
        }
        let units = self.state.pedal.units.clone();
        let frame = Frame::down(pen, LEFT, TOP_BAR, frame::TOP).of(UNIT, units.len());
        let list = self.roll_page(pen, frame, true);
        let ink = &pen.clipped(list.seen);
        let ground = column(pen);
        let high = UNIT * units.len() as f32;
        let ground = area(ground.left(), list.first(), ground.width(), high);
        ink.fill(ground, 24.0, ink.p.raised);
        for (n, unit) in units.iter().enumerate() {
            let r = area(
                ground.left(),
                ground.top() + UNIT * n as f32,
                ground.width(),
                UNIT,
            );
            if n > 0 {
                let line = area(
                    r.left() + INSET,
                    r.top(),
                    r.width() - INSET * 2.0,
                    frame::LINE,
                );
                ink.fill(line, 0.0, ink.p.edge);
            }
            let lock = &self.state.pedal_lock;
            let words = unit_words(&self.state.pedal, lock, unit);
            // The words say which risk the second tap takes.
            let with_trial = lock.trials.contains(&unit.id);
            let goes = if lock.locked_units.contains(&unit.id) {
                Goes::Not
            } else if self.is_asked(&removal(unit.id)) {
                Goes::AfterThis
            } else {
                Goes::AfterTwo
            };
            let reach = |r: Rect| list.reach(r);
            match unit_row(ink, r, unit, words, goes, reach) {
                Some(Tapped::Use) => {
                    a.push(ask(PedalCommand::Use { id: unit.id }));
                    open = Some(PedalPage::Main);
                }
                Some(Tapped::Rename) => {
                    self.pedal_view.text = unit.name.clone();
                    open = Some(PedalPage::Rename(unit.id));
                }
                Some(Tapped::Remove) if self.second_tap(&removal(unit.id)) => {
                    let id = unit.id;
                    a.push(ask(PedalCommand::Remove { id, with_trial }));
                }
                Some(Tapped::Remove) | None => {}
            }
        }
        if let Some(open) = open {
            self.pedal_open(open);
        }
    }

    /// Own names for the modes: they are kept here and never go to the unit.
    pub(super) fn draw_pedal_mode_names(&mut self, page: &Page<'_>, a: &mut Vec<UiAction>) {
        self.pedal_head(page, "Names of the modes", page.end - MAIN_TOUCH - 24.0, a);
        let pen = &page.pen;
        let mut group = Group::new(pen, frame::TOP, PedalMode::ALL.len());
        let mut chosen = None;
        for mode in PedalMode::ALL {
            let name = mode_name(&self.state.pedal, mode).to_owned();
            let own = name != mode.name();
            let hint = own.then(|| format!("{} on the unit", mode.name()));
            let end = End::Leads("");
            if group.row_of(
                pen,
                ("pedal-name", mode.name()),
                &name,
                hint.as_deref(),
                end,
                true,
            ) {
                chosen = Some((mode, if own { name } else { String::new() }));
            }
        }
        let top = frame::TOP + ROW * PedalMode::ALL.len() as f32 + 24.0;
        let r = area(
            frame::LEFT + INSET,
            top,
            page.end - frame::LEFT - INSET * 2.0,
            100.0,
        );
        let words = "Your names show only here. The unit keeps its own.";
        pen.paragraph(r, words, BODY, pen.p.text_dim);
        if let Some((mode, name)) = chosen {
            self.pedal_view.text = name;
            self.pedal_open(PedalPage::ModeName(mode));
        }
    }

    pub(super) fn draw_pedal_about(&mut self, page: &Page<'_>, a: &mut Vec<UiAction>) {
        self.pedal_head(page, "About the modes", page.end - MAIN_TOUCH - 24.0, a);
        let p = &page.pen.p;
        let left = frame::LEFT;
        for (n, (mode, first, then)) in MODES.into_iter().enumerate() {
            let top = 140.0 + ABOUT * n as f32;
            curve::small(page, area(left, top + 12.0, 176.0, 104.0), mode);
            let x = left + 224.0;
            let name = mode_name(&self.state.pedal, mode);
            let room = if page.wide { 270.0 } else { 180.0 };
            let (middle, cy) = (Align2::LEFT_CENTER, top + 64.0);
            page.pen.bold(x, cy, middle, name, CONTROL, p.text, room);
            let x = x + room + 26.0;
            if page.wide {
                let words = format!("{first} {then}");
                page.put([x, cy + 12.0], Side::Left, &words, WORDS, p.text);
            } else {
                page.put([x, cy - 12.0], Side::Left, first, WORDS, p.text);
                page.put([x, cy + 36.0], Side::Left, then, WORDS, p.text_dim);
            }
        }
        let mut y = 140.0 + ABOUT * 4.0 + 42.0;
        for line in page.lines(ABOUT_WORDS, WORDS, page.end - left) {
            page.put([left, y], Side::Left, &line, WORDS, p.text_dim);
            y += 44.0;
        }
    }

    pub(super) fn draw_pedal_help(&mut self, page: &Page<'_>, a: &mut Vec<UiAction>) {
        self.pedal_head(page, "Help", page.end - MAIN_TOUCH - 24.0, a);
        let p = &page.pen.p;
        for (n, line) in HELP.iter().enumerate() {
            let cy = 206.0 + 132.0 * n as f32;
            let c = [frame::LEFT + 32.0, cy];
            page.draw(|form| form.ring(c, 32.0, 2.5, page.ink.faint(0.45)));
            let number = (n + 1).to_string();
            page.put([c[0], cy + 13.0], Side::Middle, &number, STRONG, p.text);
            let x = frame::LEFT + 104.0;
            let lines = page.lines(line, WORDS, page.end - x);
            let first = cy + 12.0 - 23.0 * (lines.len() as f32 - 1.0);
            for (k, line) in lines.iter().enumerate() {
                page.put(
                    [x, first + 46.0 * k as f32],
                    Side::Left,
                    line,
                    WORDS,
                    p.text,
                );
            }
        }
    }
}

/// What was tapped of a unit.
enum Tapped {
    Use,
    Rename,
    Remove,
}

/// Whether a unit can be removed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goes {
    /// It is locked: without it here nothing could unlock it.
    Not,
    AfterTwo,
    /// The first tap is done.
    AfterThis,
}

/// One unit: its name and how it is, and its two buttons.
fn unit_row(
    pen: &Pen<'_>,
    r: Rect,
    unit: &PedalUnit,
    words: &str,
    goes: Goes,
    reach: impl Fn(Rect) -> Option<Rect>,
) -> Option<Tapped> {
    let (p, cy, id) = (&pen.p, r.center().y, unit.id);
    let [wide, high] = PILL;
    let remove = around(r.right() - 20.0 - wide / 2.0, cy, wide, high);
    let rename = remove.translate(egui::vec2(-wide - PILLS_APART, 0.0));
    let body = r.with_max_x(rename.left() - PILLS_APART);
    let mut tapped = None;
    if let Some(part) = reach(body).filter(|_| !unit.in_use) {
        let response = pen.hit(part, ("pedal-unit", id));
        pen.press(r, 24.0, &response);
        if response.clicked() {
            tapped = Some(Tapped::Use);
        }
    }
    let mark = r.left() + INSET + 24.0;
    if unit.in_use {
        pen.icon(IconKind::Check, mark, cy, 48.0, p.accent);
    }
    let (x, left) = (mark + 48.0, Align2::LEFT_CENTER);
    let room = body.right() - x;
    pen.text(x, cy - 22.0, left, &unit.name, CONTROL, p.text, room);
    pen.text(x, cy + 26.0, left, words, MIN_TEXT, p.text_dim, room);
    let red = (p.danger_fill, egui::Color32::WHITE);
    let plain = (p.surface_hi, p.text);
    let asks = goes == Goes::AfterThis;
    for (pill, word, (ground, ink), what) in [
        (rename, "Rename", plain, Tapped::Rename),
        (
            remove,
            if asks { "Tap again" } else { "Remove" },
            if asks { red } else { plain },
            Tapped::Remove,
        ),
    ] {
        let target = Rect::from_x_y_ranges(pill.x_range().expand(PILLS_APART / 2.0), r.y_range());
        let salt = ("pedal-pill", matches!(what, Tapped::Remove), id);
        let off = goes == Goes::Not && matches!(what, Tapped::Remove);
        let response = reach(target).filter(|_| !off);
        let response = response.map(|part| pen.hit(part, salt));
        if off {
            pen.edge(pill, high / 2.0);
        } else {
            pen.fill(pill, high / 2.0, ground);
        }
        let ink = if off { p.text_dim } else { ink };
        if let Some(response) = &response {
            pen.press_on(pill, high / 2.0, response, ground);
        }
        let c = pill.center();
        pen.text(
            c.x,
            c.y,
            Align2::CENTER_CENTER,
            word,
            BODY,
            ink,
            wide - 20.0,
        );
        if response.is_some_and(|r| r.clicked()) {
            tapped = Some(what);
        }
    }
    tapped
}

/// The brightness of the lights on the unit, from 0 to `most`, with minus and plus.
fn brightness(page: &Page<'_>, r: Rect, step: Option<u8>, most: u8, asked: bool) -> Option<u8> {
    let (pen, cy) = (&page.pen, r.center().y);
    let p = &pen.p;
    let left = Align2::LEFT_CENTER;
    let hint = match step {
        None => "The unit has not said how it is".to_owned(),
        Some(_) if asked => "Asking the unit".to_owned(),
        Some(0) => "Off".to_owned(),
        Some(step) => format!("{step} of {most}"),
    };
    let x = r.left() + INSET;
    let room = r.width() * 0.45;
    pen.text(
        x,
        cy - 20.0,
        left,
        "Lights on the unit",
        CONTROL,
        p.text,
        room,
    );
    pen.text(x, cy + 24.0, left, &hint, MIN_TEXT, p.text_dim, room);
    let (side, bars) = (90.0, 220.0);
    let plus = around(r.right() - 20.0 - side / 2.0, cy, side, side);
    let minus = plus.translate(egui::vec2(-side - bars - 32.0, 0.0));
    let mut wanted = None;
    for (button, icon, up) in [
        (minus, IconKind::Minus, false),
        (plus, IconKind::Plus, true),
    ] {
        let next = step.and_then(|step| {
            let next = if up {
                step.checked_add(1)
            } else {
                step.checked_sub(1)
            };
            next.filter(|next| *next <= most)
        });
        let response = next.map(|_| pen.hit(button, ("pedal-light", up)));
        let ink = if let Some(response) = &response {
            pen.fill(button, side / 2.0, p.surface_hi);
            pen.press_on(button, side / 2.0, response, p.surface_hi);
            p.text
        } else {
            pen.edge(button, side / 2.0);
            p.text_dim.gamma_multiply(0.6)
        };
        let c = button.center();
        pen.icon(icon, c.x, c.y, 42.0, ink);
        if response.is_some_and(|r| r.clicked()) {
            wanted = wanted.or(next);
        }
    }
    let count = usize::from(most).min(20);
    let each = bars / count.max(1) as f32;
    page.draw(|form| {
        for n in 0..count {
            let x = minus.right() + 16.0 + each * n as f32 + 3.0;
            let lit = step.is_some_and(|step| n * usize::from(most) < usize::from(step) * count);
            let ink = if lit { p.accent } else { page.ink.faint(0.22) };
            form.slab(area(x, cy - 17.0, each - 6.0, 34.0), 6.0, ink);
        }
    });
    wanted
}
