//! The pages of lists: the bar above them, what a page is on the left, and its songs,
//! tiles and shelves.

use super::*;

/// Between the left side of a page and its list.
pub(super) const PANEL_GAP: f32 = 40.0;
/// From the cover down to the line below it, and to the button.
const LINE_BELOW: f32 = 35.0;
pub(super) const BUTTON_BELOW: f32 = 68.0;
/// From a line below the cover to a second one.
const SECOND_LINE: f32 = 40.0;
/// Room of the button that saves a page, beside the one that plays it.
const SAVE_ROOM: f32 = MAIN_TOUCH + frame::TILE_GAP;
/// Between two pills below it.
const PILL_GAP: f32 = 16.0;
/// The next part of a list is asked for this many rows before its end.
const AHEAD: f32 = 20.0;
/// Height of the fade at the lower end of one that goes on.
const FADE: f32 = 56.0;
/// Height of a line at the end of a list.
const FOOT: f32 = 104.0;

/// The left side of a page. Its height is that of the cover.
pub(super) fn panel_of(g: &Grid) -> Rect {
    let s = g.sizes;
    let list = s.tile_x[1] + s.tile_width - s.tile_x[0];
    let side = (list * 0.3).min(420.0);
    area(s.tile_x[0], LIST_TOP, side, side)
}

/// The picture of a page.
pub(super) fn page_side(page: &MusicPage) -> Side {
    Side {
        url: page.image_url.clone().unwrap_or_default(),
        kind: match kind_of(&page.uri) {
            Some(MusicKind::Artist) => MusicKind::Artist,
            _ => MusicKind::Album,
        },
        uri: page.uri.clone(),
    }
}

/// What of a list takes a tap: a target that is cut too short is left out, and all of
/// them while a finger only stops the list.
pub(super) struct Reach {
    pub(super) clip: Rect,
    caught: bool,
}

impl Reach {
    /// All of a screen.
    pub(super) fn all(pen: &Pen<'_>) -> Self {
        Self {
            clip: area(0.0, 0.0, pen.g.width, pen.g.height),
            caught: false,
        }
    }

    /// The part of `r` that takes a tap: move the page to reach the others.
    pub(super) fn of(&self, r: Rect) -> Option<Rect> {
        let seen = r.intersect(self.clip);
        let large = seen.width() >= MIN_TOUCH - 0.1 && seen.height() >= MIN_TOUCH - 0.1;
        (large && !self.caught).then_some(seen)
    }

    fn misses(&self, r: Rect) -> bool {
        r.bottom() < self.clip.top() || r.top() > self.clip.bottom()
    }
}

/// What stands above a list and moves with it.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Tools {
    None,
    /// The search in the list, and its order.
    Find,
    /// The kinds of the library, and its order.
    Kinds(Vec<String>),
}

impl Tools {
    /// How far down the list begins.
    fn height(&self) -> f32 {
        if *self == Self::None { 0.0 } else { TOOLS_H }
    }
}

/// A line at the end of a list with a button that helps.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Foot {
    /// The page has gaps.
    Gaps,
    /// The next part did not come.
    Cut,
    /// The library has more than its page can show.
    Search,
}

impl Foot {
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Gaps => ("Not everything loaded", "Try again"),
            Self::Cut => ("The rest did not load", "Try again"),
            Self::Search => ("Not all of it is shown here", "Search"),
        }
    }
}

/// A page as it is drawn.
pub(super) struct Sheet<'p> {
    pub(super) page: &'p MusicPage,
    pub(super) list: Rect,
    /// What it is asked for by; search results have none.
    pub(super) key: Option<PageKey>,
    pub(super) tools: Tools,
    /// Everything on it is a tile with a second line.
    pub(super) grid: bool,
}

impl<'p> Sheet<'p> {
    pub(super) fn plain(page: &'p MusicPage, list: Rect) -> Self {
        Self {
            page,
            list,
            key: None,
            tools: Tools::None,
            grid: false,
        }
    }
}

impl ShellApp {
    /// The page at a place, or the section of a page that it names, with what was just
    /// tapped on it.
    fn page_at(&self, place: &Place) -> Option<Result<Arc<MusicPage>, String>> {
        let pages = &self.state.pages;
        let page = match pages.get(&place.key())? {
            Ok(page) => pages.wished(page),
            Err(why) => return Some(Err(why.clone())),
        };
        let Some((title, _)) = part_of(&place.uri) else {
            return Some(Ok(page));
        };
        let items = page.sections.iter().find(|s| s.title == title);
        let items = items.map(|s| s.items.clone()).unwrap_or_default();
        Some(Ok(Arc::new(MusicPage {
            uri: place.uri.clone(),
            title: title.to_owned(),
            sections: vec![MusicSection {
                items,
                ..MusicSection::default()
            }],
            ..MusicPage::default()
        })))
    }

    /// A tap on the heading of a shelf: all of it as tiles.
    fn open_section(&mut self, uri: &str, title: &str) {
        match self.music.spots.last_mut() {
            Some(Spot::Page(place)) if place.uri == MusicPage::LIBRARY => {
                place.kind = Some(title.to_owned());
                place.at = Scroll::default();
            }
            _ => self.open_music_part(uri, title),
        }
    }

