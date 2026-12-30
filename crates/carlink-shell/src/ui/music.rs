//! Spotify: what plays now, and the pages behind it (start page, library, artist, album,
//! playlist, what comes next, search, lyrics, and what can be done with a song).
//!
//! It is laid out as in CarPlay: the player on one dark colour of the cover, the
//! lists with tabs above them in the colours of day and night. Pages move under the
//! finger and roll on when it is lifted.

mod choices;
mod demo;
#[cfg(test)]
pub(crate) mod frame_tests;
mod library;
mod lyrics;
mod menu;
mod page;
#[cfg(test)]
mod page_tests;
mod paint;
mod player;
mod queue;
mod search;
mod songs;

use std::sync::Arc;
use std::time::Duration;

use egui::{Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Ui, Vec2, pos2, vec2};

use carlink_core::ipc::MusicCommand;
use carlink_core::music::{
    DeviceKind, Lyrics, MusicOrigin, MusicSort, PageRequest, PlayOptions, SPEEDS, SleepLeft,
    SleepTimer, SoundSettings,
};
use carlink_core::{
    MediaSource, MusicItem, MusicKind, MusicPage, MusicSection, MusicTarget, NowPlaying,
    RepeatMode, SeekTo, ServiceError, ShellCommand, ToastLevel,
};

use crate::again::{Again, Due};
use crate::app::{ShellApp, UiAction};
use crate::background;
use crate::covers::{self, Cover};
use crate::dictation::Target;
use crate::format;
use crate::icons::{self, IconKind};
use crate::layout::{Layout, TAP_SLOP_FACTOR};
use crate::motion::{self, Cross};
use crate::music_pages::PageKey;
use crate::screen::grid::{EDGE, Grid, Pen, area, around, letters};
use crate::sizes::search::FIELD_HEIGHT;
use crate::sizes::{
    BODY, CONTROL, HEADING, HERO, MAIN_TOUCH, MIN_TOUCH, SMALL_TEXT, frame, lists, playing,
    settings,
};
use crate::theme::Palette;
use crate::ui::roll::{Ground, Lists, Rolling, TOP_BAR};
use crate::ui::search::rows::{self, Row, Wait};
use crate::ui::widgets::{self, Look};

use self::choices::{Choice, End, Line, Side, THIS_CAR, quality_word, sort_word};
use self::library::{TOOLS_H, library_kind, tools_of};
use self::menu::{Go, Sign, Subject};
use self::page::{BUTTON_BELOW, PANEL_GAP, Reach, Sheet, Tools, page_side, panel_of, sentence};
use self::paint::*;
use self::player::IDLE;
use self::queue::Drag;
use self::songs::{Lead, RowLook, Touched};

/// Pages behind each other that Back goes through.
const DEPTH: usize = 12;
/// How long the name of what was asked for stays when nothing starts, ms.
const STARTING_MS: u64 = 15_000;
/// How long the player stays when nothing is loaded any more, ms.
const EMPTY_MS: u64 = 4_000;
/// The first tile of the own playlists: a tap makes a new one.
const NEW_PLAYLIST: &str = "spotify:new-playlist";
/// Stands before the name of a section in a URI of our own, and after it.
const PART: char = '\u{1}';
/// Where the lists begin.
const LIST_TOP: f32 = frame::TOP;
/// Height of a section heading.
const HEADING_H: f32 = (lists::SHELF_TOP - lists::HEADING_CY) * 2.0;
/// How far the target of a heading goes up above it.
const HEADING_UP: f32 = MIN_TOUCH - HEADING_H;
/// Between a section and the heading of the next one: three rows of tiles put it
/// where [`lists::HEADING_CY`] says.
const SECTION_GAP: f32 =
    lists::SHELF_TOP - HEADING_H - (LIST_TOP + lists::TILE_PITCH * 2.0 + lists::TILE_HEIGHT);
