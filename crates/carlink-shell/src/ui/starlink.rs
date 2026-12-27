//! The Starlink page: whether the sky is free from here, how fast and how stable the
//! internet is, and what the dish needs. "Overview" answers that in a glance, "Details"
//! ([`details`]) has all the rest. It only shows; nothing here changes the dish.
//!
//! Nothing here depends on whether the vehicle moves.

mod details;
mod dome;
mod gauges;
mod graph;
mod ink;
mod sky;

use carlink_core::{
    AppId, DishAlert, DishContact, DishGraph, DishState, StarlinkHistory, StarlinkStatus,
};
use egui::{Painter, Rect, Ui};

use crate::app::{ShellApp, UiAction};
use crate::icons::IconKind;
use crate::layout::Layout;
use crate::motion::Motion;
use crate::screen::grid::{Pen, area};
use crate::sizes::{BODY, MAIN_TOUCH, frame, lists};
use crate::theme::Palette;
use crate::ui::search::rows;
use crate::ui::widgets::{self, Look};

use dome::{Dome, Place};
use gauges::Dials;
use graph::{Graph, Plot};
use ink::{
    ALARM, EMBER, Ink, Kept, Page, READING, SAYING, SAYING_SMALL, SHARE, STATE, STRONG, Side,
    TIGHT, WORDS,
};
use sky::Sky;

/// The two views, and how wide their tabs are.
const VIEWS: [&str; 2] = ["Overview", "Details"];
const TABS: f32 = 470.0;
/// The button beside them.
const BUTTON: f32 = 330.0;
/// The button of the page without a dish.
const ACCOUNT: f32 = 350.0;
/// The wide form needs a picture this wide; one that is less wide has the small form.
const WIDE_FROM: f32 = 1904.0;
/// The line that the last words of the first view stand on, and from one to the next.
const FOOT: f32 = 842.0;
const LINE: f32 = 46.0;
/// The graphs: how wide they are, the top of the first, from one to the next and how high
/// each is. The columns begin below its words.
const GRAPHS: [f32; 2] = [540.0, 720.0];
const GRAPHS_TOP: f32 = 134.0;
const GRAPH_EACH: f32 = 223.0;
const GRAPH_HIGH: f32 = 203.0;
const GRAPH_WORDS: f32 = 98.0;
/// The words for the state do not go on behind this, for the dome is there.
const STATE_ROOM: [f32; 2] = [370.0, 400.0];
/// The words beside the share that is blocked end here.
const SHARE_END: f32 = 625.0;
/// From so many lost pings on the internet is hardly of use, percent.
const LOSSY: f32 = 20.0;
/// What stands for a number that the dish did not tell.
const NOTHING: &str = "–";

/// What the page keeps from one picture to the next.
#[derive(Debug, Default)]
pub(crate) struct StarlinkView {
    /// The second view is shown.
    pub details: bool,
    /// The first of the warnings that is shown there.
    pub warnings_from: usize,
    /// The small picture shows the second half of the list there.
    pub more_lines: bool,
    sky: Sky,
    dome: Dome,
    /// Download, upload, delay and power.
    graphs: [Graph; 4],
    dials: Dials,
    /// The light of the state, `true` for a good one, and the signs of the legend, `true`
    /// with that for the aim.
    light: Kept<(Ink, bool)>,
    legend: Kept<(Ink, bool)>,
}

impl StarlinkView {
    /// The page is opened: from its first view.
    pub(crate) fn begin(&mut self) {
        self.turn_to(false);
        self.dome.begin();
        self.graphs.iter_mut().for_each(Graph::begin);
    }

    /// Shows the first view or the details, those from their beginning.
    fn turn_to(&mut self, details: bool) {
        (self.details, self.warnings_from, self.more_lines) = (details, 0, false);
    }

    /// The daemon has no map any more, because the page was left or the dish is lost: what
    /// was drawn of it goes too.
    pub(crate) fn forget_map(&mut self) {
        if self.sky.forget() {
            self.dome.forget();
        }
    }
}

