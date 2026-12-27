//! The next turns for the car's own displays (spec 02 §6.9).
//!
//! The car declares its displays in the identification and asks for turns with
//! 0x5200. Each display gets every new turn (0x5202) and then what changed
//! (0x5201) with the number of the next turn, at most once a second. A count that
//! grows is told before the turns that it lets in. Nothing is
//! sent before there is a route. The order, the pace and the format of the
//! distances are not proven on a car.
//!
//! The messages wait here and not in the queue of the link: the session takes
//! one at a time, and only while nothing else is on its way.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use bytes::Bytes;
use carlink_core::nav::{Guidance, GuidanceState, Turn, TurnKind};
use tracing::info;

use crate::csm::{Message, Param, id};

/// Least time between two updates of one display.
const INTERVAL: Duration = Duration::from_secs(1);
/// A route that is not told again for this long is taken off the displays. Its
/// source tells it every second, and gives up an old reading by itself.
const LIFE: Duration = Duration::from_secs(5);
/// "Arrived" is shown for this long, also when the source goes on saying it.
const ARRIVED: Duration = Duration::from_secs(10);
/// Most turns in a list, also when a display declares more or nothing.
const MAX_TURNS: usize = 10;

/// RouteGuidanceDisplayComponent in the identification.
const DISPLAY_COMPONENT: u16 = 30;

/// Parameters of 0x5201.
mod update {
    pub const DISPLAY: u16 = 0;
    pub const STATE: u16 = 1;
    pub const ROAD: u16 = 3;
    pub const DESTINATION: u16 = 4;
    pub const ARRIVAL: u16 = 5;
    pub const SECONDS_LEFT: u16 = 6;
    pub const METRES_LEFT: u16 = 7;
    pub const METRES_TO_TURN: u16 = 10;
    pub const TURN_LIST: u16 = 13;
    pub const TURN_COUNT: u16 = 14;
    pub const SOURCE_NAME: u16 = 19;
    pub const SUPPORTS_GUIDANCE: u16 = 20;
}

/// The parameters of an update without its display: id and data.
type Fields = BTreeMap<u16, Bytes>;

/// One display of the car and what it knows.
#[derive(Debug)]
struct Display {
    id: u16,
    /// Longest texts in bytes; 0 for a text the display does not declare.
    road_max: usize,
    destination_max: usize,
    turn_road_max: usize,
    turns_max: usize,
    asked: bool,
    /// The car wants to know the name of the source, and whether it supports
    /// guidance.
    name_flag: bool,
    supports_flag: bool,
    /// The display shows a route, or has to be told that there is none.
    on: bool,
    /// The route may have changed since the last update.
    pending: bool,
    last: Option<Instant>,
    told: Fields,
    /// The turns ahead that it has, the first with the index `first`.
    listed: Vec<Turn>,
    first: u16,
}

impl Display {
    fn parse(component: &Param) -> Option<Self> {
        let members = component.group();
        let value = |id| members.iter().find(|p| p.id == id).and_then(Param::as_u16);
        let limit = |id| value(id).map_or(0, usize::from);
        Some(Self {
            id: value(0)?,
            road_max: limit(2),
            destination_max: limit(3),
            turn_road_max: limit(4),
            turns_max: value(6).map_or(MAX_TURNS, |n| MAX_TURNS.min(n.into())),
            asked: false,
            name_flag: false,
            supports_flag: false,
            on: false,
            pending: false,
            last: None,
            told: Fields::new(),
            listed: Vec::new(),
            first: 0,
        })
    }

    /// Forgets what the display knows, so everything is told again.
    fn forget(&mut self) {
        self.told.clear();
        self.listed.clear();
        self.first = 0;
        self.pending = true;
    }

    fn no_route(&mut self) -> Message {
        self.forget();
        self.on = false;
        Message::new(id::ROUTE_GUIDANCE_UPDATE)
            .u16(update::DISPLAY, self.id)
            .u8(update::STATE, 0)
    }

