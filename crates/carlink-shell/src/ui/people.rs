//! People on the pages of the phone: a round picture with the letters of a name, the
//! order of the phone book, and who has which number.
//!
//! What is worked out from the whole phone book is kept in [`Book`] until the phone
//! book changes; a picture then costs only the rows that one sees.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Align2, Color32, Pos2, Response, Shape, TextureId};

use carlink_core::{Contact, PhoneNumber};

use crate::format;
use crate::icons::IconKind;
use crate::photos::Photo;
use crate::screen::grid::{Pen, around};
use crate::sizes::SMALL_TEXT;
use crate::sizes::phone::{LETTER_HIGH, PERSON_ROW};
use crate::state::ShellState;

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// The grounds of the letters: upper and lower colour. Calm, of one strength, and dark
/// enough for white letters. No red and no plain green: those mean something.
const TINTS: [[Color32; 2]; 8] = [
    [rgb(0x56, 0x73, 0xC0), rgb(0x42, 0x5E, 0xA8)],
    [rgb(0x75, 0x66, 0xC4), rgb(0x5F, 0x51, 0xAB)],
    [rgb(0x93, 0x5C, 0xB1), rgb(0x7C, 0x47, 0x99)],
    [rgb(0xB0, 0x58, 0x80), rgb(0x98, 0x44, 0x6B)],
    [rgb(0xAB, 0x5F, 0x43), rgb(0x92, 0x4C, 0x33)],
    [rgb(0x8E, 0x6F, 0x28), rgb(0x76, 0x5A, 0x1A)],
    [rgb(0x3F, 0x7D, 0x62), rgb(0x2F, 0x67, 0x4F)],
    [rgb(0x2B, 0x7B, 0x86), rgb(0x1E, 0x66, 0x70)],
];
/// The ground of somebody without letters.
const NOBODY: [Color32; 2] = [rgb(0x74, 0x74, 0x7F), rgb(0x5E, 0x5E, 0x69)];

/// Size of the letters for the width of the picture.
pub(super) const LETTERS: f32 = 0.39;

/// Words before a name.
const TITLES: [&str; 6] = ["dr", "mr", "mrs", "ms", "prof", "sir"];
/// Names of places, not of people.
const PLACES: [&str; 5] = ["office", "work", "reception", "voicemail", "front desk"];

/// A cheap hash that is the same in every run: the colour of a name must not change
/// over night.
#[derive(Clone, Copy)]
pub(super) struct Steady(u64);

impl Default for Steady {
    fn default() -> Self {
        Self(0xCBF2_9CE4_8422_2325)
    }
}

impl Hasher for Steady {
    fn finish(&self) -> u64 {
        let mixed = (self.0 ^ (self.0 >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed ^ (mixed >> 32)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3);
        }
    }
}

/// The colours of somebody, always the same for a name.
fn tint(name: &str) -> [Color32; 2] {
    let mut hasher = Steady::default();
    hasher.write(name.trim().to_lowercase().as_bytes());
    TINTS[(hasher.finish() % TINTS.len() as u64) as usize]
}

/// The first letters of the first and the last word of a name. None for a number, and
/// for a place.
pub(super) fn initials(name: &str) -> String {
    if PLACES.contains(&name.trim().to_lowercase().as_str()) {
        return String::new();
    }
    let words = name.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’'));
    let words = words.filter(|w| w.starts_with(char::is_alphabetic));
    let mut words: Vec<&str> = words.collect();
    if words.len() > 1 && TITLES.contains(&words[0].to_lowercase().as_str()) {
        words.remove(0);
    }
    let last = words.last().filter(|_| words.len() > 1);
    let ends = words.first().into_iter().chain(last);
    let letters = ends.filter_map(|w| w.chars().next());
    letters.filter_map(|c| c.to_uppercase().next()).collect()
}

/// Draws the round picture of somebody: the photo, else letters, or a sign for somebody
/// without them. `press` is the finger, where the picture itself shows it.
pub(super) fn monogram(
    pen: &Pen<'_>,
    [cx, cy, across]: [f32; 3],
    name: Option<&str>,
    photo: Option<&Photo>,
    press: Option<&Response>,
) {
    let whole = photo.is_some_and(|photo| photo.share >= 1.0 || photo.below.is_some());
    let mut ground = NOBODY[0];
    // Below a photo that is there they would show as a line around it.
    if !whole {
        let size = (across * LETTERS).max(SMALL_TEXT);
        let mut letters = name.map(initials).unwrap_or_default();
        // Two wide letters would touch the edge.
        if pen.width_bold(&letters, size) > across * 0.74 {
            letters.truncate(letters.chars().next().map_or(0, char::len_utf8));
        }
        let known = !letters.is_empty() && has_glyphs(pen, &letters);
        let colours = name.filter(|_| known).map_or(NOBODY, tint);
        disc(pen, [cx, cy, across], colours);
        if known {
            let middle = Align2::CENTER_CENTER;
            pen.bold(cx, cy, middle, &letters, size, Color32::WHITE, across);
        } else {
            pen.icon(IconKind::Artist, cx, cy, across * 0.54, Color32::WHITE);
        }
        ground = colours[0];
    }
    if let Some(photo) = photo {
        if let Some(below) = &photo.below {
            portrait(pen, [cx, cy, across], below);
        }
        portrait(pen, [cx, cy, across], photo);
        ground = photo.ground;
    }
    if let Some(response) = press {
        let r = around(cx, cy, across, across);
        pen.press_on(r, across / 2.0, response, ground);
    }
}