/// The ground of the page, which goes on behind the side bar.
pub(crate) fn draw_ground(painter: &Painter, r: Rect, p: &Palette) {
    ink::ground(painter, r, p);
}

/// How good a state is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mood {
    Good,
    /// It takes its time.
    Waits,
    Bad,
}

/// What stands in the first card: a name for the state and a sentence.
fn state_words(status: &StarlinkStatus) -> (&'static str, &'static str, Mood) {
    if status.contact != DishContact::Reached {
        return ("Looking for the dish", "One moment", Mood::Waits);
    }
    match status.state {
        DishState::Online if status.obstructed == Some(true) => {
            ("Online", "Something is in the way now", Mood::Waits)
        }
        DishState::Online if is_lossy(status) => ("Online", "Many pings get lost", Mood::Waits),
        DishState::Online => ("Online", "The dish is connected", Mood::Good),
        DishState::Searching => ("Searching", "Looking for satellites", Mood::Waits),
        DishState::Starting => ("Starting", "This can take a few minutes", Mood::Waits),
        DishState::Obstructed => ("Blocked", "Something is in the way", Mood::Bad),
        DishState::Stowed => ("Folded", "Folded for transport", Mood::Bad),
        DishState::TooHot => ("Too hot", "Off until it cools down", Mood::Bad),
        DishState::Asleep => ("Asleep", "It sleeps to save power", Mood::Waits),
        DishState::NoInternet => ("No internet", "The dish is on", Mood::Bad),
        DishState::Unknown => ("Dish found", "It did not say if it is online", Mood::Waits),
    }
}

/// So much gets lost right now that all is not well.
fn is_lossy(status: &StarlinkStatus) -> bool {
    status.drop_pct.is_some_and(|lost| lost >= LOSSY)
}

/// One of its warnings, short enough for a third of the wide page.
fn warning_words(alert: DishAlert) -> &'static str {
    match alert {
        DishAlert::MotorsStuck => "The dish can't turn",
        DishAlert::Hot => "Hot, so it is slower",
        DishAlert::TooHot => "Too hot, turned itself off",
        DishAlert::NotUpright => "The dish is not upright",
        DishAlert::WrongPlace => "Not allowed at this place",
        DishAlert::UnexpectedPlace => "Not where it is expected",
        DishAlert::PlaceUnknown => "Its place is not known",
        DishAlert::SlowCable => "The cable is slow",
        DishAlert::NoCable => "The cable has no contact",
        DishAlert::UpdateWaiting => "Update after a restart",
        DishAlert::Heating => "Melting snow",
        DishAlert::PowerSupplyHot => "The power supply is hot",
        DishAlert::SavingPower => "Saving power",
        DishAlert::WeakSignal => "Signal below expected",
        DishAlert::MapReset => "Sky map starts over",
        DishAlert::WaterInDish => "Water in the dish",
        DishAlert::WaterInRouter => "Water in the router",
        DishAlert::SpeedLimited => "The speed is limited",
        DishAlert::TooFast => "Too fast for your plan",
        DishAlert::AccountStopped => "Look at your account",
        DishAlert::ServiceOff => "The service is off",
        DishAlert::Other => "The dish has a warning",
    }
}

/// These only tell something. The others say what is wrong.
fn is_mere_news(alert: DishAlert) -> bool {
    matches!(
        alert,
        DishAlert::UpdateWaiting
            | DishAlert::Heating
            | DishAlert::SavingPower
            | DishAlert::MapReset
            | DishAlert::SpeedLimited
    )
}

/// A number with two figures or more, as for a speed in Mbps.
fn mbps(value: f32) -> String {
    match value.max(0.0) {
        v if v < 0.05 => "0".to_owned(),
        v if v < 9.95 => format!("{v:.1}"),
        v => format!("{v:.0}"),
    }
}

/// A speed and its unit. That is Mbps for all that a dish usually does: a unit that
/// changes is easily missed.
fn speed(mega: f32) -> (String, &'static str) {
    if mega < 999.5 {
        (mbps(mega), "Mbps")
    } else {
        (mbps(mega / 1000.0), "Gbps")
    }
}

