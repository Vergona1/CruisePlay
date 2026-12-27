//! The second view of the Starlink page: instruments for power, direction and signal, and
//! all the other numbers and warnings below them in columns.

use egui::Color32;

use carlink_core::{
    DishAlert, DishContact, DishSignal, DishUpdate, StarlinkHistory, StarlinkStatus,
};

use super::gauges::{self, whole_turn};
use super::graph::{self, Look, Plot};
use super::ink::{HEAD, Page, Side, TIGHT, WORDS};
use super::sky::{compass_point, percent, share_told};
use super::{
    NOTHING, StarlinkView, counted, is_lossy, is_mere_news, mbps, plural, runs_for, sorted,
    warning_words,
};
use crate::icons::IconKind;
use crate::motion::Motion;
use crate::screen::grid::area;
use crate::sizes::frame;

/// From one line of a column to the next.
const LINE: f32 = 50.0;
/// The same in the small picture, and between two warnings there.
const LINE_SMALL: f32 = 45.0;
/// The first line of the list there, and the one below its hairline.
const TOP_SMALL: f32 = 478.0;
const LAST_SMALL: f32 = TOP_SMALL + LINE_SMALL * SIDE as f32 + 10.0;
/// The first line of the columns in the wide picture. The last one stands where the last
/// words of the first view do.
const TOP: f32 = super::FOOT - LINE * 4.0;
/// The width of the list there.
const LIST: f32 = 540.0;
/// A line of letters is this much below the middle of a sign beside it.
const SIGN_UP: f32 = 12.0;
/// The dish need not be turned for less than this, degrees.
const WELL: f32 = 5.0;
/// Its direction is known well enough to say how far it has to be turned.
pub(super) const SURE: f32 = 10.0;
/// So many lines are on each side of the list in the small picture.
const SIDE: usize = 8;
/// A dish that leans less than this lies flat: which way it looks means little.
const FLAT: f32 = 5.0;

/// A line of a list: a name and its value, which is bad or not. `best` is the one that the
/// green marks on the dials stand for.
struct Line {
    name: &'static str,
    value: String,
    bad: bool,
    best: bool,
}

fn line(name: &'static str, value: String) -> Line {
    Line {
        name,
        value,
        bad: false,
        best: false,
    }
}

fn line_or_bad(name: &'static str, value: String, bad: bool) -> Line {
    Line {
        bad,
        ..line(name, value)
    }
}

/// Draws the view.
pub(super) fn draw(
    page: &Page<'_>,
    view: &mut StarlinkView,
    motion: &mut Motion,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    if page.wide {
        wide(page, view, motion, status, history);
    } else {
        small(page, view, motion, status, history);
    }
}

/// Four instruments in a row, and four columns below them.
fn wide(
    page: &Page<'_>,
    view: &mut StarlinkView,
    motion: &mut Motion,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    const TITLE: f32 = 164.0;
    let (p, left, end) = (&page.pen.p, frame::LEFT, page.end);
    let dim = p.text_dim;
    let (cy, radius) = (330.0, 124.0);
    let peak = graph::peak(&history.watts);

    let cx = left + 132.0;
    page.put([cx, TITLE], Side::Middle, "Power", WORDS, dim);
    let at = [cx, cy, radius];
    view.dials.power(page, motion, at, history.watts_now, peak);
    let (x, right) = (504.0, 864.0);
    page.put([x, TITLE], Side::Left, &peak_words(peak), WORDS, dim);
    page.put([right, TITLE], Side::Right, "15 min", WORDS, dim);
    let plot = area(x, 200.0, right - x, 212.0);
    view.graphs[3].draw(page, motion, plot, history, &power_plot(history));
    let [used, day] = energy_words(history);
    for (y, name, value) in [(470.0, "Used", used), (516.0, "Rate", day)] {
        page.put([x, y], Side::Left, name, WORDS, dim);
        page.amount(right, y, &value, told(page, &value));
    }

    // The words below name the best aim, so its marks are there whenever they are.
    let (side, high) = best_marks(status, true);
    let at = [1089.0, cy, radius];
    view.dials.compass(page, motion, at, status, side);
    let (at, number) = ([1364.0, 392.0, 170.0], [1442.0, 454.0]);
    view.dials.height(page, motion, at, number, status, high);
    let middle = 1244.0;
    say_advice(page, [middle, TITLE], &advice(status));
    if let Some(best) = best_words(status) {
        let words = format!("Best {best}");
        let half = page.width(&words, WORDS) / 2.0;
        best_sign(page, middle - half - 6.0, 516.0);
        page.put([middle + 20.0, 516.0], Side::Middle, &words, WORDS, dim);
    }

    let cx = end - 132.0;
    page.put([cx, TITLE], Side::Middle, "Signal", WORDS, dim);
    let at = [cx, cy, radius];
    let word = signal_word(status);
    view.dials.signal(page, motion, at, status.signal_pct, word);

    let mut lines = used_lines(history);
    lines.push(lost_now(status));
    column(page, [left, 370.0], "Last 15 minutes", &lines);
    let [.., tilt, accuracy, turned] = aim_lines(status);
    let mut lines = Vec::from(sky_lines(status));
    lines.extend([tilt, accuracy]);
    column(page, [570.0, 390.0], "Sky and aim", &lines);
    let mut lines = dish_lines(status);
    lines.push(turned);
    column(page, [992.0, 440.0], "Dish", &lines);
    warnings(page, view, status);
}

