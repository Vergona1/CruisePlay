//! The second view of the Starlink page: power, direction, and all the other numbers and
//! warnings. The wide picture has a third column and says more.

use carlink_core::{DishContact, DishSignal, DishUpdate, StarlinkHistory, StarlinkStatus};
use egui::{Align2, Color32, Rect, Shape, Stroke, pos2, vec2};

use super::sky::{compass_point, letters, percent, share_told};
use super::{
    FOOT, NOTHING, PAD, StarlinkView, alert_sign, card, counted, graph, is_lossy, is_mere_news,
    mbps, number, plural, runs_for, sorted, warning_words,
};
use crate::icons::IconKind;
use crate::motion::Motion;
use crate::screen::grid::{Pen, area, around};
use crate::sizes::{BODY, CONTROL, WIDE_FROM, frame};
use crate::ui::search::rows;

/// From one line of a list to the next, in the small picture and in the wide one.
const LINE: [f32; 2] = [48.0, 50.0];
/// The same between two warnings.
const WARNING: f32 = 46.0;
/// Above and below the lines of a card.
const EDGE: f32 = 14.0;
/// A dial of the direction: from edge to edge.
const DIAL: f32 = 206.0;
/// The dish need not be turned for less than this, degrees.
const WELL: f32 = 5.0;
/// Its direction is known well enough to say how far it has to be turned.
const SURE: f32 = 10.0;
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
    pen: &Pen<'_>,
    view: &mut StarlinkView,
    motion: &mut Motion,
    status: &StarlinkStatus,
    history: &StarlinkHistory,
) {
    let (left, end, gap) = (frame::LEFT, rows::right(&pen.g), frame::TILE_GAP);
    let (top, high) = (frame::TOP, FOOT - frame::TOP);
    let wide = pen.g.width >= WIDE_FROM;
    let columns = if wide { 3.0 } else { 2.0 };
    let each = (end - left - gap * (columns - 1.0)) / columns;
    let half = (high - gap) / 2.0;
    let column = |n: f32| left + (each + gap) * n;

    power(pen, area(left, top, each, half), view, motion, history);
    let used = used_lines(history);
    let below = area(left, top + half + gap, each, half);
    if wide {
        let mut lines = used;
        lines.push(line("Dropouts", known(history.breaks, |n| n.to_string())));
        lines.push(lost_now(status));
        list(pen, below, Some("Last 15 minutes"), &lines, None);
        aim(pen, area(column(1.0), top, each, high), true, true, status);
        let mut lines = dish_lines(status);
        lines.splice(2..2, sky_lines(status));
        let tall = LINE[1] * lines.len() as f32 + EDGE * 2.0;
        let r = area(column(2.0), top, each, tall);
        list(pen, r, None, &lines, None);
        let y = r.bottom() + gap;
        warnings(pen, area(r.left(), y, each, FOOT - y), view, status);
    } else {
        aim(pen, below, false, view.more_lines, status);
        let mut lines = used;
        for line in &mut lines {
            line.name = match line.name {
                "Downloaded" => "Downloaded, 15 min",
                "Uploaded" => "Uploaded, 15 min",
                _ => "Offline, 15 min",
            };
        }
        lines.push(lost_now(status));
        lines.extend(dish_lines(status));
        // All that the wide picture has, on two sides of one card. How often the internet
        // was gone is on the first view.
        let mut others = lines.split_off(SIDE);
        others.extend(sky_lines(status));
        others.extend(aim_lines(status));
        let tall = LINE[0] * (SIDE + 1) as f32 + EDGE * 2.0;
        let r = area(column(1.0), top, each, tall);
        two_sides(pen, r, view, [&lines, &others]);
        let y = r.bottom() + gap;
        warnings(pen, area(r.left(), y, each, FOOT - y), view, status);
    }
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
            format!("{} min {} s", s / 60, s % 60)
        }
    }
}

