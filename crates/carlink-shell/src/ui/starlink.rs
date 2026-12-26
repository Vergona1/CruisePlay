//! The Starlink page: whether the sky is free from here, how fast and how stable the
//! internet is, and what the dish needs. "Overview" answers that in a glance, "Details"
//! ([`details`]) has all the rest. It only shows; nothing here changes the dish.
//!
//! Nothing here depends on whether the vehicle moves.

mod details;
mod graph;
mod sky;

use carlink_core::{
    AppId, DishAlert, DishContact, DishGraph, DishState, StarlinkHistory, StarlinkStatus,
};
use egui::text::LayoutJob;
use egui::{Align2, Color32, Rect, Ui};

use crate::app::{ShellApp, UiAction};
use crate::icons::IconKind;
use crate::layout::Layout;
use crate::motion::Motion;
use crate::screen::grid::{Pen, area, around};
use crate::sizes::{BODY, CONTROL, TITLE, WIDE_FROM, frame, lists};
use crate::theme::Palette;
use crate::ui::pages::{Blank, hairline};
use crate::ui::search::rows;
use crate::ui::widgets::{self, Look};

use graph::Graph;
use sky::{Sky, SkyInk};

/// Corners and inner edge of a card.
const RADIUS: f32 = 28.0;
const PAD: f32 = 32.0;
/// The two views, and how wide their tabs are.
const VIEWS: [&str; 2] = ["Overview", "Details"];
const TABS: f32 = 470.0;
/// The button beside them.
const BUTTON: f32 = 330.0;
/// Where the content ends.
const FOOT: f32 = 850.0;
/// The line that says how it is.
const STATE_HIGH: f32 = 100.0;
/// The round sign of the state.
const SIGN: f32 = 64.0;
/// The card with the map: in the small picture, and in the wide one with words beside it.
const SKY_WIDE: [f32; 2] = [500.0, 940.0];
/// The room for a number of a graph with its unit.
const NUMBER: f32 = 222.0;
/// The words below the graphs.
const AXIS: f32 = 58.0;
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
    /// Download, upload, delay and power.
    graphs: [Graph; 4],
}

impl StarlinkView {
    /// The page is opened: from its first view.
    pub(crate) fn begin(&mut self) {
        self.turn_to(false);
    }

    /// Shows the first view or the details, those from their beginning.
    fn turn_to(&mut self, details: bool) {
        (self.details, self.warnings_from, self.more_lines) = (details, 0, false);
    }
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
        DishState::TooHot => ("Too hot", "Off until it has cooled down", Mood::Bad),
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
        DishAlert::MapReset => "The sky map starts anew",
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

/// For how long it runs.
fn runs_for(seconds: u64) -> String {
    let minutes = seconds / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{} min", minutes.max(1)),
        (0, _) => format!("{hours} h {minutes} min"),
        (1, _) => format!("1 day {hours} h"),
        _ => format!("{days} days {hours} h"),
    }
}

/// The warnings, what is wrong before what is mere news.
fn sorted(status: &StarlinkStatus) -> Vec<DishAlert> {
    let mut all = status.alerts.clone();
    all.sort_by_key(|alert| is_mere_news(*alert));
    all
}

/// The sign of a warning or of news, and its colour.
fn alert_sign(news: bool, p: &Palette) -> (IconKind, Color32) {
    if news {
        (IconKind::Dish, p.text_dim)
    } else {
        (IconKind::Warning, p.warning)
    }
}

fn card(pen: &Pen<'_>, r: Rect) {
    pen.fill(r, RADIUS, pen.p.surface);
    pen.edge(r, RADIUS);
}

/// A large number and its unit, whose right end is at `x`. The figures have cells of one
/// width: they do not shiver, and nothing else moves when one more comes.
fn number(pen: &Pen<'_>, x: f32, cy: f32, value: &str, unit: &str) {
    let p = &pen.p;
    let font = widgets::bold_font(&pen.painter, pen.g.text(TITLE));
    let of_unit = pen.width(unit, BODY) + 2.0;
    let align = Align2::RIGHT_CENTER;
    let (at, unit_x) = if unit.is_empty() {
        (x, x)
    } else {
        (x - of_unit - 10.0, x - of_unit + 2.0)
    };
    widgets::figures(&pen.painter, pen.g.at(at, cy), align, value, &font, p.text);
    let from = Align2::LEFT_CENTER;
    pen.text(unit_x, cy + 5.0, from, unit, BODY, p.text_dim, of_unit);
}

