//! The player: what plays now, its buttons, and what was asked to play and does not yet.

use super::*;

/// From the centre of the button of what comes next to that of the menu.
const MORE_LEFT: f32 = 131.0;
/// The pill of the sleep timer: its left edge, and its least width.
const SLEEP_LEFT: f32 = 299.0;
const SLEEP_WIDE: f32 = 208.0;
/// From one control of the lower row to the next.
const LOWER_STEP: f32 = 190.0;
/// "Play here", for music that plays on another device.
const HERE_WIDE: f32 = 380.0;
/// Seconds of a step in an episode.
const STEP_S: f64 = 15.0;
/// From the album to the line about the source.
const SOURCE_BELOW: f32 = 42.0;

impl ShellApp {
    /// The face of the song: the one before, the one now, and how much of it.
    pub(super) fn song_face(&mut self) -> (Face, Face, f32) {
        let now_ms = self.motion.now();
        let song = self.song();
        let phone = song.is_some_and(|t| t.source == MediaSource::Phone);
        let url = song.and_then(|t| t.image_url.clone()).unwrap_or_default();
        let sign = if phone {
            IconKind::Smartphone
        } else {
            IconKind::Music
        };
        if self.music.wanted.0 != url {
            self.music.wanted = (url.clone(), now_ms);
        }
        let shown = self.music.face.shown();
        let kept = shown.map_or(PLAYER.background, |face| face.ground);
        let mut next = match self.covers.get(&url, now_ms) {
            Some(cover) => Face {
                picture: Picture::Cover(cover.sharp),
                ground: cover.ground,
            },
            None if self.covers.waiting(&url) => {
                let waited = now_ms.saturating_sub(self.music.wanted.1);
                match shown {
                    Some(face) if waited < COVER_KEPT_MS => {
                        self.motion.wake_in(COVER_KEPT_MS - waited);
                        face.clone()
                    }
                    _ => Face {
                        picture: Picture::Sign(sign),
                        ground: kept,
                    },
                }
            }
            None => Face {
                picture: Picture::Sign(sign),
                ground: PLAYER.background,
            },
        };
        if self.music.starting.is_some() {
            // The place of the cover is grey then.
            next.picture = Picture::Sign(sign);
        }
        let face = &mut self.music.face;
        face.show(next, motion::COVER_MS, &mut self.motion)
    }

    /// What plays now, laid out as in CarPlay: the cover on the right, the words,
    /// the buttons and the progress beside it.
    pub(super) fn draw_player(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>, now_ms: u64) {
        let s = pen.g.sizes;
        if pen.back_circle() && !self.music.back() {
            self.open_music_page(MusicPage::HOME);
        }
        let track = self.song().cloned();
        if let Some(starting) = self.music.starting.clone() {
            let (title, since) = (&starting.title, starting.since_ms);
            return self.draw_starting(pen, track.as_ref(), title, since, a, now_ms);
        }
        let Some(track) = track else {
            // Only the way to some music: the rest would do nothing.
            let cx = (frame::LEFT + rows::right(&pen.g)) / 2.0;
            let cy = pen.g.height / 2.0 - 80.0;
            let middle = Align2::CENTER_CENTER;
            pen.bold(
                cx,
                cy,
                middle,
                "Nothing is playing",
                HERO,
                pen.p.text,
                900.0,
            );
            let r = around(cx, cy + 130.0, 380.0, MAIN_TOUCH);
            if pen.button(r, "Choose music", None, Look::Primary, true) {
                self.open_music_page(MusicPage::HOME);
            }
            return;
        };
        // The phone offers fewer buttons, and no pictures.
        let phone = track.source == MediaSource::Phone;
        let (before, now, share) = self.song_face();
        if share < 1.0 {
            before.paint(pen, s.cover);
        }
        let mark = motion::mark(pen.ui);
        now.paint(pen, s.cover);
        motion::shift(pen.ui, mark, Vec2::ZERO, share);

        // The list it plays from stands for what comes next where that is not told, as for
        // another device; else
        // its album does.
        let list = track
            .context_uri
            .clone()
            .or_else(|| track.album_uri.clone());
        let here = track.device.is_none();
        let next = match self.state.music.can.up_next && here {
            true => Some(MusicPage::QUEUE.to_owned()),
            false => list,
        };
        let cx = pen.g.width - playing::QUEUE_ROUND_RIGHT;
        if let Some(uri) = next.filter(|_| !phone)
            && round(pen, cx, IconKind::Queue, 52.0, "queue-page")
        {
            self.open_music_page(&uri);
        }
        if !phone
            && !self.menu_entries(&Subject::Playing, now_ms).is_empty()
            && round(pen, cx - MORE_LEFT, IconKind::More, 56.0, "more-page")
        {
            self.music.push(Spot::Menu(Subject::Playing));
        }
        // The timer is for the player here.
        if !phone
            && here
            && let Some(left) = self.state.sleep.left(now_ms)
        {
            self.draw_sleep_pill(pen, &sleep_word(left, track.is_episode()));
        }

        self.draw_words(pen, &track);
        if !track.out_of_reach {
            draw_transport(pen, &track, a);
            self.draw_progress(pen, &track, phone, a);
        }
        if phone {
            return;
        }
        if track.device.is_some() {
            self.draw_play_here(pen, &track, a, now_ms);
        } else if track.is_episode() {
            self.draw_episode_row(pen, &track, a);
        } else {
            draw_lower_row(pen, &track, a);
        }
    }