/// A delay and its unit.
fn delay(ms: f32) -> (String, &'static str) {
    match ms.max(0.0) {
        ms if ms < 999.5 => (format!("{ms:.0}"), "ms"),
        ms => (format!("{:.1}", ms / 1000.0), "s"),
    }
}

/// How often the internet was gone, and the mark that the graph has for it. A smaller loss
/// is named only when there was nothing worse.
fn dropouts(history: &StarlinkHistory) -> (String, Option<bool>) {
    let marked = graph::peak(&history.drop_pct).is_some_and(|lost| lost >= graph::LOST);
    match history.breaks {
        None => (String::new(), None),
        Some(0) if marked => ("Some loss".to_owned(), Some(false)),
        Some(0) => ("No dropouts".to_owned(), None),
        Some(1) => ("1 dropout".to_owned(), Some(true)),
        Some(n) => (format!("{n} dropouts"), Some(true)),
    }
}

/// For how long it runs: the largest unit, and the next one when that is not 0.
fn runs_for(seconds: u64) -> String {
    let minutes = seconds / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    let whole = runs_about(seconds);
    match (days, hours, minutes) {
        (0, 0, _) | (0, _, 0) | (1.., 0, _) => whole,
        (0, _, minutes) => format!("{whole} {minutes} min"),
        (_, hours, _) => format!("{whole} {hours} h"),
    }
}

/// The same in the largest unit alone.
fn runs_about(seconds: u64) -> String {
    let minutes = seconds / 60;
    match (minutes / 1440, minutes / 60) {
        (0, 0) => format!("{} min", minutes.max(1)),
        (0, hours) => format!("{hours} h"),
        (days, _) => plural(days, "day"),
    }
}

/// The warnings, what is wrong before what is mere news.
fn sorted(status: &StarlinkStatus) -> Vec<DishAlert> {
    let mut all = status.alerts.clone();
    all.sort_by_key(|alert| is_mere_news(*alert));
    all
}

impl ShellApp {
    pub(crate) fn draw_starlink(
        &mut self,
        ui: &mut Ui,
        l: &Layout,
        p: &Palette,
        a: &mut Vec<UiAction>,
    ) {
        let pen = Pen::new(ui, l, p);
        let (wide, end) = (pen.g.width >= WIDE_FROM, rows::right(&pen.g));
        let page = &Page::new(pen, p, wide, end);
        // A picture of the demo is the same every time: it waits for the map.
        let at_once = self.is_demo();
        let (view, motion) = (&mut self.starlink_view, &mut self.motion);
        let status = &self.state.starlink;
        let account = match status.contact {
            DishContact::Unreachable => without_dish(
                page,
                view,
                motion,
                "Can't reach the dish",
                "It may be off, or this screen is on another Wi-Fi. \
                 Some routers also hide the dish. Your account still works.",
            ),
            DishContact::Unreadable => without_dish(
                page,
                view,
                motion,
                "Can't read the dish",
                "It answered in a way that is new here. Your account still works.",
            ),
            DishContact::Asking | DishContact::Reached => {
                let (map, day) = (&self.state.starlink_map, page.ink.day);
                view.sky.follow(ui.ctx(), map, day, at_once);
                let chosen = Some(usize::from(view.details));
                let tabs = widgets::tabs(&page.pen, motion, "starlink", &VIEWS, chosen, TABS);
                if let Some(tapped) = tabs {
                    view.turn_to(tapped == 1);
                }
                let history = &self.state.starlink_history;
                if view.details {
                    details::draw(page, view, motion, status, history);
                } else {
                    overview(page, view, motion, status, history);
                }
                let high = lists::TABS_HEIGHT;
                let button = area(end - BUTTON, lists::TABS_MIN.y, BUTTON, high);
                page.pen
                    .button(button, "Open account", None, Look::Ghost, true)
            }
        };
        if account {
            a.push(UiAction::OpenApp(AppId::StarlinkAccount));
        }
    }
}

