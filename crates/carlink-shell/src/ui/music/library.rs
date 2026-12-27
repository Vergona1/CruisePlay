//! What stands above a long list: the search in it, its order, and the kinds of the
//! library.

use super::*;

/// From the top of the content to a list below its tools.
pub(super) const TOOLS_H: f32 = 114.0;
/// A list with fewer songs is looked through faster than searched.
const LONG: u32 = 20;
/// Least width of the pill for the order: beside the search, and beside the kinds in the
/// wide picture. In the small one it is round.
const SORT_WIDE: f32 = 210.0;
const SORT_LIBRARY: f32 = 250.0;
/// How long after the last letter a list is searched, ms.
const FIND_AFTER_MS: u64 = 300;

/// The tools of a page.
pub(super) fn tools_of(page: &MusicPage, place: &Place) -> Tools {
    if place.looks() {
        return Tools::Find;
    }
    if page.uri == MusicPage::LIBRARY {
        let filled = page.sections.iter().filter(|s| !s.items.is_empty());
        let kinds: Vec<String> = filled.map(|s| s.title.clone()).collect();
        return match kinds.len() > 1 {
            true => Tools::Kinds(kinds),
            false => Tools::None,
        };
    }
    let long = page.total.is_some_and(|total| total >= LONG);
    match !page.sorts.is_empty() && (long || !place.sort.is_own()) {
        true => Tools::Find,
        false => Tools::None,
    }
}

/// Only the things of one kind, when one is chosen and there are any.
pub(super) fn library_kind(page: &MusicPage, kind: Option<&str>) -> Option<MusicPage> {
    let kind = kind.filter(|_| page.uri == MusicPage::LIBRARY)?;
    let section = page.sections.iter().find(|s| s.title == kind)?;
    let section = MusicSection {
        title: String::new(),
        ..section.clone()
    };
    Some(MusicPage {
        sections: vec![section],
        ..page.clone()
    })
}

/// The order on its pill, in the words of the page it is chosen on.
fn sort_label(sort: MusicSort) -> &'static str {
    if sort.is_own() {
        "Sort"
    } else {
        sort_word(sort)
    }
}

impl ShellApp {
    /// Draws the tools with their upper edge at `top`.
    pub(super) fn draw_tools(
        &mut self,
        ink: &Pen<'_>,
        tools: &Tools,
        list: Rect,
        top: f32,
        reach: &Reach,
    ) {
        let Spot::Page(place) = self.music.spot().clone() else {
            return;
        };
        let wide = ink.g.width >= crate::sizes::WIDE_FROM;
        let sorts = self.state.pages.any(&place.uri);
        let sorts = sorts.is_some_and(|page| page.sorts.len() > 1);
        let label = match tools {
            Tools::Kinds(_) if !wide => "",
            _ => sort_label(place.sort),
        };
        let sort = match tools {
            _ if !sorts => 0.0,
            _ if label.is_empty() => MIN_TOUCH,
            Tools::Kinds(_) => SORT_LIBRARY.max(pill_width(ink, label, CONTROL)),
            _ => SORT_WIDE.max(pill_width(ink, label, CONTROL)),
        };
        if sort > 0.0 {
            let r = area(list.right() - sort, top, sort, MIN_TOUCH);
            let sign = (Some(IconKind::Sort), label);
            // Also without its word one sees that an order was chosen.
            let on = !place.sort.is_own();
            if pill(ink, r, sign, on, reach.of(r), "page-sort") {
                self.open_choice(Choice::Sort);
            }
        }
        match tools {
            Tools::None => {}
            Tools::Find => {
                let room = list.width() - if sort > 0.0 { sort + 16.0 } else { 0.0 };
                let r = area(list.left(), top, room, MIN_TOUCH);
                self.draw_find_field(ink, r, &place.text, reach);
            }
            Tools::Kinds(kinds) => {
                let (gap, padding) = if wide { (16.0, 32.0) } else { (12.0, 22.0) };
                let mut x = list.left();
                for kind in kinds {
                    let r = area(
                        x,
                        top,
                        ink.width_bold(kind, CONTROL) + padding * 2.0,
                        MIN_TOUCH,
                    );
                    x = r.right() + gap;
                    let on = place.kind.as_ref() == Some(kind);
                    if pill(ink, r, (None, kind), on, reach.of(r), ("kind", kind))
                        && let Some(Spot::Page(place)) = self.music.spots.last_mut()
                    {
                        place.kind = (!on).then(|| kind.clone());
                        place.at = Scroll::default();
                    }
                }
            }
        }
    }