    /// How long the music goes on. A tap opens the sleep timer.
    fn draw_sleep_pill(&mut self, pen: &Pen<'_>, words: &str) {
        let wide = 75.0 + pen.width_bold(words, SMALL_TEXT) + 24.0;
        let top = frame::TITLE_CY - MIN_TOUCH / 2.0;
        let r = area(SLEEP_LEFT, top, wide.max(SLEEP_WIDE), MIN_TOUCH);
        let (response, radius) = (pen.hit(r, "sleep-pill"), MIN_TOUCH / 2.0);
        pen.fill(r, radius, Color32::from_white_alpha(PILL_WHITE));
        pen.press(r, radius, &response);
        let (cy, left) = (frame::TITLE_CY, Align2::LEFT_CENTER);
        pen.icon(IconKind::Moon, r.left() + 43.0, cy, 42.0, pen.p.text);
        let (x, room) = (r.left() + 75.0, r.width() - 75.0);
        pen.bold(x, cy, left, words, SMALL_TEXT, pen.p.text, room);
        if response.clicked() {
            self.open_choice(Choice::Sleep);
        }
    }

    /// Music that plays on another device comes here with one tap.
    fn draw_play_here(
        &mut self,
        pen: &Pen<'_>,
        track: &NowPlaying,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        let s = pen.g.sizes;
        // In the small picture it ends above the lower edge.
        let high = (2.0 * (pen.g.height - 12.0 - s.lower_cy)).min(MAIN_TOUCH);
        // Without the buttons for that device it takes their place.
        let (cx, cy) = match track.out_of_reach {
            true => (s.transport_cx[1], s.transport_cy),
            false => (middle_of(&s.bar_x), s.lower_cy),
        };
        let r = around(cx, cy, HERE_WIDE, high);
        let (response, radius) = (pen.hit(r, "play-here"), high / 2.0);
        pen.fill(r, radius, pen.p.text);
        pen.press_on(r, radius, &response, pen.p.text);
        let ink = pen.p.background;
        pen.icon(IconKind::Car, r.center().x - 112.0, cy, 46.0, ink);
        let (x, left) = (r.center().x - 62.0, Align2::LEFT_CENTER);
        pen.bold(x, cy, left, "Play here", playing::ARTIST, ink, 220.0);
        if response.clicked() {
            a.push(send(MusicCommand::TakeOver));
            self.show_starting(&track.title, now_ms);
        }
    }