/// The page while nobody answers: an empty sky, what can be the reason, and the account.
/// `true` when that is tapped.
fn without_dish(
    page: &Page<'_>,
    view: &mut StarlinkView,
    motion: &mut Motion,
    title: &str,
    sentence: &str,
) -> bool {
    let (p, left) = (&page.pen.p, frame::LEFT);
    let cx = (left + page.end) / 2.0;
    page.put([left, 82.0], Side::Left, "Starlink", STATE, p.text);
    let (radius, font, room) = if page.wide {
        (196.0, SAYING, 1000.0)
    } else {
        (176.0, SAYING_SMALL, 940.0)
    };
    let at = Place {
        c: [cx, 300.0],
        radius,
        points: 1000,
    };
    let nothing = StarlinkStatus::without_answer(DishContact::Asking);
    let mut sky = Sky::default();
    view.dome.draw(page, motion, &mut sky, at, &nothing, false);
    page.put([cx, 570.0], Side::Middle, title, font, p.text);
    let mut y = 628.0;
    for (n, line) in page.lines(sentence, WORDS, room).iter().enumerate() {
        y = 628.0 + LINE * n as f32;
        page.put([cx, y], Side::Middle, line, WORDS, p.text_dim);
    }
    let button = area(cx - ACCOUNT / 2.0, y + 38.0, ACCOUNT, MAIN_TOUCH);
    page.pen
        .button(button, "Open account", None, Look::Primary, true)
}

/// The first view: how it is, the sky, and the graphs.
fn overview(
    page: &Page<'_>,
    view: &mut StarlinkView,
    motion: &mut Motion,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    let graphs_at = page.end - GRAPHS[usize::from(page.wide)];
    let verdict = view.sky.verdict(status);
    let at = if page.wide {
        Place {
            c: [776.0, 462.0],
            radius: 292.0,
            points: 2600,
        }
    } else {
        // In the middle between the edge and the graphs.
        Place {
            c: [(frame::LEFT + graphs_at - 40.0) / 2.0, 478.0],
            radius: 184.0,
            points: 1300,
        }
    };
    let marks = verdict.share.is_some() || status.obstructed == Some(true);
    let sky = &mut view.sky;
    let aimed = view.dome.draw(page, motion, sky, at, status, marks);
    state(page, &mut view.light, status, at, graphs_at - 40.0);
    say_verdict(page, &verdict, status);
    if page.wide {
        legend(page, &mut view.legend, aimed);
    }
    graphs(page, graphs_at, view, motion, status, history);
    if status.contact == DishContact::Reached && chip(page, &sorted(status)) {
        view.turn_to(true);
    }
}

