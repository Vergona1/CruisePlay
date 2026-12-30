//! The search: a field with the keyboard and the last searches, then the results.

use super::*;

/// How many of the last searches are shown, and the room between them.
const SEARCHES: usize = 4;
const SEARCH_GAP: f32 = 16.0;

impl ShellApp {
    /// The search: a field with the keyboard, then the results on the whole screen.
    pub(super) fn draw_music_search(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        typing: bool,
        now_ms: u64,
    ) {
        let (p, s) = (&pen.p, pen.g.sizes);
        self.draw_page_bar(pen, None, a, now_ms);
        let wide = rows::right(&pen.g) - frame::LEFT;
        let field = area(frame::LEFT, frame::TOP, wide, FIELD_HEIGHT);
        let mut input = pen.g.rect(field);
        let query = self.music_query.clone();
        self.draw_mic(pen.ui, l, p, &mut input, Target::Music, &query, now_ms);
        let hint = "Songs, artists, your playlists";
        let (shown, size) = (&self.music_query, pen.g.text(CONTROL));
        widgets::text_field(&pen.painter, input, shown, hint, p, size, typing);
        if !typing && pen.hit(pen.g.back(input), "music-field").clicked() {
            self.set_typing(true);
        }

        let keyboard = l.search(rows::content(l)).keyboard;
        let bottom = if typing {
            pen.g.back(keyboard).top() - EDGE
        } else {
            pen.g.height
        };
        let top = field.bottom() + 24.0;
        let right = s.tile_x[1] + s.tile_width;
        let list = area(frame::LEFT, top, right - frame::LEFT, bottom - top);
        let results = self.state.music_results.clone();
        if !typing && !results.is_empty() {
            let page = results_page(results);
            self.draw_sections(pen, l, a, &Sheet::plain(&page, list), now_ms);
        } else if !typing {
            self.draw_no_results(pen, a, list, now_ms);
        }
        if !typing {
            return;
        }
        if self.music_query.is_empty() {
            self.draw_searches(pen, a, list);
        }

        let mut text = self.music_query.clone();
        self.keyboard.confirm = "Search";
        let out = widgets::gated_keyboard(
            pen.ui,
            keyboard,
            &letters(l),
            p,
            self.state.gates.keyboard_allowed,
            &mut self.keyboard,
            &mut self.repeat,
            &mut text,
            now_ms,
        );
        if out.edited {
            self.music_query = text;
        }
        if out.submit && !self.music_query.trim().is_empty() {
            self.search_music(a);
            self.set_typing(false);
        }
    }

    /// The last searches, while nothing is typed.
    fn draw_searches(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>, room: Rect) {
        let wide = (rows::right(&pen.g) - frame::LEFT - SEARCH_GAP) / 2.0;
        let items: Vec<String> = self.state.music_searches.items.clone();
        for (n, words) in items.iter().take(SEARCHES).enumerate() {
            let left = frame::LEFT + (wide + SEARCH_GAP) * (n % 2) as f32;
            let top = room.top() + (MIN_TOUCH + SEARCH_GAP) * (n / 2) as f32;
            let r = area(left, top, wide, MIN_TOUCH);
            if r.bottom() > room.bottom() + 1.0 {
                return;
            }
            let (p, cy, radius) = (&pen.p, r.center().y, lists::TILE_RADIUS);
            pen.fill(r, radius, p.raised);
            let line = r.with_max_x(r.right() - MIN_TOUCH);
            let forget = r.with_min_x(line.right());
            let tapped = pen.hit(line, ("search-again", n));
            pen.press(line, radius, &tapped);
            let gone = pen.hit(forget, ("search-forget", n));
            pen.press_sign(forget.center().x, cy, &gone);
            pen.icon(IconKind::Clock, left + 46.0, cy, 42.0, p.text_dim);
            let (x, align) = (left + 84.0, Align2::LEFT_CENTER);
            pen.text(x, cy, align, words, CONTROL, p.text, line.right() - x - 8.0);
            pen.icon(IconKind::Close, forget.center().x, cy, 36.0, p.text_dim);
            if tapped.clicked() {
                self.music_query.clone_from(words);
                self.search_music(a);
                self.set_typing(false);
            } else if gone.clicked() {
                let query = Some(words.clone());
                a.push(send(MusicCommand::ForgetSearch { query }));
            }
        }
    }