/// What the shown time adds up to.
fn used_lines(history: &StarlinkHistory) -> Vec<Line> {
    vec![
        line("Downloaded", known(history.down_bytes, bytes)),
        line("Uploaded", known(history.up_bytes, bytes)),
        line("Offline", known(history.lost_s, seconds)),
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
        line("Sky watched for", known(watched, runs_for)),
    ]
}

/// Where it looks to, beside the dials.
fn aim_lines(status: &StarlinkStatus) -> [Line; 4] {
    let aim = &status.aim;
    let best = match (aim.wanted_azimuth, aim.wanted_elevation) {
        (Some(side), Some(high)) => Some(format!("{}, {}", towards(whole_turn(side)), up(high))),
        _ => None,
    };
    let by = |motors| if motors { "By motors" } else { "By hand" }.to_owned();
    [
        Line {
            best: best.is_some(),
            ..line("Best aim", best.unwrap_or(NOTHING.to_owned()))
        },
        line(
            "Tilt of the dish",
            known(aim.tilt, |deg| format!("{deg:.0}°")),
        ),
        line(
            "Accuracy",
            known(aim.uncertainty, |deg| format!("±{deg:.0}°")),
        ),
        line("Turned", known(aim.motors, by)),
    ]
}

/// A direction of the compass, and a height above the horizon.
fn towards(deg: f32) -> String {
    format!("{} {deg:.0}°", compass_point(deg))
}

fn up(deg: f32) -> String {
    format!("{deg:.0}° up")
}

