//! The pedal lock: the page that covers everything while the gas pedal is locked, and in
//! [`pages`] the way to it.
//!
//! While [`carlink_core::PedalLockStatus::shut`] holds, nothing else is drawn, so there is
//! nothing below that a finger could reach. The page says only what everybody may read who
//! sits in the truck: no name, no song, no picture of the owner. What the pedal does is
//! told by the unit alone, and the page never says more than that.

mod pad;
mod pages;
mod sign;
#[cfg(test)]
mod tests;

use carlink_core::{LockStep, PedalLockCommand, PedalLockStatus, ShellCommand, UnitLock};
use egui::{Color32, Rect, Ui};

use crate::app::ShellApp;
use crate::layout::Layout;
use crate::motion;
use crate::screen::grid::{Pen, area};
use crate::sizes::{BODY, CONTROL, HERO, MIN_TEXT};
use crate::theme::Palette;
use pad::{Pad, Shown, centred, glow};
use pages::PinPage;
use sign::{Metal, Ring, Signs};

/// The page is dark by day too, like the pages of instruments by night.
const NIGHT: Palette = Palette {
    background: Color32::from_rgb(0x04, 0x05, 0x0A),
    key: Color32::from_rgb(0x17, 0x1B, 0x28),
    text_dim: Color32::from_rgb(0xAE, 0xB5, 0xC6),
    ..Palette::DARK
};
/// The light behind the sign, and the same when it opens.
const HAZE: Color32 = Color32::from_rgb(62, 108, 230);
const HAZE_OPEN: Color32 = Color32::from_rgb(52, 199, 89);

/// The sign and the pad are this far from the middle: a share of the width, and no more
/// than so much.
const APART: (f32, f32) = (0.24, 400.0);
const SIGN_CY: f32 = 340.0;
const TITLE_CY: f32 = 628.0;
/// Top of the words below the title, and the room for them.
const WORDS_TOP: f32 = 676.0;
const WORDS_ROOM: f32 = 560.0;
/// So much higher all of it is when it stands alone, with a button below.
const ALONE_UP: f32 = 44.0;

/// It closes over an open screen in this time, and takes no tap for a little longer: they
/// were meant for what was there before. ms.
const CLOSE_MS: f32 = 333.0;
const DEAF_MS: u64 = 400;
/// The sign opens, stands open, and the page goes over into the home screen, ms.
const OPEN_MS: f32 = 333.0;
const STANDS_MS: f32 = 733.0;
const GONE_MS: f32 = 1_133.0;
/// With less motion it only fades, ms.
const PLAIN_MS: f32 = 200.0;
/// The light goes once round the ring in this time. It does so for a minute at most, ms.
const ROUND_MS: u64 = 2_000;
const WORKS_FOR_MS: u64 = 60_000;
/// Nobody answers any more after this time, ms.
const NO_ANSWER_MS: u64 = 40_000;

/// How the daemon ended the last wish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LockAnswer {
    Done,
    /// Why not, as a sentence.
    Refused(String),
}

/// What of the lock one picture shows while it goes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Going {
    /// How far the sign is open, and how much one sees of the page.
    open: f32,
    share: f32,
}

/// What the page keeps from one picture to the next.
#[derive(Debug, Default)]
pub(crate) struct LockView {
    /// It was shut as of the last pump.
    shut: bool,
    /// Something else was on the screen since the program started.
    was_open: bool,
    /// Since when it covers what was open before, ms.
    since: Option<u64>,
    /// Since when it goes, ms.
    opened: Option<u64>,
    /// Since when something goes on, ms.
    works: Option<u64>,
    pad: Pad,
    /// Since when an answer to a PIN is awaited, ms, and how long that one was.
    asked: Option<(u64, usize)>,
    /// The last PIN was wrong.
    wrong: bool,
    /// A finger that went down before the screen was open is still there.
    finger: bool,
    signs: Signs,
    /// The pages of the settings.
    page: PinPage,
    /// The finger on the button that locks, and since when, ms.
    held: Option<u64>,
}