/// The same with a list of two sides in place of the columns.
fn small(
    page: &Page<'_>,
    view: &mut StarlinkView,
    motion: &mut Motion,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    const TITLE: f32 = 158.0;
    let (p, left, end) = (&page.pen.p, frame::LEFT, page.end);
    let dim = p.text_dim;
    let (cy, radius) = (306.0, 112.0);
    let peak = graph::peak(&history.watts);
    // On a wider picture the dials of the direction stay in the middle.
    let aside = ((left + end) / 2.0 - 735.0).max(0.0);

    let cx = left + 121.0;
    page.put([cx, TITLE], Side::Middle, "Power", WORDS, dim);
    let at = [cx, cy, radius];
    view.dials.power(page, motion, at, history.watts_now, peak);
    let cx = end - 121.0;
    page.put([cx, TITLE], Side::Middle, "Signal", WORDS, dim);
    let at = [cx, cy, radius];
    let word = signal_word(status);
    view.dials.signal(page, motion, at, status.signal_pct, word);
    // The marks for the best aim come only with words that say what they are.
    let advice = advice(status);
    let marks = view.more_lines || matches!(advice, Advice::Turn(..));
    let (side, high) = best_marks(status, marks);
    let at = [588.0 + aside, cy, radius];
    view.dials.compass(page, motion, at, status, side);
    let (at, number) = ([822.0 + aside, 364.0, 150.0], [882.0 + aside, 424.0]);
    view.dials.height(page, motion, at, number, status, high);
    say_advice(page, [735.0 + aside, TITLE], &advice);

    // It ends as far from the list as that is from it on the narrowest picture.
    let right = end - LIST - 54.0;
    page.put([left, 478.0], Side::Left, &peak_words(peak), WORDS, dim);
    page.put([right, 478.0], Side::Right, "15 min", WORDS, dim);
    let plot = area(left, 496.0, right - left, 84.0);
    view.graphs[3].draw(page, motion, plot, history, &power_plot(history));
    let ([used, day], y) = (energy_words(history), 630.0);
    let wide = page.put([left, y], Side::Left, "Used", WORDS, dim);
    // The unit stands still while the figures change.
    let room = page.amount_width("0.0 Wh").max(page.amount_width("00 Wh"));
    page.amount(left + wide + 12.0 + room, y, &used, told(page, &used));
    // Its own words say that it is a rate.
    let known = if day == NOTHING { "– a day" } else { &day };
    page.amount(right, y, known, told(page, &day));
    page.hairline(left, right, 648.0);
    warnings_small(page, view, status);
    two_sides(page, view, status, history);
}