impl ShellApp {
    pub(crate) fn draw_starlink(
        &mut self,
        ui: &mut Ui,
        l: &Layout,
        p: &Palette,
        a: &mut Vec<UiAction>,
    ) {
        let pen = &Pen::new(ui, l, p);
        let end = rows::right(&pen.g);
        let (view, motion) = (&mut self.starlink_view, &mut self.motion);
        let status = &self.state.starlink;
        let blank = |title, sentence| {
            pen.title("Starlink", false, end);
            let blank = Blank {
                sign: IconKind::Dish,
                title,
                sentence,
                button: Some("Open account"),
            };
            blank.draw(pen)
        };
        let account = match status.contact {
            DishContact::Unreachable => blank(
                "Can't reach the dish",
                "It may be off, or this screen is on another Wi-Fi. \
                 Some routers also hide the dish. Your account still works.",
            ),
            DishContact::Unreadable => blank(
                "Can't read the dish",
                "It answered in a way that is new here. Your account still works.",
            ),
            DishContact::Asking | DishContact::Reached => {
                view.sky.follow(ui.ctx(), &self.state.starlink_map);
                let chosen = Some(usize::from(view.details));
                if let Some(tapped) = widgets::tabs(pen, motion, "starlink", &VIEWS, chosen, TABS) {
                    view.turn_to(tapped == 1);
                }
                let history = &self.state.starlink_history;
                if view.details {
                    details::draw(pen, view, motion, status, history);
                } else {
                    overview(pen, view, motion, status, history);
                }
                let high = lists::TABS_HEIGHT;
                let button = area(end - BUTTON, lists::TABS_MIN.y, BUTTON, high);
                pen.button(button, "Open account", None, Look::Ghost, true)
            }
        };
        if account {
            a.push(UiAction::OpenApp(AppId::StarlinkAccount));
        }
    }
}

/// The first view: how it is, the sky, and the graphs.
fn overview(
    pen: &Pen<'_>,
    view: &mut StarlinkView,
    motion: &mut Motion,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    let (left, end) = (frame::LEFT, rows::right(&pen.g));
    let r = area(left, frame::TOP, end - left, STATE_HIGH);
    if state_line(pen, r, status) {
        view.turn_to(true);
    }
    let top = r.bottom() + frame::TILE_GAP;
    let wide = pen.g.width >= WIDE_FROM;
    let sky = area(left, top, SKY_WIDE[usize::from(wide)], FOOT - top);
    sky_card(pen, sky, wide, &view.sky, status);
    let x = sky.right() + frame::TILE_GAP;
    let r = area(x, top, end - x, FOOT - top);
    graphs(pen, r, view, motion, status, history);
}

