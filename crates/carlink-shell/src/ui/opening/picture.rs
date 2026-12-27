//! What an app that opens looks like. One idea: its icon settles in, and a quiet light in
//! the colour of the app breathes behind it. Below it the name, and a slim bar in the
//! same colour. Nothing here is worked out twice that stays the same: the light is one
//! small picture that is drawn larger and tinted.

use egui::{
    Align2, Color32, ColorImage, Context, Painter, Pos2, Rect, TextureOptions, Ui, Vec2, pos2, vec2,
};

use super::{Face, Opening};
use crate::app::{ShellApp, UiAction};
use crate::background::smooth;
use crate::layout::Layout;
use crate::motion;
use crate::sizes::{self, home as size};
use crate::theme::{self, Palette};
use crate::ui::home::paint_app;
use crate::ui::widgets::{self, Look, hit};

/// How long the icon takes to settle in, and the words of a failure to come, ms.
pub(super) const SETTLE_MS: u64 = 420;
/// It begins this much smaller, and grows this much on its way into the app.
const SMALLER: f32 = 0.10;
const LARGER: f32 = 0.05;
/// The next app takes over the picture of the one before in this time, ms.
const SWAP_MS: u64 = 240;
/// A line that comes or goes, ms.
const LINE_MS: u64 = 300;
/// One breath of the light, ms.
const BREATH_MS: u64 = 3_400;
/// How far the light reaches, and how strong it is after breathing out and in.
const LIGHT: f32 = 760.0;
const STRENGTH: [f32; 2] = [0.20, 0.40];
/// It also grows by this share.
const GROWS: f32 = 0.08;
/// Edge of the picture of the light, px.
const LIGHT_PX: usize = 256;
/// The noise in it, of 255: when the light is weak a step of the screen's colours is that
/// much.
const NOISE: f32 = 5.0;
/// How much of the ground is the light of the app; the rest is the colour of the night.
const TINT: f32 = 0.055;
/// The light and the bar have at least this contrast to the ground.
const CLEAR: f64 = 4.5;

/// From the middle of the screen up to the middle of the icon.
const ICON_UP: f32 = 80.0;
/// From the lower edge of the icon down to the middle of its name, of the bar and of the
/// line below it.
const NAME_BELOW: f32 = 68.0;
const BAR_BELOW: f32 = 134.0;
const LINE_BELOW: f32 = 192.0;
/// The same for what a failure says and offers.
const WHY_BELOW: f32 = 124.0;
const BUTTONS_BELOW: f32 = 248.0;
const BUTTON: f32 = 260.0;
/// The bar.
pub(crate) const BAR: Vec2 = vec2(340.0, 8.0);

/// The colour of an app that shines.
fn light_of(ctx: &Context, app: &carlink_core::AppId) -> Color32 {
    let own = || crate::app_icons::get(ctx, app).map(|own| own.tone);
    let light = theme::app_light(app).or_else(own);
    clear(light.unwrap_or(theme::PLAIN_LIGHT))
}

/// The same colour, as bright as it must be to be seen on the night.
fn clear(colour: Color32) -> Color32 {
    let night = Palette::DARK.background;
    (0..=20)
        .map(|step| colour.lerp_to_gamma(Color32::WHITE, step as f32 / 20.0))
        .find(|c| theme::contrast(*c, night.lerp_to_gamma(*c, TINT)) >= CLEAR)
        .unwrap_or(Color32::WHITE)
}

/// The ground of the picture: the night with a breath of the light.
fn ground(light: Color32) -> Color32 {
    Palette::DARK.background.lerp_to_gamma(light, TINT)
}

/// The light, white: strong in the middle and nothing at its rim. The noise keeps it from
/// showing rings.
fn light() -> ColorImage {
    let middle = (LIGHT_PX as f32 - 1.0) / 2.0;
    let mut noise = 0x9E37_79B9_u32;
    let pixels = (0..LIGHT_PX * LIGHT_PX).map(|i| {
        let (x, y) = ((i % LIGHT_PX) as f32, (i / LIGHT_PX) as f32);
        let far = vec2(x - middle, y - middle).length() / middle;
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let share = (1.0 - smooth(far)).powf(1.6);
        let grain = ((noise % 1_000) as f32 / 1_000.0 - 0.5) * NOISE;
        // None at the rim, where it would draw the edge of the picture.
        let alpha = share * 252.0 + grain * (share * 20.0).min(1.0);
        Color32::from_white_alpha(alpha.round().clamp(0.0, 255.0) as u8)
    });
    ColorImage::new([LIGHT_PX, LIGHT_PX], pixels.collect())
}

