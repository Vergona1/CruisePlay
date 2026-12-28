//! The app of the throttle controller at the gas pedal: its mode and level as one large
//! curve with the controls below it, and the pages around that ([`pages`], [`add`]).
//!
//! What stands on the page is what the unit said, or what was asked of it and is marked as
//! such: a thin line means asked, a full one confirmed. Nothing here depends on whether the
//! vehicle moves: the word about the foot on the gas is a hint, not a lock.

mod add;
mod curve;
mod pages;

use carlink_core::{
    PedalCommand, PedalFavourite, PedalLevel, PedalLink, PedalMode, PedalProof, PedalSerial,
    PedalStatus, ShellCommand,
};
use egui::{Align2, Color32, Rect, Ui};

use crate::app::{ShellApp, UiAction};
use crate::icons::IconKind;
use crate::keyboard::Keyboard;
use crate::layout::Layout;
use crate::motion::Motion;
use crate::screen::Screen;
use crate::screen::grid::{Pen, area, around};
use crate::sizes::{BODY, CONTROL, MAIN_TOUCH, MIN_TEXT, SMALL_TEXT, frame};
use crate::theme::Palette;
use crate::ui::ink::{Font, MODE, MODE_WIDE, Page, SAYING, SAYING_SMALL, STATE, Side, WORDS};
use crate::ui::search::rows;
use crate::ui::widgets::Look;

use curve::{Curve, Shown};

/// The favourites stand beside the curve from this width on, else below everything.
const WIDE_FROM: f32 = 1700.0;
/// The button at the top right.
const OPTIONS: f32 = 230.0;
/// Room between two rows of controls, and between a button and what it changes.
const ROW_GAP: f32 = 18.0;
const GAP: f32 = 14.0;
/// Width of the favourites beside the curve, and the height of one of them there.
const BESIDE: f32 = 420.0;
const BESIDE_HIGH: f32 = 92.0;
/// Corners of a favourite and its height below the controls.
const CHIP_RADIUS: f32 = 28.0;
const CHIP: f32 = 96.0;
/// The unit keeps no more of them (`carlink-pedal`).
const MAX_FAVOURITES: usize = 6;
/// The line that the last words stand on.
const FOOT: f32 = 842.0;
/// The same for two lines.
const FOOT_HIGH: f32 = 826.0;
const FOOT_LOW: f32 = 866.0;
/// An answer to "add this unit" that says nothing new is there after this long, ms.
const ADDED_MS: u64 = 1_500;
/// The search counts as begun for this long before the daemon has said so, ms.
const LOOK_MS: u64 = 2_000;
/// Longest name of a unit or a mode (`carlink-pedal`).
const MAX_NAME: usize = 30;

/// Calm and kind to the gas: it is said once, and nothing waits for it.
const HINT: &str = "Lift off the gas before you change this";

/// One page of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PedalPage {
    /// The curve, the modes, the levels and the favourites.
    #[default]
    Main,
    /// Everything about the unit that is not needed every day.
    Options,
    Devices,
    /// The three steps of adding: which unit, its number, its name.
    Find,
    Digits,
    Name,
    /// Another name for a unit.
    Rename(u32),
    ModeNames,
    ModeName(PedalMode),
    About,
    Help,
}

impl PedalPage {
    /// The page has the keyboard with the letters.
    fn has_keyboard(self) -> bool {
        matches!(self, Self::Name | Self::Rename(_) | Self::ModeName(_))
    }
}

/// A unit that is being added: what was there before, and since when.
#[derive(Debug)]
struct Adding {
    units: usize,
    failures: u64,
    since: u64,
}

/// What the app keeps from one picture to the next.
#[derive(Debug, Default)]
pub(crate) struct PedalView {
    page: PedalPage,
    /// The first unit is to be added: nobody chose this page.
    first: bool,
    /// The unit that was picked: its number in the search, and what it calls itself.
    chosen: Option<(u32, String)>,
    /// The six digits while they are typed. `Debug` hides them, and they are wiped.
    serial: PedalSerial,
    /// Somebody went on with too few of them.
    short: bool,
    /// The name of the new unit.
    name: String,
    /// The other name that is typed: of a unit or a mode.
    text: String,
    adding: Option<Adding>,
    /// When the daemon was asked to look for units, while it is to do so.
    looks: Option<u64>,
    /// It has begun, so that its end can be told from its beginning.
    looked: bool,
    /// The mode that was shown when the finger came down on this page. It is gone once
    /// another one is shown: what the finger does then was meant for the mode before.
    held: Option<PedalMode>,
    /// Where a finger that moves over the levels is.
    drag: Option<PedalLevel>,
    curve: Curve,
}

