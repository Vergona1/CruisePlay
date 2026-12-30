//! Pages with one thing to choose: speed, sleep timer, device, sound and the order of a
//! list. What is chosen now has a check mark.

use super::*;
use crate::ui::settings::{self as preferences, Group};

/// What is chosen on a page of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    /// How fast an episode plays.
    Speed,
    /// When the music stops by itself.
    Sleep,
    /// The device that plays.
    Devices,
    /// Quality, loudness, and what follows a list.
    Sound,
    /// The order of the list on the page before.
    Sort,
}

impl Choice {
    fn title(self) -> &'static str {
        match self {
            Self::Speed => "Speed",
            Self::Sleep => "Sleep timer",
            Self::Devices => "Playing on",
            Self::Sound => "Sound",
            Self::Sort => "Sort by",
        }
    }
}

/// How the car is called in the list of the devices.
pub(super) const THIS_CAR: &str = "This car";
/// Between the lower end of a list and a line below it.
const NOTE_BELOW: f32 = 36.0;

/// What stands at the end of a row.
pub(super) enum End<'e> {
    Nothing,
    /// A value, and the row leads on.
    Leads(&'e str),
    /// It may hold: a check mark.
    Holds(bool, &'e str),
}

/// A row of a menu or a choice.
pub(super) struct Line<'l> {
    pub(super) icon: Option<IconKind>,
    pub(super) label: &'l str,
    pub(super) below: Option<&'l str>,
    pub(super) end: End<'l>,
}

impl Line<'_> {
    /// Draws it; `true` when it is tapped.
    pub(super) fn draw(
        &self,
        pen: &Pen<'_>,
        row: Row,
        salt: impl std::hash::Hash + std::fmt::Debug,
    ) -> bool {
        let (r, p) = (row.rect, &pen.p);
        // What holds already is no button.
        let holds = matches!(self.end, End::Holds(true, _));
        let reach = row.reach.filter(|_| !holds);
        let response = reach.map(|reach| pen.hit(reach, salt));
        if let Some(response) = &response {
            row.press(pen, r, response);
        }
        let cy = r.center().y;
        let mut x = r.left() + 30.0;
        if let Some(icon) = self.icon {
            let cx = r.left() + 58.0;
            match icon {
                // The same sign as in the player.
                IconKind::Heart => {
                    let liked = Some(self.label == "Liked");
                    paint_liked(pen, cx, cy, 50.0, liked, (p.text, p.raised));
                }
                _ => pen.icon(icon, cx, cy, 50.0, p.text),
            }
            x = r.left() + 112.0;
        }
        if !row.first {
            divide(pen, x, r.right() - 28.0, r.top());
        }
        let (left, right) = (Align2::LEFT_CENTER, Align2::RIGHT_CENTER);
        let (value, end) = match self.end {
            End::Nothing => ("", r.right() - 28.0),
            End::Leads(value) => {
                pen.leads_on(r.right() - 42.0, cy, p.text_dim);
                (value, r.right() - 84.0)
            }
            End::Holds(false, value) => (value, r.right() - 38.0),
            End::Holds(true, value) => {
                pen.icon(IconKind::Check, r.right() - 56.0, cy, 58.0, p.accent);
                (value, r.right() - 114.0)
            }
        };
        let mut room = end - x;
        if !value.is_empty() {
            let label = pen.width(self.label, CONTROL);
            let space = (room - label - 30.0).max(room * 0.3);
            pen.text(end, cy, right, value, SMALL_TEXT, p.text_dim, space);
            room -= pen.width(value, SMALL_TEXT).min(space) + 30.0;
        }
        match self.below {
            Some(below) => {
                pen.text(x, cy - 22.0, left, self.label, CONTROL, p.text, room);
                pen.text(x, cy + 24.0, left, below, SMALL_TEXT, p.text_dim, room);
            }
            None => pen.text(x, cy, left, self.label, CONTROL, p.text, room),
        }
        response.is_some_and(|r| r.clicked())
    }
}

/// The picture on the left side of a page: where it is from, and what stands for it.
#[derive(Debug, Clone, Default)]
pub(super) struct Side {
    pub(super) url: String,
    pub(super) kind: MusicKind,
    pub(super) uri: String,
}