/// How much of a time that began at `since` is over, softly at both ends.
fn passed(since: u64, ms: u64, now: u64) -> f32 {
    smooth(now.saturating_sub(since) as f32 / ms as f32)
}

/// Where the parts of the picture are.
struct Places {
    icon: Rect,
    scale: f32,
}

impl Places {
    fn new(l: &Layout) -> Self {
        let middle = l.beside_dock().center();
        let side = l.px(size::ICON);
        let icon = middle - vec2(0.0, l.px(ICON_UP));
        Self {
            icon: Rect::from_center_size(icon, Vec2::splat(side)),
            scale: l.px(1.0),
        }
    }

    fn below(&self, down: f32) -> Pos2 {
        pos2(self.icon.center().x, self.icon.bottom() + down * self.scale)
    }

    fn bar(&self) -> Rect {
        Rect::from_center_size(self.below(BAR_BELOW), BAR * self.scale)
    }
}

/// The icon, `by` times as large.
fn icon(painter: &Painter, face: &Face, rect: Rect, by: f32, share: f32) {
    let mark = motion::mark_on(painter);
    paint_app(painter, &face.tile, face.icon, rect, share);
    motion::scale(painter, mark, rect.center(), by);
}

/// The bar, `full` of it in the colour of the app.
fn bar(painter: &Painter, rect: Rect, full: f32, light: Color32, share: f32) {
    let round = rect.height() / 2.0;
    let track = Color32::WHITE.gamma_multiply(0.14 * share);
    painter.rect_filled(rect, round, track);
    // It begins as a dot.
    let width = rect.height() + (rect.width() - rect.height()) * full;
    let filled = Rect::from_min_size(rect.min, vec2(width, rect.height()));
    painter.rect_filled(filled, round, light.gamma_multiply(share));
}

impl ShellApp {
    /// The picture between a tap on an app and the app itself, in the colour of the app:
    /// always a dark one, like the strip beside it. Until it is there our screen shows,
    /// and takes no taps.
    pub(crate) fn draw_opening(&self, ui: &mut Ui, l: &Layout, a: &mut Vec<UiAction>) {
        let Some(opening) = &self.opening else { return };
        let area = l.beside_dock();
        let _ = hit(ui, area, "opening");
        let now = self.motion.now();
        let share = opening.share(now);
        if share <= 0.0 {
            return;
        }
        let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        let (mark, places) = (motion::mark(ui), Places::new(l));
        let face = &opening.face;
        let light = light_of(painter.ctx(), &face.tile);
        // The app before this one makes room.
        let before = opening.before.as_ref();
        let own = before.map_or(1.0, |(_, at)| passed(*at, SWAP_MS, now));
        let old = before.filter(|_| own < 1.0).map(|(face, _)| face);
        let under = old.map_or(light, |old| light_of(painter.ctx(), &old.tile));
        painter.rect_filled(area, 0.0, ground(under).lerp_to_gamma(ground(light), own));
        if let Some(old) = old {
            icon(&painter, old, places.icon, 1.0, 1.0 - own);
        }

        // What loads goes before the words of a failure come.
        let failed = opening.failed.map_or(0.0, |at| passed(at, SETTLE_MS, now));
        let loads = own * (1.0 - failed * 2.0).max(0.0);
        let rest = opening.rest(now);
        self.paint_light(&painter, opening, &places, light, loads, now);
        let by = if self.motion.reduced() {
            1.0
        } else {
            let since = before.map_or(opening.from, |(_, at)| *at);
            let small = SMALLER * (1.0 - passed(since, SETTLE_MS, now));
            1.0 - small + LARGER * (1.0 - rest)
        };
        icon(&painter, face, places.icon, by, own);
        if loads > 0.0 {
            let ink = Palette::DARK.text.gamma_multiply(loads);
            self.line(&painter, l, &places, &face.title, NAME_BELOW, ink);
            bar(
                &painter,
                places.bar(),
                opening.progress.at(now),
                light,
                loads,
            );
            let calm = self.says_that_it_opens(opening, now) * loads;
            if calm > 0.0 {
                let ink = Palette::DARK.text_dim.gamma_multiply(calm);
                self.line(&painter, l, &places, "It opens by itself", LINE_BELOW, ink);
            }
        }
        let words = (failed * 2.0 - 1.0).max(0.0);
        if words > 0.0 {
            let from = motion::mark(ui);
            self.draw_failure(ui, &painter, l, &places, opening, a);
            motion::shift(ui, from, Vec2::ZERO, words);
        }
        motion::shift(ui, mark, Vec2::ZERO, share * rest);
    }

