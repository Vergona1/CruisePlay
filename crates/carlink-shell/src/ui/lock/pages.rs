//! The way to the lock: its page in the settings, with the PIN and the button that locks,
//! and the page with the number pad behind it.
//!
//! For another page of ours that wants to lead here: [`ShellApp::open_pedal_lock`], and
//! [`ShellApp::pedal_lock_says`] for the value of its row.

use std::time::Duration;

use carlink_core::{
    LockAbility, LockNote, LockStep, PedalLockCommand, PedalLockStatus, ShellCommand, UnitLock,
};
use egui::{Align2, Color32};

use crate::app::{ShellApp, UiAction};
use crate::icons::IconKind;
use crate::motion::STEP;
use crate::screen::grid::{Pen, area};
use crate::screen::{Screen, SettingsPage};
use crate::sizes::settings::LEFT;
use crate::sizes::{BODY, CONTROL, TITLE};
use crate::theme::Palette;
use crate::ui::settings::{Button, End, FIRST, Group, column};

use super::pad::{Shown, Typed, centred};
use super::sign::{Metal, Ring, ring};
use super::{LockAnswer, wait_words, wrong_words};

/// So long the button is held before the PIN is asked, ms.
pub(super) const HOLD_MS: u64 = 1_200;
/// The button, and from the rows to it.
const HOLD: [f32; 2] = [640.0, 116.0];
const HOLD_GAP: f32 = 48.0;
/// The number pad is this far right of the middle of the page, and the words left of it:
/// a share of its width, and no more than so much.
const APART: (f32, f32) = (0.255, 390.0);
const SIGN_CY: f32 = 350.0;
const SIGN: f32 = 0.86;
const TITLE_TOP: f32 = 574.0;
const WORDS_TOP: f32 = 648.0;

/// What the PIN is typed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PinTask {
    #[default]
    Set,
    Change,
    Remove,
    Arm,
}

/// Which PIN is asked for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PinAsk {
    /// The one that counts now.
    Old,
    #[default]
    New,
    Again,
}

/// The page with the number pad.
#[derive(Debug, Default)]
pub(crate) struct PinPage {
    task: PinTask,
    ask: PinAsk,
    old: Typed,
    new: Typed,
    /// Why it did not work, until the next one is typed.
    trouble: Option<String>,
}

impl PinPage {
    fn new(task: PinTask) -> Self {
        let ask = match task {
            PinTask::Set => PinAsk::New,
            _ => PinAsk::Old,
        };
        Self {
            task,
            ask,
            ..Self::default()
        }
    }

    fn words(&self) -> (&'static str, &'static str) {
        match (self.task, self.ask) {
            (_, PinAsk::New) => ("Choose a PIN", "4 to 8 digits. It stays in the truck"),
            (_, PinAsk::Again) => ("Once more", "Type the same PIN again"),
            (PinTask::Remove, _) => ("Your PIN", "Without one the pedal cannot be locked"),
            (PinTask::Arm, _) => (
                "Lock the pedal",
                "Enter your PIN. The gas pedal stops working",
            ),
            _ => ("Your PIN", "First the one that you have now"),
        }
    }
}

/// Whether this unit can be locked at all, as far as is known.
fn is_able(status: &PedalLockStatus) -> bool {
    matches!(status.ability, LockAbility::AntiTheft | LockAbility::Curve)
}

/// The unit, in one or two words, and what can be done with it.
fn unit_words(status: &PedalLockStatus) -> (&'static str, &'static str) {
    let value = match (status.ability, status.unit) {
        (LockAbility::None, _) => "Cannot be locked",
        (_, UnitLock::Unknown) => "Not connected",
        (LockAbility::Unknown, _) => "Not known yet",
        (_, UnitLock::Enabled) => "Pedal works",
        (_, UnitLock::Locked) => "Pedal disabled",
    };
    let hint = match status.ability {
        _ if status.made_up => "Simulated. No real pedal is locked",
        LockAbility::AntiTheft => "It has a theft protection of its own",
        LockAbility::Curve => "It is locked with a curve without throttle",
        LockAbility::None => "It has nothing that could lock the pedal",
        LockAbility::Unknown => "Whether it can be locked is not known yet",
    };
    (value, hint)
}