/// Height of a shelf: the cover and two lines below it.
const SHELF_H: f32 = lists::SHELF_COVER + 92.0;
/// Height of a song in a list.
const ROW: f32 = 110.0;
/// Said when an answer takes too long.
const SLOW: &str = "Spotify has not answered yet.";
/// Room for the sign that a name leads on.
const CHEVRON: f32 = 40.0;
/// Edge of the square in which the skip signs are as wide as
/// [`playing::SKIP_WIDTH`]; the same for the play sign and the height of the pause.
const SKIP_SIDE: f32 = playing::SKIP_WIDTH * 1.3;
const PLAY_SIDE: f32 = playing::PAUSE.y * 1.55;
/// How far from the progress bar a finger that began on it still moves it.
const SEEK_ROOM: f32 = 160.0;
/// The knob on the progress bar.
const KNOB: Vec2 = vec2(18.0, 42.0);
/// Between the bar and the times at its ends.
const TIME_GAP: f32 = 18.0;
/// How long the last cover stays while the next one is on its way, ms. Longer it
/// would be the wrong picture beside the words.
const COVER_KEPT_MS: u64 = 1_000;

/// What the music screen shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Spot {
    /// What plays now.
    Player,
    /// A page.
    Page(Place),
    /// The search: with the keyboard, or its results.
    Search { typing: bool, at: Scroll },
    /// What can be done with something.
    Menu(Subject),
    /// One thing to choose.
    Choice(Choice, Scroll),
    /// The words of the song.
    Lyrics(Scroll),
}

/// A page, and how it is shown.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Place {
    pub(crate) uri: String,
    /// Its name on what was tapped, until the page itself is there.
    name: String,
    at: Scroll,
    sort: MusicSort,
    /// What is typed to be found in the list.
    text: String,
    /// What the list was asked for, and when it is asked for what is typed.
    find: String,
    find_due: Option<u64>,
    /// The search in the list has the keyboard.
    typing: bool,
    /// The one kind of the library that is shown.
    kind: Option<String>,
    /// What a tap on a playlist adds to it.
    adds: Option<String>,
    /// How often the queue and the library had changed when it was asked for.
    asked: Revs,
    /// The same for the whole list, while something is looked for in it.
    asked_whole: Revs,
}

/// How often the queue and the library have changed.
type Revs = (u64, u64);

impl Place {
    fn of(uri: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            ..Self::default()
        }
    }

    /// What the daemon is asked for.
    fn key(&self) -> PageKey {
        PageKey {
            uri: part_of(&self.uri)
                .map_or(self.uri.as_str(), |p| p.1)
                .to_owned(),
            sort: self.sort,
            find: self.find.clone(),
        }
    }

    /// Something is looked for in the list.
    fn looks(&self) -> bool {
        self.typing || !self.text.is_empty() || !self.find.is_empty()
    }

    /// Shows the whole list again.
    fn end_search(&mut self) {
        *self = Self {
            uri: std::mem::take(&mut self.uri),
            name: std::mem::take(&mut self.name),
            kind: self.kind.take(),
            adds: self.adds.take(),
            sort: self.sort,
            asked: self.asked_whole,
            asked_whole: self.asked_whole,
            ..Self::default()
        };
    }
}

/// How far a page is moved, in design pixels.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Scroll {
    y: f32,
    /// The shelves, by their section.
    x: Vec<f32>,
}

impl Scroll {
    fn shelf(&mut self, section: usize) -> &mut f32 {
        if self.x.len() <= section {
            self.x.resize(section + 1, 0.0);
        }
        &mut self.x[section]
    }
}

impl Lists for Scroll {
    /// `None` is the page itself, else one of its shelves.
    type Key = Option<usize>;

    fn place(&mut self, shelf: Option<usize>) -> &mut f32 {
        match shelf {
            Some(section) => self.shelf(section),
            None => &mut self.y,
        }
    }

    fn sideways(shelf: Option<usize>) -> bool {
        shelf.is_some()
    }
}

/// What stands for a song: its cover and the ground behind the player.
#[derive(Debug, Clone, PartialEq)]
struct Face {
    picture: Picture,
    ground: Color32,
}

#[derive(Clone, PartialEq)]
enum Picture {
    Cover(egui::TextureHandle),
    Sign(IconKind),
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cover(cover) => write!(f, "Cover({:?})", cover.id()),
            Self::Sign(icon) => write!(f, "Sign({icon:?})"),
        }
    }
}