impl LockView {
    fn is_leaving(&self) -> bool {
        self.opened.is_some()
    }

    /// What the page shows on its way to the open screen. `None` once it is gone.
    fn going(&self, now: u64, reduced: bool) -> Option<Going> {
        let ms = now.saturating_sub(self.opened?) as f32;
        let ease = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
        let going = if reduced {
            Going {
                open: 1.0,
                share: 1.0 - ms / PLAIN_MS,
            }
        } else {
            Going {
                open: ease(ms / OPEN_MS),
                share: 1.0 - ((ms - STANDS_MS) / (GONE_MS - STANDS_MS)).max(0.0),
            }
        };
        (going.share > 0.0).then_some(going)
    }

    /// What a tap can change here.
    #[cfg(test)]
    pub(crate) fn seen(&self) -> String {
        let (typed, asked) = (self.pad.typed.len(), self.asked.is_some());
        format!("{typed} {asked} {:?}", self.page)
    }
}

/// How long a wait still is, in words.
fn wait_words(seconds: u32) -> String {
    let (count, unit) = match seconds {
        0..60 => (seconds.max(1), "second"),
        // Rounded up: it is never sooner than it says.
        60..3_541 => (seconds.div_ceil(60), "minute"),
        _ => (seconds.div_ceil(3_600), "hour"),
    };
    let many = if count == 1 { "" } else { "s" };
    format!("Try again in {count} {unit}{many}")
}

/// The words for a wrong PIN.
fn wrong_words(status: &PedalLockStatus) -> String {
    match status.tries_left {
        0 => "Wrong PIN. Try again".into(),
        1 => "Wrong PIN. One more try before a wait".into(),
        left => format!("Wrong PIN. {left} tries before a wait"),
    }
}

/// How much of a wait is left, from 0 to 1.
fn wait_share(status: &PedalLockStatus) -> Option<f32> {
    let (left, whole) = (status.wait_s?, status.wait_of_s?.max(1));
    Some((left as f32 / whole as f32).clamp(0.0, 1.0))
}

/// What stands on the page, and what one can do there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Says {
    title: &'static str,
    words: String,
    /// The words are about something that went wrong.
    bad: bool,
    keys: Keys,
}

/// What stands beside the sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keys {
    Live,
    /// They are there and take nothing now.
    Rest,
    /// No PIN is needed: one button.
    Button,
    /// The PIN was right and the unit is not here: a button that opens without it.
    Alone,
    /// Nothing here can open it.
    None,
}

/// The keys while there is nothing to type.
fn rests(status: &PedalLockStatus) -> Keys {
    match status.has_pin {
        true => Keys::Rest,
        false => Keys::None,
    }
}

fn says(status: &PedalLockStatus, wrong: bool, connected: bool) -> Says {
    let of = |title, words: &str, bad, keys| Says {
        title,
        words: words.to_owned(),
        bad,
        keys,
    };
    // Only what the unit has said.
    let off =
        status.unit == UnitLock::Locked || (status.unit == UnitLock::Unknown && status.confirmed);
    let title = if off {
        "Pedal disabled"
    } else {
        "CruisePlay locked"
    };
    let trouble = status.trouble.as_deref();
    if !connected {
        return of(title, "One moment", false, rests(status));
    }
    if status.step == LockStep::Unlocking {
        return match trouble {
            None => of(
                "Unlocking",
                "Waiting for the pedal unit",
                false,
                rests(status),
            ),
            // The daemon knows why: another unit is a different matter than a silent one.
            Some(why) if status.can_open_alone => of("Unlocking", why, true, Keys::Alone),
            Some(why) => of("Unlocking", why, true, rests(status)),
        };
    }
    if status.reset_by_card {
        let lost = status.curve_lost.then_some(CURVE_LOST);
        let words = trouble
            .or(lost)
            .unwrap_or("The PIN was reset with the card");
        return of(title, words, trouble.is_some(), Keys::Button);
    }
    if !status.has_pin {
        return of(title, NO_PIN, false, Keys::None);
    }
    if let Some(left) = status.wait_s {
        return of(title, &wait_words(left), false, Keys::Rest);
    }
    let wrong = wrong || trouble == Some(PedalLockStatus::WRONG_PIN);
    // After a wait it begins anew.
    if wrong && status.tries_left > 0 {
        return of(title, &wrong_words(status), true, Keys::Live);
    }
    if let Some(trouble) = trouble.filter(|_| !wrong) {
        return of(title, trouble, true, Keys::Live);
    }
    let words = if status.curve_lost {
        CURVE_LOST
    } else if off {
        "Enter your PIN to enable it"
    } else {
        "The pedal may be disabled. Enter your PIN"
    };
    of(title, words, false, Keys::Live)
}