/// A list on two sides, with all that the columns of the wide picture have. A tap turns it.
fn two_sides(
    page: &Page<'_>,
    view: &mut StarlinkView,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    let (x, end) = (page.end - LIST, page.end);
    let mut lines = used_lines(history);
    for line in &mut lines {
        // Here nothing above them says for how long.
        line.name = match line.name {
            "Downloaded" => "Downloaded, 15 min",
            "Uploaded" => "Uploaded, 15 min",
            "Offline" => "Offline, 15 min",
            _ => "Dropouts, 15 min",
        };
    }
    lines.push(lost_now(status));
    lines.extend(dish_lines(status));
    let mut others = lines.split_off(SIDE);
    others.extend(sky_lines(status));
    others.extend(aim_lines(status));

    let whole = area(x, 440.0, end - x, 410.0);
    let response = page.pen.hit(whole, "more lines");
    if response.clicked() {
        view.more_lines = !view.more_lines;
    }
    page.pen
        .press(whole.expand2([12.0, 0.0].into()), 22.0, &response);
    let side = if view.more_lines { &others } else { &lines };
    for (n, line) in side.iter().enumerate() {
        line.draw(page, x, end, TOP_SMALL + LINE_SMALL * n as f32);
    }
    let y = LAST_SMALL;
    page.hairline(x, end, y - LINE_SMALL + 6.0);
    let words = ["Sky, aim and more", "Traffic, GPS and more"][usize::from(view.more_lines)];
    page.put([x, y], Side::Left, words, WORDS, page.pen.p.text);
    page.chevron(end - 8.0, y - SIGN_UP);
}

/// The most that it took in the shown time.
fn peak_words(peak: Option<f32>) -> String {
    format!("Peak {}", known(peak, |watts| format!("{watts:.0} W")))
}

fn power_plot(history: &StarlinkHistory) -> Plot<'_> {
    Plot {
        name: "power",
        look: Look::Columns,
        values: &history.watts,
        least: 50.0,
        lost: false,
    }
}

/// What it used in the shown time, and the rate of that. It is no use of a whole day, which
/// nobody has measured.
fn energy_words(history: &StarlinkHistory) -> [String; 2] {
    [
        known(history.energy_wh, |wh| format!("{} Wh", mbps(wh))),
        known(per_day(history), |kwh| format!("{} kWh a day", mbps(kwh))),
    ]
}

/// The colour of a value: one that was not told is as pale as its name.
fn told(page: &Page<'_>, value: &str) -> Color32 {
    if value == NOTHING {
        page.pen.p.text_dim
    } else {
        page.pen.p.text
    }
}

/// A name and a line, and its lines below.
fn column(page: &Page<'_>, [x, wide]: [f32; 2], title: &str, lines: &[Line]) {
    head(page, [x, wide], title);
    for (n, line) in lines.iter().enumerate() {
        line.draw(page, x, x + wide, first_line(n));
    }
}

fn head(page: &Page<'_>, [x, wide]: [f32; 2], title: &str) {
    page.put([x, TOP - 56.0], Side::Left, title, HEAD, page.pen.p.text);
    page.hairline(x, x + wide, TOP - 40.0);
}

fn first_line(n: usize) -> f32 {
    TOP + LINE * n as f32
}

fn known<T>(value: Option<T>, words: impl Fn(T) -> String) -> String {
    value.map_or(NOTHING.to_owned(), words)
}

/// An amount of data.
fn bytes(n: u64) -> String {
    let mega = n as f64 / 1e6;
    match mega {
        m if m < 0.95 => format!("{:.0} kB", n as f64 / 1e3),
        m if m < 9.95 => format!("{m:.1} MB"),
        m if m < 999.5 => format!("{m:.0} MB"),
        m if m < 99_950.0 => format!("{:.1} GB", m / 1e3),
        m => format!("{:.0} GB", m / 1e3),
    }
}

/// A short time, as "1 min 5 s".
fn seconds(s: f32) -> String {
    match s.max(0.0) {
        s if s < 0.5 => "Never".to_owned(),
        s if s < 59.5 => format!("{s:.0} s"),
        s => {
            let s = s.round() as u32;
            match (s / 60, s % 60) {
                (minutes, 0) => format!("{minutes} min"),
                (minutes, s) => format!("{minutes} min {s} s"),
            }
        }
    }
}

/// What the shown time adds up to.
fn used_lines(history: &StarlinkHistory) -> Vec<Line> {
    vec![
        line("Downloaded", known(history.down_bytes, bytes)),
        line("Uploaded", known(history.up_bytes, bytes)),
        line("Offline", known(history.lost_s, seconds)),
        line("Dropouts", known(history.breaks, |n| n.to_string())),
    ]
}