impl Face {
    fn paint(&self, pen: &Pen<'_>, r: Rect) {
        let radius = playing::COVER_RADIUS;
        match &self.picture {
            Picture::Sign(icon) => paint_mark(pen, r, *icon, radius),
            Picture::Cover(cover) => {
                covers::paint(&pen.painter, cover, pen.g.rect(r), pen.g.px(radius));
            }
        }
    }
}

/// Something was asked to play and does not play yet.
#[derive(Debug, Clone, PartialEq)]
struct Starting {
    title: String,
    since_ms: u64,
    since_unix_ms: u64,
    /// The song before, and whether it played.
    before: Option<String>,
    played: bool,
    /// It played on another device.
    elsewhere: bool,
}

/// The music screen's own state.
#[derive(Debug, Default)]
pub(crate) struct MusicView {
    spots: Vec<Spot>,
    /// The page (`None`) or the shelf that the finger moves.
    lists: Rolling<Option<usize>>,
    /// The cover of the player and its ground. The ground stays until the cover of
    /// the next song is there, so that the screen does not go black in between.
    face: Cross<Face>,
    /// The picture that is wanted there, and since when, ms.
    wanted: (String, u64),
    /// Since when nothing is loaded.
    empty_since: Option<u64>,
    /// What was asked to play last, until it does.
    starting: Option<Starting>,
    /// The song under the finger that moves it in the queue.
    drag: Option<Drag>,
    /// The song that is not offered any more and was tapped once.
    tried: Option<String>,
    /// The devices were asked for while this song played, and when.
    devices_asked: Option<(Option<String>, u64)>,
    /// The device that played when they were drawn last.
    device_seen: Option<Option<String>>,
    /// The song whose words were asked for, and when.
    words: Option<(String, u64)>,
    /// The line that is sung, counted from 1.
    line: Cross<usize>,
}

impl MusicView {
    /// What is shown.
    pub(crate) fn spot(&self) -> &Spot {
        self.spots.last().unwrap_or(&Spot::Player)
    }

    /// Forgets where it was: the screen is opened afresh.
    pub(crate) fn leave(&mut self) {
        *self = Self::default();
    }

    /// The search field has the keyboard.
    pub(crate) fn typing(&self) -> bool {
        match self.spot() {
            Spot::Search { typing, .. } => *typing,
            Spot::Page(place) => place.typing,
            _ => false,
        }
    }

    /// The same, and what is typed is searched in all of Spotify.
    pub(crate) fn searches(&self) -> bool {
        matches!(self.spot(), Spot::Search { typing: true, .. })
    }

    /// Something rolls on by itself.
    #[cfg(test)]
    pub(crate) fn rolling(&self) -> bool {
        self.lists.rolls()
    }

    /// How deep the page is that is shown, which one it is, and whether it has tabs.
    pub(crate) fn place(&self) -> (usize, String, bool) {
        let (part, tabs) = match self.spot() {
            Spot::Player => (String::new(), false),
            Spot::Page(place) => (place.uri.clone(), is_tab(&place.uri)),
            Spot::Search { .. } => ("search".to_owned(), true),
            Spot::Menu(_) => ("menu".to_owned(), false),
            Spot::Choice(choice, _) => (format!("{choice:?}"), false),
            Spot::Lyrics(_) => ("lyrics".to_owned(), false),
        };
        (self.spots.len(), part, tabs)
    }

    /// Goes one step back; `false` at the first one.
    pub(crate) fn back(&mut self) -> bool {
        self.lists.stop();
        if let Some(Spot::Page(place)) = self.spots.last_mut()
            && place.looks()
        {
            place.end_search();
            return true;
        }
        if self.spots.len() > 1 {
            self.spots.pop();
            return true;
        }
        false
    }

    fn push(&mut self, spot: Spot) {
        self.lists.stop();
        if self.spots.len() >= DEPTH {
            self.spots.remove(1);
        }
        self.spots.push(spot);
    }

    /// How far the page is moved down.
    #[cfg(test)]
    pub(crate) fn rolled(&mut self) -> f32 {
        self.scroll().map_or(0.0, |scroll| *scroll.place(None))
    }

