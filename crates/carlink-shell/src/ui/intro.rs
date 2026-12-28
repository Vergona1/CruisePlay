//! The start intro: light draws the picture of the home screen, uncovers the name of the
//! project, greets the owner, and the side bar and the icons settle into their places.
//!
//! The daemon says when it waits, runs and is off (`carlinkd/src/intro.rs`). It is drawn
//! over the real screen, which is there from the first picture with all its touch areas:
//! the first touch ends it in the same picture and counts as any other. A call, the
//! assistant, a card or an app ends it as well. Every place comes from the time since
//! the first picture, so that a late picture shows the right one, and the last one is
//! the normal screen.

use std::sync::Arc;

use carlink_core::intro::{BAR_MS, END_MS, GreetName, IntroStep};
use carlink_core::{CallStatus, LinkPhase, SHOWN_NAME};
use egui::epaint::TextShape;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Galley, Painter, Pos2, Rect, Ui, Vec2, pos2, vec2};

use crate::app::ShellApp;
use crate::background::{self, Light, NAME_CURVE, smooth};
use crate::layout::Layout;
use crate::motion::{self, STEP};
use crate::screen::Screen;
use crate::theme::Palette;
use crate::ui::overlay::assistant_active;

/// A waiting intro whose car does not come gives the screen back after this time, ms.
const WAIT_MS: u64 = 10_000;
/// Without a word about the first picture it starts by itself this long after the
/// stream, ms. That word still counts for as long.
const ALONE_MS: u64 = 600;
const AGAIN_MS: u64 = 1_000;
/// A shell that joins later than this begins at the beginning, ms: the car had a picture,
/// but nothing of ours in it yet.
const LATE_MS: u64 = 250;
/// Two pictures further apart than this are too slow, ms, ...
const SLOW_MS: u64 = 100;
/// ... and two such gaps in the first part end it.
const SLOW_WITHIN_MS: u64 = 500;
/// The cover says nothing for this long after the start of the shell, ms.
const QUIET_COVER_MS: u64 = 1_500;

/// The whole of `reduce_motion`, and what a late shell shows, ms.
const PLAIN_MS: f32 = 200.0;
/// The way to the normal screen when it ends early, ms.
const LAND_MS: f32 = 133.0;
/// A page may come this much before the side bar and still be the end of the course, ms.
const EARLY_PAGE_MS: f32 = 100.0;

/// The side bar and the icons: how far they come, px, how long they move and fade, ms.
const BAR_WAY: f32 = 32.0;
const BAR_MOVE_MS: f32 = 300.0;
const ICON_WAY: f32 = 24.0;
const ICON_MOVE_MS: f32 = 333.0;
/// Each column and row comes this much later, ms.
const ICON_LATER_MS: f32 = 20.0;
/// They are seen well before they are there: that is what makes them settle.
const SEEN_MS: f32 = 133.0;
const PAGE_MS: f32 = 167.0;
const FADE_MS: f32 = 167.0;
/// The greeting.
const GREET_WAY: f32 = 24.0;
const GREET_MOVE_MS: f32 = 233.0;
/// A text that goes.
const GONE_MS: f32 = 133.0;
/// How long the light takes to uncover a place of the name, and then to lose its colour
/// there, ms.
const UNCOVER_MS: f32 = 150.0;
const TINT_AFTER_MS: f32 = 60.0;
const TINT_MS: f32 = 200.0;

/// Text sizes, px in a picture 882 px high: the usual one, and the smallest.
const NAME: [f32; 2] = [104.0, 64.0];
const GREETING: [f32; 2] = [84.0, 64.0];
/// The name of somebody on a line of its own, below the word.
const LONG_NAME: [f32; 2] = [84.0, 52.0];
const WORD: f32 = 44.0;
const WORD_SHARE: f32 = 0.86;
/// Where the middle of the capitals is, as a share of the height.
const TEXT_Y: f32 = 0.352;
/// The same for the word and the long name below it.
const WORD_Y: f32 = 0.272;
const LONG_NAME_Y: f32 = 0.342;
/// Widest line, as a share of the width: on the wide and on the small screen.
const WIDEST: [f32; 2] = [0.46, 0.52];
/// Half the height of a capital of Inter, for a text of size 1.
const HALF_CAPITAL: f32 = 0.3635;

/// When the parts of a course come and go, ms after the first picture.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Times {
    name_goes: f32,
    /// The greeting comes and goes.
    greets: Option<(f32, f32)>,
    bar: f32,
    /// The first icon, or the page that is open in place of them.
    screen: f32,
    end: f32,
}