    /// The top of every list: the places to go to, or the way back and the name of
    /// the page, and what plays.
    pub(super) fn draw_page_bar(
        &mut self,
        pen: &Pen<'_>,
        title: Option<&str>,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        let s = pen.g.sizes;
        let mini = rows::right(&pen.g) - s.mini_width;
        if let Some(title) = title {
            if pen.back_circle() && !self.music.back() {
                self.music.spots.clear();
                self.open_music_page(MusicPage::HOME);
            }
            pen.title(title, true, mini - 30.0);
        } else {
            // Always all of them: nothing moves under a finger.
            let places = ["Home", "Recents", "Search", "Library"];
            let here = match self.music.spot() {
                Spot::Search { .. } => "Search",
                Spot::Page(place) if place.uri == MusicPage::LIBRARY => "Library",
                Spot::Page(place) if place.uri == MusicPage::RECENTS => "Recents",
                _ => "Home",
            };
            let chosen = places.iter().position(|place| *place == here);
            let motion = &mut self.motion;
            if let Some(tapped) = widgets::tabs(pen, motion, "music", &places, chosen, s.tabs_width)
            {
                match places[tapped] {
                    "Search" => self.open_music_search(),
                    // Tapped where it is already: back to the top, and what is new.
                    place if place == here => {
                        if let Some(at) = self.music.scroll() {
                            *at = Scroll::default();
                        }
                        self.ask_page_again(true);
                    }
                    "Recents" => self.open_music_page(MusicPage::RECENTS),
                    "Library" => self.open_music_page(MusicPage::LIBRARY),
                    _ => self.open_music_page(MusicPage::HOME),
                }
            }
        }
        let top = frame::TITLE_CY - lists::MINI_HEIGHT / 2.0;
        let r = area(mini, top, s.mini_width, lists::MINI_HEIGHT);
        self.draw_mini(pen, r, s.mini_next, a, now_ms);
    }

    /// What plays, to get back to it.
    fn draw_mini(
        &mut self,
        pen: &Pen<'_>,
        r: Rect,
        skips: bool,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        let p = &pen.p;
        let (radius, cy) = (r.height() / 2.0, r.center().y);
        pen.glass(r, radius);
        let Some(track) = self.song().cloned() else {
            // Takes over what the account played last, on whatever device.
            let response = pen.hit(r, "continue");
            pen.press(r, radius, &response);
            pen.icon(IconKind::Play, r.left() + 62.0, cy, 48.0, p.text);
            let (x, room) = (r.left() + 104.0, r.width() - 134.0);
            let whole = "Continue listening";
            let words = if pen.width_bold(whole, BODY) <= room {
                whole
            } else {
                "Continue"
            };
            pen.bold(x, cy, Align2::LEFT_CENTER, words, BODY, p.text, room);
            if response.clicked() {
                a.push(send(MusicCommand::Resume));
                self.show_starting("Your last music", now_ms);
            }
            return;
        };
        // With one button only the title has all the rest.
        let (button, mut buttons, inset, space) = if skips {
            (120.0, 2.0, 34.0, 22.0)
        } else {
            (MAIN_TOUCH, 1.0, 26.0, 18.0)
        };
        if track.out_of_reach {
            // They would do nothing: only the title is left, and it leads to the player.
            buttons = 0.0;
        }
        let body = area(
            r.left(),
            r.top(),
            r.width() - button * buttons - 10.0,
            r.height(),
        );
        let response = pen.hit(body, "mini-player");
        pen.press(body, radius, &response);
        let side = lists::MINI_COVER;
        let art = around(r.left() + inset + side / 2.0, cy, side, side);
        if track.source == MediaSource::Phone {
            paint_mark(pen, art, IconKind::Smartphone, playing::COVER_RADIUS);
        } else {
            let url = track.image_url.clone().unwrap_or_default();
            let cover = self.covers.get(&url, now_ms);
            let radius = playing::COVER_RADIUS;
            paint_cover(pen, cover.as_ref(), MusicKind::Track, "", art, radius);
        }
        let (x, left) = (art.right() + space, Align2::LEFT_CENTER);
        pen.text(x, cy, left, &track.title, BODY, p.text, body.right() - x);
        if response.clicked() {
            self.music.push(Spot::Player);
        }
        if track.out_of_reach {
            return;
        }
        let place = |i: f32| area(body.right() + button * i, r.top(), button, r.height());
        let pause = pen.hit(place(0.0), "mini-play");
        pen.press(place(0.0), radius, &pause);
        paint_pause(pen, place(0.0).center().x, cy, 0.62, track.playing, p.text);
        if pause.clicked() {
            a.push(send(play_or_pause(&track)));
        }
        if skips {
            let next = pen.hit(place(1.0), "mini-next");
            pen.press(place(1.0), radius, &next);
            let cx = place(1.0).center().x - 6.0;
            pen.icon(IconKind::Forward, cx, cy, 56.0, p.text);
            if next.clicked() {
                a.push(send(MusicCommand::Next));
            }
        }
    }