/// The font has these letters.
fn has_glyphs(pen: &Pen<'_>, letters: &str) -> bool {
    letters.is_ascii() || {
        let font = egui::FontId::proportional(20.0);
        pen.painter
            .fonts_mut(|fonts| letters.chars().all(|c| fonts.has_glyph(&font, c)))
    }
}

/// A disc whose colour runs from the first at the top to the second at the bottom.
fn disc(pen: &Pen<'_>, face: [f32; 3], [top, bottom]: [Color32; 2]) {
    round(pen, face, TextureId::default(), |at| {
        (WHITE_UV, top.lerp_to_gamma(bottom, at.y.clamp(0.0, 1.0)))
    });
}

/// A photo in the same disc.
fn portrait(pen: &Pen<'_>, face: [f32; 3], photo: &Photo) {
    let texture = photo.texture(pen.g.px(face[2]));
    let ink = Color32::WHITE.gamma_multiply(photo.share);
    round(pen, face, texture.id(), |at| (at, ink));
}

/// A disc with a soft edge of one pixel. `paint` gives the place in the texture and the
/// colour for a place in the square around it, from 0 to 1.
fn round(
    pen: &Pen<'_>,
    [cx, cy, across]: [f32; 3],
    texture: TextureId,
    paint: impl Fn(Pos2) -> (Pos2, Color32),
) {
    let (c, r) = (pen.g.at(cx, cy), pen.g.px(across) / 2.0);
    let steps: u32 = if r > 60.0 { 96 } else { 56 };
    let mut mesh = Mesh::with_texture(texture);
    let mut point = |at: Pos2, opacity: f32| {
        let (uv, color) = paint(((at - c) / r / 2.0 + egui::vec2(0.5, 0.5)).to_pos2());
        mesh.vertices.push(Vertex {
            pos: at,
            uv,
            color: color.gamma_multiply(opacity),
        });
    };
    // Around from the top.
    for step in 0..steps {
        let turn = std::f32::consts::TAU * step as f32 / steps as f32;
        let way = egui::vec2(turn.sin(), -turn.cos());
        point(c + way * (r - 0.5), 1.0);
        point(c + way * (r + 0.5), 0.0);
    }
    let at = |step: u32| 2 * (step % steps);
    // Bands from side to side: triangles that all meet in the middle leave gaps there.
    for step in 0..steps / 2 {
        let right = [at(step), at(step + 1)];
        let left = [at(steps - step), at(steps - step - 1)];
        mesh.add_triangle(right[0], right[1], left[1]);
        mesh.add_triangle(right[0], left[1], left[0]);
    }
    for step in 0..steps {
        let [a, b] = [at(step), at(step + 1)];
        mesh.add_triangle(a, a + 1, b);
        mesh.add_triangle(b, a + 1, b + 1);
    }
    pen.painter.add(Shape::mesh(mesh));
}

/// The digits of a number without the code of the country.
pub(super) fn number_key(number: &str) -> String {
    format::phone_digits(&format::phone_number(number))
}

/// The letter under which a name stands: `A` to `Z`, else `#`.
fn heading_of(name: &str) -> char {
    let first = name.trim_start().chars().next().unwrap_or('#');
    let plain = match first.to_lowercase().next().unwrap_or(first) {
        c @ 'a'..='z' => c,
        'à'..='æ' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì'..='ï' | 'ī' | 'į' | 'ı' => 'i',
        'ł' | 'ľ' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' | 'œ' => 'o',
        'ř' => 'r',
        'ś' | 'ş' | 'š' | 'ș' | 'ß' => 's',
        'ť' | 'ţ' | 'ț' | 'þ' => 't',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        _ => '#',
    };
    plain.to_ascii_uppercase()
}

/// The names under one letter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Section {
    pub letter: char,
    /// The place of its first name in [`Book::order`].
    pub first: usize,
    /// Where its heading begins, from the top of the list.
    pub top: f32,
}