    fn search_music(&mut self, a: &mut Vec<UiAction>) {
        let request_id = self.request_id();
        let query = self.music_query.trim().to_owned();
        self.state.music_results.clear();
        self.state.search_again = Again::default();
        a.push(send(MusicCommand::Search { request_id, query }));
    }

    /// Searches once more by itself when the last search did not get through.
    fn search_again(&mut self, ctx: &egui::Context, now_ms: u64) {
        if !self.state.ready() {
            return;
        }
        let Some(due) = self.state.search_again.watch(ctx, now_ms) else {
            return;
        };
        let request_id = self.request_id();
        let query = self.music_query.trim().to_owned();
        let command = MusicCommand::Search { request_id, query };
        self.send(ShellCommand::Music(command));
        // After a pause it says what is wrong until there is an answer.
        self.state.music_failed = due == Due::Pause;
    }

    /// The search while its answer is on its way, or without any result.
    fn draw_no_results(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>, list: Rect, now_ms: u64) {
        let (left, top, width) = (list.left(), list.top(), list.width());
        let ctx = pen.ui.ctx();
        self.search_again(ctx, now_ms);
        let asked = self.state.expected.music;
        let since = rows::asked_ms(ctx, "music", asked, now_ms);
        if self.state.music_failed {
            let words = "Spotify could not search just now.";
            if rows::notice(pen, left, top, width, words, Some("Try again")) {
                self.search_music(a);
            }
            return;
        }
        if asked.is_none() {
            let (none, again) = ("Nothing found. Try other words.", Some("Search again"));
            if rows::notice(pen, left, top, width, none, again) {
                self.set_typing(true);
            }
            return;
        }
        match Wait::follow(ctx, now_ms.saturating_sub(since)) {
            Wait::Nothing => {}
            Wait::Shapes => rows::row_shapes(pen, top),
            Wait::Words => {
                rows::notice(pen, left, top, width, "Searching…", None);
            }
            Wait::Button => {
                if rows::notice(pen, left, top, width, SLOW, Some("Try again")) {
                    self.search_music(a);
                }
            }
        }
    }

    pub(crate) fn show_music_results(&mut self) {
        self.set_typing(false);
    }

    fn set_typing(&mut self, on: bool) {
        self.repeat.release();
        self.music.lists.stop();
        if let Some(Spot::Search { typing, at }) = self.music.spots.last_mut() {
            *typing = on;
            *at = Scroll::default();
        }
    }
}

/// Search results as a page: the songs first, then a shelf for each other kind.
fn results_page(items: Vec<MusicItem>) -> MusicPage {
    let mut sections: Vec<MusicSection> = Vec::new();
    for (title, kinds) in [
        ("Artists", &[MusicKind::Artist][..]),
        ("Songs", &[MusicKind::Track, MusicKind::Episode]),
        ("Albums", &[MusicKind::Album]),
        ("Playlists", &[MusicKind::Playlist]),
        ("Podcasts", &[MusicKind::Show]),
    ] {
        let found: Vec<MusicItem> = items
            .iter()
            .filter(|i| kinds.contains(&i.kind))
            .cloned()
            .collect();
        if !found.is_empty() {
            sections.push(MusicSection {
                title: title.into(),
                items: found,
                ..MusicSection::default()
            });
        }
    }
    // The kind of the best match comes first.
    if let Some(best) = items.first() {
        sections.sort_by_key(|s| s.items.first().is_none_or(|i| i.uri != best.uri));
    }
    MusicPage {
        sections,
        ..MusicPage::default()
    }
}