fn lost_now(status: &StarlinkStatus) -> Line {
    let lost = known(status.drop_pct, percent);
    line_or_bad("Pings lost now", lost, is_lossy(status))
}

/// How free its view is: the part of it that is blocked, and the part of the time in which
/// that was in the way.
fn sky_lines(status: &StarlinkStatus) -> [Line; 3] {
    let share = |share| known(share_told(status, share), percent);
    let watched = status.watched_s.filter(|seconds| *seconds > 0);
    [
        line("View blocked", share(status.obstructed_pct)),
        line("Time blocked", share(status.obstructed_time_pct)),
        line("Sky watched", known(watched, runs_for)),
    ]
}

/// Where it looks to, beside the dials.
fn aim_lines(status: &StarlinkStatus) -> [Line; 4] {
    let aim = &status.aim;
    let best = best_words(status);
    let by = |motors| if motors { "By motors" } else { "By hand" }.to_owned();
    [
        Line {
            best: best.is_some(),
            ..line("Best aim", best.unwrap_or(NOTHING.to_owned()))
        },
        line("Dish tilt", known(aim.tilt, |deg| format!("{deg:.0}°"))),
        line(
            "Accuracy",
            known(aim.uncertainty, |deg| format!("±{deg:.0}°")),
        ),
        line("Turned", known(aim.motors, by)),
    ]
}

/// Where it should look to: a direction of the compass, and a height above the horizon.
fn best_words(status: &StarlinkStatus) -> Option<String> {
    let aim = &status.aim;
    let (side, high) = (aim.wanted_azimuth?, aim.wanted_elevation?);
    let side = whole_turn(side);
    Some(format!("{} {side:.0}°, {high:.0}° up", compass_point(side)))
}

/// Where the green marks on the dials are, when they are wanted: only for an aim that the
/// words can name.
fn best_marks(status: &StarlinkStatus, wanted: bool) -> (Option<f32>, Option<f32>) {
    let aim = &status.aim;
    let both = aim.wanted_azimuth.zip(aim.wanted_elevation);
    both.filter(|_| wanted).unzip()
}

/// A word for the signal, and whether it is bad.
fn signal_word(status: &StarlinkStatus) -> (&'static str, bool) {
    match status.signal {
        DishSignal::Good => ("Good", false),
        DishSignal::Weak => ("Weak", true),
        DishSignal::AlwaysWeak => ("Too weak", true),
        DishSignal::Unknown => ("", false),
    }
}

/// What the dish tells about itself.
fn dish_lines(status: &StarlinkStatus) -> Vec<Line> {
    let lost = status.gps_ok == Some(false);
    let gps = match (status.gps_satellites, status.gps_ok) {
        (Some(n), Some(false)) => format!("Searching, {n} found"),
        (None, Some(false)) => "Searching".to_owned(),
        (Some(1), _) => "1 satellite".to_owned(),
        (Some(n), _) => format!("{n} satellites"),
        (None, Some(true)) => "Good".to_owned(),
        (None, None) => NOTHING.to_owned(),
    };
    let cable = known(status.cable_mbps, |mbps| match mbps {
        1000.. if mbps % 1000 == 0 => format!("{} Gbps", mbps / 1000),
        1000.. => format!("{:.1} Gbps", mbps as f32 / 1000.0),
        _ => format!("{mbps} Mbps"),
    });
    let failed = status.update == DishUpdate::Failed;
    vec![
        line_or_bad("GPS", gps, lost),
        line("Cable", cable),
        line_or_bad("Software", update_words(status), failed),
        line("Running", known(status.uptime_s, runs_for)),
    ]
}

/// A share without a part of a percent, which would only flicker.
fn percent_flat(share: f32) -> String {
    format!("{:.0}%", share.clamp(0.0, 100.0))
}

fn update_words(status: &StarlinkStatus) -> String {
    let at = |word: &str| match status.update_pct {
        Some(share) => format!("{word}, {}", percent_flat(share)),
        None => word.to_owned(),
    };
    match status.update {
        DishUpdate::UpToDate => "Up to date".to_owned(),
        DishUpdate::Loading => at("Loading"),
        DishUpdate::Installing => at("Installing"),
        DishUpdate::NeedsRestart => "Ready to restart".to_owned(),
        DishUpdate::Off => "Updates are off".to_owned(),
        DishUpdate::Failed => "Update failed".to_owned(),
        DishUpdate::Unknown => NOTHING.to_owned(),
    }
}