    fn paint_light(
        &self,
        painter: &Painter,
        opening: &Opening,
        places: &Places,
        light_colour: Color32,
        share: f32,
        now: u64,
    ) {
        if share <= 0.0 {
            return;
        }
        let breath = if self.motion.reduced() {
            0.5
        } else {
            // It begins with breathing in.
            let gone = now.saturating_sub(opening.from) % BREATH_MS;
            let turn = gone as f32 / BREATH_MS as f32 * std::f32::consts::TAU;
            0.5 - 0.5 * turn.cos()
        };
        let picture = self.light.get_or_init(|| {
            let ctx = painter.ctx();
            ctx.load_texture("opening light", light(), TextureOptions::LINEAR)
        });
        let side = LIGHT * places.scale * (1.0 + GROWS * breath);
        let rect = Rect::from_center_size(places.icon.center(), Vec2::splat(side));
        let strength = STRENGTH[0] + (STRENGTH[1] - STRENGTH[0]) * breath;
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let tint = light_colour.gamma_multiply(strength * share);
        painter.image(picture.id(), rect, whole, tint);
    }

    /// How much one sees of the line that the app comes by itself: only the start of
    /// Android takes so long that somebody may want to do something else.
    fn says_that_it_opens(&self, opening: &Opening, now: u64) -> f32 {
        let since = self.state.android_since;
        if opening.android_starts(&self.state).is_some() {
            // With the picture, or a little after it.
            let late = since > opening.from;
            return if late {
                passed(since, LINE_MS, now)
            } else {
                1.0
            };
        }
        let waited = opening.app.is_android() && since > opening.from;
        let up = self.state.android.phase == carlink_core::AndroidPhase::Up;
        if waited && up {
            1.0 - passed(since, LINE_MS, now)
        } else {
            0.0
        }
    }

    /// A line in the middle of the picture. The name is the largest one.
    fn line(
        &self,
        painter: &Painter,
        l: &Layout,
        places: &Places,
        text: &str,
        below: f32,
        ink: Color32,
    ) {
        let room = l.beside_dock().width() - l.px(80.0);
        let (at, middle) = (places.below(below), Align2::CENTER_CENTER);
        if below == NAME_BELOW {
            let size = l.text(sizes::HEADING);
            widgets::bold(painter, at, middle, text, size, ink, room);
        } else {
            let size = l.text(sizes::BODY);
            let text = widgets::fit_text(painter, text, size, room);
            widgets::text(painter, at, middle, &text, size, ink);
        }
    }

    /// The app did not open: why, if that helps, and what can be done.
    fn draw_failure(
        &self,
        ui: &Ui,
        painter: &Painter,
        l: &Layout,
        places: &Places,
        opening: &Opening,
        a: &mut Vec<UiAction>,
    ) {
        let p = &Palette::DARK;
        let text = opening.face.failed();
        self.line(painter, l, places, &text, NAME_BELOW, p.text);
        if let Some(why) = opening.refused.iter().flatten().next() {
            self.line(painter, l, places, why, WHY_BELOW, p.text_dim);
        }
        let each = vec2(l.px(BUTTON), l.touch(sizes::MAIN_TOUCH));
        let aside = vec2((each.x + l.px(sizes::TOUCH_GAP)) / 2.0, 0.0);
        let (middle, size) = (places.below(BUTTONS_BELOW), l.text(sizes::CONTROL));
        let again = Rect::from_center_size(middle - aside, each);
        if widgets::pill(ui, again, "Try again", None, Look::Primary, p, size) {
            a.push(UiAction::OpenApp(opening.app.clone()));
        }
        let home = Rect::from_center_size(middle + aside, each);
        if widgets::pill(ui, home, "Home", None, Look::Normal, p, size) {
            a.push(UiAction::Home);
        }
    }
}