    /// Below an episode: the one before, how fast it plays, and the next one.
    fn draw_episode_row(&mut self, pen: &Pen<'_>, track: &NowPlaying, a: &mut Vec<UiAction>) {
        let s = pen.g.sizes;
        let speed = track.speed_pct.filter(|_| self.state.music.can.speed);
        let (cy, room) = (s.lower_cy, playing::LOWER.x);
        for (i, icon) in [IconKind::Rewind, IconKind::Speed, IconKind::Forward]
            .into_iter()
            .enumerate()
        {
            let cx = middle_of(&s.bar_x) + LOWER_STEP * (i as f32 - 1.0);
            let hit = around(cx, cy, playing::LOWER_PITCH, MIN_TOUCH);
            if icon != IconKind::Speed {
                let response = pen.hit(hit, ("lower", icon));
                paint_control(pen, cx, cy, room, icon, false, &response);
                if response.clicked() {
                    a.push(send(match icon {
                        IconKind::Rewind => MusicCommand::Previous,
                        _ => MusicCommand::Next,
                    }));
                }
                continue;
            }
            let Some(speed) = speed else { continue };
            let response = pen.hit(hit, ("lower", icon));
            let (r, radius) = (
                around(cx, cy, room, playing::LOWER.y),
                playing::LOWER.y / 2.0,
            );
            pen.fill(r, radius, Color32::from_white_alpha(PILL_WHITE));
            pen.press(r, radius, &response);
            let (words, centre) = (speed_word(speed), Align2::CENTER_CENTER);
            pen.bold(
                cx,
                cy,
                centre,
                &words,
                playing::ARTIST,
                pen.p.text,
                room - 8.0,
            );
            if response.clicked() {
                self.open_choice(Choice::Speed);
            }
        }
    }

    /// The player from the tap on something until it plays: its name at once. What
    /// is shown of a song and works on one waits for the new one.
    fn draw_starting(
        &mut self,
        pen: &Pen<'_>,
        before: Option<&NowPlaying>,
        title: &str,
        since: u64,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        let s = pen.g.sizes;
        let wait = Wait::follow(pen.ui.ctx(), now_ms.saturating_sub(since));
        let two = [s.long_text_cy[0], s.long_text_cy[1]];
        let long = rows::hero(pen, s.text_cx, s.text_cy[0], two, title, s.text_width);
        let cy = if long {
            s.long_text_cy[2]
        } else {
            s.text_cy[1]
        };
        // What plays until then can still be stopped.
        if let Some(track) = before.filter(|track| !track.out_of_reach) {
            draw_transport(pen, track, a);
        }
        let [left, right] = s.bar_x;
        let thick = playing::BAR_HEIGHT;
        let bar = area(left, s.bar_cy - thick / 2.0, right - left, thick);
        pen.fill(bar, thick / 2.0, Color32::from_white_alpha(70));
        if wait == Wait::Nothing {
            return;
        }
        rows::shapes(pen, [s.cover], playing::COVER_RADIUS);
        let (cx, middle) = (s.text_cx, Align2::CENTER_CENTER);
        if wait == Wait::Shapes {
            return rows::shapes(pen, [around(cx, cy, 260.0, 30.0)], 15.0);
        }
        let (size, ink) = (playing::ARTIST, pen.p.text_dim);
        pen.text(cx, cy, middle, "Starting…", size, ink, s.text_width);
        let r = area(cx - 190.0, cy + 26.0, 380.0, MIN_TOUCH);
        if wait == Wait::Button && pen.button(r, "Back to the list", None, Look::Ghost, true) {
            self.music.starting = None;
            if !self.music.back() {
                self.open_music_page(MusicPage::HOME);
            }
        }
    }