/// How it is, in one line. What the dish complains about is at its end and leads to the
/// second view. `true` when that is tapped.
fn state_line(pen: &Pen<'_>, r: Rect, status: &StarlinkStatus) -> bool {
    let p = &pen.p;
    card(pen, r);
    let all = sorted(status);
    let all = if status.contact == DishContact::Reached {
        all.as_slice()
    } else {
        &[]
    };
    let response = (!all.is_empty()).then(|| pen.hit(r, "warnings"));
    if let Some(response) = &response {
        pen.press(r, RADIUS, response);
    }
    let (name, sentence, mood) = state_words(status);
    let (ground, sign, ink) = match mood {
        Mood::Good => (p.ok, IconKind::Check, p.surface),
        Mood::Waits => (p.surface_hi, IconKind::Dish, p.text),
        Mood::Bad => (p.warning, IconKind::Warning, p.surface),
    };
    let (cy, middle) = (r.center().y, Align2::LEFT_CENTER);
    let cx = r.left() + 20.0 + SIGN / 2.0;
    pen.fill(around(cx, cy, SIGN, SIGN), SIGN / 2.0, ground);
    pen.icon(sign, cx, cy, SIGN * 0.6, ink);
    let x = cx + SIGN / 2.0 + 22.0;
    let said = pen.width_bold(name, CONTROL);
    pen.bold(x, cy, middle, name, CONTROL, p.text, said + 2.0);
    let x = x + said + 20.0;

    // From the right: a chevron, the words and their sign.
    let mut right = r.right() - PAD;
    let ends = Align2::RIGHT_CENTER;
    if let [first, rest @ ..] = all {
        pen.leads_on(right - 8.0, cy, p.text_dim);
        right -= 36.0;
        let needs = pen.width(sentence, BODY) + 60.0;
        let words = match rest {
            // In full where there is room.
            [] if pen.width(warning_words(*first), BODY) + 60.0 < right - x - needs => {
                warning_words(*first).to_owned()
            }
            _ => {
                let both = count_all(all);
                let fits = pen.width(&both, BODY) + 60.0 < right - x - needs;
                if fits { both } else { count_words(all) }
            }
        };
        let wide = pen.width(&words, BODY);
        pen.text(right, cy, ends, &words, BODY, p.text, wide + 2.0);
        let (sign, ink) = alert_sign(is_mere_news(*first), p);
        pen.icon(sign, right - wide - 32.0, cy, 40.0, ink);
        right -= wide + 60.0;
    } else if let Some(runs) = status.uptime_s {
        let words = format!("Running {}", runs_for(runs));
        let wide = pen.width(&words, BODY);
        if pen.width(sentence, BODY) + wide + 40.0 < right - x {
            pen.text(right, cy, ends, &words, BODY, p.text_dim, wide + 2.0);
            right -= wide + 40.0;
        }
    }
    pen.text(x, cy, middle, sentence, BODY, p.text_dim, right - x);
    response.is_some_and(|response| response.clicked())
}

/// So many are warnings, and so many mere news.
fn counted(all: &[DishAlert]) -> [usize; 2] {
    let news = all.iter().filter(|alert| is_mere_news(**alert)).count();
    [all.len() - news, news]
}

