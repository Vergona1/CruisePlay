//! One song or episode of a list: its words, how long it is, and the signs at its end.

use super::*;

/// Width of a sign at the end of a row, which is also its target.
const SIGN: f32 = MAIN_TOUCH;
/// Between the time and the first sign.
const TIME_END: f32 = 8.0;
/// Room for a time.
const TIME_ROOM: f32 = 110.0;
/// A list of this width or more shows how long the songs are.
const TIMED: f32 = 800.0;

/// What stands before the words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Lead {
    Cover,
    Number(u32),
    /// Nothing: the picture beside the list is that of every row.
    Words,
}

/// How a row looks besides its item.
pub(super) struct RowLook<'s> {
    pub(super) lead: Lead,
    /// The signs at the end, from left to right. `None` leaves a place free.
    pub(super) signs: &'s [Option<IconKind>],
    /// It plays now.
    pub(super) on: bool,
    pub(super) timed: bool,
}

/// What a finger did to a row.
#[derive(Default)]
pub(super) struct Touched {
    pub(super) row: bool,
    pub(super) sign: Option<IconKind>,
    /// The sign to drag it by.
    pub(super) grip: Option<egui::Response>,
}

/// The name of a sign among the targets.
fn salt_of(icon: IconKind) -> &'static str {
    match icon {
        IconKind::Plus => "queue",
        IconKind::Close => "remove",
        IconKind::Grip => "grip",
        _ => "more",
    }
}

/// The second line of an episode: the day, and how much of it is left.
pub(super) fn episode_line(item: &MusicItem, unix_ms: u64) -> String {
    let day = item.released.as_deref();
    let day = day.and_then(|day| format::release_day(day, unix_ms));
    let long = match (item.duration_ms, item.heard_ms) {
        _ if item.finished => Some("Played".to_owned()),
        (Some(all), Some(heard)) if heard > 0 && heard < all => {
            Some(format!("{} left", format::minutes(all - heard)))
        }
        (Some(all), _) => Some(format::minutes(all)),
        _ => None,
    };
    let parts: Vec<String> = day.into_iter().chain(long).collect();
    if parts.is_empty() {
        return item.subtitle.clone().unwrap_or_default();
    }
    parts.join(" · ")
}