/// How it is: a sign and a word, a sentence, and for how long it runs. In the wide picture
/// the last line ends before the scale of the dome, in the small one all ends at `right`.
fn state(
    page: &Page<'_>,
    light: &mut Kept<(Ink, bool)>,
    status: &StarlinkStatus,
    dome: Place,
    right: f32,
) {
    let (p, x) = (&page.pen.p, frame::LEFT);
    let dim = p.text_dim;
    let (name, sentence, mood) = state_words(status);
    let (ink, good) = (page.ink, mood == Mood::Good);
    if mood != Mood::Waits {
        let form = light.get(page.pen.g, (ink, good), |form| {
            let c = [x + 16.0, 170.0];
            if !ink.day {
                let rgb = if good { [52, 199, 89] } else { [255, 176, 46] };
                form.glow(c, 46.0, rgb, 0.55);
            }
            if good {
                form.disc(c, 13.0, ink.well(1.0));
            }
        });
        page.show(&form);
    }
    let words_at = match mood {
        Mood::Good => x + 46.0,
        Mood::Bad => {
            page.pen
                .icon(IconKind::Warning, x + 20.0, 168.0, 52.0, p.warning);
            x + 58.0
        }
        Mood::Waits => {
            page.pen.icon(IconKind::Dish, x + 20.0, 169.0, 50.0, dim);
            x + 58.0
        }
    };
    let running = |words: fn(u64) -> String| {
        let runs = status.uptime_s.map(words);
        runs.map_or(String::new(), |runs| format!("Running {runs}"))
    };
    if !page.wide {
        let named = page.put([words_at, 189.0], Side::Left, name, STATE, p.text);
        let said = page.put([x, 237.0], Side::Left, sentence, WORDS, dim);
        // Beside the one or the other: what the round sign above has no room for, or for how
        // long it runs. The details have both.
        let ends = [(words_at + named, 189.0), (x + said, 237.0)];
        let beside = |words: &str, font, sign: f32| {
            let from = right - page.width(words, font) - sign - 20.0;
            ends.into_iter().find(|(end, _)| *end < from)
        };
        let mut all = Vec::new();
        match status.alerts.as_slice() {
            _ if status.contact != DishContact::Reached => {}
            [one] => {
                let words = warning_words(*one);
                all.extend([WORDS, TIGHT].map(|font| (words.to_owned(), font, 0.0)));
            }
            many => {
                let [bad, news] = counted(many);
                if bad > 0 && news > 0 {
                    all.push((plural(news, "note"), WORDS, 46.0));
                }
            }
        }
        let told = all.len();
        all.extend([runs_for, runs_about].map(|words| (running(words), WORDS, 0.0)));
        for (n, (words, font, sign)) in all.into_iter().enumerate() {
            let Some((_, y)) = beside(&words, font, sign) else {
                continue;
            };
            let ink = if n < told { p.text } else { dim };
            let wide = page.put([right, y], Side::Right, &words, font, ink);
            if sign > 0.0 {
                let cx = right - wide - 27.0;
                page.pen.icon(IconKind::Note, cx, y - 12.0, 40.0, dim);
            }
            return;
        }
        return;
    }
    let mut down = 0.0;
    let [name_room, sentence_room] = STATE_ROOM;
    if page.width(name, STATE) > name_room {
        for (n, line) in page.halves(name, STATE).iter().enumerate() {
            let y = 189.0 + 54.0 * n as f32;
            page.put([words_at, y], Side::Left, line, STATE, p.text);
        }
        down = 54.0;
    } else {
        page.put([words_at, 189.0], Side::Left, name, STATE, p.text);
    }
    let runs_at = if page.width(sentence, WORDS) > sentence_room {
        for (n, line) in page.halves(sentence, WORDS).iter().enumerate() {
            let y = 233.0 + 40.0 * n as f32 + down;
            page.put([x, y], Side::Left, line, WORDS, dim);
        }
        313.0
    } else {
        page.put([x, 237.0 + down], Side::Left, sentence, WORDS, dim);
        281.0
    };
    let y = runs_at + down;
    // Without the hours, or the minutes, when the scale of the dome comes too near.
    let room = dome.scale_at(y) - 16.0 - x;
    let mut runs = running(runs_for);
    if page.width(&runs, WORDS) > room {
        runs = running(runs_about);
    }
    page.put([x, y], Side::Left, &runs, WORDS, dim);
}

/// What the sky is like: a large number or a few words, where, and for how much of the time.
fn say_verdict(page: &Page<'_>, verdict: &sky::Verdict, status: &StarlinkStatus) {
    let (p, x) = (&page.pen.p, frame::LEFT);
    let y = FOOT - LINE * 2.0;
    if let Some(share) = &verdict.share {
        let wide = page.put([x - 4.0, y], Side::Left, share, SHARE, p.text);
        let mut at = x - 4.0 + wide + 14.0;
        if !page.wide {
            // There is no legend, so this says what the colour means.
            let c = [at + 9.0, y - 13.0];
            page.draw(|form| {
                if !page.ink.day {
                    form.glow(c, 24.0, EMBER, 0.60);
                }
                form.disc(c, 9.0, page.ink.amber(1.0));
            });
            at += 30.0;
        }
        let fits = at + page.width(&verdict.title, STRONG) <= SHARE_END;
        // The state says "now" already.
        let title = if fits { &verdict.title } else { "blocked" };
        page.put([at, y], Side::Left, title, STRONG, p.text);
    } else {
        let at = [x - 2.0, y - 2.0];
        page.put(at, Side::Left, &verdict.title, SAYING, p.text);
    }
    let place = &verdict.place;
    page.put([x, FOOT - LINE], Side::Left, place, WORDS, p.text_dim);
    if let Some(share) = sky::share_told(status, status.obstructed_time_pct) {
        let wide = page.put([x, FOOT], Side::Left, "Time blocked", WORDS, p.text_dim);
        let at = [x + wide + 12.0, FOOT];
        page.put(at, Side::Left, &sky::percent(share), WORDS, p.text);
    }
}