    /// The search in a list while it has no keyboard.
    fn draw_find_field(&mut self, ink: &Pen<'_>, r: Rect, text: &str, reach: &Reach) {
        let (radius, cy, p) = (r.height() / 2.0, r.center().y, &ink.p);
        let clear = Rect::from_min_max(pos2(r.right() - MIN_TOUCH, r.top()), r.max);
        let field = match text.is_empty() {
            true => r,
            false => r.with_max_x(clear.left()),
        };
        ink.glass(r, radius);
        if let Some(response) = reach.of(field).map(|seen| ink.hit(seen, "find-field")) {
            ink.press(field, radius, &response);
            if response.clicked() {
                self.open_find();
            }
        }
        ink.icon(IconKind::Search, r.left() + 48.0, cy, 40.0, p.text_dim);
        let (words, colour) = match text.is_empty() {
            true => ("Find in this list", p.text_dim),
            false => (text, p.text),
        };
        let (x, left) = (r.left() + 84.0, Align2::LEFT_CENTER);
        ink.text(
            x,
            cy,
            left,
            words,
            CONTROL,
            colour,
            field.right() - x - 24.0,
        );
        if text.is_empty() {
            return;
        }
        if let Some(response) = reach.of(clear).map(|seen| ink.hit(seen, "find-clear")) {
            ink.press_sign(clear.center().x, cy, &response);
            if response.clicked() {
                self.music.back();
            }
        }
        ink.icon(IconKind::Close, clear.center().x, cy, 36.0, p.text_dim);
    }

    /// Opens the keyboard to search in the list that is shown.
    pub(super) fn open_find(&mut self) {
        self.keyboard = crate::keyboard::Keyboard::new();
        self.repeat.release();
        self.music.lists.stop();
        if let Some(Spot::Page(place)) = self.music.spots.last_mut() {
            place.typing = true;
            place.at = Scroll::default();
        }
    }

    /// The search in a list with its keyboard: what is found stands between the two.
    pub(super) fn draw_find(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        place: &Place,
        now_ms: u64,
    ) {
        let head = self.state.pages.any(&place.uri);
        let title = head.map(|page| page.title.clone()).unwrap_or_default();
        let title = (!is_tab(&place.uri)).then_some(title);
        self.draw_page_bar(pen, title.as_deref(), a, now_ms);
        let wide = rows::right(&pen.g) - frame::LEFT;
        let (side, gap) = (FIELD_HEIGHT, frame::TILE_GAP / 2.0);
        let field = area(frame::LEFT, frame::TOP, wide - side - gap, side);
        let size = pen.g.text(CONTROL);
        let hint = "Find in this list";
        let input = pen.g.rect(field);
        widgets::text_field(&pen.painter, input, &place.text, hint, &pen.p, size, true);
        let clear = area(field.right() + gap, field.top(), side, side);
        let sign = (Some(IconKind::Close), "");
        if pill(pen, clear, sign, false, Some(clear), "find-clear") {
            self.music.back();
            return;
        }

        let keyboard = l.search(rows::content(l)).keyboard;
        let bottom = pen.g.back(keyboard).top() - EDGE;
        let (top, right) = (field.bottom() + 24.0, rows::right(&pen.g));
        let list = area(frame::LEFT, top, right - frame::LEFT, bottom - top);
        let page = self.state.pages.get(&place.key()).cloned();
        let same = place.text.trim() == place.find;
        match page {
            Some(Ok(page)) if page.sections.iter().any(|s| !s.items.is_empty()) => {
                let sheet = Sheet {
                    key: Some(place.key()),
                    ..Sheet::plain(&page, list)
                };
                self.draw_sections(pen, l, a, &sheet, now_ms);
            }
            Some(Ok(_)) if same => {
                let none = "Nothing in this list has these words.";
                rows::notice(pen, list.left(), top, list.width(), none, None);
            }
            Some(Err(why)) => {
                rows::notice(pen, list.left(), top, list.width(), &sentence(&why), None);
            }
            _ => {}
        }

        let mut text = place.text.clone();
        self.keyboard.confirm = "Done";
        let out = widgets::gated_keyboard(
            pen.ui,
            keyboard,
            &letters(l),
            &pen.p,
            self.state.gates.keyboard_allowed,
            &mut self.keyboard,
            &mut self.repeat,
            &mut text,
            now_ms,
        );
        if !out.edited && !out.submit {
            return;
        }
        if let Some(Spot::Page(place)) = self.music.spots.last_mut() {
            if out.edited {
                place.text = text;
                place.find_due = Some(now_ms + FIND_AFTER_MS);
            }
            if out.submit {
                place.typing = false;
                place.at = Scroll::default();
                // What was typed last does not wait.
                place.find_due = place.find_due.map(|_| now_ms);
            }
        }
        pen.ui.ctx().request_repaint();
    }
}
