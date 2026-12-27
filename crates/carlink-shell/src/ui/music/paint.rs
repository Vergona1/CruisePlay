//! What the music pages draw with: covers, signs, pills and lines.

use super::*;

pub(super) fn kind_word(kind: MusicKind) -> &'static str {
    match kind {
        MusicKind::Track => "Song",
        MusicKind::Album => "Album",
        MusicKind::Playlist => "Playlist",
        MusicKind::Artist => "Artist",
        MusicKind::Show => "Podcast",
        MusicKind::Episode => "Episode",
    }
}

/// Stands for a cover: a sign on a rounded tile.
pub(super) fn paint_mark(pen: &Pen<'_>, r: Rect, icon: IconKind, radius: f32) {
    // Rows and tiles are raised: on that ground it must still be seen.
    pen.fill(r, radius, pen.p.surface_hi);
    let (c, small) = (r.center(), r.width() <= lists::TILE_COVER);
    let share = if small { 0.5 } else { 0.42 };
    pen.icon(icon, c.x, c.y, r.width() * share, pen.p.text_dim);
}

/// Draws the cover, or something in its place.
pub(super) fn paint_cover(
    pen: &Pen<'_>,
    cover: Option<&Cover>,
    kind: MusicKind,
    uri: &str,
    r: Rect,
    radius: f32,
) {
    let radius = if kind == MusicKind::Artist {
        r.width() / 2.0
    } else {
        radius
    };
    if uri == MusicPage::LIKED {
        paint_liked_cover(&pen.painter, pen.g.rect(r), pen.g.px(radius));
    } else if let Some(cover) = cover {
        covers::paint(&pen.painter, &cover.sharp, pen.g.rect(r), pen.g.px(radius));
    } else {
        paint_mark(pen, r, IconKind::Music, radius);
    }
}

/// The liked songs: violet above, pale blue below on the right, and a heart.
pub(super) fn paint_liked_cover(painter: &Painter, rect: Rect, radius: f32) {
    let (dark, light) = (
        Color32::from_rgb(0x4A, 0x24, 0xE0),
        Color32::from_rgb(0xA6, 0xCB, 0xDC),
    );
    let inner = rect.shrink(radius);
    let mut mesh = Mesh::default();
    let mut corner = |at: Pos2| {
        let far = (at - rect.min) / rect.size();
        mesh.colored_vertex(at, dark.lerp_to_gamma(light, (far.x + far.y) / 2.0));
    };
    corner(rect.center());
    for (i, at) in [
        inner.right_bottom(),
        inner.left_bottom(),
        inner.left_top(),
        inner.right_top(),
    ]
    .into_iter()
    .enumerate()
    {
        for step in 0..=6 {
            let turn = (i as f32 + step as f32 / 6.0) * std::f32::consts::FRAC_PI_2;
            corner(at + vec2(turn.cos(), turn.sin()) * radius);
        }
    }
    for i in 1..=28 {
        mesh.add_triangle(0, i, i % 28 + 1);
    }
    painter.add(mesh);
    let mark = Rect::from_center_size(rect.center(), rect.size() * 0.42);
    icons::paint(painter, IconKind::Heart, mark, Color32::WHITE);
}

/// A tick on a disc when the song is liked, a plus in a ring when it is not. A dim ring
/// without a sign says that this is not known. `disc` and `check` are the colours of the
/// tick.
pub(super) fn paint_liked(
    pen: &Pen<'_>,
    cx: f32,
    cy: f32,
    side: f32,
    liked: Option<bool>,
    (disc, check): (Color32, Color32),
) {
    let (centre, radius) = (pen.g.at(cx, cy), pen.g.px(side / 2.0));
    if liked == Some(true) {
        pen.painter.circle_filled(centre, radius, disc);
        // Heavier than the sign alone, which is thin on so small a disc.
        let at = |x: f32, y: f32| pen.g.at(cx + x * side, cy + y * side);
        let line = [at(-0.23, 0.03), at(-0.07, 0.19), at(0.24, -0.17)];
        let stroke = egui::Stroke::new(pen.g.px(side * 0.085), check);
        for end in line {
            pen.painter.circle_filled(end, stroke.width / 2.0, check);
        }
        pen.painter.add(egui::Shape::line(line.to_vec(), stroke));
    } else {
        let known = liked.is_some();
        let ink = if known {
            pen.p.text
        } else {
            pen.p.text_dim.gamma_multiply(0.45)
        };
        let ring = egui::Stroke::new((radius * 0.14).max(1.5), ink);
        let radius = radius - ring.width / 2.0;
        pen.painter.circle_stroke(centre, radius, ring);
        if known {
            pen.icon(IconKind::Plus, cx, cy, side * 0.62, ink);
        }
    }
}