impl PedalView {
    /// How many steps this page is behind the main one, and what tells it from its
    /// neighbours.
    pub(crate) fn place(&self) -> (usize, String) {
        let steps = match self.page {
            PedalPage::Main => 0,
            PedalPage::Find if self.first => 0,
            PedalPage::Options => 1,
            PedalPage::Devices | PedalPage::ModeNames | PedalPage::About | PedalPage::Help => 2,
            PedalPage::Find | PedalPage::Rename(_) | PedalPage::ModeName(_) => 3,
            PedalPage::Digits => 4,
            PedalPage::Name => 5,
        };
        (steps, format!("{:?}", self.page))
    }

    /// What a tap can change on these pages without a command.
    #[cfg(test)]
    pub(crate) fn seen(&self) -> (PedalPage, usize, bool) {
        (self.page, self.serial.expose().len(), self.short)
    }

    /// The keyboard is on the page.
    pub(crate) fn typing(&self) -> bool {
        self.page.has_keyboard()
    }

    /// Remembers in which mode the finger came down. A drag ends with that mode.
    fn follow_finger(&mut self, ui: &Ui, mode: Option<PedalMode>) {
        if ui.input(|input| input.pointer.primary_pressed()) {
            self.held = mode;
        } else if self.held != mode {
            (self.held, self.drag) = (None, None);
        }
    }

    /// Nothing that was typed stays.
    fn forget_typed(&mut self) {
        self.serial = PedalSerial::default();
        self.name.clear();
        (self.chosen, self.short, self.adding) = (None, false, None);
    }
}

fn ask(command: PedalCommand) -> UiAction {
    UiAction::Send(ShellCommand::Pedal(command))
}

/// A level with a real minus.
fn signed(level: PedalLevel) -> String {
    level.to_string().replace('-', "\u{2212}")
}

fn mode_place(mode: PedalMode) -> usize {
    PedalMode::ALL.iter().position(|m| *m == mode).unwrap_or(0)
}

/// How the name of a mode is written here.
fn mode_name(status: &PedalStatus, mode: PedalMode) -> &str {
    status
        .unit()
        .map_or(mode.name(), |unit| unit.mode_name(mode))
}

/// The unit takes orders, and says what it does.
fn is_ready(status: &PedalStatus) -> bool {
    status.commands_known && status.link == PedalLink::Ready && status.on != Some(false)
}

/// What stands in place of the curve while nothing can be changed: a name for the state and
/// a sentence, and the way out if there is one here.
fn state_words(status: &PedalStatus) -> (&'static str, String, Option<Way>) {
    let trouble = || status.trouble.clone();
    if !status.commands_known {
        let words = "Your unit is saved. CruisePlay does not know its commands yet, so nothing \
                     can be changed from here for now.";
        return ("Not ready yet", words.to_owned(), None);
    }
    if status.serial == PedalProof::Refused {
        let words = "The unit did not take it. The six digits are on its back.";
        return ("Check the number", words.to_owned(), Some(Way::Number));
    }
    if status.waits_for_music {
        let words = "Music from your phone plays over the same radio, so the search waits.";
        return ("Not connected", words.to_owned(), Some(Way::Search));
    }
    let (title, words) = match status.link {
        PedalLink::Off => ("Bluetooth is off", "It runs while the car is connected."),
        PedalLink::Searching => (
            "Looking for it",
            "The unit is on only while the vehicle is.",
        ),
        PedalLink::Connecting => ("Connecting", "The unit is there. One moment."),
        PedalLink::Ready => ("The unit is off", "Switch it on at the unit itself."),
        PedalLink::Gone | PedalLink::UnknownDevice => (
            "Out of reach",
            "It is on only while the vehicle is, and it talks to one device at a time. Close \
             the maker's app on your phone.",
        ),
    };
    let own = matches!(status.link, PedalLink::Off)
        .then(trouble)
        .flatten();
    let way = matches!(status.link, PedalLink::Gone).then_some(Way::Search);
    (title, own.unwrap_or_else(|| words.to_owned()), way)
}

/// What helps when the unit does not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Its serial number is typed again.
    Number,
    /// It is searched for at once, also beside music.
    Search,
}

/// Where everything on the main page is, in design pixels.
struct Places {
    /// The curve: its left and right end, its top and its foot.
    plot: Rect,
    modes: Rect,
    levels: Rect,
    /// The favourites, and the button that keeps what is set now.
    star: Rect,
    chips: [Rect; MAX_FAVOURITES],
}