const NO_PIN: &str = "The PIN was lost. Reset it with the card, or try the button on the unit";
const CURVE_LOST: &str = "The saved curve was lost. Unlocking gives the pedal a plain one";

/// Whether the daemon hears this command while it is shut. The others are not even sent.
fn is_heard(command: &ShellCommand) -> bool {
    match command {
        ShellCommand::Hello { .. } | ShellCommand::Ping => true,
        ShellCommand::PedalLock(command) => matches!(
            command,
            PedalLockCommand::Disarm { .. }
                | PedalLockCommand::StopTrying
                | PedalLockCommand::OpenAlone
        ),
        ShellCommand::ScreenChanged { app } => *app == carlink_core::AppId::Home,
        _ => false,
    }
}

impl ShellApp {
    /// The page covers everything. It does so without a connection too, as last known.
    pub(crate) fn is_locked(&self) -> bool {
        self.state.pedal_lock.shut
    }

    /// The same, or it is on its way to the open screen: this window is opaque.
    pub(crate) fn lock_covers(&self) -> bool {
        self.is_locked() || self.lock.is_leaving()
    }

    /// Whether a command may go out now.
    pub(crate) fn lock_lets_out(&self, command: &ShellCommand) -> bool {
        !self.is_locked() || is_heard(command)
    }

    pub(crate) fn lock_ground(&self) -> Color32 {
        NIGHT.background
    }

    /// Shows a made-up state of the lock, for the tool that makes pictures and for tests.
    pub(crate) fn show_lock_page(&mut self, name: &str) -> bool {
        let Some(status) = crate::demo::pedal_lock::special(name) else {
            return false;
        };
        self.still_demo();
        self.state.pedal_lock = status;
        self.show_lock_settings(name);
        self.watch_lock(self.now_ms());
        match name {
            "lock-typed" => (1..5).for_each(|digit| self.lock.pad.typed.push(digit)),
            "lock-wrong" => self.lock.wrong = true,
            "lock-alone" => self.state.connected = false,
            _ => {}
        }
        true
    }

    /// Follows the daemon: the page comes, an answer is there, the page goes.
    pub(crate) fn watch_lock(&mut self, now_ms: u64) {
        let shut = self.is_locked();
        if let Some((at, _)) = self.lock.asked {
            self.motion
                .wake_in((at + NO_ANSWER_MS + 1).saturating_sub(now_ms));
        }
        if shut != self.lock.shut {
            self.lock.shut = shut;
            self.lock.pad.clear();
            (self.lock.asked, self.lock.wrong) = (None, false);
            if shut {
                self.lock.opened = None;
                self.lock.since = self.lock.was_open.then_some(now_ms);
                self.close_for_lock();
            } else {
                self.lock.opened = Some(now_ms);
                self.lock.since = None;
                self.open_after_lock(now_ms);
            }
        }
        if !shut && self.state.ready() {
            self.lock.was_open = true;
        }
        for answer in std::mem::take(&mut self.state.lock_answers) {
            self.on_lock_answer(answer, now_ms);
        }
        if self.state.pedal_lock.step == LockStep::Unlocking {
            self.lock.asked = None;
        }
        let late = |at: u64| now_ms.saturating_sub(at) > NO_ANSWER_MS;
        let asked = self.lock.asked;
        if !self.state.connected || asked.is_some_and(|(at, _)| late(at)) {
            self.lock.asked = None;
        }
        if self.lock.asked.is_none() && self.state.pedal_lock.step == LockStep::Idle {
            self.lock.pad.sent = None;
        }
        let works = matches!(
            self.state.pedal_lock.step,
            LockStep::Unlocking | LockStep::Locking | LockStep::Proving | LockStep::Restoring
        );
        self.lock.works = works.then(|| self.lock.works.unwrap_or(now_ms));
        let reduced = self.motion.reduced();
        if self.lock.is_leaving()
            && (self.motion.is_instant() || self.lock.going(now_ms, reduced).is_none())
        {
            self.lock.opened = None;
        }
        if shut {
            // Nothing that came before or meanwhile may be there when it opens.
            self.state.toasts.clear();
        } else {
            self.watch_pin_page();
        }
    }