/// The second line of something on a shelf, unless it only repeats what it is or
/// where it stands.
pub(super) fn below_name<'i>(item: &'i MusicItem, shelf: &str) -> Option<&'i str> {
    let below = item.subtitle.as_deref()?.trim();
    let known = [kind_word(item.kind), shelf.trim()];
    let repeats = known.iter().any(|word| word.eq_ignore_ascii_case(below));
    (!below.is_empty() && !repeats).then_some(below)
}

/// The words below a cover of a shelf: a name and a line, or a name on two lines.
pub(super) fn draw_caption(ink: &Pen<'_>, art: Rect, pitch: f32, item: &MusicItem, shelf: &str) {
    let (left, room) = (art.left(), pitch - lists::SHELF_NAME_GAP);
    let (align, p) = (Align2::LEFT_CENTER, &ink.p);
    let line = |y: f32, text: &str, size: f32, colour: Color32| {
        ink.text(left, art.bottom() + y, align, text, size, colour, room);
    };
    if let Some(below) = below_name(item, shelf) {
        line(28.0, &item.title, CONTROL, p.text);
        return line(68.0, below, SMALL_TEXT, p.text_dim);
    }
    let title = widgets::one_line(item.title.chars());
    let fits = |text: &str| ink.width(text, CONTROL) <= room;
    let (first, rest) = rows::split_line(title.trim(), fits);
    line(28.0, first, CONTROL, p.text);
    line(70.0, rest, CONTROL, p.text);
}

/// Two bars, or a triangle; `size` 1 is that of the player.
pub(super) fn paint_pause(pen: &Pen<'_>, cx: f32, cy: f32, size: f32, playing: bool, ink: Color32) {
    if !playing {
        return pen.icon(IconKind::Play, cx, cy, PLAY_SIDE * size, ink);
    }
    let (whole, bar) = (playing::PAUSE * size, 19.0 * size);
    for x in [cx - whole.x / 2.0, cx + whole.x / 2.0 - bar] {
        pen.fill(area(x, cy - whole.y / 2.0, bar, whole.y), 5.0 * size, ink);
    }
}

/// Bars of [`paint_level`], as parts of its side: how high they are while music plays, how
/// high while it pauses, how wide, and from one to the next.
const LEVEL: [f32; 4] = [0.45, 1.0, 0.7, 0.35];
const LEVEL_PAUSED: f32 = 0.36;
const LEVEL_WIDE: f32 = 0.16;
const LEVEL_PITCH: f32 = 0.28;

/// Marks the song of now in a list: the bars of a level, low and even while it pauses.
/// It stands still, so that nothing is drawn again for it.
pub(super) fn paint_level(pen: &Pen<'_>, c: Pos2, side: f32, playing: bool, ink: Color32) {
    for (i, high) in LEVEL.into_iter().enumerate() {
        let high = if playing { high } else { LEVEL_PAUSED };
        let x = c.x + side * LEVEL_PITCH * (i as f32 - 1.5);
        let wide = side * LEVEL_WIDE;
        pen.fill(around(x, c.y, wide, side * high), wide / 2.0, ink);
    }
}

/// A control without words, on a pill no wider than `room`: the active one is dark
/// on a light pill, and the other way round by day.
pub(super) fn paint_control(
    pen: &Pen<'_>,
    cx: f32,
    cy: f32,
    room: f32,
    icon: IconKind,
    on: bool,
    response: &egui::Response,
) {
    let pill = around(cx, cy, playing::LOWER.x.min(room), playing::LOWER.y);
    let radius = playing::LOWER.y / 2.0;
    let (fill, ink) = if on {
        pen.fill(pill, radius, pen.p.text);
        (pen.p.text, pen.p.background)
    } else {
        (pen.p.background, pen.p.text)
    };
    pen.press_on(pill, radius, response, fill);
    pen.icon(icon, cx, cy, 52.0, ink);
}