impl Line {
    /// The name at the left and the value at the right, with a sign before a bad one.
    fn draw(&self, page: &Page<'_>, x: f32, right: f32, y: f32) {
        const APART: f32 = 10.0;
        let p = &page.pen.p;
        let value = page.width(&self.value, WORDS);
        // The sign stands a little closer where it has no room otherwise.
        let marked = self.bad || self.best;
        let close = page.width(self.name, WORDS) + APART + 44.0 + value > right - x;
        let sign = match (marked, close) {
            (false, _) => 0.0,
            (true, false) => 44.0,
            (true, true) => 36.0,
        };
        let mut name = self.name;
        // There are days on which the long name has no room.
        if name == "Sky watched" && page.width(name, WORDS) + 14.0 + value > right - x {
            name = "Watched";
        }
        let said = page.put([x, y], Side::Left, name, WORDS, p.text_dim);
        let room = right - x - said - APART - sign;
        let ink = told(page, &self.value);
        page.cut([right, y], Side::Right, &self.value, ink, room + 2.0);
        let before = right - value.min(room);
        if self.bad {
            let (cx, side) = if close { (14.0, 32.0) } else { (16.0, 38.0) };
            let (cx, cy) = (before - sign + cx, y - SIGN_UP);
            page.pen.icon(IconKind::Warning, cx, cy, side, p.warning);
        }
        if self.best {
            best_sign(page, before - sign + 16.0, y);
        }
    }
}

/// The energy of a day, if it went on like in the shown time, in kWh. Nothing is said from
/// less than a minute.
fn per_day(history: &StarlinkHistory) -> Option<f32> {
    let part = history.seconds as f32 / 86_400.0;
    let wh = history.energy_wh.filter(|_| history.seconds >= 60)?;
    Some(wh / part / 1000.0)
}

/// What to do about the direction.
#[derive(Debug, Clone, PartialEq)]
enum Advice {
    /// Nothing is known, or nothing helps.
    None,
    /// It looks where it should.
    Well,
    /// It lies flat: turned the other way it sees nearly the same.
    Flat,
    /// It is not known well enough.
    Unsure(f32),
    /// It turns itself.
    Itself,
    /// Turn it clockwise, seen from above, and raise it by so much.
    Turn(f32, f32),
}

fn advice(status: &StarlinkStatus) -> Advice {
    let aim = &status.aim;
    if aim.motors == Some(true) {
        return Advice::Itself;
    }
    let (Some(azimuth), Some(elevation)) = (aim.azimuth, aim.elevation) else {
        return Advice::None;
    };
    if aim.tilt.is_some_and(|tilt| tilt < FLAT) {
        return Advice::Flat;
    }
    if let Some(off) = aim.uncertainty.filter(|off| *off > SURE) {
        return Advice::Unsure(off);
    }
    let (Some(wanted), Some(high)) = (aim.wanted_azimuth, aim.wanted_elevation) else {
        return Advice::None;
    };
    let way = |azimuth: f32, elevation: f32| {
        let ((sin, cos), (up, flat)) = (
            azimuth.to_radians().sin_cos(),
            elevation.to_radians().sin_cos(),
        );
        [flat * cos, flat * sin, up]
    };
    let (now, then) = (way(azimuth, elevation), way(wanted, high));
    let beside: f32 = now.iter().zip(then).map(|(a, b)| a * b).sum();
    if beside.clamp(-1.0, 1.0).acos().to_degrees() < WELL {
        return Advice::Well;
    }
    let turn = (wanted - azimuth + 180.0).rem_euclid(360.0) - 180.0;
    Advice::Turn(turn, high - elevation)
}

/// How to turn it to the side, and how to raise or lower it. "Up" is not said here: that is
/// the height above the horizon everywhere else.
fn turn_words(turn: f32, raise: f32) -> String {
    let whole = |by: f32| Some(by.abs().round()).filter(|by| *by >= 1.0);
    let side = whole(turn).map(|by| {
        let way = if turn > 0.0 { "right" } else { "left" };
        format!("Turn {by:.0}° {way}")
    });
    let verb = match (raise > 0.0, side.is_some()) {
        (true, true) => "raise",
        (true, false) => "Raise",
        (false, true) => "lower",
        (false, false) => "Lower",
    };
    let high = whole(raise).map(|by| format!("{verb} {by:.0}°"));
    let both: Vec<String> = side.into_iter().chain(high).collect();
    both.join(", ")
}

