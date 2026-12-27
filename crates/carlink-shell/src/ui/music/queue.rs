//! Up next: the songs that were queued by hand, which can be moved and taken out, and what
//! the list and the similar songs bring after them.

use super::*;

/// Of the first heading: down to its middle, and to the rows below it. "Clear" keeps its
/// distance to the small player above it.
const FIRST: [f32; 2] = [56.0, 116.0];
/// The same for a heading below other rows.
const LATER: [f32; 2] = [60.0, 110.0];
/// "Clear".
const CLEAR_WIDE: f32 = 190.0;
/// A dragged row this close to an end of the list moves the list.
const NEAR_END: f32 = 70.0;
/// By this much in a picture.
const PUSH: f32 = 14.0;

/// A song under the finger that moves it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Drag {
    uid: String,
    /// From the top of the row down to the finger.
    held: f32,
}

/// Where a row at `place` pixels below the first one lands among `count`.
fn landing(place: f32, count: usize) -> usize {
    ((place / ROW).round().max(0.0) as usize).min(count.saturating_sub(1))
}

impl ShellApp {
    /// The left side: the song of now, and the way to its list.
    pub(super) fn draw_queue_panel(
        &mut self,
        pen: &Pen<'_>,
        a: &mut Vec<UiAction>,
        page: Option<&MusicPage>,
        now_ms: u64,
    ) {
        let panel = panel_of(&pen.g);
        let track = self.song().cloned();
        let named = |text: &Option<String>| text.clone().filter(|t| !t.trim().is_empty());
        let list = track.as_ref().and_then(|t| named(&t.context_title));
        let list = list.or_else(|| page.and_then(|page| named(&page.subtitle)));
        let (_, side) = self.song_card();
        self.draw_art(pen, &side, &list.unwrap_or_default(), panel, now_ms);
        let Some(track) = track else { return };
        let top = panel.bottom() + BUTTON_BELOW;
        let open = match (&track.context_uri, &track.album_uri) {
            (Some(uri), _) => Some(("Open list", uri)),
            (None, Some(uri)) => Some(("Open album", uri)),
            _ => None,
        };
        if let Some((word, uri)) = open {
            let r = area(panel.left(), top, panel.width(), MAIN_TOUCH);
            if pen.button(r, word, Some(IconKind::Queue), Look::Primary, true) {
                self.open_music_page(uri);
            }
        }
        let can = self.state.music.can.radio && !track.is_episode();
        if let Some(uri) = track.uri.clone().filter(|_| can) {
            let signs = [Sign {
                icon: IconKind::Radio,
                word: "Song radio",
                short: "Radio",
                go: Go::Radio(uri, format!("{} radio", track.title)),
            }];
            self.draw_panel_signs(pen, a, panel, &signs, &track.title, now_ms);
        }
    }

    /// The songs that come.
    pub(super) fn draw_queue(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        page: &MusicPage,
        list: Rect,
        now_ms: u64,
    ) {
        let sections: Vec<&MusicSection> = page
            .sections
            .iter()
            .filter(|section| !section.items.is_empty())
            .collect();
        // Where the middle of each heading and its first row are, from the top.
        let mut places = Vec::with_capacity(sections.len());
        let mut y = 0.0;
        for (i, section) in sections.iter().enumerate() {
            let [middle, rows] = if i == 0 { FIRST } else { LATER };
            places.push((y + middle, y + rows));
            y += rows + ROW * section.items.len() as f32;
        }
        let most = y + EDGE * 2.0 - list.height();
        let reach = self.move_songs(pen, l, list, most);
        let shift = self.music.scroll().map_or(0.0, |s| s.y);
        let ink = &pen.clipped(reach.clip);
        let edits = self.state.music.can.edit_queue;
        let playing = song_of(self);
        for (i, section) in sections.iter().enumerate() {
            let cy = list.top() + places[i].0 - shift;
            let top = list.top() + places[i].1 - shift;
            let queue = section.origin == Some(MusicOrigin::Queue);
            if cy + HEADING_H > reach.clip.top() {
                let clear = queue && edits;
                let room = list.width() - if clear { CLEAR_WIDE + 24.0 } else { 0.0 };
                let (left, title) = (Align2::LEFT_CENTER, &section.title);
                ink.bold(list.left(), cy, left, title, CONTROL, ink.p.text, room);
                let r = area(
                    list.right() - CLEAR_WIDE,
                    cy - MIN_TOUCH / 2.0,
                    CLEAR_WIDE,
                    MIN_TOUCH,
                );
                let salt = ("heading-clear", 0);
                if clear && pill(ink, r, (None, "Clear"), false, reach.of(r), salt) {
                    a.push(send(MusicCommand::ClearQueue));
                    let songs = section.items.iter().map(|item| item.uri.clone());
                    self.state.queue_cleared(songs.collect(), now_ms);
                }
            }
            let (count, high) = (section.items.len(), ROW * section.items.len() as f32);
            let card = rows::card(ink, list.left(), top, list.width(), high);
            // The row under the finger stands where the finger is; the others make room.
            let dragged = self.drag_place(pen, section, top, list).filter(|_| queue);
            let order = (0..count).filter(|n| dragged.is_none_or(|(from, _)| *n != from));
            let order: Vec<usize> = order.chain(dragged.map(|(from, _)| from)).collect();
            for n in order {
                let item = &section.items[n];
                let mut row = Row::of(card, ROW, n, count);
                if let Some((from, place)) = dragged {
                    let to = landing(place, count);
                    let at = if n == from {
                        place
                    } else {
                        // Its place among the others, and with the gap for the one that moves.
                        let slot = n - usize::from(n > from);
                        ROW * (slot + usize::from(slot >= to)) as f32
                    };
                    let r = area(card.left(), top + at, card.width(), ROW);
                    (row.rect, row.reach) = (r, Some(r));
                    if n == from {
                        ink.fill(r, lists::TILE_RADIUS, ink.p.surface_hi);
                    }
                }
                let (r, clip) = (row.rect, reach.clip);
                if r.bottom() < clip.top() || r.top() > clip.bottom() {
                    continue;
                }
                let edits = queue && edits && item.uid.is_some();
                let signs: &[_] = match (edits, count) {
                    (true, 1) => &[None, Some(IconKind::Close)],
                    (true, _) => &[Some(IconKind::Close), Some(IconKind::Grip)],
                    _ if self.has_menu(item, None) => &[Some(IconKind::More)],
                    _ => &[],
                };
                let look = RowLook {
                    lead: Lead::Cover,
                    signs,
                    on: playing.as_deref() == Some(&item.uri) && item.uid.is_none(),
                    timed: !queue,
                };
                let touched = self.song_row(ink, item, &look, row, (i, n), (&reach, now_ms));
                self.queue_touched(pen, a, (section, top), item, touched, now_ms);
            }
        }
        // Where the finger let go counts, whether or not the row of the song is in sight.
        let is_queue = |section: &&MusicSection| section.origin == Some(MusicOrigin::Queue);
        let released = pen.ui.input(|i| i.pointer.primary_released());
        if released
            && let Some(drag) = self.music.drag.take()
            && let Some(i) = sections.iter().position(is_queue)
            && let Some(finger) = pen.ui.input(|i| i.pointer.interact_pos())
        {
            let finger = pen.g.back(Rect::from_min_max(finger, finger)).top();
            let place = finger - drag.held - (list.top() + places[i].1 - shift);
            self.drop_song(a, &sections[i].items, &drag.uid, place);
        }
        self.draw_end(pen, list, most);
    }