/// What the pages need of the whole phone book.
#[derive(Debug, Default)]
pub(crate) struct Book {
    key: Option<(u64, bool)>,
    /// The contacts in the order they are shown.
    pub(super) order: Vec<usize>,
    /// Empty while only some of the contacts are there.
    pub(super) sections: Vec<Section>,
    /// All names and headings below each other.
    pub(super) height: f32,
    /// By [`number_key`]: the contacts, and which of their numbers it is.
    by_number: HashMap<String, Vec<(usize, usize)>>,
    /// The names in small letters.
    folded: Vec<String>,
    /// Who has the name that is typed, and for which text that was worked out.
    found: Option<(String, Vec<usize>)>,
}

impl Book {
    /// Takes in the contacts, when they are others than before. With `all` of them
    /// they stand under letters; an answer to a search keeps its order.
    pub(super) fn follow(&mut self, contacts: &[Contact], all: bool) {
        let mut hasher = Steady::default();
        for contact in contacts {
            contact.name.hash(&mut hasher);
            for number in &contact.numbers {
                (&number.number, &number.label).hash(&mut hasher);
            }
        }
        let key = Some((hasher.finish(), all));
        if self.key == key {
            return;
        }
        *self = Self {
            key,
            folded: contacts.iter().map(|c| c.name.to_lowercase()).collect(),
            order: (0..contacts.len()).collect(),
            ..Self::default()
        };
        for (who, contact) in contacts.iter().enumerate() {
            for (which, number) in contact.numbers.iter().enumerate() {
                let key = number_key(&number.number);
                if !key.is_empty() {
                    self.by_number.entry(key).or_default().push((who, which));
                }
            }
        }
        if all {
            let letters: Vec<char> = contacts.iter().map(|c| heading_of(&c.name)).collect();
            let folded = &self.folded;
            // What has no letter comes last, as on the phone.
            let place = |who: usize| {
                let letter = letters[who];
                (letter == '#', letter, folded[who].trim_start())
            };
            self.order.sort_by(|a, b| place(*a).cmp(&place(*b)));
            for (slot, who) in self.order.iter().enumerate() {
                let letter = letters[*who];
                if self.sections.last().is_none_or(|s| s.letter != letter) {
                    let above = self.sections.len() as f32 * LETTER_HIGH;
                    self.sections.push(Section {
                        letter,
                        first: slot,
                        top: above + slot as f32 * PERSON_ROW,
                    });
                }
            }
        }
        let headings = self.sections.len() as f32 * LETTER_HIGH;
        self.height = headings + contacts.len() as f32 * PERSON_ROW;
    }

    /// Where the row at `slot` begins, from the top of the list.
    pub(super) fn row_top(&self, slot: usize) -> f32 {
        let headings = self.sections.partition_point(|s| s.first <= slot);
        headings as f32 * LETTER_HIGH + slot as f32 * PERSON_ROW
    }