impl Places {
    fn new(page: &Page<'_>) -> Self {
        let (left, width) = (frame::LEFT, page.end - frame::LEFT);
        let row = |top: f32, high: f32| area(left, top, width, high);
        if page.wide {
            let x = page.end - BESIDE;
            let cell = (BESIDE - GAP) / 2.0;
            let chip = |n: usize| {
                let (column, line) = ((n % 2) as f32, (n / 2) as f32);
                area(
                    x + (cell + GAP) * column,
                    222.0 + (BESIDE_HIGH + 12.0) * line,
                    cell,
                    BESIDE_HIGH,
                )
            };
            return Self {
                plot: area(left, 148.0, x - 72.0 - left, 354.0),
                modes: row(540.0, 108.0),
                levels: row(666.0, 108.0),
                star: area(page.end - 90.0, 124.0, 90.0, 90.0),
                chips: std::array::from_fn(chip),
            };
        }
        let levels = row(442.0 + MAIN_TOUCH + ROW_GAP, MAIN_TOUCH);
        let top = levels.bottom() + ROW_GAP;
        let cell = (width - CHIP - GAP * MAX_FAVOURITES as f32) / MAX_FAVOURITES as f32;
        let chip = |n: usize| {
            let x = left + CHIP + GAP + (cell + GAP) * n as f32;
            area(x, top, cell, CHIP)
        };
        Self {
            plot: area(left, 154.0, width - 14.0, 258.0),
            modes: row(442.0, MAIN_TOUCH),
            levels,
            star: area(left, top, CHIP, CHIP),
            chips: std::array::from_fn(chip),
        }
    }
}

impl ShellApp {
    /// The app is opened: at its curve, or at adding a unit when there is none.
    pub(crate) fn pedal_begin(&mut self) {
        let status = &self.state.pedal;
        let none = status.units.is_empty();
        if !none && status.commands_known && !matches!(status.link, PedalLink::Ready) {
            // Who opens the page wants it now, and not at the end of a pause.
            self.send(ShellCommand::Pedal(PedalCommand::Seek));
        }
        let view = &mut self.pedal_view;
        view.forget_typed();
        view.first = none;
        view.page = if none {
            PedalPage::Find
        } else {
            PedalPage::Main
        };
    }

    /// Shows another page of the app.
    fn pedal_open(&mut self, page: PedalPage) {
        self.list = Default::default();
        self.forgets = None;
        self.pedal_view.page = page;
        self.pedal_view.drag = None;
        if page.has_keyboard() {
            self.keyboard = Keyboard::new();
            self.repeat.release();
        }
    }

    /// One step back within the app. `false` on its first page.
    pub(crate) fn pedal_back(&mut self) -> bool {
        let first = self.state.pedal.units.is_empty();
        let to = match self.pedal_view.page {
            PedalPage::Main => return false,
            PedalPage::Find if first => return false,
            PedalPage::Options => PedalPage::Main,
            PedalPage::Digits => PedalPage::Find,
            PedalPage::Name => PedalPage::Digits,
            _ if first => PedalPage::Find,
            PedalPage::Devices | PedalPage::ModeNames | PedalPage::About | PedalPage::Help => {
                PedalPage::Options
            }
            PedalPage::Find | PedalPage::Rename(_) => PedalPage::Devices,
            PedalPage::ModeName(_) => PedalPage::ModeNames,
        };
        self.pedal_open(to);
        true
    }

    /// Follows what the daemon says of the unit: a search that is wanted, a unit that was
    /// added or is gone.
    pub(crate) fn watch_pedal(&mut self, now_ms: u64) {
        let here = self.stack.current() == Screen::Pedal && self.centre_is_ours();
        let status = &self.state.pedal;
        let (units, failures) = (status.units.len(), self.state.pedal_failures);
        let none = units == 0;
        if here {
            let page = self.pedal_view.page;
            if let Some(adding) = &self.pedal_view.adding {
                // A unit that was there before gets its new number without a sign.
                let done = units != adding.units
                    || (!none && now_ms.saturating_sub(adding.since) >= ADDED_MS);
                if adding.failures != failures {
                    self.pedal_view.adding = None;
                } else if done {
                    self.pedal_view.forget_typed();
                    self.pedal_view.first = false;
                    self.pedal_open(PedalPage::Main);
                }
            } else if self.pedal_view.first && !none {
                // They were only told after the page was opened.
                self.pedal_view.first = false;
                self.pedal_open(PedalPage::Main);
            } else if none && !self.pedal_view.first {
                self.pedal_view.first = true;
                self.pedal_open(PedalPage::Find);
            } else if let PedalPage::Rename(id) = page
                && !status.units.iter().any(|unit| unit.id == id)
            {
                self.pedal_open(PedalPage::Devices);
            }
        }
        let wanted = here && self.pedal_view.page == PedalPage::Find && self.state.connected;
        let looking = self.state.pedal.looking;
        match (wanted, self.pedal_view.looks) {
            (true, None) => self.pedal_look(now_ms),
            (false, Some(_)) => {
                self.pedal_view.looks = None;
                self.send(ShellCommand::Pedal(PedalCommand::Look { on: false }));
            }
            _ => {}
        }
        self.pedal_view.looked |= wanted && looking;
    }