    /// Title, artist, album, and where the sound comes from.
    fn draw_words(&mut self, pen: &Pen<'_>, track: &NowPlaying) {
        let s = pen.g.sizes;
        let (cx, room) = (s.text_cx, s.text_width);
        let two = [s.long_text_cy[0], s.long_text_cy[1]];
        let long = rows::hero(pen, cx, s.text_cy[0], two, &track.title, room);
        let [artist_cy, album_cy] = if long {
            [s.long_text_cy[2], s.long_text_cy[3]]
        } else {
            [s.text_cy[1], s.text_cy[2]]
        };
        let named = |name: &Option<String>| name.clone().filter(|n| !n.trim().is_empty());
        // The two lines are close: each takes the taps on its side of the middle.
        let between = (artist_cy + album_cy) / 2.0;
        let above = area(cx - room / 2.0, between - MIN_TOUCH, room, MIN_TOUCH);
        // An episode is made by its podcast, and has the day it came out.
        let episode = track.is_episode();
        let (by, by_uri) = match episode {
            true if named(&track.album).is_some() => (named(&track.album), &track.album_uri),
            _ => (named(&track.artist), &track.artist_uri),
        };
        if let Some(name) = by {
            self.draw_link(pen, above, artist_cy, &name, by_uri.clone(), false);
        }
        let (middle, ink) = (Align2::CENTER_CENTER, pen.p.text_dim);
        let below = match episode {
            true => {
                let uri = track.uri.as_deref().unwrap_or_default();
                let known = self.state.pages.item(uri);
                let day = known.and_then(|item| item.released.as_deref());
                let day = day.and_then(|day| format::release_day(day, crate::app::unix_ms()));
                if let Some(day) = &day {
                    pen.text(cx, album_cy, middle, day, SMALL_TEXT, ink, room);
                }
                day.is_some()
            }
            false => match named(&track.album) {
                Some(name) => {
                    let r = area(cx - room / 2.0, between, room, MIN_TOUCH);
                    let uri = track.album_uri.clone();
                    self.draw_link(pen, r, album_cy, &name, uri, true);
                    true
                }
                None => false,
            },
        };
        let Some((name, words)) = comes_from(track, self.state.offline()) else {
            return;
        };
        let cy = album_cy + if below { SOURCE_BELOW } else { 0.0 };
        // Of a long name the end goes, not of what it says of the sound.
        let end = pen.width(&words, SMALL_TEXT);
        let (size, unit) = (pen.g.text(SMALL_TEXT), pen.g.px(1.0));
        let name = widgets::fit_text(&pen.painter, &name, size, (room - end) * unit);
        pen.text(
            cx,
            cy,
            middle,
            &(name + &words),
            SMALL_TEXT,
            ink,
            room + 2.0,
        );
    }

    /// A name in the middle of `r` that leads to its page. The album has a chevron
    /// behind it, and both together stand in the middle.
    fn draw_link(
        &mut self,
        pen: &Pen<'_>,
        r: Rect,
        cy: f32,
        name: &str,
        uri: Option<String>,
        album: bool,
    ) {
        let (size, ink) = if album {
            (playing::ALBUM, pen.p.text_dim)
        } else {
            (playing::ARTIST, pen.p.text)
        };
        let cx = r.center().x;
        let Some(uri) = uri else {
            return pen.text(cx, cy, Align2::CENTER_CENTER, name, size, ink, r.width());
        };
        let room = r.width() - CHEVRON * 2.0;
        let half = pen.width(name, size).min(room) / 2.0;
        let words = Rect::from_x_y_ranges(
            (cx - half - CHEVRON).max(r.left())..=(cx + half + CHEVRON).min(r.right()),
            r.y_range(),
        );
        let wide = (MIN_TOUCH - words.width()).max(0.0) / 2.0;
        let words = words.expand2(vec2(wide, 0.0));
        let response = pen.hit(words, ("link", r.top() as i32));
        pen.press(words, 20.0, &response);
        let cx = if album { cx - CHEVRON / 2.0 } else { cx };
        pen.text(cx, cy, Align2::CENTER_CENTER, name, size, ink, room);
        if album {
            pen.leads_on(cx + half + CHEVRON / 2.0 + 4.0, cy + 2.0, ink);
        }
        if response.clicked() {
            self.open_named_page(&uri, name);
        }
    }