    /// The first row of which one sees something at `y` or below it.
    pub(super) fn slot_at(&self, y: f32) -> usize {
        let (mut low, mut high) = (0, self.order.len());
        while low < high {
            let middle = (low + high) / 2;
            if self.row_top(middle) + PERSON_ROW <= y {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        low
    }

    /// The section at `y`.
    pub(super) fn section_at(&self, y: f32) -> usize {
        let after = self.sections.partition_point(|s| s.top <= y);
        after.saturating_sub(1)
    }

    /// The section for a letter: its own, else the one before it.
    pub(super) fn section_of(&self, letter: char) -> usize {
        let place = |c: char| (c == '#', c);
        let before = |s: &Section| place(s.letter) <= place(letter);
        self.sections.partition_point(before).saturating_sub(1)
    }

    /// The contact with this number, and which of its numbers it is.
    pub(super) fn with_number(&self, number: &str) -> Option<(usize, usize)> {
        self.all_with(number).first().copied()
    }

    /// All contacts with this number: a family can share one.
    fn all_with(&self, number: &str) -> &[(usize, usize)] {
        let all = self.by_number.get(&number_key(number));
        all.map_or(&[], Vec::as_slice)
    }

    /// The contacts in whose name `filter` stands.
    pub(super) fn matches(&mut self, filter: &str) -> &[usize] {
        let known = self.found.as_ref().is_some_and(|(text, _)| text == filter);
        if !known {
            let wanted = filter.trim().to_lowercase();
            let has = |who: &usize| self.folded[*who].contains(&wanted);
            let found = self.order.iter().copied().filter(has).collect();
            self.found = Some((filter.to_owned(), found));
        }
        self.found.as_ref().map_or(&[], |(_, found)| found)
    }
}

/// Who has this number: the contact, else the favourite, and which of their numbers it is.
/// With a `name` only somebody who is called so. `book` has to be up to date.
pub(super) fn person<'s>(
    book: &Book,
    state: &'s ShellState,
    number: &str,
    name: Option<&str>,
) -> Option<(&'s Contact, &'s PhoneNumber)> {
    let fits = |contact: &Contact| name.is_none_or(|name| contact.name == name);
    let mut contacts = book.all_with(number).iter().filter_map(|(who, which)| {
        let contact = state.contacts.get(*who)?;
        Some((contact, contact.numbers.get(*which)?))
    });
    contacts.find(|(contact, _)| fits(contact)).or_else(|| {
        let key = number_key(number);
        let favourites = state.phone_lists.favourites.iter();
        let mut favourites = favourites.filter(|c| !key.is_empty() && fits(c));
        favourites.find_map(|contact| {
            let mut numbers = contact.numbers.iter();
            Some((contact, numbers.find(|n| number_key(&n.number) == key)?))
        })
    })
}

/// The letters of the strip beside a long phone book, and their places among `A` to
/// `Z` and `#`. All of them would be too small to read: a dot stands for those between
/// two. The letters are equally far from each other.
pub(super) const STRIP: [(char, usize); 10] = [
    ('A', 0),
    ('D', 3),
    ('G', 6),
    ('J', 9),
    ('M', 12),
    ('P', 15),
    ('S', 18),
    ('V', 21),
    ('Y', 24),
    ('#', 26),
];

/// The letter at a share of the height of the strip.
pub(super) fn strip_letter(share: f32) -> char {
    let last = STRIP.len() - 1;
    let at = (share * STRIP.len() as f32 - 0.5).clamp(0.0, last as f32);
    let before = (at as usize).min(last - 1);
    let [from, to] = [STRIP[before].1 as f32, STRIP[before + 1].1 as f32];
    let place = from + (to - from) * (at - before as f32);
    match place.round() as u8 {
        place @ 0..26 => char::from(b'A' + place),
        _ => '#',
    }
}

/// What the strip lights for a letter: the sign with this index (`true`), or the dot
/// after it.
pub(super) fn strip_mark(letter: char) -> (usize, bool) {
    let place = match letter {
        'A'..='Z' => letter as usize - 'A' as usize,
        _ => STRIP[STRIP.len() - 1].1,
    };
    let after = STRIP.partition_point(|(_, at)| *at <= place);
    let index = after.saturating_sub(1);
    (index, STRIP[index].1 == place)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ShellApp;
    use crate::screen::{PhoneTab, Screen};
    use crate::theme::contrast;
    use crate::ui::testing::demo_sized;
    use carlink_core::ipc::{ShellCommand, ShellEvent};
    use carlink_core::{CallState, CallStatus, contact_photo};
    use eframe::App as _;
    use egui::{Rect, vec2};

    fn contact(name: &str, number: &str) -> Contact {
        Contact {
            name: name.into(),
            numbers: vec![PhoneNumber {
                label: "mobile".into(),
                number: number.into(),
            }],
            address: None,
            photo: None,
        }
    }

    #[test]
    fn white_letters_stand_out_on_every_colour() {
        for ground in TINTS.iter().chain([&NOBODY]).flatten() {
            let clear = contrast(Color32::WHITE, *ground);
            assert!((4.5..=7.5).contains(&clear), "{ground:?} {clear}");
        }
    }

    #[test]
    fn the_letters_are_those_of_the_first_and_the_last_name() {
        for (name, letters) in [
            ("Ana Maria Lopez", "AL"),
            ("mom", "M"),
            ("", ""),
            ("+1 (512) 555", ""),
            ("Dr. B. Featherstone-Haugh", "BH"),
            ("Dr", "D"),
            ("Sam O'Demo", "SO"),
            ("Demo Person 12", "DP"),
            ("🎸 Élodie", "É"),
            ("Office", ""),
        ] {
            assert_eq!(initials(name), letters, "{name}");
        }
    }

    #[test]
    fn a_name_keeps_its_colour_and_names_share_the_palette() {
        assert_eq!(tint("Alex Demo"), tint(" alex demo "));
        let names = (0..80).map(|n| tint(&format!("Person {n}")));
        let used: std::collections::HashSet<_> = names.collect();
        assert!(used.len() >= 6, "{}", used.len());
    }

    #[test]
    fn the_names_stand_under_their_letters_and_each_place_is_found() {
        let names = ["1 Taxi", "bo", "Ana", "Élodie", "Ada", "Zed", "Ben"];
        let all: Vec<Contact> = names.iter().map(|n| contact(n, "5550100")).collect();
        let mut book = Book::default();
        book.follow(&all, true);
        let shown: Vec<&str> = book.order.iter().map(|i| names[*i]).collect();
        let sorted = ["Ada", "Ana", "Ben", "bo", "Élodie", "Zed", "1 Taxi"];
        assert_eq!(shown, sorted);
        let letters: String = book.sections.iter().map(|s| s.letter).collect();
        assert_eq!(letters, "ABEZ#");
        assert_eq!(book.height, 7.0 * PERSON_ROW + 5.0 * LETTER_HIGH);
        for slot in 0..names.len() {
            let top = book.row_top(slot);
            assert_eq!(book.slot_at(top + 1.0), slot);
            let section = book.sections[book.section_at(top)];
            assert!(section.first <= slot && section.top + LETTER_HIGH <= top);
        }
        assert_eq!(book.row_top(6) + PERSON_ROW, book.height);
        // A letter without a name leads to the one before it.
        for (letter, own) in [('A', 'A'), ('D', 'B'), ('Y', 'E'), ('Z', 'Z'), ('#', '#')] {
            assert_eq!(book.sections[book.section_of(letter)].letter, own);
        }
        // An answer to a search stays as it came.
        book.follow(&all, false);
        assert_eq!(book.order, [0, 1, 2, 3, 4, 5, 6]);
        assert!(book.sections.is_empty() && book.row_top(3) == 3.0 * PERSON_ROW);
    }

    #[test]
    fn a_number_finds_its_owner_also_after_a_change() {
        let mut all = vec![contact("Ana", "+1 512-555-0123"), contact("Bo", "")];
        let mut book = Book::default();
        book.follow(&all, true);
        assert_eq!(book.with_number("(512) 555-0123"), Some((0, 0)));
        assert_eq!(book.with_number(""), None);
        assert_eq!(book.matches("AN"), [0]);
        all[1].name = "Hannah".into();
        all[1].numbers[0].number = "5550199".into();
        book.follow(&all, true);
        assert_eq!(book.with_number("5550199"), Some((1, 0)));
        assert_eq!(book.matches("AN"), [0, 1]);
    }

    #[test]
    fn the_strip_goes_from_the_first_letter_to_the_last() {
        assert_eq!(strip_letter(-1.0), 'A');
        assert_eq!(strip_letter(2.0), '#');
        for (index, (letter, _)) in STRIP.into_iter().enumerate() {
            let share = (index as f32 + 0.5) / STRIP.len() as f32;
            assert_eq!(strip_letter(share), letter);
            assert_eq!(strip_mark(letter), (index, true));
        }
        // Every letter can be reached, one after the other.
        let mut all: Vec<char> = (0..=1_000).map(|n| strip_letter(n as f32 / 1e3)).collect();
        all.dedup();
        assert_eq!(String::from_iter(all), "ABCDEFGHIJKLMNOPQRSTUVWXYZ#");
        assert_eq!(strip_mark('K'), (3, false));
        assert_eq!(strip_mark('Z'), (8, false));
    }

    /// A screen of the demo, 50 ms from picture to picture.
    struct Stage {
        app: ShellApp,
        ctx: egui::Context,
        size: egui::Vec2,
        now: u64,
    }

    /// What one sees of the people: the photos and where they are, and the words.
    struct Seen {
        photos: Vec<(Rect, f32)>,
        words: Vec<(String, Rect)>,
        shapes: usize,
    }

    impl Stage {
        fn new(width: u32, set: impl Fn(&mut ShellApp)) -> Self {
            let mut stage = Self {
                app: demo_sized(&format!("{width}x882")),
                ctx: egui::Context::default(),
                size: vec2(width as f32, 882.0),
                now: 10_000,
            };
            stage.app.still_demo();
            stage.draw(vec![]);
            set(&mut stage.app);
            stage
        }

        fn draw(&mut self, events: Vec<egui::Event>) -> Seen {
            self.now += 50;
            self.app.set_clock(self.now);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                time: Some(self.now as f64 / 1e3),
                events,
                ..egui::RawInput::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
            out.textures_delta.clear();
            let mut seen = Seen {
                photos: Vec::new(),
                words: Vec::new(),
                shapes: out.shapes.len(),
            };
            let named = self.ctx.tex_manager();
            for shape in &out.shapes {
                match &shape.shape {
                    Shape::Mesh(mesh) => {
                        let texture = named.read().meta(mesh.texture_id).cloned();
                        if texture.is_some_and(|t| t.name == "photo") {
                            let share = f32::from(mesh.vertices[0].color.a()) / 255.0;
                            seen.photos.push((mesh.calc_bounds(), share));
                        }
                    }
                    Shape::Text(text) => {
                        let words = text.galley.text().to_owned();
                        seen.words.push((words, text.visual_bounding_rect()));
                    }
                    _ => {}
                }
            }
            seen
        }

        /// Draws until every photo has come and is there as a whole.
        fn rest(&mut self) -> Seen {
            for _ in 0..500 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                self.draw(vec![]);
                if !self.app.photos.busy() {
                    break;
                }
            }
            for _ in 0..8 {
                self.draw(vec![]);
            }
            self.draw(vec![])
        }
    }