/// Why the pedal cannot be locked now, as a sentence. `None`: it can.
fn why_not(status: &PedalLockStatus) -> Option<&str> {
    if let Some(why) = &status.cannot_arm {
        return Some(why);
    }
    // Said here too, so that a status that nobody has filled in never looks like "it can".
    (!is_able(status) || !status.has_pin).then_some("The pedal cannot be locked now")
}

impl ShellApp {
    /// Opens the page of the lock. Back leads to the page that was there before.
    pub(crate) fn open_pedal_lock(&mut self) {
        if self.stack.current() != Screen::Settings {
            self.open(Screen::Settings);
            self.stack.open_alone(SettingsPage::PedalLock);
        } else {
            self.stack.open_page(SettingsPage::PedalLock);
        }
        self.list = Default::default();
        self.lock.held = None;
    }

    /// How it stands with the lock, in one or two words.
    pub(crate) fn pedal_lock_says(&self) -> &'static str {
        let status = &self.state.pedal_lock;
        match status.ability {
            LockAbility::None => "Not possible",
            LockAbility::Unknown => "Not known yet",
            _ if status.unit == UnitLock::Locked => "Pedal disabled",
            _ if !status.has_pin => "No PIN",
            _ => "Ready",
        }
    }

    /// The pages of the settings, for pictures and tests.
    pub(super) fn show_lock_settings(&mut self, name: &str) {
        if !name.starts_with("pedal-lock") {
            return;
        }
        self.open_pedal_lock();
        match name {
            "pedal-lock-pin" => self.open_pin_page(PinTask::Set),
            "pedal-lock-again" => {
                self.open_pin_page(PinTask::Change);
                self.lock.page.ask = PinAsk::Again;
            }
            "pedal-lock-arm" => self.open_pin_page(PinTask::Arm),
            _ => {}
        }
    }

    fn open_pin_page(&mut self, task: PinTask) {
        self.lock.page = PinPage::new(task);
        self.lock.pad.clear();
        self.lock.asked = None;
        self.stack.open_page(SettingsPage::PedalPin);
    }

    /// Back to the page of the lock. Nothing that was typed stays.
    fn close_pin_page(&mut self) {
        self.lock.page = PinPage::default();
        self.lock.pad.clear();
        self.lock.asked = None;
        if self.on_pin_page() {
            self.stack.open_page(SettingsPage::PedalLock);
        }
    }

    fn on_pin_page(&self) -> bool {
        self.stack.current() == Screen::Settings && self.stack.page() == SettingsPage::PedalPin
    }

    /// Which step of the PIN is shown, for the way from one to the next.
    pub(crate) fn pin_step(&self) -> String {
        format!("{:?}", self.lock.page.ask)
    }

    /// Follows the pages of the lock while it is open.
    pub(super) fn watch_pin_page(&mut self) {
        if self.on_pin_page() {
            let status = &self.state.pedal_lock;
            // The time to type it after the button was held is over.
            let over = !status.arming && status.step == LockStep::Idle;
            let waits = self.lock.asked.is_some();
            if self.lock.page.task == PinTask::Arm && over && !waits {
                self.close_pin_page();
            }
            return;
        }
        // Left by any way: the button counts no more, and what was typed is gone.
        if self.lock.page.task == PinTask::Arm {
            if self.state.pedal_lock.arming && self.lock.asked.is_none() {
                self.send(ShellCommand::PedalLock(PedalLockCommand::CancelArm));
            }
            self.close_pin_page();
        } else if self.lock.page.ask != PinAsk::default() || self.lock.pad.typed.len() > 0 {
            self.close_pin_page();
        }
        let page = self.stack.current() == Screen::Settings
            && self.stack.page() == SettingsPage::PedalLock;
        if !page {
            self.lock.held = None;
        }
        if page && self.state.pedal_lock.arming && self.state.pedal_lock.step == LockStep::Idle {
            self.open_pin_page(PinTask::Arm);
        }
    }

    /// An answer that no PIN waits for. The page shows why from the status.
    pub(super) fn on_unasked_answer(&mut self, _answer: LockAnswer) {}

    /// The answer to a PIN that was typed in the settings.
    pub(super) fn on_pin_answer(
        &mut self,
        answer: LockAnswer,
        wrong: bool,
        dots: usize,
        now_ms: u64,
    ) {
        let LockAnswer::Refused(why) = answer else {
            return self.close_pin_page();
        };
        if !self.on_pin_page() {
            return;
        }
        if self.lock.page.task == PinTask::Arm {
            // The button has to be held again. Its page says why.
            return self.close_pin_page();
        }
        // From the beginning.
        self.lock.page = PinPage::new(self.lock.page.task);
        self.lock.pad.refuse(dots, wrong, now_ms);
        self.lock.wrong = wrong;
        self.lock.page.trouble = (!wrong).then_some(why);
    }

    /// The page of the lock: what is known of the unit, the PIN, and the button.
    pub(crate) fn draw_pedal_lock(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>) {
        let status = self.state.pedal_lock.clone();
        let curve = status.ability == LockAbility::Curve;
        let count = 2 + usize::from(status.has_pin) + usize::from(curve);
        let mut group = Group::new(pen, FIRST, count);
        let (value, hint) = unit_words(&status);
        group.row(pen, "Pedal unit", Some(hint), End::Value(value), false);
        let mut task = None;
        if status.has_pin {
            let end = End::Leads("");
            if group.row(pen, "Change PIN", None, end, true) {
                task = Some(PinTask::Change);
            }
            if group.row(pen, "Remove PIN", None, end, true) {
                task = Some(PinTask::Remove);
            }
        } else {
            let hint = Some("It unlocks the pedal and CruisePlay");
            if group.row(pen, "Set a PIN", hint, End::Leads("Not set"), true) {
                task = Some(PinTask::Set);
            }
        }
        if curve {
            let hint = "Its own curve is changed a little and put back";
            if status.note == Some(LockNote::NoThrottle) {
                let hint = Some("The lock changed it in one mode");
                if status.step == LockStep::Restoring {
                    let end = End::Value("Putting back…");
                    group.row(pen, "Curve", hint, end, false);
                } else if group.button(pen, None, "Curve", hint, Button::Does("Put back")) {
                    let command = PedalLockCommand::RestoreCurve;
                    a.push(UiAction::Send(ShellCommand::PedalLock(command)));
                }
            } else if status.curve_proven {
                let end = End::Value("Passed");
                group.row(pen, "Trial", Some(hint), end, false);
            } else if status.step == LockStep::Proving {
                let end = End::Value("Trying…");
                group.row(pen, "Trial", Some(hint), end, false);
            } else if status.step == LockStep::Restoring {
                let end = End::Value("Putting back…");
                group.row(pen, "Trial", Some(hint), end, false);
            } else if status.note == Some(LockNote::TrialCurve) {
                let hint = Some("It broke off. In Park the own curve can be put back");
                if group.button(pen, None, "Trial", hint, Button::Does("Put back")) {
                    let command = PedalLockCommand::RestoreCurve;
                    a.push(UiAction::Send(ShellCommand::PedalLock(command)));
                }
            } else {
                let hint = Some("Once, in Park. Its curve is changed a little and put back");
                if group.button(pen, None, "Trial", hint, Button::Does("Try")) {
                    let command = PedalLockCommand::ProveCurve;
                    a.push(UiAction::Send(ShellCommand::PedalLock(command)));
                }
            }
        }
        let below = FIRST + crate::sizes::settings::ROW * count as f32 + HOLD_GAP;
        self.draw_hold(pen, below, &status, a);
        if let Some(task) = task {
            self.open_pin_page(task);
        }
    }

    /// The button that has to be held, and the words below it: why it cannot be done, or
    /// what it does.
    fn draw_hold(
        &mut self,
        pen: &Pen<'_>,
        top: f32,
        status: &PedalLockStatus,
        a: &mut Vec<UiAction>,
    ) {
        let whole = column(pen);
        let cx = whole.center().x;
        let r = area(cx - HOLD[0] / 2.0, top, HOLD[0], HOLD[1]);
        let radius = HOLD[1] / 2.0;
        let why = why_not(status);
        let busy = status.step != LockStep::Idle;
        let can = why.is_none() && !busy;
        let response = pen.hit(r, "hold-to-lock");
        let now = self.motion.now();
        let finger = response.is_pointer_button_down_on() && response.contains_pointer();
        if !(finger && can) {
            self.lock.held = None;
        } else if pen.ui.input(|i| i.pointer.any_pressed()) {
            self.lock.held = Some(now);
        }
        let p = &pen.p;
        // By day the ground tells more than the letters whether it can be used.
        let ground = if can { 1.0 } else { 0.45 };
        pen.fill(r, radius, p.key.gamma_multiply(ground));
        let mut ink = if can { p.text } else { p.text_dim };
        // Nothing else may look as if the pedal was being locked.
        let mut words = if status.step == LockStep::Locking {
            "Locking…"
        } else {
            "Hold to lock the pedal"
        };
        if let Some(since) = self.lock.held {
            let share = (now.saturating_sub(since) as f32 / HOLD_MS as f32).min(1.0);
            // It fills from the left, inside the round ends.
            let filled = area(r.left(), r.top(), r.width() * share, r.height());
            let part = Pen {
                painter: pen.painter.with_clip_rect(pen.g.rect(filled)),
                ..pen.clipped(filled)
            };
            part.fill(r, radius, p.accent);
            pen.ui.ctx().request_repaint_after(if share < 1.0 {
                STEP
            } else {
                Duration::from_secs(1)
            });
            words = "Keep holding";
            if share > 0.5 {
                ink = p.on_accent;
            }
            if share >= 1.0 {
                // Once: the next one needs a new finger.
                self.lock.held = None;
                a.push(UiAction::Send(ShellCommand::PedalLock(
                    PedalLockCommand::BeginArm,
                )));
            }
        }
        pen.edge(r, radius);
        let wide = pen.width_bold(words, CONTROL);
        let (side, gap) = (50.0, 18.0);
        let left = cx - (side + gap + wide) / 2.0;
        pen.icon(IconKind::Lock, left + side / 2.0, r.center().y, side, ink);
        let at = left + side + gap;
        let align = Align2::LEFT_CENTER;
        pen.bold(at, r.center().y, align, words, CONTROL, ink, wide + 2.0);

        let wrong = status.trouble.as_deref() == Some(PedalLockStatus::WRONG_PIN);
        let wait = status.wait_s.map(wait_words);
        let (words, ink) = if wrong && wait.is_none() {
            (wrong_words(status), p.warning)
        } else if let Some(trouble) = status.trouble.as_ref().filter(|_| wait.is_none()) {
            (trouble.clone(), p.warning)
        } else if let Some(wait) = wait {
            (format!("Too many wrong PINs. {wait}"), p.text_dim)
        } else if let Some(note) = status.note {
            (note.words().to_owned(), p.warning)
        } else if let Some(why) = why {
            (why.to_owned(), p.text_dim)
        } else {
            // Nobody has seen yet that the button on the unit does it too.
            let does =
                "The gas pedal stops working and CruisePlay locks. Your PIN brings both back";
            (does.to_owned(), p.text_dim)
        };
        let room = (whole.width() - 80.0, 3);
        let at = [cx, r.bottom() + 26.0];
        centred(pen, at, &words, (BODY, false), ink, room);
    }

    /// The page with the number pad.
    pub(crate) fn draw_pedal_pin(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>) {
        let whole = column(pen);
        let middle = (LEFT + whole.right()) / 2.0;
        let apart = (whole.width() * APART.0).min(APART.1);
        let (left, right) = (middle - apart, middle + apart);
        let status = self.state.pedal_lock.clone();
        let wait = status.wait_s.filter(|_| self.lock.page.ask == PinAsk::Old);
        let metal = if pen.p.text == Palette::LIGHT.text {
            Metal::DAY
        } else {
            Metal::NIGHT
        };
        let state = match wait {
            None if self.lock.works.is_none() => Ring::Rest,
            _ => self.lock_ring(&status),
        };
        ring(pen, [left, SIGN_CY], SIGN, state, 1.0);
        // It is open, for the pedal works.
        let how = (SIGN, 1.0);
        self.lock.signs.draw(pen, [left, SIGN_CY], how, metal, 1.0);

        let (title, hint) = self.lock.page.words();
        let room = (whole.width() * 0.43).min(560.0);
        let ink = pen.p.text;
        centred(pen, [left, TITLE_TOP], title, (TITLE, true), ink, (room, 1));
        let (words, ink): (String, Color32) = if let Some(left) = wait {
            (wait_words(left), pen.p.text_dim)
        } else if self.lock.wrong {
            (wrong_words(&status), pen.p.warning)
        } else if let Some(trouble) = &self.lock.page.trouble {
            (trouble.clone(), pen.p.warning)
        } else {
            (hint.to_owned(), pen.p.text_dim)
        };
        let at = [left, WORDS_TOP];
        centred(pen, at, &words, (BODY, false), ink, (room, 3));

        let to = if wait.is_some() { 0.3 } else { 1.0 };
        let share = self.motion.level("pin-pad", to);
        let live = wait.is_none() && self.lock.asked.is_none();
        let before = self.lock.pad.typed.len();
        let how = Shown { live, share };
        let done = self.lock.pad.draw(pen, right, how, &mut self.motion);
        if self.lock.pad.typed.len() != before {
            (self.lock.wrong, self.lock.page.trouble) = (false, None);
        }
        if done && let Some(command) = self.pin_typed() {
            a.push(UiAction::Send(ShellCommand::PedalLock(command)));
        }
    }

    /// The last key was tapped: the next PIN is asked for, or all of them go out.
    fn pin_typed(&mut self) -> Option<PedalLockCommand> {
        let now = self.motion.now();
        let page = &mut self.lock.page;
        match (page.task, page.ask) {
            (PinTask::Change, PinAsk::Old) => {
                page.old = self.lock.pad.typed.take();
                page.ask = PinAsk::New;
                self.lock.pad.clear();
                None
            }
            (PinTask::Remove, _) => {
                let old = self.ask_with_pin();
                Some(PedalLockCommand::RemovePin { old })
            }
            (PinTask::Arm, _) => {
                let pin = self.ask_with_pin();
                Some(PedalLockCommand::Arm { pin })
            }
            (_, PinAsk::New | PinAsk::Old) => {
                page.new = self.lock.pad.typed.take();
                page.ask = PinAsk::Again;
                self.lock.pad.clear();
                None
            }
            (task, PinAsk::Again) => {
                if !page.new.is_same(&self.lock.pad.typed) {
                    let dots = self.lock.pad.typed.len();
                    // The old one was right as far as we know, so only the new one is asked.
                    (page.ask, page.new) = (PinAsk::New, Typed::default());
                    page.trouble = Some("These two were not the same. Choose it again".into());
                    self.lock.pad.refuse(dots, true, now);
                    return None;
                }
                let pin = page.new.pin();
                let old = (task == PinTask::Change).then(|| page.old.pin());
                let again = self.ask_with_pin();
                Some(PedalLockCommand::SetPin { pin, again, old })
            }
        }
    }
}