    fn on_lock_answer(&mut self, answer: LockAnswer, now_ms: u64) {
        let Some((_, dots)) = self.lock.asked.take() else {
            return self.on_unasked_answer(answer);
        };
        let wrong = answer == LockAnswer::Refused(PedalLockStatus::WRONG_PIN.into());
        if self.is_locked() {
            self.lock.wrong = wrong;
            self.lock.pad.refuse(dots, wrong, now_ms);
        } else {
            self.on_pin_answer(answer, wrong, dots, now_ms);
        }
    }

    /// Everything that was open or typed goes: nothing of it may shine through, and nobody
    /// finds it when the screen opens again.
    fn close_for_lock(&mut self) {
        self.home.let_go();
        self.home.arranging = None;
        self.stack.home();
        self.list = Default::default();
        self.repeat.release();
        self.keyboard = crate::keyboard::Keyboard::new();
        (self.setup, self.type_sheet, self.sheet_field) = (None, None, None);
        (self.opening, self.announced, self.wanted) = (None, None, None);
        (self.assistant_open, self.mic) = (false, None);
        self.assistant = Default::default();
        (self.contact_shown, self.forgets) = (None, None);
        (self.adding_call, self.call_keypad) = (false, false);
        self.contact_filter_open = false;
        for typed in [
            &mut self.phone_digits,
            &mut self.contact_filter,
            &mut self.music_query,
            &mut self.video_query,
            &mut self.typed_name,
        ] {
            typed.clear();
        }
        self.nav_choices.clear();
        self.wifi = Default::default();
        self.music.leave();
        // Also the digits and the names that were typed there.
        self.pedal_view = Default::default();
        self.lock.page = PinPage::default();
        self.lock.held = None;
        self.state.arrival = None;
        self.state.place_card = None;
        self.card_rects.clear();
        self.lock_ends_intro();
    }

    /// The daemon tells its whole state again; we tell ours.
    fn open_after_lock(&mut self, now_ms: u64) {
        self.forget_daemon();
        self.state.toasts.clear();
        // This one is no leftover: it says how it was opened.
        self.state.tell_lock_note(now_ms);
    }

    /// A finger does not reach what is below the page while that goes, and one that was
    /// down before that not at all. Called with every event before anything is drawn.
    pub(crate) fn lock_filters(&mut self, event: &egui::Event) -> bool {
        use egui::Event as E;
        if !self.lock.is_leaving() && !self.lock.finger {
            return false;
        }
        match event {
            E::PointerButton { pressed, .. } => {
                let ours = self.lock.finger || self.lock.is_leaving();
                self.lock.finger = *pressed;
                ours
            }
            E::PointerGone => {
                self.lock.finger = false;
                false
            }
            E::PointerMoved(_) | E::MouseMoved(_) | E::Touch { .. } | E::MouseWheel { .. } => true,
            E::Key { .. } | E::Text(_) => self.lock.is_leaving(),
            _ => false,
        }
    }