    fn says(seen: &Seen, what: &str) -> bool {
        seen.words.iter().any(|(words, _)| words == what)
    }

    fn call(app: &mut ShellApp, status: CallStatus, number: Option<&str>) {
        app.show_event(ShellEvent::Call(CallState {
            phone_connected: true,
            status,
            name: Some("Alex Demo".into()),
            number: number.map(Into::into),
            photo: crate::demo::photos::of("Alex Demo").filter(|_| number.is_none()),
            ..CallState::default()
        }));
    }

    #[test]
    fn a_photo_takes_the_place_of_the_letters_and_moves_nothing() {
        type Set = fn(&mut ShellApp);
        let pages: [(&str, usize, f32, Set); 8] = [
            ("favourites", 3, 160.0, |app| app.open(Screen::Phone)),
            ("recent calls", 5, 76.0, |app| {
                app.open(Screen::Phone);
                app.stack.phone = PhoneTab::Recents;
            }),
            ("contacts", 2, 76.0, |app| {
                app.open(Screen::Phone);
                app.stack.phone = PhoneTab::Contacts;
            }),
            ("contact", 1, 220.0, |app| {
                assert!(app.show_page("phone-contact"));
            }),
            ("call", 1, 164.0, |app| {
                app.open(Screen::Phone);
                call(app, CallStatus::Active, None);
            }),
            ("a call that rings", 1, 164.0, |app| {
                app.open(Screen::Phone);
                call(app, CallStatus::Incoming, None);
            }),
            ("card of a call", 1, 108.0, |app| {
                app.open(Screen::Home);
                call(app, CallStatus::Incoming, None);
            }),
            // The daemon did not name the photo: the contact with this number has it.
            ("card over an app", 1, 96.0, |app| {
                let app_id = carlink_core::AppId::Waze;
                app.show_event(ShellEvent::Foreground { app: app_id });
                call(app, CallStatus::Incoming, Some("5125550123"));
            }),
        ];
        for width in [1334, 1920] {
            for (name, least, across, set) in pages {
                let mut stage = Stage::new(width, set);
                let before = stage.draw(vec![]);
                assert!(before.photos.is_empty(), "{width} {name}");
                assert!(says(&before, "AD"), "{width} {name}: {:?}", before.words);
                let after = stage.rest();
                assert!(after.photos.len() >= least, "{width} {name}");
                assert!(!says(&after, "AD"), "{width} {name}");
                for (place, share) in &after.photos {
                    assert_eq!(*share, 1.0, "{width} {name}");
                    // With the soft edge. A row of favourites that is alone is larger.
                    let edge = place.width();
                    let alone = name == "favourites" && (edge - 211.0).abs() < 0.6;
                    assert!((edge - across - 1.0).abs() < 0.6 || alone, "{name} {edge}");
                    assert!((edge - place.height()).abs() < 0.1, "{name}");
                }
                let words = |seen: &Seen| {
                    let all = seen.words.iter().filter(|(w, _)| w.chars().count() > 2);
                    // The time of the call goes on.
                    let all = all.filter(|(w, _)| !w.contains(':'));
                    all.map(|(w, r)| format!("{w} {r:?}")).collect::<Vec<_>>()
                };
                // The home screen goes when the app comes.
                let (before, after) = (words(&before), words(&after));
                let stays = after.iter().all(|w| before.contains(w));
                assert!(stays && after.len() > 1, "{name} {before:?} {after:?}");
            }
        }
    }