    /// Asks the daemon to look for units.
    fn pedal_look(&mut self, now_ms: u64) {
        (self.pedal_view.looks, self.pedal_view.looked) = (Some(now_ms), false);
        self.send(ShellCommand::Pedal(PedalCommand::Look { on: true }));
    }

    /// One of the pages for the tests and pictures of the demo.
    pub(crate) fn show_pedal_page(&mut self, name: &str) -> bool {
        if name == "home-pedal" {
            let (key, value) = ("pedal.enabled".to_owned(), true.into());
            self.send(ShellCommand::SetSetting { key, value });
            return true;
        }
        let Some(name) = name.strip_prefix("pedal") else {
            return false;
        };
        let Some(status) = crate::demo::pedal::special(name) else {
            return false;
        };
        if name.is_empty() {
            // The unit of the demo answers.
            self.open(Screen::Pedal);
        } else {
            self.still_demo();
            self.show_pedal(status.clone());
            self.open(Screen::Pedal);
            // Opening it looks for a unit that is away, which is another picture.
            self.show_pedal(status);
        }
        let now = self.now_ms();
        let view = &mut self.pedal_view;
        // Nothing is asked of the demo, which would change this picture.
        view.looks = name.starts_with("-find").then_some(now);
        view.looked = true;
        let unit = self.state.pedal.units.first().map_or(0, |unit| unit.id);
        let digits = match name {
            "-digits" => "123",
            "-digits-short" => "12",
            "-digits-all" | "-name" | "-adding" => "123456",
            _ => "",
        };
        view.serial = PedalSerial::new(digits);
        view.short = name == "-digits-short";
        if !digits.is_empty() {
            view.chosen = Some((1, "Pedal unit".to_owned()));
        }
        let page = match name {
            "-options" | "-options-new" => PedalPage::Options,
            "-devices" | "-remove" => PedalPage::Devices,
            "-rename" => PedalPage::Rename(unit),
            "-modes" => PedalPage::ModeNames,
            "-mode-name" => PedalPage::ModeName(PedalMode::Eco),
            "-about" => PedalPage::About,
            "-help" => PedalPage::Help,
            "-find" | "-find-none" | "-find-ended" | "-find-first" => PedalPage::Find,
            "-digits" | "-digits-short" | "-digits-all" => PedalPage::Digits,
            "-name" | "-adding" => PedalPage::Name,
            _ => return true,
        };
        self.pedal_open(page);
        let view = &mut self.pedal_view;
        match name {
            "-rename" => view.text = "My truck".to_owned(),
            "-mode-name" => view.text = "Snow".to_owned(),
            "-name" | "-adding" => view.name = "My truck".to_owned(),
            "-remove" => self.forgets = Some((pages::removal(unit), now)),
            _ => {}
        }
        if name == "-adding" {
            self.pedal_view.adding = Some(Adding {
                units: 0,
                failures: self.state.pedal_failures,
                since: now,
            });
        }
        true
    }

    pub(crate) fn draw_pedal(
        &mut self,
        ui: &mut Ui,
        l: &Layout,
        p: &Palette,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        let pen = Pen::new(ui, l, p);
        let (wide, end) = (pen.g.width >= WIDE_FROM, rows::right(&pen.g));
        let page = &Page::new(pen, p, wide, end);
        match self.pedal_view.page {
            PedalPage::Main => self.draw_pedal_main(page, a),
            PedalPage::Options => self.draw_pedal_options(page, a),
            PedalPage::Devices => self.draw_pedal_devices(page, a),
            PedalPage::Find => self.draw_pedal_find(page, a, now_ms),
            PedalPage::Digits => self.draw_pedal_digits(page, a),
            PedalPage::Name | PedalPage::Rename(_) | PedalPage::ModeName(_) => {
                self.draw_pedal_name(page, l, a, now_ms);
            }
            PedalPage::ModeNames => self.draw_pedal_mode_names(page, a),
            PedalPage::About => self.draw_pedal_about(page, a),
            PedalPage::Help => self.draw_pedal_help(page, a),
        }
    }

    /// The top of every page but the first: back, its title, and the way to the first one.
    fn pedal_head(&mut self, page: &Page<'_>, title: &str, right: f32, a: &mut Vec<UiAction>) {
        let pen = &page.pen;
        let first = self.pedal_view.first && self.pedal_view.page == PedalPage::Find;
        if !first && pen.back_circle() {
            a.push(UiAction::Back);
        }
        pen.title(title, !first, right);
        if self.pedal_close(page) {
            self.pedal_open(PedalPage::Main);
        }
    }