const FULL: Times = Times {
    name_goes: 900.0,
    greets: None,
    bar: BAR_MS[0] as f32,
    screen: 1_000.0,
    end: END_MS[0] as f32,
};
const GREETS: Times = Times {
    name_goes: 900.0,
    greets: Some((1_000.0, 1_500.0)),
    bar: BAR_MS[1] as f32,
    screen: 1_600.0,
    end: END_MS[1] as f32,
};
/// A page of ours is open already.
const SHORT: Times = Times {
    name_goes: 600.0,
    greets: None,
    bar: 600.0,
    screen: 733.0,
    end: 900.0,
};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Course {
    /// Lights and words.
    Lit(Times),
    /// From the plain ground to the screen, and nothing else.
    Plain,
}

impl Course {
    fn end(self) -> f32 {
        match self {
            Self::Lit(times) => times.end,
            Self::Plain => PLAIN_MS,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Lit(times) if times == SHORT => "short",
            Self::Lit(times) if times.greets.is_some() => "greeting",
            Self::Lit(_) => "full",
            Self::Plain => "plain",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Run {
    /// When the first picture went to the car, ms.
    since: u64,
    course: Course,
    /// It began over the icons, not over a page.
    home: bool,
    /// Nobody said that the picture is on its way.
    alone: bool,
    /// Since when it goes to its end early, ms, and why.
    landing: Option<(u64, &'static str)>,
    /// The colours of its ground and its words. A page may bring its own.
    palette: Option<Palette>,
}

#[derive(Debug, Clone, Copy)]
enum Stage {
    /// The plain ground, since then, ms; and since when the car takes the stream.
    Waits {
        since: u64,
        streams: Option<u64>,
    },
    Runs(Run),
}

/// How well it ran, for the log.
#[derive(Debug, Clone, Copy, Default)]
struct Pace {
    pictures: u32,
    last: Option<u64>,
    longest: u64,
    /// The first picture that moved, ms after the start.
    moved: Option<u64>,
    slow: u32,
}

/// The intro, from the wait for the car to its end.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Intro {
    stage: Stage,
    greet: bool,
    pace: Pace,
}

/// What of it one picture shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Moment {
    /// So much of the plain ground lies over the screen.
    Ground(f32),
    /// The light draws.
    Lit(Lit),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Lit {
    ms: f32,
    times: Times,
    /// How much of the way to the normal screen is gone early.
    settle: f32,
    palette: Palette,
}

/// Fast at first, then slowly to its end; the stronger the higher.
fn ease(share: f32, strength: i32) -> f32 {
    1.0 - (1.0 - share.clamp(0.0, 1.0)).powi(strength)
}

impl Lit {
    fn to_end(self, share: f32) -> f32 {
        share + (1.0 - share) * self.settle
    }

    fn since(self, at: f32) -> f32 {
        self.ms - at
    }

    fn light(self) -> Light {
        Light {
            ms: self.ms,
            settle: self.settle,
        }
    }

    /// How far the side bar is from its place, design px, and how much one sees of it.
    pub(crate) fn bar(self) -> (Vec2, f32) {
        let since = self.since(self.times.bar);
        let there = self.to_end(ease(since / BAR_MOVE_MS, 3));
        let share = self.to_end(smooth(since / SEEN_MS));
        (vec2(-BAR_WAY * (1.0 - there), 0.0), share)
    }

    /// The same for an icon, by its column and row together.
    pub(crate) fn icon(self, order: usize) -> (Vec2, f32) {
        let since = self.since(self.times.screen + order as f32 * ICON_LATER_MS);
        let there = self.to_end(ease(since / ICON_MOVE_MS, 3));
        let share = self.to_end(smooth(since / SEEN_MS));
        (vec2(0.0, ICON_WAY * (1.0 - there)), share)
    }

    /// How much one sees of a page that is open in place of the icons.
    fn page(self) -> f32 {
        self.to_end(smooth(self.since(self.times.screen) / PAGE_MS))
    }

    /// How far the greeting is below its place, design px, and how much one sees of it.
    fn greeting(self) -> Option<(f32, f32)> {
        let (comes, goes) = self.times.greets?;
        let there = ease(self.since(comes) / GREET_MOVE_MS, 3);
        let share = smooth(self.since(comes) / FADE_MS)
            * (1.0 - smooth(self.since(goes) / GONE_MS))
            * (1.0 - self.settle);
        (share > 0.0).then_some((GREET_WAY * (1.0 - there), share))
    }

    /// How much one sees of the name of the project where it is uncovered.
    fn name(self) -> f32 {
        (1.0 - smooth(self.since(self.times.name_goes) / GONE_MS)) * (1.0 - self.settle)
    }
}

/// A line of the intro, laid out.
#[derive(Debug, Clone)]
struct Line {
    galley: Arc<Galley>,
    at: Pos2,
    share: f32,
}

/// Lays out one line, in the size between the two at which it is no wider than `room`;
/// one that is too long even then is cut.
fn line(
    painter: &Painter,
    l: &Layout,
    text: &str,
    [size, least]: [f32; 2],
    (y, room): (f32, f32),
    ink: Color32,
) -> (Line, bool) {
    let lay = |text: &str, size: f32| {
        let format = TextFormat {
            font_id: FontId::proportional(size.max(1.0)),
            extra_letter_spacing: -size / NAME[0],
            color: ink,
            ..TextFormat::default()
        };
        painter.layout_job(LayoutJob::single_section(text.to_owned(), format))
    };
    let (mut now, least) = (l.px(size).round(), l.px(least).round());
    let mut galley = lay(text, now);
    if galley.size().x > room {
        now = (now * room / galley.size().x).floor().max(least);
        galley = lay(text, now);
        while galley.size().x > room && now > least {
            now -= 1.0;
            galley = lay(text, now);
        }
    }
    let fits = galley.size().x <= room;
    let mut kept: Vec<char> = text.chars().collect();
    while galley.size().x > room && kept.pop().is_some() {
        let short: String = kept.iter().collect();
        galley = lay(&format!("{}…", short.trim_end()), now);
    }
    let screen = l.screen();
    // The capitals stand in the middle, whatever goes below the line.
    let base = galley.rows.first().map_or(0.0, |row| {
        row.pos.y + row.glyphs.first().map_or(0.0, |glyph| glyph.pos.y)
    });
    let at = pos2(
        screen.center().x - galley.size().x / 2.0,
        screen.top() + y * screen.height() + HALF_CAPITAL * now - base,
    );
    let share = 1.0;
    (Line { galley, at, share }, fits)
}

fn widest(l: &Layout) -> f32 {
    WIDEST[usize::from(!l.is_wide())] * l.screen().width()
}

/// The name of the project.
fn shown_name(painter: &Painter, l: &Layout, name: &str, p: &Palette) -> Line {
    line(painter, l, name, NAME, (TEXT_Y, widest(l)), p.text).0
}

/// The greeting: on one line when it fits, else the name below the word. A name that we
/// cannot draw is left out.
fn greeting(painter: &Painter, l: &Layout, name: &GreetName, p: &Palette) -> Vec<Line> {
    let one = |text: &str| line(painter, l, text, GREETING, (TEXT_Y, widest(l)), p.text);
    if name.is_empty() || !can_draw(painter, name) {
        return vec![one("Welcome").0];
    }
    let (whole, fits) = one(&format!("Welcome, {}", name.expose()));
    if fits {
        return vec![whole];
    }
    let room = widest(l);
    let mut word = line(painter, l, "Welcome", [WORD; 2], (WORD_Y, room), p.text).0;
    word.share = WORD_SHARE;
    let at = (LONG_NAME_Y, room);
    let below = line(painter, l, name.expose(), LONG_NAME, at, p.text).0;
    vec![word, below]
}

/// Whether the car screen can show this name: the fonts have all of its signs, and none
/// of them changes its form or its place with those beside it.
pub(crate) fn can_draw(painter: &Painter, name: &GreetName) -> bool {
    let joined = |c: char| {
        matches!(c,
            '\u{300}'..='\u{36f}' | '\u{590}'..='\u{8ff}' | '\u{900}'..='\u{109f}'
            | '\u{1100}'..='\u{11ff}' | '\u{1780}'..='\u{18af}' | '\u{1a00}'..='\u{1cff}'
            | '\u{20d0}'..='\u{20ff}' | '\u{a800}'..='\u{abff}' | '\u{fb1d}'..='\u{fdff}'
            | '\u{fe20}'..='\u{fe2f}' | '\u{fe70}'..='\u{feff}' | '\u{10a00}'..='\u{11fff}'
            | '\u{1f3fb}'..='\u{1f3ff}')
    };
    let font = FontId::proportional(GREETING[0]);
    let mut signs = name.expose().chars().filter(|c| *c != ' ');
    painter.fonts_mut(|fonts| signs.all(|c| !joined(c) && fonts.has_glyph(&font, c)))
}

/// The name as far as the light has uncovered it: each place in the colour of the light
/// first, and in its own after that.
fn uncovered(name: &Line, screen: Rect, lit: Lit) -> Arc<Galley> {
    let mut galley = Galley::clone(&name.galley);
    let (_, tint) = background::light_colours(&lit.palette);
    let there = lit.name();
    for placed in &mut galley.rows {
        let left = name.at.x + placed.pos.x - screen.left();
        let row = Arc::make_mut(&mut placed.row);
        for corner in &mut row.visuals.mesh.vertices {
            let x = (left + corner.pos.x) / screen.width();
            let along = background::along_at(NAME_CURVE, x);
            let since = lit.ms - background::passed(NAME_CURVE, along);
            let own = smooth((since - TINT_AFTER_MS) / TINT_MS);
            let ink = tint.lerp_to_gamma(lit.palette.text, own);
            corner.color = ink.gamma_multiply(smooth(since / UNCOVER_MS) * there);
        }
    }
    Arc::new(galley)
}

impl ShellApp {
    /// Takes over what the daemon said about the intro, and ends one that waited too
    /// long.
    pub(crate) fn watch_intro(&mut self, now_ms: u64) {
        for step in std::mem::take(&mut self.state.intro) {
            match step {
                IntroStep::Wait { greet } => {
                    self.end_intro("another one");
                    if self.intro_barred().is_none() {
                        self.intro = Some(Intro {
                            stage: Stage::Waits {
                                since: now_ms,
                                streams: None,
                            },
                            greet,
                            pace: Pace::default(),
                        });
                    }
                }
                IntroStep::Run { since_ms } => match self.intro.map(|intro| intro.stage) {
                    Some(Stage::Waits { .. }) => self.run_intro(now_ms, since_ms, false),
                    // It began too early: the car has seen nothing of it yet.
                    Some(Stage::Runs(run))
                        if run.alone && now_ms.saturating_sub(run.since) < AGAIN_MS =>
                    {
                        self.run_intro(now_ms, since_ms, false);
                    }
                    _ => {}
                },
                IntroStep::Off => self.end_intro("the car or a button"),
            }
        }
        let Some(intro) = &mut self.intro else {
            return;
        };
        if let Stage::Waits { since, streams } = &mut intro.stage {
            if self.state.link.phase == LinkPhase::Streaming {
                let since = *streams.get_or_insert(now_ms);
                if now_ms.saturating_sub(since) >= ALONE_MS {
                    self.run_intro(now_ms, 0, true);
                }
            } else if now_ms.saturating_sub(*since) >= WAIT_MS {
                self.end_intro("no car");
            }
        }
    }

    /// The first picture went to the car `since_ms` ago.
    fn run_intro(&mut self, now_ms: u64, since_ms: u64, alone: bool) {
        let look = self.look();
        let home = self.stack.current() == Screen::Home;
        let Some(intro) = &mut self.intro else {
            return;
        };
        let course = if look.reduce_motion {
            Course::Plain
        } else if !home {
            Course::Lit(SHORT)
        } else if intro.greet {
            Course::Lit(GREETS)
        } else {
            Course::Lit(FULL)
        };
        let since_ms = if since_ms > LATE_MS { 0 } else { since_ms };
        intro.pace = Pace::default();
        intro.stage = Stage::Runs(Run {
            since: now_ms.saturating_sub(since_ms),
            course,
            home,
            alone,
            landing: None,
            palette: None,
        });
    }

    /// Plays it now, as it is at the start, over whatever page is open.
    pub(crate) fn play_intro(&mut self) {
        let look = self.look();
        self.end_intro("another one");
        let greet = !look.greet_name.is_empty();
        let course = match (look.reduce_motion, greet) {
            (true, _) => Course::Plain,
            (_, true) => Course::Lit(GREETS),
            (_, false) => Course::Lit(FULL),
        };
        self.intro = Some(Intro {
            stage: Stage::Runs(Run {
                // The next picture is its first.
                since: self.now_ms() + STEP.as_millis() as u64,
                course,
                home: self.stack.current() == Screen::Home,
                alone: false,
                landing: None,
                palette: None,
            }),
            greet,
            pace: Pace::default(),
        });
    }

    /// The normal screen is there with the next picture.
    fn end_intro(&mut self, reason: &'static str) {
        let Some(intro) = self.intro.take() else {
            return;
        };
        self.intro_now = None;
        self.home.wallpaper.set_light(None);
        let (form, reason) = match intro.stage {
            Stage::Waits { .. } => ("waiting", reason),
            Stage::Runs(run) => (run.course.name(), run.landing.map_or(reason, |l| l.1)),
        };
        let Pace {
            pictures,
            longest,
            moved,
            ..
        } = intro.pace;
        tracing::info!(
            form,
            pictures,
            longest_gap_ms = longest,
            first_move_ms = moved,
            reason,
            "start intro ended"
        );
    }

    /// The page of the pedal lock covers everything.
    pub(crate) fn lock_ends_intro(&mut self) {
        self.end_intro("the pedal lock");
    }

    /// What must not be covered, or is wanted now.
    fn intro_barred(&self) -> Option<&'static str> {
        let state = &self.state;
        if !state.ready() {
            Some("no connection")
        } else if self.lock_covers() {
            Some("the pedal lock")
        } else if !self.centre_is_ours() || self.opening.is_some() || state.video_gate_closed() {
            Some("an app")
        } else if state.call.status != CallStatus::Idle || state.call.waiting.is_some() {
            Some("a call")
        } else if self.assistant_open || assistant_active(state.assistant.phase) {
            Some("the assistant")
        } else if state.arrival.is_some()
            || state.place_card.is_some()
            || self.setup.is_some()
            || self.type_sheet.is_some()
        {
            Some("a card")
        } else {
            None
        }
    }

    /// Before a picture is drawn: ends the intro when somebody touches the screen or
    /// something else needs it, and works out what this picture shows of it.
    pub(crate) fn begin_intro(&mut self, now_ms: u64, touched: bool, p: &Palette) {
        self.intro_now = None;
        if self.intro.is_none() {
            return;
        }
        let barred = if touched {
            Some("a touch")
        } else {
            self.intro_barred()
        };
        if let Some(reason) = barred {
            self.end_intro(reason);
            return;
        }
        let page = self.stack.current() != Screen::Home;
        let notes = !self.state.toasts.is_empty();
        let own = !self.player_in_front();
        let Some(intro) = &mut self.intro else {
            return;
        };
        let Stage::Runs(run) = &mut intro.stage else {
            self.intro_now = Some(Moment::Ground(1.0));
            return;
        };
        let ms = now_ms.saturating_sub(run.since);
        intro.pace.note(ms);
        let early = |times: Times| ms as f32 <= times.bar - EARLY_PAGE_MS;
        let why = match run.course {
            _ if notes => Some("a note"),
            Course::Lit(times) if run.home && page && early(times) => Some("a page"),
            Course::Lit(_) if !run.home && !page => Some("the home screen"),
            _ if intro.pace.slow >= 2 => Some("too slow"),
            _ => None,
        };
        if let Some(why) = why {
            run.landing.get_or_insert((now_ms, why));
        }
        // The colours of a page that comes in are not those of the ground below it.
        if run.palette.is_none() || (own && !page) {
            run.palette = Some(*p);
        }
        let landed = run
            .landing
            .map(|(since, _)| (now_ms - since) as f32 / LAND_MS);
        // The last step may miss its time by less than a millisecond.
        if ms as f32 + 1.0 >= run.course.end() || landed.is_some_and(|share| share >= 1.0) {
            self.end_intro("done");
            return;
        }
        let settle = smooth(landed.unwrap_or(0.0));
        let ms = ms as f32;
        self.intro_now = Some(match run.course {
            Course::Plain => Moment::Ground((1.0 - smooth(ms / PLAIN_MS)) * (1.0 - settle)),
            Course::Lit(times) => Moment::Lit(Lit {
                ms,
                times,
                settle,
                palette: run.palette.unwrap_or(*p),
            }),
        });
        let light = self.lit().map(Lit::light);
        self.home.wallpaper.set_light(light);
    }

    /// The intro needs its next picture soon.
    pub(crate) fn move_intro(&mut self) {
        let now = self.motion.now();
        match self.intro.map(|intro| intro.stage) {
            Some(Stage::Runs(_)) => {
                self.motion.moves();
                // Pages come with it, not with their own way in.
                self.motion.arrive();
            }
            Some(Stage::Waits { since, streams }) => {
                let end = streams.map_or(since + WAIT_MS, |at| at + ALONE_MS);
                self.motion.wake_in(end.saturating_sub(now));
            }
            None => {}
        }
    }

    /// The light draws this picture.
    pub(crate) fn lit(&self) -> Option<Lit> {
        match self.intro_now {
            Some(Moment::Lit(lit)) => Some(lit),
            _ => None,
        }
    }

    /// The light draws, and a page is open in place of the icons.
    fn lit_page(&self) -> Option<Lit> {
        self.lit().filter(|_| self.stack.current() != Screen::Home)
    }

    /// The picture of the light below a page, before the page and its side bar are
    /// drawn over it.
    pub(crate) fn draw_intro_ground(&mut self, ui: &Ui, l: &Layout) {
        if let Some(lit) = self.lit_page() {
            let wallpaper = &mut self.home.wallpaper;
            wallpaper.paint(ui.painter(), l.screen(), &lit.palette);
        }
    }

    /// Lets the page that was drawn since `mark` come in.
    pub(crate) fn enter_with_intro(&self, ui: &Ui, mark: egui::layers::ShapeIdx) {
        if let Some(lit) = self.lit_page() {
            motion::shift(ui, mark, Vec2::ZERO, lit.page());
        }
    }

    /// The same for the side bar: beside a page it comes with the page (`page`), over the
    /// icons it comes by itself, without the picture behind it.
    pub(crate) fn bar_with_intro(
        &self,
        ui: &Ui,
        l: &Layout,
        mark: egui::layers::ShapeIdx,
        page: bool,
    ) {
        if let Some(lit) = self.lit()
            && page == self.lit_page().is_some()
        {
            let (off, share) = if page {
                (Vec2::ZERO, lit.page())
            } else {
                lit.bar()
            };
            motion::shift(ui, mark, off * l.px(1.0), share);
        }
    }

    /// The words, over everything else; or the plain ground over all of it.
    pub(crate) fn draw_intro(&mut self, ui: &Ui, l: &Layout, p: &Palette) {
        let painter = ui.painter();
        let name = self.look().greet_name;
        match self.intro_now {
            None => {}
            Some(Moment::Ground(share)) => {
                if self.waits_for_intro() {
                    // Below the ground: so their letters are ready.
                    let name = shown_name(painter, l, SHOWN_NAME, p);
                    painter.galley(name.at, name.galley, p.text);
                    for line in self.greeting(painter, l, p) {
                        painter.galley(line.at, line.galley, p.text);
                    }
                }
                let ground = p.background.gamma_multiply(share);
                painter.rect_filled(ui.max_rect().union(l.screen()), 0.0, ground);
            }
            Some(Moment::Lit(lit)) => {
                let p = &lit.palette;
                if lit.name() > 0.0 {
                    let name = shown_name(painter, l, SHOWN_NAME, p);
                    let galley = uncovered(&name, l.screen(), lit);
                    painter.galley(name.at, galley, p.text);
                }
                if let Some((below, share)) = lit.greeting() {
                    for line in greeting(painter, l, &name, p) {
                        let at = line.at + vec2(0.0, l.px(below).round());
                        let mut text = TextShape::new(at, line.galley, p.text);
                        text.opacity_factor = share * line.share;
                        painter.add(text);
                    }
                }
            }
        }
    }

    fn greeting(&self, painter: &Painter, l: &Layout, p: &Palette) -> Vec<Line> {
        let greets = self.intro.is_some_and(|intro| intro.greet);
        if greets {
            greeting(painter, l, &self.look().greet_name, p)
        } else {
            Vec::new()
        }
    }

    fn waits_for_intro(&self) -> bool {
        matches!(
            self.intro.map(|intro| intro.stage),
            Some(Stage::Waits { .. })
        )
    }

    /// The cover says nothing yet: the shell has just started, and the first picture
    /// that the car gets may be the one of the intro.
    pub(crate) fn cover_is_quiet(&self, now_ms: u64) -> bool {
        self.config.shell.intro && self.state.hello_count == 0 && now_ms < QUIET_COVER_MS
    }
}

impl Pace {
    /// A picture is drawn `ms` after the start.
    fn note(&mut self, ms: u64) {
        self.pictures += 1;
        if let Some(last) = self.last.replace(ms) {
            let gap = ms.saturating_sub(last);
            self.longest = self.longest.max(gap);
            self.slow += u32::from(gap > SLOW_MS && last < SLOW_WITHIN_MS);
        }
        if ms > 0 {
            self.moved.get_or_insert(ms);
        }
    }
}

#[cfg(test)]
#[path = "intro_tests.rs"]
mod tests;