/// In words, for [`SoundSettings::QUALITIES`].
pub(super) fn quality_word(kbps: u32) -> &'static str {
    match kbps {
        0..=96 => "Normal",
        97..=160 => "High",
        _ => "Very high",
    }
}

pub(super) fn sort_word(sort: MusicSort) -> &'static str {
    match sort {
        MusicSort::Own => "Own order",
        MusicSort::Title => "Title",
        MusicSort::Artist => "Artist",
        MusicSort::Added => "Added last",
    }
}

fn device_icon(kind: DeviceKind) -> IconKind {
    match kind {
        DeviceKind::Car => IconKind::Car,
        DeviceKind::Phone | DeviceKind::Tablet => IconKind::Smartphone,
        DeviceKind::Computer => IconKind::Computer,
        DeviceKind::Speaker => IconKind::Speaker,
        DeviceKind::Tv => IconKind::Video,
        DeviceKind::Other => IconKind::Devices,
    }
}

impl ShellApp {
    /// Opens a page with something to choose.
    pub(crate) fn open_choice(&mut self, choice: Choice) {
        self.music.push(Spot::Choice(choice, Scroll::default()));
        if choice == Choice::Devices {
            self.ask_devices();
        }
    }

    /// Asks for the devices of the account.
    pub(super) fn ask_devices(&mut self) {
        let now_ms = self.now_ms();
        self.music.devices_asked = Some((song_of(self), now_ms));
        self.state.devices_again = Again::default();
        self.send(ShellCommand::Music(MusicCommand::Devices));
    }

    /// The second line and the picture of what plays.
    pub(super) fn song_card(&self) -> (String, Side) {
        let Some(track) = self.song() else {
            return Default::default();
        };
        let by = match track.is_episode() {
            true => track.album.as_ref().or(track.artist.as_ref()),
            false => track.artist.as_ref(),
        };
        let side = Side {
            url: track.image_url.clone().unwrap_or_default(),
            ..Side::default()
        };
        (by.cloned().unwrap_or_default(), side)
    }

    /// The picture and a line on the left side. Returns the room of the card beside it.
    pub(super) fn draw_choice_panel(
        &mut self,
        pen: &Pen<'_>,
        side: &Side,
        below: &str,
        now_ms: u64,
    ) -> Rect {
        let panel = panel_of(&pen.g);
        self.draw_art(pen, side, below, panel, now_ms);
        let left = panel.right() + PANEL_GAP;
        let right = rows::right(&pen.g);
        area(left, LIST_TOP, right - left, pen.g.height - LIST_TOP)
    }

    pub(super) fn draw_choice(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        choice: Choice,
        now_ms: u64,
    ) {
        self.draw_page_bar(pen, Some(choice.title()), a, now_ms);
        if choice == Choice::Sound {
            return self.draw_sound(pen, a, now_ms);
        }
        let (mut below, mut side) = self.song_card();
        if choice == Choice::Sort
            && let Some(page) = self.sorted_page()
        {
            side = page_side(&page);
            below = page.title.clone();
        }
        let card = self.draw_choice_panel(pen, &side, &below, now_ms);
        match choice {
            Choice::Speed => {
                let now = self.song().and_then(|t| t.speed_pct);
                let choices = SPEEDS.map(|speed| (speed_word(speed), now == Some(speed)));
                if let Some(i) = draw_choices(pen, card, &choices) {
                    a.push(send(MusicCommand::SetSpeed { percent: SPEEDS[i] }));
                }
            }
            Choice::Sleep => self.draw_sleep(pen, a, card, now_ms),
            Choice::Devices => self.draw_devices(pen, l, a, card, now_ms),
            Choice::Sort => self.draw_sorts(pen, card),
            Choice::Sound => {}
        }
    }

    fn draw_sleep(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>, card: Rect, now_ms: u64) {
        let episode = self.song().is_some_and(NowPlaying::is_episode);
        let after = SleepTimer::CHOICES.map(|minutes| Some(SleepTimer::After { minutes }));
        let end = Some(SleepTimer::EndOfItem);
        let all: Vec<_> = [None].into_iter().chain(after).chain([end]).collect();
        let chosen = self.state.sleep.chosen(now_ms);
        let word = |timer: &Option<SleepTimer>| match timer {
            None => "Off".to_owned(),
            Some(SleepTimer::After { minutes: 60 }) => "1 hour".to_owned(),
            Some(SleepTimer::After { minutes }) => format!("{minutes} minutes"),
            Some(SleepTimer::EndOfItem) if episode => "End of the episode".to_owned(),
            Some(SleepTimer::EndOfItem) => "End of the song".to_owned(),
        };
        let choices: Vec<_> = all.iter().map(|t| (word(t), chosen == Some(*t))).collect();
        if let Some(i) = draw_choices(pen, card, &choices) {
            a.push(send(MusicCommand::SetSleep { timer: all[i] }));
        }
    }