    /// The same for the picture in which the page begins to go: its finger came in already.
    pub(crate) fn lock_takes_finger(&mut self, ctx: &egui::Context, now_ms: u64) {
        if self.lock.opened != Some(now_ms) {
            return;
        }
        ctx.input_mut(|i| {
            self.lock.finger = i.pointer.any_down();
            i.pointer = Default::default();
        });
    }

    /// The whole picture while it is locked. Nothing else is drawn.
    pub(crate) fn draw_lock_page(&mut self, ui: &Ui, l: &Layout) {
        let now = self.motion.now();
        let closes = self.lock.since.map(|at| now.saturating_sub(at));
        let closes = closes.filter(|_| !self.motion.rests());
        let came = closes.map_or(1.0, |ms| (ms as f32 / CLOSE_MS).min(1.0));
        if came < 1.0 {
            self.motion.moves();
        }
        let deaf = closes.is_some_and(|ms| ms < DEAF_MS);
        // The shackle falls: slowly at first.
        let open = 1.0 - came.powi(2);
        self.draw_lock(ui, l, open, None, deaf);
    }

    /// The page on its way to the open screen, over everything that is drawn already.
    pub(crate) fn draw_lock_going(&mut self, ui: &Ui, l: &Layout) {
        let (now, reduced) = (self.motion.now(), self.motion.reduced());
        let Some(going) = self.lock.going(now, reduced) else {
            return;
        };
        self.motion.moves();
        let mark = motion::mark(ui);
        self.draw_lock(ui, l, going.open, Some(going), true);
        motion::shift(ui, mark, egui::Vec2::ZERO, going.share);
    }

    fn draw_lock(&mut self, ui: &Ui, l: &Layout, open: f32, going: Option<Going>, deaf: bool) {
        // Also beside the safe area of the car: there is only this page.
        let whole = ui.ctx().content_rect().union(l.screen());
        let painter = ui.painter().with_clip_rect(whole);
        painter.rect_filled(whole, 0.0, NIGHT.background);
        let pen = &Pen::new(ui, l, &NIGHT);
        let apart = (pen.g.width * APART.0).min(APART.1);
        let middle = pen.g.width / 2.0;
        let status = self.state.pedal_lock.clone();
        // Without a PIN there are no keys, and the sign stands alone.
        let (left, right, room, up) = match status.has_pin {
            true => (middle - apart, middle + apart, WORDS_ROOM, 0.0),
            false => (middle, middle, WORDS_ROOM * 1.5, ALONE_UP),
        };
        let sign_cy = SIGN_CY - up;
        let ready = self.state.ready();

        let mut says = says(&status, self.lock.wrong, ready);
        if going.is_some() {
            says = Says {
                title: match status.unit {
                    UnitLock::Enabled => "Pedal enabled",
                    _ => "CruisePlay unlocked",
                },
                words: String::new(),
                bad: false,
                keys: rests(&status),
            };
        }
        let light = HAZE.lerp_to_gamma(HAZE_OPEN, going.map_or(0.0, |g| g.open));
        let at = pen.g.at(left, sign_cy);
        glow(ui, at, pen.g.px(430.0), light.gamma_multiply(0.20));
        let ring = match going {
            Some(going) => Ring::Done(going.open),
            None => self.lock_ring(&status),
        };
        sign::ring(pen, [left, sign_cy], 1.0, ring, 1.0);
        let (at, how) = ([left, sign_cy], (1.0, open));
        self.lock.signs.draw(pen, at, how, Metal::NIGHT, 1.0);

        let title = [left, TITLE_CY - up - HERO * 0.6];
        let ink = pen.p.text;
        centred(pen, title, says.title, (HERO, true), ink, (room, 1));
        let ink = if says.bad {
            pen.p.warning
        } else {
            pen.p.text_dim
        };
        let words = [left, WORDS_TOP - up];
        centred(pen, words, &says.words, (BODY, false), ink, (room, 3));
        if status.made_up {
            // Below the button, if there is one.
            let foot = [left, if status.has_pin { 812.0 } else { 846.0 }];
            let ink = pen.p.text_dim;
            let words = "Simulated pedal unit";
            centred(pen, foot, words, (MIN_TEXT, false), ink, (WORDS_ROOM, 1));
        }

        // Two lines of words have room above it.
        let below = WORDS_TOP - up + 100.0;
        match says.keys {
            Keys::Live | Keys::Rest => {
                // Taken for a moment only, while the PIN is looked at: they stay bright.
                let live = says.keys == Keys::Live && self.lock.asked.is_none() && !deaf;
                let to = match says.keys {
                    // Its last picture is the sign alone.
                    _ if going.is_some() => 0.0,
                    Keys::Live => 1.0,
                    _ => 0.26,
                };
                let share = self.motion.level("lock-pad", to);
                let how = Shown { live, share };
                if self.lock.pad.draw(pen, right, how, &mut self.motion) {
                    let pin = Some(self.ask_with_pin());
                    self.send(ShellCommand::PedalLock(PedalLockCommand::Disarm { pin }));
                }
            }
            Keys::Button => {
                let r = area(right - 200.0, below, 400.0, 108.0);
                if one_button(pen, r, "pad-enable", "Enable pedal") && !deaf {
                    let command = PedalLockCommand::Disarm { pin: None };
                    self.send(ShellCommand::PedalLock(command));
                }
            }
            Keys::Alone => {
                // Without a PIN the sign stands in the middle.
                let y = if status.has_pin {
                    let ink = pen.p.text;
                    let top = [right, SIGN_CY - 78.0];
                    let words = "The PIN is right. The pedal may stay disabled";
                    centred(pen, top, words, (BODY, false), ink, (520.0, 2));
                    SIGN_CY + 58.0
                } else {
                    below
                };
                let r = area(right - 270.0, y, 540.0, 108.0);
                if one_button(pen, r, "pad-alone", "Open without the pedal") && !deaf {
                    self.send(ShellCommand::PedalLock(PedalLockCommand::OpenAlone));
                }
            }
            Keys::None => {}
        }
    }