/// What the colours on the dome mean.
fn legend(page: &Page<'_>, kept: &mut Kept<(Ink, bool)>, aimed: bool) {
    let ink = page.ink;
    let rows: &[&str] = if aimed {
        &["Clear", "Blocked", "Dish aim"]
    } else {
        &["Clear", "Blocked"]
    };
    let line = |n: usize| FOOT - LINE * (rows.len() - 1 - n) as f32;
    for (n, words) in rows.iter().enumerate() {
        page.put(
            [986.0, line(n)],
            Side::Left,
            words,
            WORDS,
            page.pen.p.text_dim,
        );
    }
    let signs = kept.get(page.pen.g, (ink, aimed), |form| {
        for n in 0..rows.len() {
            let c = [962.0, line(n) - 12.0];
            let (light, colour) = match n {
                0 => {
                    let clear = ink.either(([111, 168, 255], 1.0), ([127, 166, 242], 1.0));
                    ([90, 140, 255], clear)
                }
                1 => (EMBER, ink.amber(1.0)),
                _ => {
                    let ink = ink.either(([255; 3], 1.0), ([10, 18, 48], 1.0));
                    form.ring(c, 9.0, 2.6, ink);
                    form.disc(c, 2.6, ink);
                    continue;
                }
            };
            if !ink.day {
                form.glow(c, 26.0, light, 0.60);
            }
            form.disc(c, 10.0, colour);
        }
    });
    page.show(&signs);
}

/// What the dish complains about, between the tabs and the button. `true` when it is tapped.
fn chip(page: &Page<'_>, all: &[DishAlert]) -> bool {
    let [first, rest @ ..] = all else {
        return false;
    };
    let (p, wide) = (&page.pen.p, page.wide);
    let news = is_mere_news(*first);
    let words = match rest {
        [] if wide => warning_words(*first).to_owned(),
        _ if wide => count_all(all),
        _ => count_words(all),
    };
    let (before, sign, gap, after, arrow) = if wide {
        (28.0, 40.0, 14.0, 76.0, 34.0)
    } else {
        (20.0, 40.0, 8.0, 48.0, 24.0)
    };
    let across = before + sign + gap + page.width(&words, WORDS) + after;
    let (tabs, button) = (frame::LEFT + TABS, page.end - BUTTON);
    let x = if wide {
        button - frame::TILE_GAP - across
    } else {
        (tabs + button - across) / 2.0
    };
    let r = area(x, lists::TABS_MIN.y, across, lists::TABS_HEIGHT);
    let radius = r.height() / 2.0;
    let response = page.pen.hit(r, "warnings");
    if news {
        page.pen.glass(r, radius);
        page.pen.press(r, radius, &response);
    } else {
        let ground = ALARM[usize::from(page.ink.day)];
        page.pen.fill(r, radius, ground);
        page.pen.edge_in(r, radius, page.ink.amber(0.55));
        page.pen.press_on(r, radius, &response, ground);
    }
    let (kind, ink) = if news {
        (IconKind::Note, p.text_dim)
    } else {
        (IconKind::Warning, p.warning)
    };
    let cy = r.center().y;
    page.pen
        .icon(kind, x + before + sign / 2.0, cy, sign * 1.12, ink);
    let at = [x + before + sign + gap, cy + BODY * 0.36];
    page.put(at, Side::Left, &words, WORDS, p.text);
    page.chevron(r.right() - arrow, cy);
    response.clicked()
}