    /// The devices of the account, this one first where the daemon says so.
    fn draw_devices(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        card: Rect,
        now_ms: u64,
    ) {
        // The music may have moved: the list says where it is now.
        let there = self.song().and_then(|t| t.device.clone());
        if self.music.device_seen.as_ref() != Some(&there) {
            let first = self.music.device_seen.replace(there).is_none();
            if !first {
                self.ask_devices();
            }
        }
        let say = |words: &str, button| {
            rows::notice(pen, card.left(), card.top(), card.width(), words, button)
        };
        let Some(devices) = self.state.music_devices.shown(now_ms) else {
            if let Some(due) = self.state.devices_again.watch(pen.ui.ctx(), now_ms) {
                let again = self.state.devices_again.clone();
                let before = self.music.devices_asked.take();
                self.ask_devices();
                self.state.devices_again = again;
                // After a pause it says what is wrong until there is an answer.
                if due == Due::Pause && before.is_some() {
                    self.music.devices_asked = before;
                }
            }
            let since = self.music.devices_asked.as_ref().map_or(now_ms, |a| a.1);
            let again = match Wait::follow(pen.ui.ctx(), now_ms.saturating_sub(since)) {
                Wait::Nothing => false,
                Wait::Shapes => {
                    let row = |n| {
                        Row::of(card, settings::ROW, n, 3)
                            .rect
                            .shrink2(vec2(0.0, 6.0))
                    };
                    rows::shapes(pen, (0..3).map(row), settings::GROUP_RADIUS);
                    false
                }
                Wait::Words => say("Looking for your devices.", None),
                Wait::Button => say(SLOW, Some("Try again")),
            };
            if again {
                self.ask_devices();
            }
            return;
        };
        if devices.is_empty() {
            if say("No device was found.", Some("Look again")) {
                self.ask_devices();
            }
            return;
        }
        let most = settings::ROW * devices.len() as f32 + EDGE * 2.0 - card.height();
        // Without arrows it runs on to the margin.
        let card = match most > 0.5 {
            true => card.with_max_x(pen.g.width - lists::ARROW_HIT - EDGE),
            false => card,
        };
        let reach = self.move_songs(pen, l, card, most);
        let y = card.top() - self.music.scroll().map_or(0.0, |s| s.y);
        let ink = &pen.clipped(reach.clip);
        let playing = self.song().is_some_and(|t| t.playing);
        let whole = settings::ROW * devices.len() as f32;
        let ground = rows::card(ink, card.left(), y, card.width(), whole);
        for (i, device) in devices.iter().enumerate() {
            let row = Row::of(ground, settings::ROW, i, devices.len());
            let row = Row {
                reach: reach.of(row.rect),
                ..row
            };
            let line = Line {
                icon: Some(match device.here {
                    true => IconKind::Car,
                    false => device_icon(device.kind),
                }),
                label: if device.here { THIS_CAR } else { &device.name },
                below: match (device.active && playing, device.here) {
                    (true, true) => Some("Playing here"),
                    (true, false) => Some("Playing there"),
                    _ => None,
                },
                end: End::Holds(device.active, ""),
            };
            if line.draw(ink, row, ("device", i)) {
                a.push(send(if device.here {
                    MusicCommand::TakeOver
                } else {
                    MusicCommand::PlayOn {
                        device: device.id.clone(),
                    }
                }));
            }
        }
    }

    /// The page whose order is chosen here.
    fn sorted_page(&self) -> Option<Arc<MusicPage>> {
        let below = self.music.spots.iter().rev().nth(1)?;
        let Spot::Page(place) = below else {
            return None;
        };
        self.state.pages.any(&place.uri).cloned()
    }