    /// The start page, an artist, an album, a playlist, the library or what comes next.
    pub(super) fn draw_page(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        place: &Place,
        now_ms: u64,
    ) {
        let key = place.key();
        self.watch_page(pen, place, &key, now_ms);
        if place.typing {
            return self.draw_find(pen, l, a, place, now_ms);
        }
        let s = pen.g.sizes;
        let page = self.page_at(place);
        let (uri, whole) = (place.uri.as_str(), key.uri.as_str());
        let (tab, part) = (is_tab(uri), part_of(uri).is_some());
        let queue = uri == MusicPage::QUEUE;
        // The head of a list is the same in every order.
        let head = match &page {
            Some(Ok(page)) => Some(page.clone()),
            Some(Err(_)) => None,
            None if part => None,
            None => self.state.pages.any(uri).cloned(),
        };
        let title = match &head {
            _ if tab => None,
            _ if queue => Some("Up next".to_owned()),
            _ if uri == MusicPage::ADD_TO => Some("Add to playlist".to_owned()),
            Some(page) => Some(page.title.clone()),
            _ => Some(place.name.clone()),
        };
        self.draw_page_bar(pen, title.as_deref(), a, now_ms);
        let right = s.tile_x[1] + s.tile_width;
        let mut list = area(
            s.tile_x[0],
            LIST_TOP,
            right - s.tile_x[0],
            pen.g.height - LIST_TOP,
        );
        let mut beside = queue;
        if queue {
            self.draw_queue_panel(pen, a, head.as_deref(), now_ms);
        } else if let Some(page) = &head
            && !tab
            && !part
            && uri != MusicPage::ADD_TO
        {
            self.draw_page_panel(pen, a, page, place, now_ms);
            beside = true;
        }
        if beside {
            list.min.x = panel_of(&pen.g).right() + PANEL_GAP;
        }
        let tools = head.as_ref().map_or(Tools::None, |p| tools_of(p, place));
        let empty = |page: &MusicPage| page.sections.iter().all(|s| s.items.is_empty());
        match &page {
            Some(Ok(page)) if queue && !empty(page) => {
                return self.draw_queue(pen, l, a, page, list, now_ms);
            }
            Some(Ok(page)) if !empty(page) => {
                let shown = library_kind(page, place.kind.as_deref());
                let sheet = Sheet {
                    page: shown.as_ref().unwrap_or(page),
                    list,
                    key: Some(key),
                    tools,
                    grid: shown.is_some() || [MusicPage::RECENTS, MusicPage::ADD_TO].contains(&uri),
                };
                return self.draw_sections(pen, l, a, &sheet, now_ms);
            }
            _ => {}
        }
        // Without a list what stands above it stays where it is.
        if tools != Tools::None {
            self.draw_tools(pen, &tools, list, list.top(), &Reach::all(pen));
            list.min.y += tools.height();
        }
        let say = |sentence: &str, button: Option<&str>| {
            rows::notice(pen, list.left(), list.top(), list.width(), sentence, button)
        };
        let again = match page {
            Some(Ok(_)) if !place.find.is_empty() => {
                if say(
                    "Nothing in this list has these words.",
                    Some("Show the list"),
                ) {
                    self.music.back();
                }
                false
            }
            Some(Ok(_)) if queue => {
                say("Nothing is queued. Add songs with the plus.", None);
                false
            }
            Some(Ok(_)) => {
                let sentence = match uri {
                    MusicPage::RECENTS => "Nothing played yet.",
                    MusicPage::ADD_TO => "You have no playlist of your own yet.",
                    _ => "There is nothing here yet.",
                };
                let button = (uri != MusicPage::ADD_TO).then_some("Search for music");
                if say(sentence, button) {
                    self.open_music_search();
                }
                false
            }
            Some(Err(why)) => say(&sentence(&why), Some("Try again")),
            None => match self.page_wait(pen, &place.key(), now_ms) {
                Wait::Nothing => false,
                Wait::Shapes => {
                    if tab || uri == MusicPage::ADD_TO {
                        let down = vec2(0.0, list.top() - LIST_TOP);
                        let places = tile_places(&pen.g).map(|r| r.translate(down));
                        rows::shapes(pen, places, lists::TILE_RADIUS);
                    } else if beside {
                        let row = |n| {
                            area(
                                list.left(),
                                list.top() + ROW * n as f32,
                                list.width(),
                                ROW - 12.0,
                            )
                        };
                        rows::shapes(pen, (0..6).map(row), settings::GROUP_RADIUS);
                    } else {
                        rows::row_shapes(pen, LIST_TOP);
                    }
                    false
                }
                Wait::Words => say("Waiting for Spotify.", None),
                Wait::Button => say(SLOW, Some("Try again")),
            },
        };
        if again {
            self.state.forget_music_page(whole);
            self.ask_page_again(false);
        }
    }