    fn scroll(&mut self) -> Option<&mut Scroll> {
        match self.spots.last_mut()? {
            Spot::Page(place) => Some(&mut place.at),
            Spot::Search { at, .. } | Spot::Choice(_, at) | Spot::Lyrics(at) => Some(at),
            Spot::Player | Spot::Menu(_) => None,
        }
    }
}

/// The player has the colours of the night by day too, for the covers.
const PLAYER: Palette = Palette {
    text_dim: Color32::from_rgb(0xC8, 0xCA, 0xCE),
    ..Palette::DARK
};

/// Items that are listed below each other; anything else stands on a shelf.
fn is_row(item: &MusicItem) -> bool {
    matches!(item.kind, MusicKind::Track | MusicKind::Episode)
}

fn send(command: MusicCommand) -> UiAction {
    UiAction::Send(ShellCommand::Music(command))
}

fn play(target: MusicTarget) -> UiAction {
    let options = PlayOptions::default();
    send(MusicCommand::Play { target, options })
}

fn uri_target(uri: &str) -> MusicTarget {
    MusicTarget::Uri {
        uri: uri.to_owned(),
    }
}

impl ShellApp {
    /// Looks at what changed since the last picture, before it is drawn: where it
    /// starts, and what has begun or ended to play.
    pub(crate) fn begin_music(&mut self, now_ms: u64) {
        if self.music.spots.is_empty() {
            self.start_music();
        }
        let starting = self.music.starting.as_ref();
        if starting.is_some_and(|starting| self.has_started(starting, now_ms)) {
            self.music.starting = None;
        }
        if !matches!(self.music.spot(), Spot::Lyrics(_)) {
            // The words are not kept.
            (self.music.words, self.state.lyrics) = (None, None);
            self.state.expected.lyrics = None;
        }
        if self.music.device_seen.is_some()
            && !matches!(self.music.spot(), Spot::Choice(Choice::Devices, _))
        {
            self.music.device_seen = None;
        }
        self.follow_changes();
        let idle = self.song().is_none() && self.music.starting.is_none();
        // These say nothing without a song.
        let of_song = matches!(
            self.music.spot(),
            Spot::Player | Spot::Lyrics(_) | Spot::Menu(Subject::Playing)
        );
        if !idle || !of_song {
            self.music.empty_since = None;
            return;
        }
        let since = *self.music.empty_since.get_or_insert(now_ms);
        if now_ms.saturating_sub(since) > EMPTY_MS {
            self.music.empty_since = None;
            if !self.music.back() {
                self.music.spots.clear();
                self.open_music_page(MusicPage::HOME);
            }
        }
    }

    /// Starts with the song of Spotify, or else with its start page. What the phone plays
    /// is not Spotify's: the small player on the pages leads to it.
    fn start_music(&mut self) {
        if self.song().is_some() && !self.phone_plays() {
            self.music.push(Spot::Player);
        } else {
            self.open_music_page(MusicPage::HOME);
        }
    }

    /// Opens a page of the music screen by its URI.
    pub fn open_music_page(&mut self, uri: &str) {
        self.music.push(Spot::Page(Place::of(uri)));
        self.ask_page_again(false);
    }

    /// The same for something with a name, which stands above the page at once.
    fn open_named_page(&mut self, uri: &str, name: &str) {
        let name = name.to_owned();
        self.music.push(Spot::Page(Place {
            name,
            ..Place::of(uri)
        }));
        self.ask_page_again(false);
    }

    fn music_revs(&self) -> Revs {
        (self.state.music.next_rev, self.state.music.library_rev)
    }

    /// Asks for the page that is shown when what it shows has changed since it was asked
    /// for, also while something else lay on top of it.
    fn follow_changes(&mut self) {
        let revs = self.music_revs();
        let Spot::Page(place) = self.music.spot() else {
            return;
        };
        let before = place.asked;
        let own = [MusicPage::LIBRARY, MusicPage::LIKED, MusicPage::ADD_TO];
        let mine = || {
            let page = self.state.pages.any(&place.uri);
            page.is_some_and(|page| page.editable)
        };
        let next = place.uri == MusicPage::QUEUE && revs.0 != before.0;
        let library = revs.1 != before.1 && (own.contains(&place.uri.as_str()) || mine());
        if next || library {
            self.ask_page_again(false);
        }
    }