    /// Takes what was typed, to send it, and waits for the answer.
    fn ask_with_pin(&mut self) -> carlink_core::PedalPin {
        let typed = self.lock.pad.typed.take();
        let dots = typed.len();
        self.lock.asked = Some((self.motion.now(), dots));
        self.lock.pad.sent = Some(dots);
        self.lock.wrong = false;
        typed.pin()
    }

    /// What the ring around the sign says now.
    fn lock_ring(&mut self, status: &PedalLockStatus) -> Ring {
        if let Some(since) = self.lock.works {
            let ms = self.motion.now().saturating_sub(since);
            if self.motion.rests() || ms >= WORKS_FOR_MS {
                return Ring::Works(None);
            }
            self.motion.moves();
            return Ring::Works(Some((ms % ROUND_MS) as f32 / ROUND_MS as f32));
        }
        match wait_share(status) {
            // From tick to tick, and it rests between them: a long wait asks for few pictures.
            Some(left) => {
                let ticks = sign::TICKS as f32;
                let left = (left * ticks).ceil() / ticks;
                Ring::Left(self.motion.needle("lock-wait", left))
            }
            None => Ring::Rest,
        }
    }
}

/// The one button when there is nothing to type.
fn one_button(pen: &Pen<'_>, r: Rect, salt: &str, words: &str) -> bool {
    let response = pen.hit(r, salt);
    let radius = r.height() / 2.0;
    let (fill, ink) = (pen.p.text, pen.p.background);
    pen.fill(r, radius, fill);
    pen.press_on(r, radius, &response, fill);
    let c = r.center();
    let middle = egui::Align2::CENTER_CENTER;
    pen.text(c.x, c.y, middle, words, CONTROL, ink, r.width() - 60.0);
    response.clicked()
}