/// A round button of glass at the height of the title, with a sign `side` wide.
pub(super) fn round(pen: &Pen<'_>, cx: f32, icon: IconKind, side: f32, salt: &str) -> bool {
    let size = playing::QUEUE_ROUND;
    let r = around(cx, frame::TITLE_CY, size, size);
    let response = pen.hit(r, salt);
    pen.glass(r, size / 2.0);
    pen.press(r, size / 2.0, &response);
    pen.icon(icon, cx, frame::TITLE_CY, side, pen.p.text);
    response.clicked()
}

/// A pill of glass with a word, a sign or both in its middle. The chosen one is lighter.
/// `reach` is the part of it that takes the tap.
pub(super) fn pill(
    pen: &Pen<'_>,
    r: Rect,
    what: (Option<IconKind>, &str),
    on: bool,
    reach: Option<Rect>,
    salt: impl std::hash::Hash + std::fmt::Debug,
) -> bool {
    pill_of(pen, r, what, CONTROL, on, reach, salt)
}

/// Width of a pill that has room for its sign and its word of `size`.
pub(super) fn pill_width(pen: &Pen<'_>, word: &str, size: f32) -> f32 {
    pen.width_bold(word, size) + (PILL_SIGN + PILL_SPACE) * size / CONTROL + pill_ends(size)
}

/// What stays free at both ends of a pill together.
fn pill_ends(size: f32) -> f32 {
    if size < CONTROL { 28.0 } else { 36.0 }
}

/// The same pill with a word of any size.
pub(super) fn pill_of(
    pen: &Pen<'_>,
    r: Rect,
    (icon, word): (Option<IconKind>, &str),
    size: f32,
    on: bool,
    reach: Option<Rect>,
    salt: impl std::hash::Hash + std::fmt::Debug,
) -> bool {
    let radius = r.height() / 2.0;
    if on {
        pen.fill(r, radius, pen.p.surface_hi);
        pen.edge(r, radius);
    } else {
        pen.glass(r, radius);
    }
    let response = reach.map(|reach| pen.hit(reach, salt));
    if let Some(response) = &response {
        pen.press(r, radius, response);
    }
    let c = r.center();
    let (side, gap) = match (icon, word) {
        (None, _) => (0.0, 0.0),
        (_, "") => (PILL_SIGN, 0.0),
        _ => (PILL_SIGN * size / CONTROL, PILL_SPACE * size / CONTROL),
    };
    let room = r.width() - pill_ends(size) - side - gap;
    let words = pen.width_bold(word, size).min(room);
    let left = c.x - (side + gap + words) / 2.0;
    if let Some(icon) = icon {
        pen.icon(icon, left + side / 2.0, c.y, side, pen.p.text);
    }
    let (x, align) = (left + side + gap, Align2::LEFT_CENTER);
    pen.bold(x, c.y, align, word, size, pen.p.text, room + 2.0);
    response.is_some_and(|r| r.clicked())
}

/// Edge of the sign on a pill, and from it to the word.
const PILL_SIGN: f32 = 42.0;
const PILL_SPACE: f32 = 12.0;

/// The line between two rows, `y` below the upper one.
pub(super) fn divide(pen: &Pen<'_>, left: f32, right: f32, y: f32) {
    let (from, to) = (pen.g.at(left, y), pen.g.at(right, y));
    let line = Rect::from_min_size(
        pos2(from.x, from.y.round()),
        vec2(to.x - from.x, frame::LINE),
    );
    pen.painter.rect_filled(line, 0.0, pen.p.edge);
}

/// What an address stands for.
pub(super) fn kind_of(uri: &str) -> Option<MusicKind> {
    Some(match uri.split(':').nth(1)? {
        "track" => MusicKind::Track,
        "album" => MusicKind::Album,
        "artist" => MusicKind::Artist,
        "playlist" => MusicKind::Playlist,
        "show" => MusicKind::Show,
        "episode" => MusicKind::Episode,
        _ => return None,
    })
}

/// "1.2×".
pub(super) fn speed_word(percent: u16) -> String {
    let (whole, part) = (percent / 100, percent % 100);
    match part {
        0 => format!("{whole}×"),
        _ if part % 10 == 0 => format!("{whole}.{}×", part / 10),
        _ => format!("{whole}.{part:02}×"),
    }
}

/// What is left of the sleep timer. A minute that has begun counts.
pub(super) fn sleep_word(left: SleepLeft, episode: bool) -> String {
    match left {
        SleepLeft::After { seconds } => format!("{} min", seconds.div_ceil(60).max(1)),
        SleepLeft::EndOfItem if episode => "End of episode".to_owned(),
        SleepLeft::EndOfItem => "End of song".to_owned(),
    }
}