/// What to do about the direction, above the dials.
fn say_advice(page: &Page<'_>, [cx, y]: [f32; 2], advice: &Advice) {
    let p = &page.pen.p;
    let words = match advice {
        Advice::None => return,
        Advice::Well => "Aimed well".to_owned(),
        Advice::Flat => "Lies flat".to_owned(),
        Advice::Unsure(off) => format!("Still finding out, ±{off:.0}°"),
        Advice::Itself => "It turns by itself".to_owned(),
        Advice::Turn(turn, raise) => turn_words(*turn, *raise),
    };
    let half = page.width(&words, WORDS) / 2.0;
    let by = match advice {
        Advice::Well => {
            let (cx, cy) = (cx - half - 4.0, y - SIGN_UP);
            page.pen.icon(IconKind::Check, cx, cy, 38.0, p.ok);
            22.0
        }
        Advice::Turn(..) => {
            best_sign(page, cx - half - 8.0, y);
            18.0
        }
        _ => 0.0,
    };
    let ink = if by > 0.0 { p.text } else { p.text_dim };
    page.put([cx + by, y], Side::Middle, &words, WORDS, ink);
}

/// The green mark of the dials beside the words that say what it is.
fn best_sign(page: &Page<'_>, cx: f32, y: f32) {
    let ink = page.pen.p.ok;
    let r = area(cx - 14.0, y - 15.0, 28.0, 8.0);
    page.draw(|form| form.slab(r, 0.0, ink));
}

/// The sign of a warning, or of mere news.
fn alert_sign(page: &Page<'_>, news: bool, cx: f32, y: f32, side: f32) {
    let p = &page.pen.p;
    let (sign, ink) = if news {
        (IconKind::Note, p.text_dim)
    } else {
        (IconKind::Warning, p.warning)
    };
    page.pen.icon(sign, cx, y - SIGN_UP, side * 1.12, ink);
}

/// Where the warnings are, and how they are set.
struct Room {
    /// The left edge of the signs and of the words, and the right end.
    sign: f32,
    words: f32,
    end: f32,
    /// The line of the first one, and from one to the next.
    top: f32,
    each: f32,
    fits: usize,
    /// The line of the last one that fits, or of what leads to the others.
    last: f32,
    /// The size of the signs.
    side: f32,
    /// What takes the taps when there are more.
    hit: egui::Rect,
}

/// All that the dish complains about, in the last column.
fn warnings(page: &Page<'_>, view: &mut StarlinkView, status: &StarlinkStatus) {
    let (p, wide) = (&page.pen.p, 424.0);
    let x = page.end - wide;
    let room = Room {
        sign: x,
        words: x + 46.0,
        end: page.end,
        top: TOP,
        each: LINE,
        fits: 5,
        last: first_line(4),
        side: 36.0,
        hit: area(x, 554.0, wide, 296.0),
    };
    if status.contact != DishContact::Reached {
        head(page, [x, wide], "Warnings");
        let cy = room.top - SIGN_UP;
        page.pen
            .icon(IconKind::Dish, x + 19.0, cy, 38.0, p.text_dim);
        let at = [x + 50.0, room.top];
        page.put(at, Side::Left, "Not known yet", WORDS, p.text_dim);
        return;
    }
    if status.alerts.is_empty() {
        head(page, [x, wide], "Warnings");
        let (cx, cy) = (x + wide / 2.0, 696.0);
        well_sign(page, view, [cx, cy, 64.0], 10);
        page.put([cx, 812.0], Side::Middle, "No warnings", WORDS, p.text);
        return;
    }
    room.list(page, view, status);
    head(page, [x, wide], "Warnings");
}