    /// The cross at the top right that leads to the first page. Without a unit there is no
    /// such page.
    fn pedal_close(&self, page: &Page<'_>) -> bool {
        if self.state.pedal.units.is_empty() {
            return false;
        }
        let (pen, side) = (&page.pen, MAIN_TOUCH);
        let r = area(page.end - side, 12.0, side, side);
        let response = pen.hit(r, "pedal-close");
        pen.glass(r, side / 2.0);
        pen.press(r, side / 2.0, &response);
        let c = r.center();
        pen.icon(IconKind::Close, c.x, c.y, 48.0, pen.p.text);
        response.clicked()
    }

    fn draw_pedal_main(&mut self, page: &Page<'_>, a: &mut Vec<UiAction>) {
        let pen = &page.pen;
        let places = Places::new(page);
        let status = &self.state.pedal;
        let (view, motion) = (&mut self.pedal_view, &mut self.motion);
        let ready = is_ready(status);
        head(page, status);
        let mut open = None;
        let button = area(page.end - OPTIONS, 12.0, OPTIONS, MAIN_TOUCH);
        if pen.button(button, "Options", None, Look::Ghost, true) {
            open = Some(PedalPage::Options);
        }

        let mode = status.mode.filter(|_| ready);
        view.follow_finger(page.pen.ui, mode);
        let level = view.drag.or(status.level).filter(|_| ready);
        let sure = !(status.asked.mode || status.asked.level || view.drag.is_some());
        let shown = Shown::follow(motion, mode, level, sure);
        view.curve.draw(page, places.plot, &shown);
        let rgb = shown.rgb(page.ink.day);
        match mode {
            Some(mode) => {
                let name = mode_name(status, mode);
                saying(page, places.plot, name, level, rgb);
            }
            None if ready => {
                let at = [places.plot.center().x, places.plot.center().y];
                let font = if page.wide { SAYING } else { SAYING_SMALL };
                page.put(at, Side::Middle, "Asking the unit", font, pen.p.text_dim);
            }
            None => match unready(page, places.plot, status) {
                Some(Way::Number) => open = Some(PedalPage::Find),
                Some(Way::Search) => a.push(ask(PedalCommand::Seek)),
                None => {}
            },
        }
        if let Some(tapped) = modes(page, motion, places.modes, status, mode, rgb) {
            a.push(ask(PedalCommand::SetMode { mode: tapped }));
        }
        if let Some(command) = levels(page, motion, places.levels, view, status, mode, rgb) {
            a.push(ask(command));
        }
        if let Some(command) = favourites(page, &places, status, ready) {
            a.push(ask(command));
        }
        foot(page, status, ready);
        if let Some(open) = open {
            self.pedal_open(open);
        }
    }
}

/// The name of the unit, and how it is: a full dot when all is well, a ring while something
/// is asked or missing. The word says the same.
fn head(page: &Page<'_>, status: &PedalStatus) {
    let p = &page.pen.p;
    let name = status.unit().map_or("Pedal Commander", |u| u.name.as_str());
    let (word, good) = match status.link {
        _ if !status.commands_known => ("Not ready yet", false),
        _ if status.waits_for_music => ("Waiting", false),
        PedalLink::Ready if status.on == Some(false) => ("Off", false),
        PedalLink::Ready if status.asked.any() => ("Asking", false),
        PedalLink::Ready if status.made_up => ("Ready, made up", true),
        PedalLink::Ready => ("Ready", true),
        PedalLink::Connecting => ("Connecting", false),
        PedalLink::Searching => ("Looking", false),
        PedalLink::Off => ("Bluetooth off", false),
        PedalLink::Gone | PedalLink::UnknownDevice => ("Out of reach", false),
    };
    let left = frame::LEFT;
    let word_wide = page.width(word, WORDS) + 60.0;
    let room = page.end - OPTIONS - 32.0 - left - word_wide - 28.0;
    page.pen.bold(
        left,
        frame::TITLE_CY,
        Align2::LEFT_CENTER,
        name,
        STATE.size,
        p.text,
        room,
    );
    let wide = page.pen.width_bold(name, STATE.size).min(room);
    let x = left + wide + 42.0;
    let (at, ink) = ([x, frame::TITLE_CY + 6.0], page.ink);
    page.draw(|form| {
        if good {
            form.disc(at, 9.0, ink.well(1.0));
        } else {
            form.ring(at, 8.0, 3.5, p.text_dim);
        }
    });
    page.put([x + 24.0, 82.0], Side::Left, word, WORDS, p.text_dim);
}