    /// What this display does not know yet of `route`, in order.
    fn update(&mut self, route: &Guidance, metric: bool) -> Vec<Message> {
        let mut out = Vec::new();
        let mut fields = self.fields(route, metric);
        // Only a text and the list can be told as empty. When a number is no
        // longer known the route starts over, so the old one does not stay.
        for text in [update::ROAD, update::DESTINATION, update::SOURCE_NAME] {
            if self.told.contains_key(&text) {
                fields.entry(text).or_insert(Bytes::from_static(&[0]));
            }
        }
        let gone = |id: &u16| {
            !matches!(*id, update::TURN_LIST | update::TURN_COUNT) && !fields.contains_key(id)
        };
        if self.told.keys().any(gone) {
            out.push(self.no_route());
        }

        let turns = &route.turns[..route.turns.len().min(self.turns_max)];
        let had_list = self.told.contains_key(&update::TURN_LIST);
        let news = self.list(turns);
        let count = self.first.saturating_add(self.listed.len() as u16);
        let count = Bytes::copy_from_slice(&count.to_be_bytes());
        // An accessory may drop a turn whose number is not below the count it has.
        let grows = |old: &Bytes| old < &count;
        if !news.is_empty() && self.told.get(&update::TURN_COUNT).is_some_and(grows) {
            let first = Message::new(id::ROUTE_GUIDANCE_UPDATE).u16(update::DISPLAY, self.id);
            out.push(first.with(update::TURN_COUNT, &count));
            self.told.insert(update::TURN_COUNT, count.clone());
        }
        for (index, turn) in news {
            out.push(self.turn_message(index, &turn, metric));
        }
        if !self.listed.is_empty() || had_list {
            // The list names the turn to show now and not all that are known. The
            // count is that of the whole route, so it is above every index: an
            // accessory may forget the turns from the count on.
            let next = self.listed.first().map(|_| self.first);
            let list = next.iter().flat_map(|i| i.to_be_bytes()).collect();
            fields.insert(update::TURN_LIST, list);
            fields.insert(update::TURN_COUNT, count);
        }

        let mut message = Message::new(id::ROUTE_GUIDANCE_UPDATE).u16(update::DISPLAY, self.id);
        for (id, data) in &fields {
            if self.told.get(id) != Some(data) {
                message = message.with(*id, data);
            }
        }
        if message.params.len() > 1 {
            out.push(message);
        }
        self.told = fields;
        self.on = true;
        self.pending = false;
        out
    }

    /// Everything 0x5201 says about `route`, without the list of turns.
    fn fields(&self, route: &Guidance, metric: bool) -> Fields {
        let mut message =
            Message::new(id::ROUTE_GUIDANCE_UPDATE).u8(update::STATE, state_code(route.state));
        if let Some(road) = cut(route.road.as_deref(), self.road_max) {
            message = message.text(update::ROAD, &road);
        }
        if let Some(name) = cut(route.destination.as_deref(), self.destination_max) {
            message = message.text(update::DESTINATION, &name);
        }
        if let Some(arrival) = route.arrival {
            message = message.u64(update::ARRIVAL, arrival);
        }
        if let Some(seconds) = route.seconds_left {
            message = message.u64(update::SECONDS_LEFT, seconds);
        }
        if let Some(metres) = route.metres_left {
            message = distance(message, update::METRES_LEFT, metres, metric);
        }
        if let Some(metres) = route.metres_to_turn {
            message = distance(message, update::METRES_TO_TURN, metres, metric);
        }
        if let Some(app) = route.app.filter(|_| self.name_flag) {
            message = message.text(update::SOURCE_NAME, app.display_name());
        }
        if self.supports_flag {
            message = message.bool(update::SUPPORTS_GUIDANCE, true);
        }
        message.params.into_iter().map(|p| (p.id, p.data)).collect()
    }

    /// Makes `turns` those of this display. A turn it has keeps its index, also
    /// when the ones before it were passed. A later turn that is another one now
    /// takes the place of the old one; another *next* turn always gets a new
    /// index, so that no display goes on with the old arrow. Returns the turns to
    /// tell.
    fn list(&mut self, turns: &[Turn]) -> Vec<(u16, Turn)> {
        let same = |passed: usize| {
            self.listed[passed..]
                .iter()
                .zip(turns)
                .take_while(|(old, new)| old == new)
                .count()
        };
        // The most turns kept, and of those the fewest passed.
        let (kept, passed) = (0..self.listed.len())
            .map(|passed| (same(passed), passed))
            .max_by_key(|(kept, passed)| (*kept, std::cmp::Reverse(*passed)))
            .unwrap_or_default();
        let passed = if kept == 0 { self.listed.len() } else { passed };
        self.first = self.first.wrapping_add(passed as u16);
        self.listed = turns.to_vec();
        let first = self.first;
        let index = |i: usize| first.wrapping_add(i as u16);
        let turns = turns.iter().cloned().enumerate().skip(kept);
        turns.map(|(i, turn)| (index(i), turn)).collect()
    }

    fn turn_message(&self, index: u16, turn: &Turn, metric: bool) -> Message {
        let mut message = Message::new(id::ROUTE_GUIDANCE_MANEUVER)
            .u16(0, self.id)
            .u16(1, index)
            .u8(3, kind_code(turn.kind));
        if let Some(road) = cut(turn.road.as_deref(), self.turn_road_max) {
            message = message.text(4, &road);
        }
        match turn.metres {
            Some(metres) => distance(message, 5, metres, metric),
            None => message,
        }
    }
}