/// The same below the power in the small picture.
fn warnings_small(page: &Page<'_>, view: &mut StarlinkView, status: &StarlinkStatus) {
    let (p, x) = (&page.pen.p, frame::LEFT);
    let wide = page.end - LIST - 54.0 - x;
    let room = Room {
        sign: x,
        words: x + 56.0,
        end: x + wide,
        // On the lines of the list beside it.
        top: TOP_SMALL + LINE_SMALL * 5.0,
        each: LINE_SMALL,
        fits: 4,
        last: LAST_SMALL,
        side: 38.0,
        hit: area(x, 655.0, wide, 195.0),
    };
    if status.contact != DishContact::Reached {
        let cy = room.top - SIGN_UP;
        page.pen
            .icon(IconKind::Dish, x + 19.0, cy, 38.0, p.text_dim);
        let words = "Warnings: not known yet";
        page.put([room.words, room.top], Side::Left, words, WORDS, p.text_dim);
        return;
    }
    if status.alerts.is_empty() {
        well_sign(page, view, [x + 44.0, 736.0, 42.0], 15);
        page.put([x + 108.0, 748.0], Side::Left, "No warnings", WORDS, p.text);
        return;
    }
    room.list(page, view, status);
}

fn well_sign(page: &Page<'_>, view: &mut StarlinkView, at: [f32; 3], every: usize) {
    let form = view.dials.all_well.get(page.pen.g, (at, page.ink), |form| {
        gauges::all_well(form, at, page.ink, every)
    });
    page.show(&form);
}