    /// Opens one section of a page as a page of its own.
    fn open_music_part(&mut self, uri: &str, title: &str) {
        let uri = format!("{PART}{title}{PART}{uri}");
        self.music.push(Spot::Page(Place::of(uri)));
    }

    /// Opens the search of the music screen.
    pub fn open_music_search(&mut self) {
        self.music_query.clear();
        self.state.music_results.clear();
        self.state.expected.music = None;
        self.state.music_failed = false;
        self.state.search_again = Again::default();
        self.keyboard = crate::keyboard::Keyboard::new();
        self.repeat.release();
        self.music.push(Spot::Search {
            typing: true,
            at: Scroll::default(),
        });
    }

    /// Asks for the visible page again, for a daemon that knows nothing of it.
    pub(crate) fn refresh_music(&mut self) {
        self.covers.ask_again();
        self.photos.ask_again();
        match self.music.spot() {
            Spot::Page(_) => self.ask_page_again(false),
            Spot::Choice(Choice::Devices, _) => self.ask_devices(),
            // Asked for in the next picture.
            Spot::Lyrics(_) => self.music.words = None,
            _ => {}
        }
    }

    /// Spotify or the internet is there again. What is shown and did not load is asked for
    /// in this picture, and the rest when it is shown.
    pub(crate) fn music_came_back(&mut self) {
        self.covers.failed_again();
        let state = &mut self.state;
        state.pages.came_back();
        state.search_again.came_back();
        state.lyrics_again.came_back();
        state.devices_again.came_back();
    }

    /// Asks for the page that is shown, from its beginning.
    fn ask_page_again(&mut self, fresh: bool) {
        let revs = self.music_revs();
        if let Some(Spot::Page(place)) = self.music.spots.last_mut() {
            place.asked = revs;
            if place.find.is_empty() {
                place.asked_whole = revs;
            }
            let page = PageRequest {
                fresh,
                ..place.key().request()
            };
            self.ask_page(page);
        }
    }

    fn ask_page(&mut self, page: PageRequest) {
        let request_id = self.request_id();
        let command = MusicCommand::Browse { request_id, page };
        self.send(ShellCommand::Music(command));
    }

    /// Asks the daemon for the pictures that were drawn as empty places, and for the
    /// photos of people that were drawn with letters.
    pub(crate) fn ask_covers(&mut self, now_ms: u64) {
        if !self.state.ready() {
            return;
        }
        let covers = self.covers.due(now_ms);
        for url in covers.into_iter().chain(self.photos.due(now_ms)) {
            self.send(ShellCommand::Music(MusicCommand::Picture { url }));
        }
    }

    /// The player is shown, or will be in the next picture, and not a list. It is
    /// dark by day too.
    pub(crate) fn player_shown(&self) -> bool {
        match self.music.spots.last() {
            Some(spot) => matches!(spot, Spot::Player | Spot::Lyrics(_)),
            None => self.song().is_some() && !self.phone_plays(),
        }
    }

    /// The song is one of the phone's own player ("Phone audio").
    pub(crate) fn phone_plays(&self) -> bool {
        self.song().is_some_and(|t| t.source == MediaSource::Phone)
    }

    /// The song that is loaded in Spotify or on the phone, if any.
    pub(crate) fn song(&self) -> Option<&NowPlaying> {
        self.state
            .now_playing
            .as_ref()
            .filter(|t| t.source != MediaSource::YouTube)
    }

    /// Notes that something was asked to play, and shows the player.
    fn show_starting(&mut self, title: &str, now_ms: u64) {
        self.music.starting = Some(Starting {
            title: title.to_owned(),
            since_ms: now_ms,
            since_unix_ms: crate::app::unix_ms(),
            before: song_of(self),
            played: self.song().is_some_and(|t| t.playing),
            elsewhere: self.song().is_some_and(|t| t.device.is_some()),
        });
        self.show_player();
    }