    #[test]
    fn a_photo_that_does_not_come_leaves_the_letters() {
        let nowhere = contact_photo::address(&[0xAB; contact_photo::HASH_BYTES]);
        for data in [None, Some("bm8gcGljdHVyZQ==".to_owned())] {
            let mut stage = Stage::new(1334, |app| app.open(Screen::Phone));
            stage.rest();
            for favourite in &mut stage.app.state.phone_lists.favourites {
                favourite.photo = Some(nowhere.clone());
            }
            stage.draw(vec![]);
            let answer = (nowhere.clone(), data);
            stage.app.state.pictures.push(answer);
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                stage.draw(vec![]);
            }
            let seen = stage.draw(vec![]);
            assert!(seen.photos.is_empty());
            assert!(says(&seen, "AD") && says(&seen, "SS") && says(&seen, "MF"));
        }
    }

    #[test]
    fn a_new_photo_comes_softly_and_one_that_is_known_at_once() {
        for reduced in [false, true] {
            let mut stage = Stage::new(1334, |_| {});
            stage.app.motion.set_instant(false);
            if let Some(settings) = &mut stage.app.state.settings {
                settings.look.reduce_motion = reduced;
            }
            // The page is there before the photos: it comes softly itself.
            let lists = stage.app.state.phone_lists.clone();
            for favourite in &mut stage.app.state.phone_lists.favourites {
                favourite.photo = None;
            }
            stage.app.open(Screen::Phone);
            for _ in 0..20 {
                assert!(stage.draw(vec![]).photos.is_empty());
            }
            stage.app.state.phone_lists = lists;
            let mut shares = Vec::new();
            for _ in 0..400 {
                let seen = stage.draw(vec![]);
                shares.extend(seen.photos.iter().map(|(_, share)| *share));
                if shares.last().is_some_and(|last| *last >= 1.0) {
                    break;
                }
            }
            assert_eq!(shares.iter().any(|s| *s < 1.0), !reduced, "{shares:?}");
            stage.rest();
            // The same people on another page.
            stage.app.stack.phone = PhoneTab::Recents;
            let seen = stage.draw(vec![]);
            assert!(seen.photos.iter().all(|(_, share)| *share == 1.0));
            assert!(seen.photos.len() >= 4);
        }
    }

    /// Mom has a photo, and Dad has none and shares a number with her.
    fn family(app: &mut ShellApp) {
        app.open(Screen::Phone);
        app.state.expected.contacts = None;
        app.state.phone_lists.favourites.clear();
        app.state.phone_lists.calls.clear();
        let mom = Contact {
            photo: crate::demo::photos::of("Mom"),
            ..contact("Mom", "5125550100")
        };
        let mut dad = contact("Dad", "5125550100");
        dad.numbers.extend(contact("", "5125550101").numbers);
        app.state.contacts = vec![mom, dad];
    }

    fn family_call(name: &str, photo: Option<String>) -> CallState {
        CallState {
            phone_connected: true,
            status: CallStatus::Active,
            name: Some(name.into()),
            number: Some("5125550100".into()),
            photo,
            ..CallState::default()
        }
    }

    #[test]
    fn who_shares_a_number_does_not_share_the_photo() {
        type Set = fn(&mut ShellApp, &str);
        let places: [(&str, Set); 3] = [
            ("call", |app, name| {
                app.show_event(ShellEvent::Call(family_call(name, None)));
            }),
            ("contact", |app, name| {
                let mut all = app.state.contacts.iter();
                app.contact_shown = all.find(|c| c.name == name).cloned();
            }),
            ("recent call", |app, name| {
                app.stack.phone = PhoneTab::Recents;
                app.state.phone_lists.calls = vec![carlink_core::CallRecord {
                    name: Some(name.into()),
                    number: Some("5125550100".into()),
                    ..Default::default()
                }];
                app.state.recent_calls.clear();
            }),
        ];
        for (what, set) in places {
            for (name, photos) in [("Mom", 1), ("Dad", 0)] {
                let mut stage = Stage::new(1334, |app| {
                    family(app);
                    set(app, name);
                });
                let seen = stage.rest();
                assert!(says(&seen, name), "{what} {name}: {:?}", seen.words);
                assert_eq!(seen.photos.len(), photos, "{what} {name}");
            }
        }
    }

    #[test]
    fn a_recent_call_has_the_photo_that_the_contact_has_now() {
        let mut stage = Stage::new(1334, |app| {
            family(app);
            app.stack.phone = PhoneTab::Recents;
            app.state.recent_calls.clear();
            // The daemon does not have this one any more.
            let gone = contact_photo::address(&[0xAB; contact_photo::HASH_BYTES]);
            let mut call = family_call("Mom", Some(gone));
            app.show_event(ShellEvent::Call(call.clone()));
            call.status = CallStatus::Idle;
            app.show_event(ShellEvent::Call(call));
        });
        let seen = stage.rest();
        assert!(says(&seen, "Mom"), "{:?}", seen.words);
        assert_eq!(seen.photos.len(), 1);
    }

    #[test]
    fn photos_that_come_later_reach_the_contacts_that_are_open() {
        let mut stage = Stage::new(1334, |app| {
            app.open(Screen::Phone);
            app.stack.phone = PhoneTab::Contacts;
        });
        stage.rest();
        for contact in &mut stage.app.state.contacts {
            contact.photo = None;
        }
        assert!(stage.rest().photos.is_empty());
        let moved = stage.app.state.contacts_changed;
        let mut lists = stage.app.state.phone_lists.clone();
        lists.photos += 1;
        stage.app.show_event(ShellEvent::PhoneLists(lists));
        assert!(!stage.rest().photos.is_empty());
        assert_eq!(stage.app.state.contacts_changed, moved);
        // It is asked once.
        stage.app.sent.clear();
        stage.rest();
        let asks = |c: &ShellCommand| {
            matches!(
                c,
                ShellCommand::Call(carlink_core::ipc::CallCommand::FindContacts { .. })
            )
        };
        assert!(!stage.app.sent.iter().any(asks));
    }

    #[test]
    fn a_photo_that_changes_shows_no_letters() {
        let mut stage = Stage::new(1334, |app| app.open(Screen::Phone));
        stage.app.motion.set_instant(false);
        let before = stage.rest();
        assert!(!says(&before, "AD"));
        stage.app.state.phone_lists.favourites[0].photo = crate::demo::photos::of("Kira Sample");
        let mut comes = false;
        for _ in 0..60 {
            let seen = stage.draw(vec![]);
            assert!(!says(&seen, "AD"));
            comes |= seen.photos.len() > before.photos.len();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(comes, "one over the other");
        assert_eq!(stage.draw(vec![]).photos.len(), before.photos.len());
    }

    #[test]
    fn the_photo_on_the_small_card_begins_where_the_button_does() {
        for width in [1334, 1920] {
            let mut stage = Stage::new(width, |app| {
                let waze = carlink_core::AppId::Waze;
                app.show_event(ShellEvent::Foreground { app: waze });
                call(app, CallStatus::Incoming, None);
            });
            let seen = stage.rest();
            let button = crate::ui::overlay::small_card_button(&stage.app.layout(width, 882));
            let photo = seen.photos[0].0;
            // The soft edge is half a pixel.
            let off = (photo.left() + 0.5 - button.left()).abs();
            assert!(off < 1.0, "{width}: {photo:?} {button:?}");
        }
    }

    #[test]
    fn a_finger_on_a_photo_is_seen() {
        let mut stage = Stage::new(1334, |app| app.open(Screen::Phone));
        let rest = stage.rest();
        let at = rest.photos[0].0.center();
        let held = stage.draw(vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let held = held.shapes.max(stage.draw(vec![]).shapes);
        assert!(held > rest.shapes, "{held} {}", rest.shapes);
    }

    /// A phone book with 828 names, all with a photo.
    fn whole_book(app: &mut ShellApp) {
        app.open(Screen::Phone);
        app.stack.phone = PhoneTab::Contacts;
        app.state.expected.contacts = None;
        app.state.contacts = (0..828_usize)
            .map(|n| {
                let mut hash = [7; contact_photo::HASH_BYTES];
                hash[..8].copy_from_slice(&n.to_be_bytes());
                Contact {
                    photo: Some(contact_photo::address(&hash)),
                    ..contact(&format!("Person {n:03}"), &format!("5125{n:06}"))
                }
            })
            .collect();
    }

    #[test]
    fn who_flies_past_is_not_asked_for() {
        let mut stage = Stage::new(1920, whole_book);
        stage.draw(vec![]);
        for n in 1..100 {
            stage.app.list.put(n as f32 * 700.0);
            stage.draw(vec![]);
        }
        let known = stage.app.photos.known();
        assert!(known < 20, "{known} of the names that flew past");
        // Where it comes to rest they are asked for, and a few beside them.
        for _ in 0..3 {
            stage.draw(vec![]);
        }
        let more = stage.app.photos.known() - known;
        assert!((6..=20).contains(&more), "{more}");
    }

    #[test]
    #[ignore = "only measures"]
    fn time_to_draw_a_list_full_of_photos() {
        let file = crate::demo::photos::of("Alex Demo").expect("one");
        let file = crate::demo::photos::file(&file);
        let mut stage = Stage::new(1920, whole_book);
        let (mut longest, mut photos) = (0.0_f64, 0);
        for n in 0..600 {
            stage.app.list.put(n as f32 * 60.0);
            for contact in &stage.app.state.contacts {
                let url = contact.photo.clone().expect("one");
                if stage.app.photos.waits(&url) {
                    stage.app.state.pictures.push((url, file.clone()));
                }
            }
            let begin = std::time::Instant::now();
            photos += stage.draw(vec![]).photos.len();
            if n > 2 {
                longest = longest.max(begin.elapsed().as_secs_f64() * 1e3);
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        println!("{longest:.2} ms at most, {photos} photos drawn");
        assert!(longest < 33.0, "{longest:.2} ms at most");
        assert!(photos > 1_000, "{photos}");
    }
}