impl Room {
    /// The warnings that fit. More than that come with a tap.
    fn list(&self, page: &Page<'_>, view: &mut StarlinkView, status: &StarlinkStatus) {
        let p = &page.pen.p;
        let all = sorted(status);
        // The last line leads on when there are more.
        let more = all.len() > self.fits;
        let shown = if more { self.fits - 1 } else { all.len() };
        if view.warnings_from >= all.len() {
            view.warnings_from = 0;
        }
        let from = if more { view.warnings_from } else { 0 };
        let part = &all[from..(from + shown).min(all.len())];
        let response = more.then(|| page.pen.hit(self.hit, "more warnings"));
        if let Some(response) = &response {
            let ground = self.hit.expand2([12.0, 0.0].into());
            page.pen.press(ground, 22.0, response);
        }
        let line = |n: usize| match n + 1 {
            n if n == self.fits => self.last,
            _ => self.top + self.each * n as f32,
        };
        // One size for all that are shown.
        let room = self.end - self.words;
        let is_wide = |alert: &DishAlert| page.width(warning_words(*alert), WORDS) > room;
        let font = if part.iter().any(is_wide) {
            TIGHT
        } else {
            WORDS
        };
        for (n, alert) in part.iter().enumerate() {
            let (y, words) = (line(n), warning_words(*alert));
            let middle = self.sign + self.side / 2.0;
            alert_sign(page, is_mere_news(*alert), middle, y, self.side);
            page.put([self.words, y], Side::Left, words, font, p.text);
        }
        if !more {
            return;
        }
        let y = line(part.len());
        let left = all.len() - (from + part.len());
        // They add up to the numbers in the line of the state.
        let words = match counted(&all[from + part.len()..]) {
            [0, 0] => "First warnings again".to_owned(),
            [_, 0] => format!("{left} more"),
            [0, news] => format!("{news} more {}", if news == 1 { "note" } else { "notes" }),
            [bad, news] => format!("{bad} more, {}", plural(news, "note")),
        };
        page.put([self.words, y], Side::Left, &words, WORDS, p.text_dim);
        page.chevron(self.end - 9.0, y - SIGN_UP);
        if response.is_some_and(|response| response.clicked()) {
            view.warnings_from = if left > 0 { from + shown } else { 0 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carlink_core::DishAim;

    #[test]
    fn it_says_how_to_turn_the_dish_only_when_that_helps() {
        let mut status = StarlinkStatus::default();
        assert_eq!(advice(&status), Advice::None);
        status.aim = DishAim {
            azimuth: Some(350.0),
            elevation: Some(60.0),
            tilt: Some(30.0),
            wanted_azimuth: Some(10.0),
            wanted_elevation: Some(60.0),
            uncertainty: Some(1.0),
            motors: Some(false),
        };
        let with = |change: fn(&mut DishAim)| {
            let mut status = status.clone();
            change(&mut status.aim);
            advice(&status)
        };
        // The short way, over north.
        assert_eq!(with(|_| {}), Advice::Turn(20.0, 0.0));
        assert_eq!(
            with(|a| a.wanted_azimuth = Some(300.0)),
            Advice::Turn(-50.0, 0.0)
        );
        // Nearly straight up a large turn changes little.
        let high = |a: &mut DishAim| {
            (a.elevation, a.wanted_elevation) = (Some(86.0), Some(87.0));
        };
        assert_eq!(with(high), Advice::Well);
        assert_eq!(with(|a| a.wanted_azimuth = Some(353.0)), Advice::Well);
        assert_eq!(with(|a| a.tilt = Some(2.0)), Advice::Flat);
        assert_eq!(with(|a| a.uncertainty = Some(20.0)), Advice::Unsure(20.0));
        assert_eq!(with(|a| a.motors = Some(true)), Advice::Itself);
        assert_eq!(with(|a| a.wanted_elevation = None), Advice::None);
        assert_eq!(turn_words(20.0, 0.2), "Turn 20° right");
        assert_eq!(turn_words(-7.0, -12.0), "Turn 7° left, lower 12°");
        assert_eq!(turn_words(168.0, 41.0), "Turn 168° right, raise 41°");
        assert_eq!(turn_words(0.3, 41.0), "Raise 41°");
        assert_eq!(turn_words(-0.3, -9.0), "Lower 9°");
    }

    /// There is no green mark that no words explain.
    #[test]
    fn the_best_aim_is_marked_only_when_the_words_can_name_it() {
        let mut status = StarlinkStatus::default();
        status.aim.wanted_azimuth = Some(12.0);
        assert_eq!(
            (best_marks(&status, true), best_words(&status)),
            ((None, None), None)
        );
        status.aim.wanted_elevation = Some(72.0);
        assert!(best_words(&status).is_some());
        assert_eq!(best_marks(&status, true), (Some(12.0), Some(72.0)));
        assert_eq!(best_marks(&status, false), (None, None));
        status.aim.wanted_azimuth = None;
        assert_eq!(
            (best_marks(&status, true), best_words(&status)),
            ((None, None), None)
        );
    }

    #[test]
    fn amounts_and_times_are_short() {
        let said = [
            20_000,
            1_240_000,
            56_000_000,
            6_830_000_000,
            123_000_000_000,
        ]
        .map(bytes);
        assert_eq!(said, ["20 kB", "1.2 MB", "56 MB", "6.8 GB", "123 GB"]);
        let said = [0.2, 1.0, 47.6, 120.0, 236.0].map(seconds);
        assert_eq!(said, ["Never", "1 s", "48 s", "2 min", "3 min 56 s"]);
        let history = StarlinkHistory {
            seconds: 900,
            energy_wh: Some(15.0),
            ..StarlinkHistory::default()
        };
        assert_eq!(per_day(&history).map(mbps), Some("1.4".to_owned()));
        let short = StarlinkHistory {
            seconds: 20,
            ..history
        };
        assert_eq!(per_day(&short), None);
    }

    #[test]
    fn every_line_has_words_for_what_is_not_known() {
        let unknown = StarlinkStatus::default();
        let mut lines = dish_lines(&unknown);
        lines.extend(sky_lines(&unknown));
        lines.extend(aim_lines(&unknown));
        lines.push(lost_now(&unknown));
        assert_eq!(lines.len(), 12);
        assert_eq!(signal_word(&unknown), ("", false));
        assert_eq!(best_words(&unknown), None);
        for line in &lines {
            let said = (line.value.as_str(), line.bad, line.best);
            assert_eq!(said, (NOTHING, false, false), "{}", line.name);
        }
        for line in used_lines(&StarlinkHistory::default()) {
            assert_eq!(line.value, NOTHING, "{}", line.name);
        }
        let status = StarlinkStatus {
            signal: DishSignal::AlwaysWeak,
            gps_ok: Some(false),
            cable_mbps: Some(2500),
            update: DishUpdate::Loading,
            update_pct: Some(40.4),
            ..StarlinkStatus::default()
        };
        let lines = dish_lines(&status);
        let value = |name: &str| {
            let line = lines.iter().find(|line| line.name == name).unwrap();
            (line.value.as_str(), line.bad)
        };
        assert_eq!(signal_word(&status), ("Too weak", true));
        assert_eq!(value("GPS"), ("Searching", true));
        assert_eq!(value("Cable"), ("2.5 Gbps", false));
        assert_eq!(value("Software"), ("Loading, 40%", false));
    }
}