    /// Asks for the page anew when it is an old one, when it or a part of it did not come,
    /// and when the words that are looked for in it have changed.
    fn watch_page(&mut self, pen: &Pen<'_>, place: &Place, key: &PageKey, now_ms: u64) {
        let ctx = pen.ui.ctx();
        if let Some(due) = place.find_due {
            if now_ms >= due {
                if let Some(Spot::Page(place)) = self.music.spots.last_mut() {
                    (place.find_due, place.at) = (None, Scroll::default());
                    place.find = place.text.trim().to_owned();
                }
                self.ask_page_again(false);
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(due - now_ms));
            }
        }
        if !self.state.ready() {
            return;
        }
        match self.state.pages.take_due(key, now_ms) {
            Some(page) if page.from == 0 => self.ask_page_again(page.fresh),
            Some(part) => self.ask_page(part),
            None => {}
        }
        if let Some(left) = self.state.pages.due_in(key, now_ms) {
            ctx.request_repaint_after(Duration::from_millis(left));
        }
    }

    /// How long the page has been on its way.
    fn page_wait(&self, pen: &Pen<'_>, key: &PageKey, now_ms: u64) -> Wait {
        let within = |ms: &u64| self.state.pages.pending(key, now_ms, *ms);
        let since = match Wait::FROM.iter().position(within) {
            Some(0) => 0,
            Some(step) => Wait::FROM[step - 1],
            None => return Wait::Button,
        };
        let soon = Duration::from_millis(if since == 0 { 100 } else { 500 });
        pen.ui.ctx().request_repaint_after(soon);
        Wait::after(since)
    }

    /// A picture and the line below it.
    pub(super) fn draw_art(
        &mut self,
        pen: &Pen<'_>,
        side: &Side,
        below: &str,
        art: Rect,
        now_ms: u64,
    ) {
        let cover = self.covers.get(&side.url, now_ms);
        let radius = playing::COVER_RADIUS;
        paint_cover(pen, cover.as_ref(), side.kind, &side.uri, art, radius);
        let (cx, cy) = (art.center().x, art.bottom() + LINE_BELOW);
        let (middle, ink) = (Align2::CENTER_CENTER, pen.p.text_dim);
        pen.text(cx, cy, middle, below, SMALL_TEXT, ink, art.width());
    }

    /// The same for a page. What would be cut at its end, where the number of songs is, goes
    /// on two lines, and the picture gives the room for them.
    fn draw_page_art(&mut self, pen: &Pen<'_>, side: &Side, below: &str, panel: Rect, now_ms: u64) {
        let Some([first, second]) = in_two(pen, below, panel.width()) else {
            return self.draw_art(pen, side, below, panel, now_ms);
        };
        let edge = panel.width() - SECOND_LINE;
        let art = area(panel.center().x - edge / 2.0, panel.top(), edge, edge);
        self.draw_art(pen, side, "", art, now_ms);
        let (middle, ink) = (Align2::CENTER_CENTER, pen.p.text_dim);
        let last = panel.bottom() + LINE_BELOW;
        for (cy, line) in [(last - SECOND_LINE, first), (last, second)] {
            pen.text(
                panel.center().x,
                cy,
                middle,
                line,
                SMALL_TEXT,
                ink,
                panel.width(),
            );
        }
    }

    /// The left side of a page: its picture, what it is, what starts it, and what else
    /// can be done with it.
    fn draw_page_panel(
        &mut self,
        pen: &Pen<'_>,
        a: &mut Vec<UiAction>,
        page: &MusicPage,
        place: &Place,
        now_ms: u64,
    ) {
        let panel = panel_of(&pen.g);
        let kind = kind_of(&page.uri);
        let artist = kind == Some(MusicKind::Artist);
        let below = match &page.subtitle {
            Some(text) => text.as_str(),
            None if artist => "Artist",
            None => "",
        };
        self.draw_page_art(pen, &page_side(page), below, panel, now_ms);
        let top = panel.bottom() + BUTTON_BELOW;
        // An own playlist is in the library as long as there is one.
        let saves = kind.is_some_and(|kind| self.state.music.can.saves(kind))
            && (page.saved.is_some() || !page.editable);
        let start = page.play_uri.clone();
        if let Some(uri) = &start {
            let wide = panel.width() - if saves { SAVE_ROOM } else { 0.0 };
            let r = area(panel.left(), top, wide, MAIN_TOUCH);
            if pen.button(r, "Play", Some(IconKind::Play), Look::Primary, true) {
                let options = PlayOptions {
                    sort: place.sort,
                    ..PlayOptions::default()
                };
                let target = uri_target(uri);
                a.push(send(MusicCommand::Play { target, options }));
                self.show_starting(&page.title, now_ms);
            }
        }
        if saves {
            self.draw_save(pen, a, page, pos2(panel.right() - MAIN_TOUCH, top));
        }

        let mut signs = Vec::new();
        if let Some(uri) = start.filter(|_| kind != Some(MusicKind::Show)) {
            let options = PlayOptions {
                shuffle: Some(true),
                ..PlayOptions::default()
            };
            let target = uri_target(&uri);
            let command = MusicCommand::Play { target, options };
            signs.push(Sign {
                icon: IconKind::Shuffle,
                word: "Shuffle",
                short: "Shuffle",
                go: Go::Start(command),
            });
        }
        // The radio of the page itself, else of who made it.
        let radio = if page.radio {
            Some((page.uri.clone(), format!("{} radio", page.title)))
        } else {
            let by = page.artist_uri.clone().filter(|uri| *uri != page.uri);
            by.map(|uri| (uri, "Artist radio".to_owned()))
        };
        if let Some((uri, name)) = radio.filter(|_| self.state.music.can.radio) {
            signs.push(Sign {
                icon: IconKind::Radio,
                word: "Radio",
                short: "Radio",
                go: Go::Radio(uri, name),
            });
        }
        let mut more = self.page_entries(&page.uri);
        if more.len() > 1 {
            let uri = page.uri.clone();
            signs.push(Sign {
                icon: IconKind::More,
                word: "More",
                short: "More",
                go: Go::Menu(Subject::Page { uri }),
            });
        } else if let Some(only) = more.pop() {
            signs.push(only.sign());
        }
        self.draw_panel_signs(pen, a, panel, &signs, &page.title, now_ms);
    }

    /// In the library or not: a tap changes it.
    fn draw_save(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>, page: &MusicPage, at: Pos2) {
        let r = Rect::from_min_size(at, Vec2::splat(MAIN_TOUCH));
        let (radius, c) = (MAIN_TOUCH / 2.0, r.center());
        let saved = self.state.pages.saved(&page.uri, page.saved);
        let response = pen.hit(r, "page-save");
        pen.glass(r, radius);
        pen.press(r, radius, &response);
        paint_liked(pen, c.x, c.y, 54.0, saved, (pen.p.accent, pen.p.on_accent));
        if response.clicked() {
            let (uri, on) = (page.uri.clone(), saved != Some(true));
            a.push(send(MusicCommand::SetSaved { uri, on }));
        }
    }

    /// The signs below the button of a page. One or two are pills with their word; more
    /// stand beside each other without, each in its share of the width.
    pub(super) fn draw_panel_signs(
        &mut self,
        pen: &Pen<'_>,
        a: &mut Vec<UiAction>,
        panel: Rect,
        signs: &[Sign],
        title: &str,
        now_ms: u64,
    ) {
        let top = panel.bottom() + BUTTON_BELOW + MAIN_TOUCH + frame::TILE_GAP;
        if let Some((places, size)) = pill_places(pen, panel, top, signs) {
            for (sign, r) in signs.iter().zip(places) {
                let fits = pill_width(pen, sign.word, size) <= r.width();
                let word = if fits { sign.word } else { sign.short };
                let what = (Some(sign.icon), word);
                if pill_of(pen, r, what, size, false, Some(r), ("page", sign.icon)) {
                    self.follow(a, &sign.go, title, now_ms);
                }
            }
            return;
        }
        let step = panel.width() / signs.len().max(1) as f32;
        for (i, Sign { icon, go, .. }) in signs.iter().enumerate() {
            let r = area(panel.left() + step * i as f32, top, step, MAIN_TOUCH);
            let r = r.shrink2(vec2(4.0, 0.0));
            let response = pen.hit(r, ("page", *icon));
            let c = r.center();
            paint_control(pen, c.x, c.y, r.width(), *icon, false, &response);
            if response.clicked() {
                self.follow(a, go, title, now_ms);
            }
        }
    }

    /// Moves the page under the finger, and lets it roll on.
    pub(super) fn move_page(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        list: Rect,
        shelves: &[(usize, Rect, f32)],
        most_y: f32,
    ) {
        let ground = Ground {
            list,
            slop: self.tap_slop(l),
            covered: self.lists_are_covered() || self.music.drag.is_some(),
            cards: &self.card_rects,
        };
        let mut lists = std::mem::take(&mut self.music.lists);
        if let Some(scroll) = self.music.scroll() {
            lists.follow(pen, &mut self.motion, ground, scroll, |origin, moved| {
                let at = |s: &&(usize, Rect, f32)| pen.g.rect(s.1).contains(origin);
                let shelf = shelves.iter().find(at).map(|s| s.0);
                shelf.filter(|_| moved.x.abs() > moved.y.abs())
            });
            lists.hold(None, scroll.place(None), most_y);
            for (section, _, most_x) in shelves {
                lists.hold(Some(*section), scroll.place(Some(*section)), *most_x);
            }
        }
        self.music.lists = lists;
    }

    /// Moves a page without shelves, and turns it by its arrows. Says what of it takes a
    /// tap.
    pub(super) fn move_songs(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        list: Rect,
        most_y: f32,
    ) -> Reach {
        self.move_shelves(pen, l, list, &[], most_y)
    }

    fn move_shelves(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        list: Rect,
        shelves: &[(usize, Rect, f32)],
        most_y: f32,
    ) -> Reach {
        self.move_page(pen, l, list, shelves, most_y);
        let y = self.music.scroll().map_or(0.0, |s| s.y);
        // Above the keyboard there is no room for them; the finger moves the list.
        let whole = list.bottom() >= lists::ARROW_CY[1] + lists::ARROW_HIT / 2.0;
        let by = match whole {
            true => pen.arrows(y > 0.5, y < most_y - 0.5),
            false => 0,
        };
        if by != 0 {
            self.music.lists.stop();
            if let Some(scroll) = self.music.scroll() {
                let step = lists::TILE_PITCH * 4.0 * by as f32;
                scroll.y = (scroll.y + step).clamp(0.0, most_y.max(0.0));
            }
        }
        // A card without arrows beside it runs on to the margin.
        let edge = list_edge(&pen.g);
        let right = match list.right() > edge {
            true => list.right() + EDGE,
            false => edge,
        };
        Reach {
            clip: Rect::from_min_max(
                pos2(list.left() - EDGE, list.top().min(TOP_BAR)),
                pos2(right, list.bottom().min(pen.g.height)),
            ),
            caught: self.music.lists.caught(),
        }
    }

    /// The songs, tiles and shelves of a page.
    pub(super) fn draw_sections(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        sheet: &Sheet<'_>,
        now_ms: u64,
    ) {
        // Two columns of tiles where the list has the whole width.
        let (s, page, list) = (pen.g.sizes, sheet.page, sheet.list);
        let whole = list.width() > s.tile_width * 1.8;
        let columns = |songs: bool| match (whole, songs) {
            (false, _) => 1,
            (true, false) => 2,
            (true, true) => s.song_columns,
        };
        let wide = |columns| {
            if columns > 1 {
                s.tile_width
            } else {
                list.width()
            }
        };
        let column = |n: usize| list.left() + (s.tile_x[1] - s.tile_x[0]) * n as f32;
        // The things without a heading that are no songs: tiles beside each other.
        let all_rows = |s: &MusicSection| !sheet.grid && s.items.iter().all(is_row);
        let is_grid = |s: &MusicSection| sheet.grid || (s.title.is_empty() && !all_rows(s));
        // A podcast has only its episodes.
        let show = kind_of(&page.uri) == Some(MusicKind::Show);
        let named = |s: &MusicSection| !s.title.is_empty() && !(show && page.sections.len() == 1);

        // Where everything is, from the top of the page.
        let mut tops = Vec::with_capacity(page.sections.len());
        let mut y = sheet.tools.height();
        for section in &page.sections {
            tops.push(y);
            if named(section) {
                y += HEADING_H;
            }
            y += if is_grid(section) {
                let rows = section.items.len().div_ceil(columns(false)) as f32;
                lists::TILE_PITCH * rows - (lists::TILE_PITCH - lists::TILE_HEIGHT)
            } else if all_rows(section) {
                ROW * section.items.len().div_ceil(columns(true)) as f32
            } else {
                SHELF_H
            };
            y += SECTION_GAP;
        }
        // Songs that are still to come have their place below the others.
        let pages = &self.state.pages;
        let key = sheet.key.as_ref().filter(|_| !whole);
        let rest = key.and_then(|key| pages.rest(key)).map_or(0, |r| r.0);
        let cut = key.is_some_and(|key| pages.is_cut(key));
        let foot = match page {
            _ if cut => Some(Foot::Cut),
            page if page.incomplete => Some(Foot::Gaps),
            page if page.uri == MusicPage::LIBRARY && is_cut_short(page) => Some(Foot::Search),
            _ => None,
        };
        let loaded = y - SECTION_GAP;
        if rest > 0 && !cut {
            y = loaded + ROW * rest as f32 + SECTION_GAP;
        }
        let foot_top = y - SECTION_GAP;
        if foot.is_some() {
            y += FOOT;
        }
        let most_y = y - SECTION_GAP + EDGE * 2.0 - list.height();
        let was = self.music.scroll().map_or(0.0, |s| s.y);
        // The covers of a shelf run on up to the arrows.
        let edge = list_edge(&pen.g);
        let shelves: Vec<(usize, Rect, f32)> = page
            .sections
            .iter()
            .enumerate()
            .filter(|(_, s)| !all_rows(s) && !is_grid(s))
            .map(|(i, section)| {
                let head = if named(section) { HEADING_H } else { 0.0 };
                let top = list.top() + tops[i] + head - was;
                let r = area(list.left(), top, edge - list.left(), SHELF_H);
                let all = s.shelf_pitch * section.items.len() as f32;
                let most = all - (s.shelf_pitch - lists::SHELF_COVER) - r.width();
                (i, r, most)
            })
            .collect();
        let reach = self.move_shelves(pen, l, list, &shelves, most_y);
        let at = self.music.scroll().cloned().unwrap_or_default();
        if let Some(key) = key
            && at.y + list.height() + AHEAD * ROW > loaded
            && let Some(page) = self.state.pages.wants_part(key, now_ms)
        {
            self.ask_page(page);
        }

        let ink = &pen.clipped(reach.clip);
        let clip = reach.clip;
        if sheet.tools != Tools::None {
            self.draw_tools(ink, &sheet.tools, list, list.top() - at.y, &reach);
        }
        // With a title above there are three sizes of text without this one.
        let titled = !page.title.is_empty() && !whole;
        let heading = if titled { CONTROL } else { HEADING };
        for (i, section) in page.sections.iter().enumerate() {
            let mut y = list.top() + tops[i] - at.y;
            let rows = all_rows(section);
            if named(section) {
                let r = area(list.left(), y - HEADING_UP, list.width(), MIN_TOUCH);
                if !reach.misses(r) {
                    self.draw_heading(ink, page, section, r, heading, !rows, &reach);
                }
                y += HEADING_H;
            }
            let columns = columns(rows);
            let tile_w = wide(columns);
            if is_grid(section) {
                for (n, item) in section.items.iter().enumerate() {
                    let top = y + lists::TILE_PITCH * (n / columns) as f32;
                    let r = area(column(n % columns), top, tile_w, lists::TILE_HEIGHT);
                    if !reach.misses(r) {
                        self.draw_tile(ink, a, sheet, item, r, &reach, (i, n), now_ms);
                    }
                }
                continue;
            }
            if rows {
                // A card for each column.
                let all = section.items.len();
                let high = |side: usize| (all + columns - 1 - side) / columns;
                let cards: Vec<Rect> = (0..columns)
                    .map(|n| rows::card(ink, column(n), y, tile_w, ROW * high(n) as f32))
                    .collect();
                for (n, item) in section.items.iter().enumerate() {
                    let side = n % columns;
                    let row = Row::of(cards[side], ROW, n / columns, high(side));
                    if !reach.misses(row.rect) {
                        self.draw_song(ink, a, sheet, item, (i, n), row, &reach, now_ms);
                    }
                }
                continue;
            }
            if reach.misses(area(list.left(), y, list.width(), SHELF_H)) {
                continue;
            }
            let shift = at.x.get(i).copied().unwrap_or(0.0);
            let side = lists::SHELF_COVER;
            for (n, item) in section.items.iter().enumerate() {
                let left = list.left() + s.shelf_pitch * n as f32 - shift;
                let art = area(left, y, side, side);
                if art.right() < clip.left() || left > clip.right() {
                    continue;
                }
                let whole = area(left, y, side, SHELF_H);
                let response = reach.of(whole).map(|seen| pen.hit(seen, ("card", i, n)));
                let url = item.image_url.clone().unwrap_or_default();
                let cover = self.covers.get(&url, now_ms);
                let radius = playing::COVER_RADIUS;
                paint_cover(ink, cover.as_ref(), item.kind, &item.uri, art, radius);
                // Half a name says nothing.
                if left >= clip.left() && art.right() <= clip.right() + 0.5 {
                    draw_caption(ink, art, s.shelf_pitch, item, &section.title);
                }
                let Some(response) = response else {
                    continue;
                };
                ink.press(whole, radius, &response);
                if response.clicked() {
                    self.open_item(a, item, now_ms);
                }
            }
        }
        if rest > 0 && !cut {
            let first = ((at.y - loaded) / ROW).floor().max(0.0) as u32;
            let places = (first..rest)
                .map(|n| {
                    let top = list.top() + loaded + ROW * n as f32 - at.y;
                    area(list.left(), top + 6.0, list.width(), ROW - 12.0)
                })
                .take_while(|r| r.top() < clip.bottom());
            rows::shapes(ink, places, settings::GROUP_RADIUS);
        }
        if let Some(foot) = foot {
            let r = area(
                list.left(),
                list.top() + foot_top - at.y,
                list.width(),
                FOOT,
            );
            self.draw_foot(ink, r, foot, sheet, &reach);
        }
        self.draw_end(pen, list, most_y);
    }

    /// The lower end of a list that goes on fades into the ground, so that a row that is cut
    /// there does not look broken.
    pub(super) fn draw_end(&mut self, pen: &Pen<'_>, list: Rect, most_y: f32) {
        let y = self.music.scroll().map_or(0.0, |s| s.y);
        if y >= most_y - 0.5 || list.bottom() < pen.g.height - 0.5 {
            return;
        }
        let r = Rect::from_min_max(
            pos2(list.left() - EDGE, pen.g.height - FADE),
            pos2(list_edge(&pen.g), pen.g.height),
        );
        let (r, ground) = (pen.g.rect(r), pen.p.background);
        let mut mesh = Mesh::default();
        for (at, colour) in [
            (r.left_top(), Color32::TRANSPARENT),
            (r.right_top(), Color32::TRANSPARENT),
            (r.left_bottom(), ground),
            (r.right_bottom(), ground),
        ] {
            mesh.colored_vertex(at, colour);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 2, 3);
        pen.painter.add(mesh);
    }

    /// Says why a list ends here, with a button that helps.
    fn draw_foot(&mut self, ink: &Pen<'_>, r: Rect, foot: Foot, sheet: &Sheet<'_>, reach: &Reach) {
        if reach.misses(r) {
            return;
        }
        let (words, button) = foot.words();
        let wide = ink.width_bold(button, CONTROL) + 80.0;
        let place = area(r.right() - wide, r.center().y - 45.0, wide, MIN_TOUCH);
        let (left, colour) = (Align2::LEFT_CENTER, ink.p.text_dim);
        let room = place.left() - r.left() - 48.0;
        let (x, cy) = (r.left() + 28.0, r.center().y);
        ink.text(x, cy, left, words, SMALL_TEXT, colour, room);
        let salt = ("foot", button);
        if !pill(ink, place, (None, button), false, reach.of(place), salt) {
            return;
        }
        match (foot, &sheet.key) {
            (Foot::Search, _) => self.open_find(),
            (Foot::Gaps, _) => self.ask_page_again(true),
            (Foot::Cut, Some(key)) => {
                let (_, from) = self.state.pages.rest(key).unwrap_or_default();
                let part = PageRequest {
                    from,
                    ..key.request()
                };
                self.ask_page(part);
            }
            _ => {}
        }
    }

    /// Opens what a tile or a cover stands for. A song plays.
    fn open_item(&mut self, a: &mut Vec<UiAction>, item: &MusicItem, now_ms: u64) {
        if !is_row(item) {
            return self.open_named_page(&item.uri, &item.title);
        }
        if self.may_play(item, now_ms) {
            a.push(play(uri_target(&item.uri)));
            self.show_song(item, now_ms);
        }
    }

    /// The heading of a section. That of a shelf opens all of it as tiles.
    #[allow(clippy::too_many_arguments)]
    fn draw_heading(
        &mut self,
        ink: &Pen<'_>,
        page: &MusicPage,
        section: &MusicSection,
        r: Rect,
        size: f32,
        opens: bool,
        reach: &Reach,
    ) {
        let p = &ink.p;
        let cy = r.top() + HEADING_UP + HEADING_H / 2.0;
        let title = &section.title;
        let room = r.width() - CHEVRON * 2.0;
        let words = ink.width_bold(title, size).min(room);
        // Search results are no page that could be opened in part.
        let opens = opens && !page.uri.is_empty();
        if opens {
            let hit = area(r.left(), r.top(), words + CHEVRON * 2.0, r.height());
            if let Some(response) = reach.of(hit).map(|seen| ink.hit(seen, ("heading", title))) {
                ink.press(hit, 20.0, &response);
                if response.clicked() {
                    self.open_section(&page.uri, title);
                }
            }
            ink.leads_on(r.left() + words + CHEVRON * 0.8, cy + 2.0, p.text);
        }
        let left = Align2::LEFT_CENTER;
        ink.bold(r.left(), cy, left, title, size, p.text, room);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tile(
        &mut self,
        ink: &Pen<'_>,
        a: &mut Vec<UiAction>,
        sheet: &Sheet<'_>,
        item: &MusicItem,
        r: Rect,
        reach: &Reach,
        salt: (usize, usize),
        now_ms: u64,
    ) {
        let response = reach.of(r).map(|seen| ink.hit(seen, ("tile", salt)));
        ink.fill(r, lists::TILE_RADIUS, ink.p.raised);
        let side = lists::TILE_COVER;
        let inset = (r.height() - side) / 2.0;
        let art = area(r.left() + inset, r.top() + inset, side, side);
        let radius = playing::COVER_RADIUS;
        if item.uri == NEW_PLAYLIST {
            paint_mark(ink, art, IconKind::Plus, radius);
        } else {
            let url = item.image_url.clone().unwrap_or_default();
            let cover = self.covers.get(&url, now_ms);
            paint_cover(ink, cover.as_ref(), item.kind, &item.uri, art, radius);
        }
        let recents = sheet.page.uri == MusicPage::RECENTS;
        let below = match recents {
            true => kind_word(item.kind),
            false => item.subtitle.as_deref().unwrap_or_default().trim(),
        };
        let words = Rect::from_min_max(
            pos2(art.right() + 24.0, r.top()),
            pos2(r.right() - 20.0, r.bottom()),
        );
        if sheet.grid && !below.is_empty() {
            let (x, left, room) = (words.left(), Align2::LEFT_CENTER, words.width());
            let (one, two) = (r.top() + 36.0, r.top() + 81.0);
            ink.bold(x, one, left, &item.title, CONTROL, ink.p.text, room);
            ink.text(x, two, left, below, SMALL_TEXT, ink.p.text_dim, room);
        } else {
            let (at, size) = (ink.g.rect(words), ink.g.text(CONTROL));
            widgets::bold_lines(&ink.painter, at, &item.title, size, ink.p.text);
        }
        let Some(response) = response else { return };
        ink.press(r, lists::TILE_RADIUS, &response);
        if !response.clicked() {
            return;
        }
        let adds = match self.music.spot() {
            Spot::Page(place) if place.uri == MusicPage::ADD_TO => place.adds.clone(),
            _ => None,
        };
        let Some(uri) = adds else {
            return self.open_item(a, item, now_ms);
        };
        let playlist = item.uri.clone();
        a.push(send(MusicCommand::AddToPlaylist { playlist, uri }));
        self.music.back();
    }

    /// One song of a list, with a sign that queues it and one for all the rest.
    #[allow(clippy::too_many_arguments)]
    fn draw_song(
        &mut self,
        ink: &Pen<'_>,
        a: &mut Vec<UiAction>,
        sheet: &Sheet<'_>,
        item: &MusicItem,
        salt: (usize, usize),
        row: Row,
        reach: &Reach,
        now_ms: u64,
    ) {
        let page = sheet.page;
        let list = page.editable.then(|| page.uri.clone());
        let more = self
            .has_menu(item, list.as_deref())
            .then_some(IconKind::More);
        let queue = (!item.gone).then_some(IconKind::Plus);
        let both = [queue, more];
        let look = RowLook {
            lead: match kind_of(&page.uri) {
                // On an album every song has the same picture, which is beside the list.
                Some(MusicKind::Album) => Lead::Number(item.number.unwrap_or(salt.1 as u32 + 1)),
                Some(MusicKind::Show) => Lead::Words,
                _ => Lead::Cover,
            },
            signs: if more.is_some() { &both } else { &both[..1] },
            on: song_of(self).as_deref() == Some(item.uri.as_str()),
            timed: true,
        };
        let touched = self.song_row(ink, item, &look, row, salt, (reach, now_ms));
        match touched.sign {
            Some(IconKind::Plus) => {
                let target = uri_target(&item.uri);
                a.push(send(MusicCommand::Queue { target }));
            }
            Some(_) => self.open_song_menu(item, list),
            None if touched.row && self.may_play(item, now_ms) => {
                // The rest of the list follows the song, in the order that one sees.
                let target = match &page.play_uri {
                    Some(context) => MusicTarget::InContext {
                        context: context.clone(),
                        uri: item.uri.clone(),
                    },
                    None => uri_target(&item.uri),
                };
                let options = PlayOptions {
                    sort: sheet.key.as_ref().map_or(MusicSort::Own, |key| key.sort),
                    ..PlayOptions::default()
                };
                a.push(send(MusicCommand::Play { target, options }));
                self.show_song(item, now_ms);
            }
            None => {}
        }
    }
}