/// The displays of the car and the newest route.
#[derive(Debug, Default)]
pub(crate) struct RouteGuidance {
    displays: Vec<Display>,
    latest: Option<(Guidance, Instant)>,
    /// Since when the route says that the car has arrived.
    arrived: Option<Instant>,
    /// Kilometres and metres in place of miles and feet.
    metric: bool,
    /// What still has to go out, each with its display.
    out: VecDeque<(u16, Message)>,
    /// Nothing is sent before this: the last message did not go out.
    hold: Option<Instant>,
}

impl RouteGuidance {
    /// Takes the displays from the car's identification.
    pub(crate) fn set_displays(&mut self, identification: &Message) {
        self.out.clear();
        self.displays = identification
            .params_with(DISPLAY_COMPONENT)
            .filter_map(Display::parse)
            .collect();
    }

    /// The car forgot everything; the route stays.
    pub(crate) fn link_restarted(&mut self) {
        self.displays.clear();
        self.out.clear();
        self.hold = None;
    }

    /// At least one display asked for turns.
    pub(crate) fn wanted(&self) -> bool {
        self.displays.iter().any(|d| d.asked)
    }

    /// The displays `request` names; all of them when it names none.
    fn named(&mut self, request: &Message) -> impl Iterator<Item = &mut Display> {
        let ids: Vec<u16> = request.params_with(0).filter_map(Param::as_u16).collect();
        let all = !request.has(0);
        self.displays
            .iter_mut()
            .filter(move |d| all || ids.contains(&d.id))
    }

    /// 0x5200. A display that asks again is told everything again.
    pub(crate) fn start(&mut self, request: &Message) {
        let (name_flag, supports_flag) = (request.has(1), request.has(2));
        let mut found = Vec::new();
        for display in self.named(request) {
            found.push(display.id);
            display.forget();
            display.asked = true;
            display.name_flag = name_flag;
            display.supports_flag = supports_flag;
            display.last = None;
        }
        self.out.retain(|(id, _)| !found.contains(id));
        info!(
            displays = ?found,
            name_flag,
            supports_flag,
            "iap2: the car's own displays ask for turns"
        );
    }

    /// 0x5203.
    pub(crate) fn stop(&mut self, request: &Message) {
        let mut found = Vec::new();
        for display in self.named(request) {
            found.push(display.id);
            display.asked = false;
        }
        self.out.retain(|(id, _)| !found.contains(id));
        info!(displays = ?found, "iap2: the car's own displays want no more turns");
    }

    /// The newest route, or none.
    pub(crate) fn set(&mut self, route: Option<Guidance>, now: Instant) {
        self.arrived = route
            .as_ref()
            .filter(|route| route.state == GuidanceState::Arrived)
            .map(|_| self.arrived.unwrap_or(now));
        let long_there = self.arrived.is_some_and(|since| now >= since + ARRIVED);
        self.latest = route.filter(|_| !long_there).map(|route| (route, now));
        for display in &mut self.displays {
            display.pending = true;
        }
    }

    /// Other units: whoever shows a route is told it anew.
    pub(crate) fn set_metric(&mut self, metric: bool) {
        if std::mem::replace(&mut self.metric, metric) == metric {
            return;
        }
        for display in self.displays.iter_mut().filter(|d| d.asked && d.on) {
            self.out.retain(|(id, _)| *id != display.id);
            let end = display.no_route();
            self.out.push_back((display.id, end));
        }
    }

    /// The car does not take these messages.
    pub(crate) fn give_up(&mut self) {
        self.out.clear();
        for display in &mut self.displays {
            display.asked = false;
        }
    }

    /// The last message did not go out: everything is told again, later.
    pub(crate) fn retry(&mut self, now: Instant) {
        self.hold = Some(now + INTERVAL);
        self.out.clear();
        for display in &mut self.displays {
            display.forget();
            display.on = true;
            display.last = None;
        }
    }

    /// When the route is no longer to be shown, if nothing new comes.
    fn ends(&self) -> Option<Instant> {
        let (_, at) = self.latest.as_ref()?;
        let end = *at + LIFE;
        Some(self.arrived.map_or(end, |since| end.min(since + ARRIVED)))
    }