/// So many are warnings, and so many mere news.
fn counted(all: &[DishAlert]) -> [u64; 2] {
    let news = all.iter().filter(|alert| is_mere_news(**alert)).count() as u64;
    [all.len() as u64 - news, news]
}

fn plural(count: impl Into<u64>, what: &str) -> String {
    let count = count.into();
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// How many warnings there are, or notes when all of them are mere news.
fn count_words(all: &[DishAlert]) -> String {
    match counted(all) {
        [0, news] => plural(news, "note"),
        [bad, _] => plural(bad, "warning"),
    }
}

/// The warnings and the notes, as many as the details have.
fn count_all(all: &[DishAlert]) -> String {
    match counted(all) {
        [bad, news] if bad > 0 && news > 0 => {
            format!("{}, {}", plural(bad, "warning"), plural(news, "note"))
        }
        _ => count_words(all),
    }
}

/// The graphs with their numbers, one below the other over the same time, from `x` on.
fn graphs(
    page: &Page<'_>,
    x: f32,
    view: &mut StarlinkView,
    motion: &mut Motion,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    let (p, end) = (&page.pen.p, page.end);
    let dim = p.text_dim;
    let of = |bps: Option<f32>| match bps {
        Some(bps) => speed(bps / 1e6),
        None => (NOTHING.to_owned(), ""),
    };
    let (down, up) = (of(status.down_bps), of(status.up_bps));
    // Its unit is the one beside it, and is said only when it is another one.
    let most = |graph: &DishGraph, beside: &str| match graph::peak(graph).map(speed) {
        Some((peak, unit)) if unit == beside || beside.is_empty() && unit == "Mbps" => {
            format!("Peak {peak}")
        }
        Some((peak, unit)) => format!("Peak {peak} {unit}"),
        None => String::new(),
    };
    let most_down = most(&history.down_mbps, down.1);
    let most_up = most(&history.up_mbps, up.1);
    let late = status.latency_ms.map_or((NOTHING.to_owned(), ""), delay);
    let (dropouts, marked) = dropouts(history);
    let plot = |name, look, values, least| Plot {
        name,
        look,
        values,
        least,
        lost: true,
    };
    use graph::Look::{Columns, Line};
    let all = [
        (
            "Download",
            down,
            most_down,
            None,
            plot("down", Columns, &history.down_mbps, 5.0),
        ),
        (
            "Upload",
            up,
            most_up,
            None,
            plot("up", Columns, &history.up_mbps, 2.0),
        ),
        (
            "Delay",
            late,
            dropouts,
            marked,
            plot("delay", Line, &history.latency_ms, 50.0),
        ),
    ];
    for (n, (name, (value, unit), below, mark, plot)) in all.into_iter().enumerate() {
        let top = GRAPHS_TOP + GRAPH_EACH * n as f32;
        page.put([x, top + 34.0], Side::Left, name, WORDS, p.text);
        let mut at = x;
        if let Some(gone) = mark {
            // What the bars in the graph mean.
            let ink = graph::lost_ink(page.ink, gone);
            page.draw(|form| form.slab(area(x, top + 52.0, 7.0, 26.0), 2.0, ink));
            at += 19.0;
        }
        let foot = top + 77.0;
        page.put([at, foot], Side::Left, &below, WORDS, dim);
        let unit = page.put([end, foot], Side::Right, unit, WORDS, dim);
        let (at, ink) = if value == NOTHING {
            (end, dim)
        } else {
            (end - unit - 12.0, p.text)
        };
        page.figures([at, foot], Side::Right, &value, READING, ink);
        let high = GRAPH_HIGH - GRAPH_WORDS;
        let r = area(x, top + GRAPH_WORDS, end - x, high);
        view.graphs[n].draw(page, motion, r, history, &plot);
    }
    page.put([x, FOOT], Side::Left, "15 min ago", WORDS, dim);
    page.put([end, FOOT], Side::Right, "Now", WORDS, dim);
}

#[cfg(test)]
mod tests;