fn plural(count: usize, what: &str) -> String {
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

/// The card with the map of the sky and what it means.
fn sky_card(pen: &Pen<'_>, r: Rect, wide: bool, sky: &Sky, status: &StarlinkStatus) {
    let p = &pen.p;
    card(pen, r);
    let said = sky.verdict(status);
    let ink = SkyInk::of(p);
    if !wide {
        let across = 456.0;
        let (cx, cy) = (r.center().x, r.top() + 22.0 + across / 2.0);
        // Without the sign for the direction: there is no room to say what it is, and the
        // details have a compass.
        sky.draw(pen, cx, cy, across, &ink);
        let room = r.width() - 40.0;
        let middle = Align2::CENTER_CENTER;
        let y = r.bottom() - 74.0;
        pen.bold(cx, y, middle, &said.title, CONTROL, p.text, room);
        let y = r.bottom() - 31.0;
        pen.text(cx, y, middle, &said.place, BODY, p.text_dim, room);
        return;
    }
    let across = r.height() - 48.0;
    let (cx, cy) = (r.left() + 24.0 + across / 2.0, r.center().y);
    sky.draw(pen, cx, cy, across, &ink);
    let aimed = sky.mark_aim(pen, cx, cy, across, status);

    let x = cx + across / 2.0 + 32.0;
    let room = r.right() - 20.0 - x;
    let left = Align2::LEFT_CENTER;
    let top = r.top() + 26.0;
    let below = hero_lines(pen, area(x, top, room, 140.0), &said.title);
    let words = area(x, below + 8.0, room, 140.0);
    pen.paragraph(words, &said.place, BODY, p.text_dim);

    // What the colours mean, from below.
    let mut y = r.bottom() - 48.0;
    let mut mark = |colour: Color32, aim: bool, words: &str| {
        let cx = x + 14.0;
        // The sign lies on the clear sky, as on the map.
        let across = if aim { 28.0 } else { 24.0 };
        pen.fill(around(cx, y, across, across), across / 2.0, colour);
        if aim {
            sky::aim_sign(pen, cx, y);
        }
        pen.text(x + 42.0, y, left, words, BODY, p.text_dim, room - 42.0);
        y -= 50.0;
    };
    if aimed {
        mark(ink.clear, true, "Dish aim");
    }
    mark(ink.blocked, false, "Blocked");
    mark(ink.clear, false, "Clear");
}

/// Bold words on two lines at most, from the top of `r`. Returns where they end.
fn hero_lines(pen: &Pen<'_>, r: Rect, words: &str) -> f32 {
    let font = widgets::bold_font(&pen.painter, pen.g.text(TITLE));
    let room = pen.g.px(r.width());
    let mut job = LayoutJob::simple(words.to_owned(), font, pen.p.text, room);
    job.wrap.max_rows = 2;
    let lines = pen.painter.layout_job(job);
    let high = lines.size().y / pen.g.px(1.0);
    pen.painter
        .galley(pen.g.at(r.left(), r.top()), lines, pen.p.text);
    r.top() + high
}

/// The graphs with their numbers, one below the other over the same time.
fn graphs(
    pen: &Pen<'_>,
    r: Rect,
    view: &mut StarlinkView,
    motion: &mut Motion,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    let p = &pen.p;
    card(pen, r);
    let each = (r.height() - AXIS) / 3.0;
    // The numbers stand where the lines end: now.
    let (x, right) = (r.left() + PAD, r.right() - PAD);
    let ends = Align2::RIGHT_CENTER;
    let plot_wide = right - NUMBER - x;
    let of = |bps: Option<f32>| match bps {
        Some(bps) => speed(bps / 1e6),
        None => (NOTHING.to_owned(), ""),
    };
    let (down, up) = (of(status.down_bps), of(status.up_bps));
    // Its unit is the one above it, and is said only when it is another one.
    let most = |graph: &DishGraph, above: &str| match graph::peak(graph).map(speed) {
        Some((peak, unit)) if unit == above || above.is_empty() && unit == "Mbps" => {
            format!("Peak {peak}")
        }
        Some((peak, unit)) => format!("Peak {peak} {unit}"),
        None => String::new(),
    };
    let most = [
        most(&history.down_mbps, down.1),
        most(&history.up_mbps, up.1),
    ];
    let [most_down, most_up] = most;
    let (dropouts, marked) = dropouts(history);
    let lost = Some(&history.drop_pct);
    let all = [
        ("Download", down, most_down, (&history.down_mbps, None, 5.0)),
        ("Upload", up, most_up, (&history.up_mbps, None, 2.0)),
        (
            "Delay",
            status.latency_ms.map_or((NOTHING.to_owned(), ""), delay),
            dropouts,
            (&history.latency_ms, lost, 50.0),
        ),
    ];
    for (n, (name, (value, unit), below, (line, lost, least))) in all.into_iter().enumerate() {
        let top = r.top() + each * n as f32;
        if n > 0 {
            hairline(pen, x, right, top);
        }
        pen.text(right, top + 38.0, ends, name, BODY, p.text_dim, NUMBER);
        number(pen, right, top + 90.0, &value, unit);
        let y = top + 141.0;
        pen.text(right, y, ends, &below, BODY, p.text_dim, NUMBER);
        if let Some(gone) = marked.filter(|_| lost.is_some()) {
            // What the bars in the graph mean.
            let at = right - pen.width(&below, BODY) - 14.0;
            if at > right - NUMBER + 12.0 {
                let ink = graph::lost_ink(p.warning, gone);
                pen.fill(around(at, y, 8.0, 26.0), 2.0, ink);
            }
        }
        let plot = area(x, top + 22.0, plot_wide, each - 34.0);
        let name = ["down", "up", "delay"][n];
        view.graphs[n].draw(pen, motion, name, plot, history, line, lost, least);
    }
    let y = r.bottom() - AXIS / 2.0 - 5.0;
    axis(pen, x, x + plot_wide, y);
}

/// The time below a graph.
fn axis(pen: &Pen<'_>, left: f32, right: f32, y: f32) {
    let ink = pen.p.text_dim;
    let wide = right - left;
    let from = Align2::LEFT_CENTER;
    pen.text(left, y, from, "15 min ago", BODY, ink, wide * 0.65);
    pen.text(
        right,
        y,
        Align2::RIGHT_CENTER,
        "Now",
        BODY,
        ink,
        wide * 0.35,
    );
}

#[cfg(test)]
mod tests;