/// The mode and its level, large, in the corner that no curve reaches.
fn saying(page: &Page<'_>, plot: Rect, name: &str, level: Option<PedalLevel>, rgb: [u8; 3]) {
    let font: Font = if page.wide { MODE_WIDE } else { MODE };
    let (mut right, y) = (plot.right() - 8.0, plot.bottom() - 30.0);
    if let Some(level) = level {
        let ink = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        let words = signed(level);
        // A place for the widest one, so that the name stands still.
        let cell = page.width("+4", font).max(page.width("\u{2212}4", font));
        page.figures([right - cell, y], Side::Left, &words, font, ink);
        right -= cell + font.size * 0.24;
    }
    let room = plot.width() * 0.56;
    // An own name may be long: then it is written smaller, and cut only at the end.
    let font = [font, SAYING, SAYING_SMALL]
        .into_iter()
        .find(|font| page.width(name, *font) <= room);
    match font {
        Some(font) => {
            page.put([right, y], Side::Right, name, font, page.pen.p.text);
        }
        None => page.cut([right, y], Side::Right, name, page.pen.p.text, room),
    }
}

/// What is wrong, in place of the curve, and the way out when its button was tapped.
fn unready(page: &Page<'_>, plot: Rect, status: &PedalStatus) -> Option<Way> {
    let (title, sentence, way) = state_words(status);
    let (p, cx) = (&page.pen.p, plot.center().x);
    let font = if page.wide { SAYING } else { SAYING_SMALL };
    let lines = page.lines(&sentence, WORDS, plot.width().min(1040.0));
    let high = 60.0 + 46.0 * lines.len() as f32 + if way.is_some() { 120.0 } else { 0.0 };
    // The button stays above the line of the curve.
    let button_end = 14.0 + 46.0 * lines.len() as f32 + 74.0 + 46.0;
    let mut y = plot.center().y - high / 2.0 + 44.0;
    if way.is_some() {
        y = y.min(plot.bottom() - 16.0 - button_end);
    }
    page.put([cx, y], Side::Middle, title, font, p.text);
    y += 14.0;
    for line in &lines {
        y += 46.0;
        page.put([cx, y], Side::Middle, line, WORDS, p.text_dim);
    }
    let button = around(cx, y + 74.0, 380.0, 92.0);
    let words = match way? {
        Way::Number => "Type it again",
        Way::Search => "Look for it now",
    };
    let pen = &page.pen;
    way.filter(|_| pen.button(button, words, None, Look::Primary, true))
}

/// The ground of a row of choices.
fn track(pen: &Pen<'_>, r: Rect) {
    let radius = r.height() / 2.0;
    pen.fill(r, radius, pen.p.key);
    pen.edge(r, radius);
}

/// The mark of what is chosen: full when the unit has said so, a mere outline before.
fn thumb(page: &Page<'_>, r: Rect, rgb: [u8; 3], sure: bool, share: f32) {
    let (pen, radius) = (&page.pen, r.height() / 2.0);
    let ink = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    if sure {
        let fill = if page.ink.day { 0.20 } else { 0.30 };
        pen.fill(r, radius, ink.gamma_multiply(fill * share));
    }
    let line = pen.g.rect(r);
    let stroke = egui::Stroke::new(pen.g.px(3.0).max(1.5), ink.gamma_multiply(share));
    let corner = egui::CornerRadius::same(pen.g.px(radius).min(255.0) as u8);
    pen.painter
        .rect_stroke(line, corner, stroke, egui::StrokeKind::Inside);
}

/// The four modes. Returns the one that was tapped.
fn modes(
    page: &Page<'_>,
    motion: &mut Motion,
    r: Rect,
    status: &PedalStatus,
    chosen: Option<PedalMode>,
    rgb: [u8; 3],
) -> Option<PedalMode> {
    let pen = &page.pen;
    let ready = is_ready(status);
    track(pen, r);
    let each = r.width() / PedalMode::ALL.len() as f32;
    let cell = |n: usize| area(r.left() + each * n as f32, r.top(), each, r.height());
    if let Some(mode) = chosen {
        let place = cell(mode_place(mode)).shrink(7.0);
        let c = place.center();
        let (off, share) = motion.tab("pedal-modes", pen.g.at(c.x, c.y));
        let place = place.translate(off / pen.g.px(1.0));
        thumb(page, place, rgb, !status.asked.mode, share);
    }
    let mut tapped = None;
    for (n, mode) in PedalMode::ALL.into_iter().enumerate() {
        let place = cell(n);
        let response = ready.then(|| pen.hit(place, ("pedal-mode", mode.name())));
        if let Some(response) = &response {
            pen.press_on(
                place.shrink(7.0),
                r.height() / 2.0 - 7.0,
                response,
                pen.p.key,
            );
        }
        let (c, middle) = (place.center(), Align2::CENTER_CENTER);
        let (name, room) = (mode_name(status, mode), each - 44.0);
        if chosen == Some(mode) {
            pen.bold(c.x, c.y, middle, name, CONTROL, pen.p.text, room);
        } else {
            pen.text(c.x, c.y, middle, name, CONTROL, quiet(pen, ready), room);
        }
        if response.is_some_and(|r| r.clicked()) {
            tapped = Some(mode);
        }
    }
    tapped
}