    /// Goes to the player, or stays there.
    fn show_player(&mut self) {
        if *self.music.spot() != Spot::Player || self.music.spots.is_empty() {
            self.music.push(Spot::Player);
        }
    }

    /// The same for one song. The one that is loaded already has its player.
    fn show_song(&mut self, item: &MusicItem, now_ms: u64) {
        if song_of(self).as_deref() == Some(item.uri.as_str()) {
            self.music.starting = None;
            self.show_player();
        } else {
            self.show_starting(&item.title, now_ms);
        }
    }

    /// It plays, it failed, or it takes too long.
    fn has_started(&self, starting: &Starting, now_ms: u64) -> bool {
        let waited = now_ms.saturating_sub(starting.since_ms);
        if waited > STARTING_MS || song_of(self) != starting.before {
            return true;
        }
        let mut news = self.state.toasts.iter();
        if news.any(|t| t.level == ToastLevel::Error && t.at_ms >= starting.since_ms) {
            return true;
        }
        // It was brought here from another device.
        if starting.elsewhere && self.song().is_some_and(|t| t.playing && t.device.is_none()) {
            return true;
        }
        // The same song from its beginning, as the first one of the list it is in.
        self.song().is_some_and(|t| {
            let since = t.updated_unix_ms.saturating_sub(starting.since_unix_ms);
            let fresh = t.position_ms.is_some_and(|at| at <= since + 1_500);
            t.playing && since > 0 && (!starting.played || fresh)
        })
    }

    /// The music screen. `p` has the colours of its lists.
    pub(crate) fn draw_music(
        &mut self,
        ui: &mut Ui,
        l: &Layout,
        p: &Palette,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        self.begin_music(now_ms);
        self.draw_backdrop(ui.painter(), l, p);
        let mark = motion::mark(ui);
        let palette = if self.player_shown() { PLAYER } else { *p };
        let pen = &Pen::new(ui, l, &palette);
        match self.music.spot().clone() {
            Spot::Player => self.draw_player(pen, a, now_ms),
            Spot::Page(place) => self.draw_page(pen, l, a, &place, now_ms),
            Spot::Search { typing, .. } => self.draw_music_search(pen, l, a, typing, now_ms),
            Spot::Menu(subject) => self.draw_menu(pen, a, &subject, now_ms),
            Spot::Choice(choice, _) => self.draw_choice(pen, l, a, choice, now_ms),
            Spot::Lyrics(_) => self.draw_lyrics(pen, l, a, now_ms),
        }
        if !pen.ui.input(|i| i.pointer.primary_down()) {
            // Whatever became of the song: without a finger nothing is held.
            self.music.drag = None;
        }
        self.motion.enter(ui, mark);
    }

    /// Behind the player a dark colour of the cover, behind a list the quiet curves.
    /// The side bar can stand on it too.
    pub(crate) fn draw_backdrop(&mut self, painter: &Painter, l: &Layout, p: &Palette) {
        let area = l.screen();
        if !self.player_shown() {
            let quiet = background::quiet(p, background::PAGE);
            self.home.behind.paint(painter, area, &quiet);
            return;
        }
        let (before, now, share) = self.song_face();
        let ground = before.ground.lerp_to_gamma(now.ground, share);
        painter.rect_filled(area, 0.0, ground);
    }

    fn tap_slop(&self, l: &Layout) -> f32 {
        self.tap_slop_px.unwrap_or(l.touch_px * TAP_SLOP_FACTOR)
    }
}

fn play_or_pause(track: &NowPlaying) -> MusicCommand {
    if track.playing {
        MusicCommand::Pause
    } else {
        MusicCommand::Resume
    }
}

fn song_of(app: &ShellApp) -> Option<String> {
    app.song().and_then(|t| t.uri.clone())
}

/// A page that has a tab.
fn is_tab(uri: &str) -> bool {
    [MusicPage::HOME, MusicPage::LIBRARY, MusicPage::RECENTS].contains(&uri)
}

/// The name of a section and the URI of its page, if `uri` stands for one.
fn part_of(uri: &str) -> Option<(&str, &str)> {
    uri.strip_prefix(PART)?.split_once(PART)
}