/// What the dish tells about itself.
fn dish_lines(status: &StarlinkStatus) -> Vec<Line> {
    let (word, weak) = match status.signal {
        DishSignal::Good => ("Good", false),
        DishSignal::Weak => ("Weak", true),
        DishSignal::AlwaysWeak => ("Too weak", true),
        DishSignal::Unknown => ("", false),
    };
    let signal = match (word, status.signal_pct.map(percent_flat)) {
        ("", None) => NOTHING.to_owned(),
        ("", Some(share)) => share,
        (word, None) => word.to_owned(),
        (word, Some(share)) => format!("{word}, {share}"),
    };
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
        line_or_bad("Signal", signal, weak),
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

/// A card with names at the left and values at the right. One that can be tapped keeps the
/// place of its last line free.
fn list(
    pen: &Pen<'_>,
    r: Rect,
    title: Option<&str>,
    lines: &[Line],
    tapped: Option<&egui::Response>,
) {
    let p = &pen.p;
    card(pen, r);
    if let Some(response) = tapped {
        pen.press(r, super::RADIUS, response);
    }
    let (x, right) = (r.left() + PAD, r.right() - PAD);
    let count = lines.len() + usize::from(title.is_some()) + usize::from(tapped.is_some());
    let each = (r.height() - EDGE * 2.0) / count.max(1) as f32;
    let mut cy = r.top() + EDGE + each / 2.0;
    if let Some(title) = title {
        let room = right - x;
        pen.bold(x, cy, Align2::LEFT_CENTER, title, BODY, p.text, room);
        cy += each;
    }
    for line in lines {
        line.draw(pen, x, right, cy);
        cy += each;
    }
}

impl Line {
    fn draw(&self, pen: &Pen<'_>, x: f32, right: f32, cy: f32) {
        let p = &pen.p;
        let said = pen.width(self.name, BODY) + 2.0;
        let (from, to) = (Align2::LEFT_CENTER, Align2::RIGHT_CENTER);
        pen.text(x, cy, from, self.name, BODY, p.text_dim, said);
        let room = right - x - said - 20.0;
        pen.text(right, cy, to, &self.value, BODY, p.text, room);
        let before = right - pen.width(&self.value, BODY).min(room);
        if self.bad {
            pen.icon(IconKind::Warning, before - 28.0, cy, 34.0, p.warning);
        }
        if self.best {
            best_sign(pen, before - 26.0, cy);
        }
    }
}

/// A card with a list on each of its two sides. A tap turns it over.
fn two_sides(pen: &Pen<'_>, r: Rect, view: &mut StarlinkView, sides: [&[Line]; 2]) {
    let p = &pen.p;
    let response = pen.hit(r, "more lines");
    if response.clicked() {
        view.more_lines = !view.more_lines;
    }
    list(
        pen,
        r,
        None,
        sides[usize::from(view.more_lines)],
        Some(&response),
    );
    let cy = r.bottom() - EDGE - LINE[0] / 2.0;
    let words = ["Sky, aim and more", "Back to the first"][usize::from(view.more_lines)];
    let x = r.left() + PAD;
    let room = r.right() - PAD - 40.0 - x;
    pen.text(x, cy, Align2::LEFT_CENTER, words, BODY, p.text, room);
    pen.leads_on(r.right() - PAD - 8.0, cy, p.text_dim);
}

/// How much it takes from the battery.
fn power(
    pen: &Pen<'_>,
    r: Rect,
    view: &mut StarlinkView,
    motion: &mut Motion,
    history: &StarlinkHistory,
) {
    let p = &pen.p;
    card(pen, r);
    let (x, right) = (r.left() + PAD, r.right() - PAD);
    let (from, room) = (Align2::LEFT_CENTER, right - x);
    let (to, half) = (Align2::RIGHT_CENTER, room / 2.0);
    let now = known(history.watts_now, |w| format!("{:.0}", w.max(0.0)));
    let used = known(history.energy_wh, mbps);
    let cy = r.top() + 88.0;
    // Each number ends where its name ends.
    let first = x + pen.width("Power now", BODY);
    for (end, name, value, unit) in [
        (first, "Power now", now, "W"),
        (right, "Used, 15 min", used, "Wh"),
    ] {
        pen.text(end, r.top() + 38.0, to, name, BODY, p.text_dim, half);
        let unit = if value == NOTHING { "" } else { unit };
        number(pen, end, cy, &value, unit);
    }
    let plot = area(x, r.top() + 126.0, room, r.height() - 126.0 - 70.0);
    let line = &history.watts;
    view.graphs[3].draw(pen, motion, "power", plot, history, line, None, 50.0);
    // What the height of the curve means, and what the shown time would be in a day.
    let y = r.bottom() - 36.0;
    if let Some(most) = graph::peak(line) {
        let most = format!("Peak {most:.0} W");
        pen.text(x, y, from, &most, BODY, p.text_dim, half);
    }
    if let Some(kwh) = per_day(history) {
        let day = format!("{} kWh a day", mbps(kwh));
        pen.text(right, y, to, &day, BODY, p.text_dim, half);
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

/// Words for a turn to the side, and for up or down. Empty when it is well.
fn turn_words(turn: f32, raise: f32) -> [String; 2] {
    let words = |by: f32, more: &str, less: &str| {
        let whole = by.abs().round();
        if whole < 1.0 {
            return String::new();
        }
        format!("{whole:.0}° {}", if by > 0.0 { more } else { less })
    };
    [words(turn, "right", "left"), words(raise, "up", "down")]
}

/// Where the dish looks to: a compass, and how high above the horizon. `named` says that a
/// list on the page has the line "Best aim".
fn aim(pen: &Pen<'_>, r: Rect, wide: bool, named: bool, status: &StarlinkStatus) {
    let p = &pen.p;
    card(pen, r);
    let aim = &status.aim;
    let advice = advice(status);
    // The marks for the best aim come only with words that say what they are.
    let marks = named || matches!(advice, Advice::Turn(..));
    let (x, right) = (r.left() + PAD, r.right() - PAD);
    let mid = r.center().x;
    let across = if wide { 226.0 } else { DIAL };
    let quarter = across - 16.0;
    let cx = (x + mid) / 2.0;
    let cy = r.top() + 24.0 + across / 2.0;
    compass(pen, cx, cy, across, status, marks);
    let height_x = (mid + right) / 2.0 - quarter / 2.0;
    height(pen, height_x, cy + quarter / 2.0, quarter, status, marks);

    let middle = Align2::CENTER_CENTER;
    let half = mid - x - 6.0;
    let places = [cx, height_x + quarter / 2.0];
    let y = r.top() + 24.0 + across + 32.0;
    let said = [
        known(aim.azimuth.map(whole_turn), towards),
        known(aim.elevation, up),
    ];
    for (cx, words) in places.into_iter().zip(&said) {
        pen.bold(cx, y, middle, words, CONTROL, p.text, half);
    }
    let y = y + 46.0;
    let words = match &advice {
        Advice::None => String::new(),
        Advice::Well => "Aimed well".to_owned(),
        Advice::Flat => "Lies flat".to_owned(),
        Advice::Unsure(off) => format!("Still finding out, ±{off:.0}°"),
        Advice::Itself => "It turns by itself".to_owned(),
        Advice::Turn(turn, raise) => {
            let [side, raise] = turn_words(*turn, *raise);
            let both = if side.is_empty() || raise.is_empty() {
                format!("{side}{raise}")
            } else {
                format!("{side}, {raise}")
            };
            format!("Better: {both}")
        }
    };
    let ink = match advice {
        Advice::Turn(..) => p.text,
        _ => p.text_dim,
    };
    if matches!(advice, Advice::Turn(..)) {
        let at = mid + 17.0 - pen.width(&words, BODY) / 2.0;
        best_sign(pen, at - 26.0, y);
        pen.text(mid + 17.0, y, middle, &words, BODY, ink, right - x - 34.0);
    } else {
        pen.text(mid, y, middle, &words, BODY, ink, right - x);
    }
    if !wide {
        return;
    }
    let lines = aim_lines(status);
    let top = y + 40.0;
    let each = (r.bottom() - EDGE - top) / lines.len() as f32;
    for (n, line) in lines.iter().enumerate() {
        let cy = top + each * (n as f32 + 0.5);
        crate::ui::pages::hairline(pen, x, right, cy - each / 2.0);
        line.draw(pen, x, right, cy);
    }
}

/// So that no 360 is written.
fn whole_turn(deg: f32) -> f32 {
    deg.round().rem_euclid(360.0)
}

/// Points on a circle around `cx`, `cy`, from one angle to another, clockwise from up.
fn arc(pen: &Pen<'_>, [cx, cy]: [f32; 2], radius: f32, [from, to]: [f32; 2]) -> Vec<egui::Pos2> {
    let steps = ((to - from).abs() / 3.0).ceil().max(1.0) as usize;
    let at = |i: usize| {
        let turn = (from + (to - from) * i as f32 / steps as f32).to_radians();
        pen.g.at(cx + turn.sin() * radius, cy - turn.cos() * radius)
    };
    (0..=steps).map(at).collect()
}

/// A beam from a point: where the dish looks to, and how sure that is.
fn beam(pen: &Pen<'_>, at: [f32; 2], radius: f32, deg: f32, off: f32) {
    let ink = pen.p.accent;
    let mut points = arc(pen, at, radius, [deg - off, deg + off]);
    points.push(pen.g.at(at[0], at[1]));
    let fill = ink.gamma_multiply(0.38);
    pen.painter
        .add(Shape::convex_polygon(points, fill, Stroke::NONE));
    let tip = arc(pen, at, radius, [deg, deg])[0];
    let line = Stroke::new(pen.g.px(5.0).max(2.0), ink);
    pen.painter
        .line_segment([pen.g.at(at[0], at[1]), tip], line);
}

/// The mark on the edge of a dial for the best place.
fn best_mark(pen: &Pen<'_>, at: [f32; 2], radius: f32, deg: f32) {
    let line = Stroke::new(pen.g.px(9.0).max(3.0), pen.p.ok);
    let points = arc(pen, at, radius - 4.5, [deg - 7.0, deg + 7.0]);
    pen.painter.add(Shape::line(points, line));
}

/// The same mark beside the words that say what it is.
fn best_sign(pen: &Pen<'_>, cx: f32, cy: f32) {
    pen.fill(around(cx, cy, 26.0, 9.0), 1.0, pen.p.ok);
}

/// How wide a beam is at least, and at most, to each side.
fn spread(off: Option<f32>) -> f32 {
    off.unwrap_or(0.0).clamp(9.0, 60.0)
}

fn compass(pen: &Pen<'_>, cx: f32, cy: f32, across: f32, status: &StarlinkStatus, mark: bool) {
    let (p, aim) = (&pen.p, &status.aim);
    let radius = across / 2.0;
    let centre = pen.g.at(cx, cy);
    pen.painter
        .circle_filled(centre, pen.g.px(radius), p.background);
    pen.painter
        .circle_stroke(centre, pen.g.px(radius), Stroke::new(1.0, p.edge));
    ticks(pen, [cx, cy], radius, (0..12).map(|n| n as f32 * 30.0));
    let inner = radius - 30.0;
    if let Some(deg) = aim.wanted_azimuth.filter(|_| mark) {
        best_mark(pen, [cx, cy], radius, deg);
    }
    if let Some(deg) = aim.azimuth {
        beam(pen, [cx, cy], inner - 16.0, deg, spread(aim.uncertainty));
    }
    pen.painter.circle_filled(
        centre,
        pen.g.px(9.0),
        if aim.azimuth.is_some() {
            p.accent
        } else {
            p.text_dim
        },
    );
    letters(pen, cx, cy, inner, p.text_dim);
}

/// The quarter from the horizon to straight up, seen from the side. Its corner is at the
/// lower left.
fn height(pen: &Pen<'_>, left: f32, foot: f32, radius: f32, status: &StarlinkStatus, mark: bool) {
    let (p, aim) = (&pen.p, &status.aim);
    let at = [left, foot];
    let corner = pen.g.at(left, foot);
    let mut points = arc(pen, at, radius, [0.0, 90.0]);
    points.push(corner);
    let edge = Stroke::new(1.0, p.edge);
    pen.painter
        .add(Shape::convex_polygon(points, p.background, edge));
    ticks(pen, at, radius, [15.0, 30.0, 45.0, 60.0, 75.0].into_iter());
    if let Some(deg) = aim.wanted_elevation.filter(|_| mark) {
        best_mark(pen, at, radius, (90.0 - deg).clamp(7.0, 83.0));
    }
    if let Some(deg) = aim.elevation {
        let turn = 90.0 - deg.clamp(0.0, 90.0);
        let off = 5.0_f32.min(turn).min(90.0 - turn).max(0.5);
        beam(pen, at, radius - 34.0, turn, off);
    }
    // The ground it stands on.
    let line = Stroke::new(pen.g.px(4.0).max(2.0), p.text_dim);
    let far = pen.g.at(left + radius, foot);
    pen.painter
        .line_segment([corner - vec2(1.0, 0.0), far], line);
}

/// Short lines inwards from the edge of a dial.
fn ticks(pen: &Pen<'_>, [cx, cy]: [f32; 2], radius: f32, all: impl Iterator<Item = f32>) {
    let line = Stroke::new(pen.g.px(2.0).max(1.0), pen.p.text_dim.gamma_multiply(0.6));
    for deg in all {
        // The letters have the places of a quarter.
        let turn = deg.to_radians();
        let way = vec2(turn.sin(), -turn.cos());
        let from = pos2(cx, cy) + way * (radius - 10.0);
        let to = pos2(cx, cy) + way * (radius - 2.0);
        let line = if deg % 90.0 == 0.0 {
            Stroke::NONE
        } else {
            line
        };
        pen.painter
            .line_segment([pen.g.at(from.x, from.y), pen.g.at(to.x, to.y)], line);
    }
}

/// All that the dish complains about. More than there is room for come with a tap.
fn warnings(pen: &Pen<'_>, r: Rect, view: &mut StarlinkView, status: &StarlinkStatus) {
    let p = &pen.p;
    card(pen, r);
    let all = sorted(status);
    let fits = (((r.height() - EDGE * 2.0) / WARNING) as usize).max(2);
    let row = |cy: f32, sign: IconKind, ink: Color32, words: &str, room: f32| {
        const SIDE: f32 = 40.0;
        let x = r.left() + PAD;
        pen.icon(sign, x + SIDE / 2.0, cy, SIDE, ink);
        let x = x + SIDE + 16.0;
        let room = r.right() - PAD - x - room;
        pen.text(x, cy, Align2::LEFT_CENTER, words, BODY, p.text, room);
    };
    let middle = r.center().y;
    if status.contact != DishContact::Reached {
        return row(
            middle,
            IconKind::Dish,
            p.text_dim,
            "Warnings: not known yet",
            0.0,
        );
    }
    if all.is_empty() {
        return row(middle, IconKind::Check, p.ok, "No warnings", 0.0);
    }
    // The last line leads on when there are more.
    let more = all.len() > fits;
    let shown = if more { fits - 1 } else { all.len() };
    if view.warnings_from >= all.len() {
        view.warnings_from = 0;
    }
    let from = if more { view.warnings_from } else { 0 };
    let part = &all[from..(from + shown).min(all.len())];
    let count = part.len() + usize::from(more);
    let first = middle - WARNING * (count as f32 - 1.0) / 2.0;
    let response = more.then(|| pen.hit(r, "more warnings"));
    if let Some(response) = &response {
        pen.press(r, super::RADIUS, response);
    }
    for (n, alert) in part.iter().enumerate() {
        let (sign, ink) = alert_sign(is_mere_news(*alert), p);
        let cy = first + WARNING * n as f32;
        row(cy, sign, ink, warning_words(*alert), 0.0);
    }
    if more {
        let cy = first + WARNING * part.len() as f32;
        let left = all.len() - (from + part.len());
        // They add up to the numbers in the line of the state.
        let words = match counted(&all[from + part.len()..]) {
            [0, 0] => "Back to the first".to_owned(),
            [_, 0] => format!("{left} more"),
            [0, news] => format!("{news} more {}", if news == 1 { "note" } else { "notes" }),
            [bad, news] => format!("{bad} more, {}", plural(news, "note")),
        };
        let x = r.left() + PAD + 56.0;
        let room = r.right() - PAD - 40.0 - x;
        pen.text(x, cy, Align2::LEFT_CENTER, &words, BODY, p.text_dim, room);
        pen.leads_on(r.right() - PAD - 8.0, cy, p.text_dim);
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
        assert_eq!(turn_words(20.0, 0.2), ["20° right", ""]);
        assert_eq!(turn_words(-7.0, -12.0), ["7° left", "12° down"]);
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
        let said = [0.2, 1.0, 47.6, 236.0].map(seconds);
        assert_eq!(said, ["Never", "1 s", "48 s", "3 min 56 s"]);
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
        assert_eq!(lines.len(), 13);
        for line in &lines {
            let said = (line.value.as_str(), line.bad, line.best);
            assert_eq!(said, (NOTHING, false, false), "{}", line.name);
        }
        for line in used_lines(&StarlinkHistory::default()) {
            assert_eq!(line.value, NOTHING, "{}", line.name);
        }
        let status = StarlinkStatus {
            signal: DishSignal::AlwaysWeak,
            signal_pct: Some(18.0),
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
        assert_eq!(value("Signal"), ("Too weak, 18%", true));
        assert_eq!(value("GPS"), ("Searching", true));
        assert_eq!(value("Cable"), ("2.5 Gbps", false));
        assert_eq!(value("Software"), ("Loading, 40%", false));
    }
}