impl ShellApp {
    /// Draws a song and tells what the finger did.
    pub(super) fn song_row(
        &mut self,
        ink: &Pen<'_>,
        item: &MusicItem,
        look: &RowLook<'_>,
        row: Row,
        salt: (usize, usize),
        (reach, now_ms): (&Reach, u64),
    ) -> Touched {
        let (p, r) = (&ink.p, row.rect);
        let first = r.right() - SIGN * look.signs.len() as f32;
        let line = Rect::from_min_max(r.min, pos2(first, r.bottom()));
        let mut touched = Touched::default();
        if let Some(response) = reach.of(line).map(|seen| ink.hit(seen, ("song", salt))) {
            row.press(ink, line, &response);
            touched.row = response.clicked();
        }
        let cy = r.center().y;
        let faint = |colour: Color32| match item.gone {
            true => colour.gamma_multiply(IDLE),
            false => colour,
        };
        let mut x = match look.lead {
            Lead::Words => r.left() + 30.0,
            Lead::Number(number) => {
                let (cx, middle) = (r.left() + 34.0, Align2::CENTER_CENTER);
                let number = number.to_string();
                ink.text(cx, cy, middle, &number, SMALL_TEXT, p.text_dim, 66.0);
                r.left() + 84.0
            }
            Lead::Cover => {
                let side = lists::TILE_COVER;
                let art = area(r.left() + 12.0, cy - side / 2.0, side, side);
                let url = item.image_url.clone().unwrap_or_default();
                let cover = self.covers.get(&url, now_ms);
                let radius = playing::COVER_RADIUS;
                paint_cover(ink, cover.as_ref(), item.kind, &item.uri, art, radius);
                art.right() + 24.0
            }
        };
        if !row.first {
            let from = match look.lead {
                Lead::Cover => x,
                _ => r.left() + 28.0,
            };
            divide(ink, from, r.right(), r.top());
        }
        for (i, icon) in look.signs.iter().enumerate() {
            let Some(icon) = *icon else { continue };
            let place = area(first + SIGN * i as f32, r.top(), SIGN, r.height());
            let c = place.center();
            let quiet = icon != IconKind::Close;
            let colour = if quiet { p.text_dim } else { p.text };
            if let Some(response) = reach.of(place) {
                let response = ink.hit(response, (salt_of(icon), salt));
                row.press(ink, place, &response);
                if icon == IconKind::Grip {
                    touched.grip = Some(response);
                } else if response.clicked() {
                    touched.sign = Some(icon);
                }
            }
            ink.icon(icon, c.x, c.y, 46.0, colour);
        }
        let mut end = first;
        let episode = item.kind == MusicKind::Episode;
        if look.timed
            && !episode
            && r.width() >= TIMED
            && let Some(ms) = item.duration_ms
        {
            let (time, align) = (format::duration_ms(ms), Align2::RIGHT_CENTER);
            let at = end - TIME_END;
            ink.text(at, cy, align, &time, SMALL_TEXT, p.text_dim, TIME_ROOM);
            end -= TIME_ROOM.max(ink.width(&time, SMALL_TEXT) + TIME_END);
        }
        let mut room = end - x - 16.0;
        let left = Align2::LEFT_CENTER;
        let colour = faint(if look.on { p.accent } else { p.text });
        let below = match episode {
            true => episode_line(item, crate::app::unix_ms()),
            false => item.subtitle.clone().unwrap_or_default(),
        };
        if below.is_empty() && !item.explicit {
            ink.text(x, cy, left, &item.title, CONTROL, colour, room);
            return touched;
        }
        let (above, under) = (cy - 23.0, cy + 25.0);
        ink.text(x, above, left, &item.title, CONTROL, colour, room);
        if episode
            && !item.finished
            && let (Some(all), Some(heard)) = (item.duration_ms, item.heard_ms)
            && heard > 0
            && all > 0
        {
            let bar = area(x, r.top() + 100.0, end - x - 24.0, 6.0);
            let share = (heard as f32 / all as f32).clamp(0.0, 1.0);
            ink.fill(bar, 3.0, p.surface_hi);
            let done = area(bar.left(), bar.top(), (bar.width() * share).max(6.0), 6.0);
            ink.fill(done, 3.0, p.accent);
        }
        let sign = match (item.explicit, item.finished) {
            (true, _) => Some((IconKind::Explicit, 20.0, 43.6, 52.0, faint(p.text_dim))),
            (_, true) => Some((IconKind::Check, 16.0, 36.0, 44.0, p.accent)),
            _ => None,
        };
        if let Some((icon, cx, side, wide, colour)) = sign {
            ink.icon(icon, x + cx, under, side, colour);
            x += wide;
            room -= wide;
        }
        let quiet = faint(p.text_dim);
        ink.text(x, under, left, &below, SMALL_TEXT, quiet, room);
        touched
    }

    /// The menu of a song has more in it than the plus beside it.
    pub(super) fn has_menu(&self, item: &MusicItem, list: Option<&str>) -> bool {
        let entries = self.menu_entries(
            &Subject::Song {
                item: Box::new(item.clone()),
                list: list.map(str::to_owned),
            },
            0,
        );
        entries.iter().any(|entry| entry.icon != IconKind::Plus)
    }

    /// The first tap on a song that is not offered any more says so; a second one tries it.
    /// `true` when it shall play.
    pub(super) fn may_play(&mut self, item: &MusicItem, now_ms: u64) -> bool {
        if !item.gone || self.music.tried.as_ref() == Some(&item.uri) {
            self.music.tried = None;
            return true;
        }
        self.music.tried = Some(item.uri.clone());
        let words = "Spotify does not offer this song any more";
        self.state
            .push_toast(ToastLevel::Info, words.to_owned(), now_ms);
        false
    }

    /// Opens the menu of a song.
    pub(super) fn open_song_menu(&mut self, item: &MusicItem, list: Option<String>) {
        self.music.push(Spot::Menu(Subject::Song {
            item: Box::new(item.clone()),
            list,
        }));
    }
}