/// The places of one or two pills in a panel and the size of their words: beside each
/// other, or below each other where the words are too long for that and the screen is high
/// enough.
fn pill_places(pen: &Pen<'_>, panel: Rect, top: f32, signs: &[Sign]) -> Option<(Vec<Rect>, f32)> {
    let whole = area(panel.left(), top, panel.width(), MIN_TOUCH);
    if signs.len() == 1 {
        return Some((vec![whole], CONTROL));
    }
    if signs.len() != 2 {
        return None;
    }
    let side = (panel.width() - PILL_GAP) / 2.0;
    let fits = |sign: &Sign| pill_width(pen, sign.short, SMALL_TEXT) <= side;
    if signs.iter().all(fits) {
        let first = whole.with_max_x(whole.left() + side);
        let second = first.translate(vec2(side + PILL_GAP, 0.0));
        return Some((vec![first, second], SMALL_TEXT));
    }
    let second = whole.translate(vec2(0.0, MIN_TOUCH + PILL_GAP));
    let room = second.bottom() + PILL_GAP <= pen.g.height;
    room.then(|| (vec![whole, second], CONTROL))
}

/// What stands below a cover in two parts, when it is too long for one line. It is parted
/// before the last number that leaves both short enough, else before the last one.
fn in_two<'t>(pen: &Pen<'_>, text: &'t str, room: f32) -> Option<[&'t str; 2]> {
    let fits = |text: &str| pen.width(text, SMALL_TEXT) <= room;
    if fits(text) {
        return None;
    }
    let marks = [" • ", ", "].into_iter();
    let mut parts: Vec<[&str; 2]> = marks
        .flat_map(|mark| text.match_indices(mark))
        .map(|(at, mark)| [&text[..at], &text[at + mark.len()..]])
        .filter(|[_, end]| end.starts_with(|c: char| c.is_ascii_digit()))
        .collect();
    parts.sort_by_key(|[first, _]| std::cmp::Reverse(first.len()));
    let whole = parts.iter().find(|part| part.iter().all(|line| fits(line)));
    whole.or(parts.first()).copied()
}

/// Where a list ends beside the arrows.
fn list_edge(g: &Grid) -> f32 {
    g.width - lists::ARROW_HIT - 4.0
}

/// The daemon left out a part of a huge library, and says so.
fn is_cut_short(page: &MusicPage) -> bool {
    page.subtitle
        .as_deref()
        .is_some_and(|s| s.starts_with("Not all"))
}

/// The places of the first tiles of a page.
fn tile_places(g: &Grid) -> impl Iterator<Item = Rect> {
    let s = g.sizes;
    (0..6).map(move |n| {
        let top = LIST_TOP + lists::TILE_PITCH * (n / 2) as f32;
        area(s.tile_x[n % 2], top, s.tile_width, lists::TILE_HEIGHT)
    })
}

/// A reason as one sentence.
pub(super) fn sentence(why: &str) -> String {
    let why = why.trim();
    if why.ends_with(['.', '!', '?']) {
        why.to_owned()
    } else {
        format!("{why}.")
    }
}