/// The colour of a word on a control: paler while the control does nothing.
fn quiet(pen: &Pen<'_>, ready: bool) -> Color32 {
    let ink = pen.p.text_dim;
    if ready { ink } else { ink.gamma_multiply(0.75) }
}

/// The nine levels with minus and plus at the outside. A tap on one is enough; a finger may
/// also move over them. `mode`: the one on the screen; without one there is nothing to set.
fn levels(
    page: &Page<'_>,
    motion: &mut Motion,
    r: Rect,
    view: &mut PedalView,
    status: &PedalStatus,
    mode: Option<PedalMode>,
    rgb: [u8; 3],
) -> Option<PedalCommand> {
    let ready = mode.is_some();
    // Only where the finger came down in the mode that is still there.
    let held = view.held;
    let (pen, side) = (&page.pen, r.height());
    let level = status.level.filter(|_| ready);
    let mut command = None;
    for (x, icon, by, end) in [
        (r.left(), IconKind::Minus, -1, PedalLevel::MIN),
        (r.right() - side, IconKind::Plus, 1, PedalLevel::MAX),
    ] {
        let on = level.is_some_and(|level| level != end);
        let button = area(x, r.top(), side, side);
        let response = on.then(|| pen.hit(button, ("pedal-step", by)));
        track(pen, button);
        if let Some(response) = &response {
            pen.press_on(button, side / 2.0, response, pen.p.key);
        }
        let ink = if on {
            pen.p.text
        } else {
            pen.p.text_dim.gamma_multiply(0.5)
        };
        let c = button.center();
        pen.icon(icon, c.x, c.y, 50.0, ink);
        if response.is_some_and(|r| r.clicked()) {
            command = held.map(|mode| PedalCommand::StepLevel { mode, by });
        }
    }

    let r = r
        .with_min_x(r.left() + side + GAP)
        .with_max_x(r.right() - side - GAP);
    track(pen, r);
    let all: Vec<PedalLevel> = (PedalLevel::MIN.get()..=PedalLevel::MAX.get())
        .filter_map(PedalLevel::new)
        .collect();
    let each = r.width() / all.len() as f32;
    let shown = view.drag.or(level);
    if let Some(place) = shown.and_then(|level| all.iter().position(|l| *l == level)) {
        let pill = area(r.left() + each * place as f32, r.top(), each, side);
        let pill = around(
            pill.center().x,
            pill.center().y,
            each.min(150.0) - 10.0,
            side - 14.0,
        );
        let c = pill.center();
        let (off, share) = motion.tab("pedal-levels", pen.g.at(c.x, c.y));
        let pill = pill.translate(off / pen.g.px(1.0));
        let sure = !status.asked.level && view.drag.is_none();
        thumb(page, pill, rgb, sure, share);
    }
    let mut moved = None;
    for (n, level) in all.iter().enumerate() {
        let place = area(r.left() + each * n as f32, r.top(), each, side);
        let response = ready.then(|| pen.hit(place, ("pedal-level", level.get())));
        let c = place.center();
        if let Some(response) = response.as_ref().filter(|r| !r.dragged()) {
            let pill = around(c.x, c.y, each.min(150.0) - 10.0, side - 14.0);
            pen.press_on(
                pill,
                pill.height().min(pill.width()) / 2.0,
                response,
                pen.p.key,
            );
        }
        let (words, middle) = (signed(*level), Align2::CENTER_CENTER);
        if shown == Some(*level) {
            pen.bold(c.x, c.y, middle, &words, CONTROL, pen.p.text, each);
        } else {
            pen.text(c.x, c.y, middle, &words, CONTROL, quiet(pen, ready), each);
        }
        let Some(response) = response else {
            continue;
        };
        if response.clicked() {
            command = held.map(|mode| PedalCommand::SetLevel {
                mode,
                level: *level,
            });
        } else if (response.dragged() || response.drag_stopped())
            && let Some(at) = response.interact_pointer_pos()
        {
            let x = pen.g.back(Rect::from_min_size(at, egui::Vec2::ZERO)).left();
            let under = ((x - r.left()) / each)
                .floor()
                .clamp(0.0, all.len() as f32 - 1.0);
            let under = all.get(under as usize).copied();
            if response.drag_stopped() {
                command = held
                    .zip(under)
                    .map(|(mode, level)| PedalCommand::SetLevel { mode, level });
            } else {
                moved = under.filter(|_| held.is_some());
            }
        }
    }
    view.drag = moved;
    command
}