    /// The bar with the times at its ends. A tap anywhere near it goes there.
    fn draw_progress(
        &mut self,
        pen: &Pen<'_>,
        track: &NowPlaying,
        phone: bool,
        a: &mut Vec<UiAction>,
    ) {
        let (p, s) = (&pen.p, pen.g.sizes);
        let duration = track.duration_ms.unwrap_or(0);
        let position = self
            .state
            .now_position_ms(crate::app::unix_ms())
            .unwrap_or(0)
            .min(duration);
        let [left, right] = bar_ends(pen, duration);
        let (width, thick) = (right - left, playing::BAR_HEIGHT);
        let bar = area(left, s.bar_cy - thick / 2.0, width, thick);
        pen.fill(bar, thick / 2.0, Color32::from_white_alpha(70));
        let near = area(
            left,
            s.bar_cy - playing::BAR_HIT_HEIGHT / 2.0,
            width,
            playing::BAR_HIT_HEIGHT,
        );
        let seek = pen.hit(near, "seek-bar");
        if duration == 0 {
            return;
        }
        // The finger on the bar, as a part of the song. Far above or below it, it has
        // left it.
        let finger = seek.interact_pointer_pos().filter(|_| !phone).map(|at| {
            let (bar, room) = (pen.g.rect(bar), pen.g.px(SEEK_ROOM));
            let share = ((at.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
            (share, (at.y - bar.center().y).abs() <= room)
        });
        let held = finger.filter(|(_, near)| *near && (seek.dragged() || seek.drag_stopped()));
        let position = match held {
            Some((share, _)) => (f64::from(share) * duration as f64) as u64,
            None => position,
        };
        let share = (position as f32 / duration as f32).clamp(0.0, 1.0);
        // The filled part is never shorter than its round ends.
        let done = (width * share).max(thick);
        pen.fill(area(left, bar.top(), done, thick), thick / 2.0, p.text);
        if !phone {
            let knob = if seek.is_pointer_button_down_on() {
                vec2(28.0, 54.0)
            } else {
                KNOB
            };
            let x = (left + width * share).clamp(left + knob.x / 2.0, right - knob.x / 2.0);
            pen.fill(around(x, s.bar_cy, knob.x, knob.y), knob.x / 2.0, p.text);
        }
        let gone = format::duration_ms(position);
        let rest = format!(
            "-{}",
            format::duration_ms(duration.saturating_sub(position))
        );
        for (x, align, time) in [
            (left - TIME_GAP, Align2::RIGHT_CENTER, gone),
            (right + TIME_GAP, Align2::LEFT_CENTER, rest),
        ] {
            pen.figures(x, s.bar_cy, align, &time, playing::TIME, p.text);
        }
        // One command, where the finger is lifted.
        if (seek.clicked() || seek.drag_stopped())
            && let Some((share, true)) = finger
        {
            let seconds = f64::from(share) * duration as f64 / 1000.0;
            a.push(send(MusicCommand::Seek {
                to: SeekTo::Absolute { seconds },
            }));
        }
    }
}

/// White over the ground of the player, for a pill that is no switch.
const PILL_WHITE: u8 = 36;

/// Previous, pause and next. In an episode one goes some seconds back and on.
fn draw_transport(pen: &Pen<'_>, track: &NowPlaying, a: &mut Vec<UiAction>) {
    let (s, ink) = (pen.g.sizes, pen.p.text);
    let hit = playing::TRANSPORT_HIT;
    let steps = track.is_episode();
    let step = |seconds| MusicCommand::Seek {
        to: SeekTo::Relative { seconds },
    };
    for (i, name) in ["previous", "play", "next"].into_iter().enumerate() {
        let (cx, cy) = (s.transport_cx[i], s.transport_cy);
        let response = pen.hit(around(cx, cy, hit.x, hit.y), name);
        pen.press_sign(cx, cy, &response);
        let command = match (i, steps) {
            (0, false) => {
                pen.icon(IconKind::Rewind, cx, cy, SKIP_SIDE, ink);
                MusicCommand::Previous
            }
            (0, true) => {
                pen.icon(IconKind::Back15, cx, cy, STEP_SIDE, ink);
                step(-STEP_S)
            }
            (1, _) => {
                paint_pause(pen, cx, cy, 1.0, track.playing, ink);
                play_or_pause(track)
            }
            (_, false) => {
                pen.icon(IconKind::Forward, cx, cy, SKIP_SIDE, ink);
                MusicCommand::Next
            }
            (_, true) => {
                pen.icon(IconKind::Forward15, cx, cy, STEP_SIDE, ink);
                step(STEP_S)
            }
        };
        if response.clicked() {
            a.push(send(command));
        }
    }
}

/// Edge of the signs for some seconds back and on.
const STEP_SIDE: f32 = 92.0;

/// The ends of the time bar. They move in where the times of something long need
/// more room.
fn bar_ends(pen: &Pen<'_>, duration: u64) -> [f32; 2] {
    let s = pen.g.sizes;
    let font = FontId::proportional(pen.g.text(playing::TIME));
    let width = |time: &str| {
        let wide = widgets::figures_width(&pen.painter, time, &font);
        wide / pen.g.px(1.0) + TIME_GAP
    };
    let time = format::duration_ms(duration);
    let end = if s.cover.y_range().contains(s.bar_cy) {
        s.cover.left() - frame::TILE_GAP
    } else {
        rows::right(&pen.g)
    };
    [
        s.bar_x[0].max(frame::LEFT + width(&time)),
        s.bar_x[1].min(end - width(&format!("-{time}"))),
    ]
}

/// The lower row stands in the middle of the bar above it.
fn middle_of([left, right]: &[f32; 2]) -> f32 {
    (left + right) / 2.0
}

/// Like, shuffle and repeat. Songs that only sound like the list have no order: a tap
/// then keeps the choice for the next list.
fn draw_lower_row(pen: &Pen<'_>, track: &NowPlaying, a: &mut Vec<UiAction>) {
    let s = pen.g.sizes;
    let shuffle = track.shuffle == Some(true);
    let repeat = track.repeat.unwrap_or_default();
    // A tap on a sign that is not known likes the song. Nothing is taken away then, and
    // one that is liked already stays as it is.
    let liked = track.liked == Some(true);
    let row = [
        (IconKind::Heart, liked),
        (IconKind::Shuffle, shuffle),
        (IconKind::Repeat, repeat != RepeatMode::Off),
    ];
    let idle = track.origin == Some(MusicOrigin::Similar);
    let first = middle_of(&s.bar_x) - LOWER_STEP;
    let (cy, room) = (s.lower_cy, playing::LOWER.x);
    for (i, (icon, on)) in row.into_iter().enumerate() {
        let cx = first + LOWER_STEP * i as f32;
        let hit = around(cx, cy, playing::LOWER_PITCH, MIN_TOUCH);
        let response = pen.hit(hit, ("lower", icon));
        if icon == IconKind::Heart {
            pen.press_sign(cx, cy, &response);
            let inks = (pen.p.text, pen.p.background);
            paint_liked(pen, cx, cy, 60.0, track.liked, inks);
        } else {
            let mark = motion::mark(pen.ui);
            if icon == IconKind::Repeat && repeat == RepeatMode::One {
                // The one song is told by a number, not by a sign too small to read. Both
                // together stand in the middle.
                let pill = around(cx, cy, room, playing::LOWER.y);
                pen.fill(pill, playing::LOWER.y / 2.0, pen.p.text);
                pen.press_on(pill, playing::LOWER.y / 2.0, &response, pen.p.text);
                let (ink, middle) = (pen.p.background, Align2::CENTER_CENTER);
                pen.icon(icon, cx - 14.0, cy, 52.0, ink);
                pen.bold(cx + 30.0, cy, middle, "1", BODY, ink, 40.0);
            } else {
                paint_control(pen, cx, cy, room, icon, on, &response);
            }
            if idle {
                motion::shift(pen.ui, mark, Vec2::ZERO, IDLE);
            }
        }
        if !response.clicked() {
            continue;
        }
        a.push(send(match icon {
            IconKind::Shuffle => MusicCommand::SetShuffle { on: !shuffle },
            IconKind::Heart => MusicCommand::SetLiked { liked: !liked },
            _ => MusicCommand::SetRepeat {
                mode: match repeat {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                },
            },
        }));
    }
}

/// How much is left of a control that does nothing now.
pub(super) const IDLE: f32 = 0.35;

/// Where the song comes from and who makes the sound, in plain words: a name that may be
/// cut, and the rest.
pub(super) fn comes_from(track: &NowPlaying, offline: bool) -> Option<(String, String)> {
    let whole = |words: &str| Some((String::new(), words.to_owned()));
    match (track.source, &track.device) {
        (MediaSource::Phone, _) => return whole("From your phone"),
        (MediaSource::Spotify, Some(device)) => {
            // It may pause there.
            let on = if track.playing { "Playing on" } else { "On" };
            return Some((format!("{on} {device}"), String::new()));
        }
        (MediaSource::Spotify, None) => {}
        _ => return None,
    }
    match track.origin {
        Some(MusicOrigin::Queue) => return whole("Your queue"),
        Some(MusicOrigin::Similar) => return whole("Similar songs"),
        _ => {}
    }
    let list = track.context_title.as_deref().unwrap_or_default().trim();
    // The album above says it already.
    let said = [&track.album, &track.artist];
    let said = said.iter().any(|name| name.as_deref() == Some(list));
    let end = if offline {
        ", loaded songs"
    } else {
        ", in the car"
    };
    if !list.is_empty() && !said {
        return Some((list.to_owned(), end.to_owned()));
    }
    whole(match offline {
        true => "Spotify in the car, loaded songs",
        false => "Spotify in the car",
    })
}