    fn queue_touched(
        &mut self,
        pen: &Pen<'_>,
        a: &mut Vec<UiAction>,
        (section, top): (&MusicSection, f32),
        item: &MusicItem,
        touched: Touched,
        now_ms: u64,
    ) {
        let uid = item.uid.clone();
        if let (Some(grip), Some(uid)) = (touched.grip, &uid) {
            let finger = grip.interact_pointer_pos();
            let finger = finger.map(|at| pen.g.back(Rect::from_min_max(at, at)).top());
            // One finger moves one song: when the rows change below it, it takes no other.
            let free = self.music.drag.is_none() && grip.is_pointer_button_down_on();
            if let Some(finger) = finger.filter(|_| free) {
                let place = section.items.iter().position(|i| i.uid == item.uid);
                let row = top + ROW * place.unwrap_or(0) as f32;
                self.music.drag = Some(Drag {
                    uid: uid.clone(),
                    held: finger - row,
                });
                return;
            }
        }
        match (touched.sign, uid) {
            (Some(IconKind::Close), Some(uid)) => {
                a.push(send(MusicCommand::RemoveQueued { uid }));
            }
            (Some(_), _) => self.open_song_menu(item, None),
            (None, uid) if touched.row && self.may_play(item, now_ms) => {
                let uri = item.uri.clone();
                a.push(send(MusicCommand::SkipTo { uri, uid }));
                self.show_song(item, now_ms);
            }
            _ => {}
        }
    }

    /// Puts a song before the one that now stands where it was let go.
    fn drop_song(&mut self, a: &mut Vec<UiAction>, items: &[MusicItem], uid: &str, place: f32) {
        let is = |item: &MusicItem| item.uid.as_deref() == Some(uid);
        let Some(from) = items.iter().position(is) else {
            return;
        };
        let to = landing(place, items.len());
        if to == from {
            return;
        }
        let mut others = items.iter().filter(|item| !is(item));
        let before = others.nth(to).and_then(|item| item.uid.clone());
        let uid = uid.to_owned();
        a.push(send(MusicCommand::MoveQueued { uid, before }));
    }

    /// The row that is dragged and how far below the first one it stands. Near an end of
    /// the list the list moves, down only as far as the songs go that can be moved.
    fn drag_place(
        &mut self,
        pen: &Pen<'_>,
        section: &MusicSection,
        top: f32,
        list: Rect,
    ) -> Option<(usize, f32)> {
        let drag = self.music.drag.as_ref()?;
        let is = |item: &MusicItem| item.uid.as_deref() == Some(drag.uid.as_str());
        let from = section.items.iter().position(is)?;
        let finger = pen.ui.input(|i| i.pointer.latest_pos())?;
        let finger = pen.g.back(Rect::from_min_max(finger, finger)).top();
        let place = finger - drag.held - top;
        let push = match finger {
            y if y < list.top() + NEAR_END => -PUSH,
            y if y > list.bottom() - NEAR_END => {
                let below = top + ROW * section.items.len() as f32 - list.bottom();
                below.clamp(0.0, PUSH)
            }
            _ => 0.0,
        };
        if push != 0.0 {
            if let Some(scroll) = self.music.scroll() {
                scroll.y = (scroll.y + push).max(0.0);
            }
            pen.ui.ctx().request_repaint();
        }
        let end = ROW * section.items.len().saturating_sub(1) as f32;
        Some((from, place.clamp(0.0, end)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_lands_on_the_nearest_place() {
        for (place, to) in [(-40.0, 0), (0.0, 0), (54.0, 0), (56.0, 1), (900.0, 3)] {
            assert_eq!(landing(place, 4), to, "{place}");
        }
        assert_eq!(landing(0.0, 0), 0);
    }
}