/// The favourites, and the star that keeps what is set now or drops it again.
fn favourites(
    page: &Page<'_>,
    places: &Places,
    status: &PedalStatus,
    ready: bool,
) -> Option<PedalCommand> {
    let pen = &page.pen;
    let p = &pen.p;
    let list = status.unit().map_or(&[][..], |unit| &unit.favourites);
    let now = status.mode.zip(status.level).filter(|_| ready);
    let now = now.map(|(mode, level)| PedalFavourite { mode, level });
    let kept = now.is_some_and(|now| list.contains(&now));
    if page.wide {
        let x = places.chips[0].left();
        let cy = places.star.center().y;
        let room = places.star.left() - x;
        pen.bold(x, cy, Align2::LEFT_CENTER, "Favorites", BODY, p.text, room);
    }
    let mut command = None;
    let full = list.len() >= MAX_FAVOURITES && !kept;
    let (star, c) = (places.star, places.star.center());
    let can = now.is_some() && !full;
    let response = can.then(|| pen.hit(star, "pedal-star"));
    track(pen, star);
    if let Some(response) = &response {
        pen.press_on(star, star.height() / 2.0, response, p.key);
    }
    if kept {
        pen.icon(IconKind::Star, c.x, c.y, 54.0, p.accent);
    } else {
        let ink = if can {
            p.text
        } else {
            p.text_dim.gamma_multiply(0.5)
        };
        page.draw(|form| form.ring_path(&curve::star([c.x, c.y + 2.0], 25.0), 4.0, ink));
    }
    if let (Some(true), Some(favourite)) = (response.map(|r| r.clicked()), now) {
        command = Some(if kept {
            PedalCommand::RemoveFavourite { favourite }
        } else {
            PedalCommand::AddFavourite { favourite }
        });
    }
    if list.is_empty() {
        let r = places.chips[0].union(places.chips[MAX_FAVOURITES - 1]);
        if page.wide {
            let words = area(r.left(), r.top(), r.width(), 140.0);
            pen.paragraph(
                words,
                "The star keeps a mode with its level for one tap.",
                BODY,
                p.text_dim,
            );
        } else {
            let (left, cy) = (Align2::LEFT_CENTER, r.center().y);
            let words = "The star keeps this mode and level for one tap";
            pen.text(
                r.left() + 12.0,
                cy,
                left,
                words,
                BODY,
                p.text_dim,
                r.width(),
            );
        }
    }
    for (favourite, r) in list.iter().zip(places.chips) {
        let salt = ("pedal-chip", favourite.mode.name(), favourite.level.get());
        let on = now == Some(*favourite);
        // Where a tap would change nothing there is no button.
        let response = (ready && !on).then(|| pen.hit(r, salt));
        pen.fill(r, CHIP_RADIUS, p.key);
        let rgb = curve::rgb(mode_place(favourite.mode) as f32, page.ink.day);
        let ink = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        if on {
            let share = if page.ink.day { 0.16 } else { 0.24 };
            pen.fill(r, CHIP_RADIUS, ink.gamma_multiply(share));
        }
        pen.edge(r, CHIP_RADIUS);
        if let Some(response) = &response {
            pen.press_on(r, CHIP_RADIUS, response, p.key);
        }
        let (c, middle) = (r.center(), Align2::CENTER_CENTER);
        let name = mode_name(status, favourite.mode);
        let (name_ink, level_ink) = if ready {
            (p.text, ink)
        } else {
            (quiet(pen, false), quiet(pen, false))
        };
        let room = r.width() - 20.0;
        pen.text(c.x, c.y - 19.0, middle, name, MIN_TEXT, name_ink, room);
        pen.bold(
            c.x,
            c.y + 21.0,
            middle,
            &signed(favourite.level),
            SMALL_TEXT,
            level_ink,
            room,
        );
        if response.is_some_and(|r| r.clicked()) {
            command = Some(PedalCommand::Apply {
                favourite: *favourite,
            });
        }
    }
    command
}

/// The last words: the one about the gas, and above it what went wrong.
fn foot(page: &Page<'_>, status: &PedalStatus, ready: bool) {
    if !ready {
        return;
    }
    let (p, cx) = (&page.pen.p, (frame::LEFT + page.end) / 2.0);
    let Some(trouble) = &status.trouble else {
        page.put([cx, FOOT], Side::Middle, HINT, WORDS, p.text_dim);
        return;
    };
    // The way to try again is a tap, so the word about the gas counts here most.
    page.put([cx, FOOT_LOW], Side::Middle, HINT, WORDS, p.text_dim);
    let room = page.end - frame::LEFT - 70.0;
    let wide = page.width(trouble, WORDS).min(room);
    page.pen.icon(
        IconKind::Warning,
        cx - wide / 2.0 - 8.0,
        FOOT_HIGH - 12.0,
        40.0,
        p.warning,
    );
    page.cut(
        [cx + 26.0, FOOT_HIGH],
        Side::Middle,
        trouble,
        p.warning,
        room,
    );
}

#[cfg(test)]
mod tests;