    fn draw_sorts(&mut self, pen: &Pen<'_>, card: Rect) {
        let sorts = self.sorted_page().map(|page| page.sorts.clone());
        let mut sorts = sorts.unwrap_or_default();
        if !sorts.contains(&MusicSort::Own) {
            sorts.insert(0, MusicSort::Own);
        }
        let below = self.music.spots.iter().rev().nth(1);
        let now = match below {
            Some(Spot::Page(place)) => place.sort,
            _ => MusicSort::Own,
        };
        let choices: Vec<_> = sorts
            .iter()
            .map(|sort| (sort_word(*sort).to_owned(), *sort == now))
            .collect();
        let Some(i) = draw_choices(pen, card, &choices) else {
            return;
        };
        self.music.back();
        if let Some(Spot::Page(place)) = self.music.spots.last_mut()
            && place.sort != sorts[i]
        {
            place.sort = sorts[i];
            place.at = Scroll::default();
            self.ask_page_again(false);
        }
    }

    /// How the player sounds or will sound, as it was chosen.
    pub(super) fn shown_sound(&self, now_ms: u64) -> Option<SoundSettings> {
        let running = self.state.music.sound;
        let settings = self.state.settings.as_ref();
        let chosen = settings.and_then(|s| s.spotify_sound);
        self.state.sound.shown(chosen.or(running), now_ms)
    }

    /// How it sounds: the same on the page of the player and in the settings.
    pub(crate) fn draw_sound(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>, now_ms: u64) {
        let Some(sound) = self.shown_sound(now_ms) else {
            return;
        };
        let (left, wide) = (frame::LEFT, rows::right(&pen.g) - frame::LEFT);
        let align = Align2::LEFT_CENTER;
        pen.bold(left, 166.0, align, "Quality", CONTROL, pen.p.text, wide);
        let mut chosen = None;
        let count = SoundSettings::QUALITIES.len();
        let card = rows::card(pen, left, 206.0, wide, settings::ROW * count as f32);
        for (i, kbps) in SoundSettings::QUALITIES.into_iter().enumerate() {
            let value = format!("{kbps} kbit/s");
            let line = Line {
                icon: None,
                label: quality_word(kbps),
                below: None,
                end: End::Holds(kbps == sound.quality_kbps, &value),
            };
            let row = Row::of(card, settings::ROW, i, count);
            if line.draw(pen, row, ("quality", kbps)) {
                chosen = Some(("bitrate_kbps", serde_json::json!(kbps)));
            }
        }
        let running = self.state.music.sound;
        let similar = sound.similar_songs;
        // Not chosen here, and the account did not say it yet: then there is no switch.
        let similar = similar.or(running.and_then(|s| s.similar_songs));
        let top = card.bottom() + frame::GROUP_GAP;
        let switches = 1 + usize::from(similar.is_some());
        let mut group = Group::new(pen, top, switches);
        let same = Some(sound.same_loudness);
        for (name, on, key) in [
            ("Same loudness for all songs", same, "same_loudness"),
            ("Similar songs when a list ends", similar, "similar_songs"),
        ] {
            let Some(on) = on else { continue };
            if group.row(pen, name, None, preferences::End::Switch(on), true) {
                chosen = Some((key, serde_json::json!(!on)));
            }
        }
        if running.is_some_and(|running| running.quality_kbps != sound.quality_kbps) {
            let cy = top + settings::ROW * switches as f32 + NOTE_BELOW;
            let (x, ink) = (left + 30.0, pen.p.text_dim);
            let words = "The quality counts from the next song on";
            pen.text(x, cy, align, words, SMALL_TEXT, ink, wide - 60.0);
        }
        if let Some((key, value)) = chosen {
            a.push(preferences::set(&format!("apps.spotify.{key}"), value));
        }
    }
}

/// Rows with one word each. Returns the one that was tapped.
fn draw_choices(pen: &Pen<'_>, card: Rect, choices: &[(String, bool)]) -> Option<usize> {
    let high = settings::ROW * choices.len() as f32;
    rows::card(pen, card.left(), card.top(), card.width(), high);
    let mut tapped = None;
    for (i, (label, on)) in choices.iter().enumerate() {
        let line = Line {
            icon: None,
            label,
            below: None,
            end: End::Holds(*on, ""),
        };
        let row = Row::of(card, settings::ROW, i, choices.len());
        if line.draw(pen, row, ("choice", i)) {
            tapped = Some(i);
        }
    }
    tapped
}