    /// The next message to send at `now`. A route that ended goes before
    /// everything that still waits for the same display.
    pub(crate) fn next(&mut self, now: Instant) -> Option<Message> {
        if self.ends().is_some_and(|end| now >= end) {
            info!(
                arrived = self.arrived.is_some(),
                "iap2: the route is too old to show"
            );
            self.latest = None;
        }
        if self.hold.is_some_and(|until| now < until) {
            return None;
        }
        self.hold = None;
        for display in self.displays.iter_mut().filter(|d| d.asked) {
            match &self.latest {
                // At once: an old arrow is worse than none.
                None if display.on => {
                    self.out.retain(|(id, _)| *id != display.id);
                    self.out.push_back((display.id, display.no_route()));
                    display.last = Some(now);
                }
                None => {}
                // What waits goes first. By then there may be newer news.
                Some(_) if self.out.iter().any(|(id, _)| *id == display.id) => {}
                Some((route, _)) => {
                    let early = display.last.is_some_and(|last| now < last + INTERVAL);
                    if display.pending && !early {
                        let news = display.update(route, self.metric);
                        if !news.is_empty() {
                            display.last = Some(now);
                        }
                        let news = news.into_iter().map(|m| (display.id, m));
                        self.out.extend(news);
                    }
                }
            }
        }
        self.out.pop_front().map(|(_, message)| message)
    }

    /// When [`next`](Self::next) has to run again after it gave nothing.
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        if !self.wanted() {
            return None;
        }
        if self.hold.is_some() {
            return self.hold;
        }
        let end = self.ends()?;
        self.displays
            .iter()
            .filter(|d| d.asked && d.pending)
            .filter_map(|d| d.last)
            .map(|last| last + INTERVAL)
            .chain([end])
            .min()
    }
}

/// RouteGuidanceState.
const fn state_code(state: GuidanceState) -> u8 {
    match state {
        GuidanceState::Active => 1,
        GuidanceState::Arrived => 2,
        GuidanceState::Loading => 3,
        GuidanceState::Locating => 4,
        GuidanceState::Rerouting => 5,
    }
}

/// ManeuverType.
const fn kind_code(kind: TurnKind) -> u8 {
    match kind {
        TurnKind::Unknown => 0,
        TurnKind::Left => 1,
        TurnKind::Right => 2,
        TurnKind::UTurn => 4,
        TurnKind::Straight => 5,
        TurnKind::Arrive => 12,
        TurnKind::ExitLeft => 22,
        TurnKind::ExitRight => 23,
        TurnKind::Roundabout { exit } => match exit {
            1..=19 => 27 + exit,
            // The roundabout without an exit.
            _ => 6,
        },
        TurnKind::SharpLeft => 47,
        TurnKind::SharpRight => 48,
        TurnKind::SlightLeft => 49,
        TurnKind::SlightRight => 50,
    }
}

/// Appends metres, the text for the driver and its unit as `id`, `id + 1` and
/// `id + 2`.
fn distance(message: Message, id: u16, metres: u32, metric: bool) -> Message {
    let (text, unit) = if metric {
        shown_metric(metres)
    } else {
        shown(metres)
    };
    message.u32(id, metres).text(id + 1, &text).u8(id + 2, unit)
}

/// A distance as a road sign has it, with its DistanceDisplayUnits.
fn shown(metres: u32) -> (String, u8) {
    const MILES: u8 = 1;
    const FEET: u8 = 4;
    let miles = f64::from(metres) / 1_609.344;
    let tenths = (miles * 10.0).round();
    if miles < 0.1 {
        // Never more feet than the tenth of a mile that came before.
        let feet = ((miles * 5_280.0 / 50.0).round() * 50.0).min(500.0);
        (format!("{feet:.0}"), FEET)
    } else if tenths < 100.0 {
        (format!("{:.1}", tenths / 10.0), MILES)
    } else {
        (format!("{miles:.0}"), MILES)
    }
}

/// The same in kilometres and metres.
fn shown_metric(metres: u32) -> (String, u8) {
    const KILOMETRES: u8 = 0;
    const METRES: u8 = 2;
    let step = if metres < 100 { 10 } else { 50 };
    let rounded = metres.saturating_add(step / 2) / step * step;
    if rounded < 1_000 {
        return (rounded.to_string(), METRES);
    }
    let tenths = (f64::from(metres) / 100.0).round();
    if tenths < 100.0 {
        (format!("{:.1}", tenths / 10.0), KILOMETRES)
    } else {
        (format!("{:.0}", f64::from(metres) / 1_000.0), KILOMETRES)
    }
}

/// `text` in at most `max` bytes with the closing zero, cut at the end of a
/// letter. `None` when nothing is left. That the car counts bytes, and the
/// zero, is the careful reading; it is not proven.
fn cut(text: Option<&str>, max: usize) -> Option<String> {
    let room = max.checked_sub(1)?;
    let clean: String = text?.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    let mut end = clean.len();
    if end > room {
        // An accent that is a character of its own goes with its letter.
        end = clean
            .char_indices()
            .filter(|(_, c)| !matches!(c, '\u{300}'..='\u{36F}'))
            .map(|(at, _)| at)
            .take_while(|at| *at <= room)
            .last()
            .unwrap_or(0);
    }
    let text = clean[..end].trim_end();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests;
