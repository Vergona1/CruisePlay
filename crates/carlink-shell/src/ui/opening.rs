//! The picture between a tap on an app and the app itself. It also comes when the
//! assistant, the phone page or the last drive opens an app, and stays until the app has
//! drawn something. While the app loads it shows its icon, its name and a bar
//! ([`crate::progress`]), and never complains. Only an app that did not open says so.

use carlink_core::{AndroidPhase, AppId, CallStatus, ToastLevel};

use crate::app::{OPENING_HOLD_MS, OPENING_WAIT_MS, ShellApp};
use crate::icons::IconKind;
use crate::motion;
use crate::progress::{Progress, Step, Usual};
use crate::screen::Screen;
use crate::state::ShellState;
use crate::tiles;

mod picture;

/// An app that is not there after this long did not open, ms. The start of Android does
/// not count. The daemon mostly knows it earlier.
const STUCK_MS: u64 = 45_000;
/// A start of Android may take this long, ms. It needs about 30 s, twice that when it
/// starts again for the size of the screen, and more while the car connects.
const ANDROID_STUCK_MS: u64 = 100_000;
/// An app in front that has not drawn yet is covered for so long at most, ms. The
/// daemon looks and says at once when it has drawn, and gives up after 25 s: this only
/// counts when word of that got lost.
const DRAW_MS: u64 = 30_000;
/// Once nobody opens the app any more it is in front, or will not come, ms.
const LEFT_MS: u64 = 2_000;
/// The picture of an app that somebody else opens stays for so long at most, ms. The
/// daemon gives up earlier: only word of that which got lost takes so long.
const REMOTE_MS: u64 = 240_000;
/// The picture goes over into the app in this time, ms.
pub(crate) const LEAVE_MS: u64 = 200;
/// Between two pictures while the app loads, ms: 30 a second. The start of Android takes
/// long and needs the processors, and nothing on the picture is fast then: 15 do.
const STEP_MS: u64 = motion::STEP.as_millis() as u64;
const CALM_STEP_MS: u64 = 2 * STEP_MS;

/// How an app is shown while it opens. It is worked out once.
#[derive(Debug, Clone, PartialEq)]
struct Face {
    /// The app whose tile it has.
    tile: AppId,
    icon: IconKind,
    /// Empty when nobody knows its name.
    title: String,
}

impl Face {
    fn new(app: &AppId, state: &ShellState) -> Self {
        // The account has no tile of its own.
        let tile = match app {
            AppId::StarlinkAccount => AppId::Starlink,
            app => app.clone(),
        };
        let known = tiles::launcher_tiles(&state.apps);
        let known = known.into_iter().find(|t| t.id == tile);
        let title = match (&known, &tile) {
            (Some(known), _) => known.title.clone(),
            (None, AppId::Browser) => "Sign in".to_owned(),
            (None, AppId::Android(package)) if package == "com.android.vending" => {
                "Google Play".to_owned()
            }
            _ => String::new(),
        };
        Self {
            icon: known.map_or(IconKind::App, |known| known.icon),
            tile,
            title,
        }
    }

    /// What it says when the app did not open.
    fn failed(&self) -> String {
        match (&self.tile, self.title.as_str()) {
            (AppId::Browser, _) => "The sign-in page did not open".to_owned(),
            (_, "") => "The app did not open".to_owned(),
            (_, title) => format!("{title} did not open"),
        }
    }
}

/// An external app that was started and is not in front yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    /// The app.
    pub app: AppId,
    /// When it was asked for last, ms.
    pub since: u64,
    /// When its picture appears, if the app is not in front before, ms.
    pub from: u64,
    /// The screen it was started from.
    pub screen: Screen,
    /// `ShellState::launch_failures` at that time.
    pub failures: u64,
    /// When it came to the front, ms. The picture stays for a moment longer.
    pub there: Option<u64>,
    /// It was not tapped here.
    pub remote: bool,
    /// It is in front and has not drawn anything.
    pub blank: bool,
    /// Since when nobody opens it any more, ms. Only for a remote one.
    pub left: Option<u64>,
    /// Since when it is clear that it does not open, ms.
    failed: Option<u64>,
    /// The daemon could not open it. Why, if that helps the driver.
    refused: Option<Option<String>>,
    progress: Progress,
    face: Face,
    /// The app whose picture was there before, and until when, ms.
    before: Option<(Face, u64)>,
}

impl Opening {
    /// An app that was asked for now.
    pub(crate) fn new(app: AppId, now: u64, screen: Screen, state: &ShellState) -> Self {
        let face = Face::new(&app, state);
        Self {
            app,
            since: now,
            from: now + OPENING_WAIT_MS,
            screen,
            failures: state.launch_failures,
            there: None,
            remote: false,
            blank: false,
            left: None,
            failed: None,
            refused: None,
            progress: Progress::default(),
            face,
            before: None,
        }
    }

    /// Comes in place of the picture of another opening, which stays below it.
    pub(crate) fn instead_of(&mut self, before: &Self, now_ms: u64) {
        self.from = before.from;
        if before.app != self.app {
            self.before = Some((before.face.clone(), now_ms));
        }
    }

    /// Its app is wanted once more while it opens: that goes on, and so do its bar and its
    /// time. `false` when it did not open: then it begins anew.
    pub(crate) fn goes_on(&mut self, screen: Screen, state: &ShellState) -> bool {
        if self.there.is_some() || self.failed.is_some() || self.refused.is_some() {
            return false;
        }
        (self.screen, self.failures) = (screen, state.launch_failures);
        // The driver wants it now, whoever asked for it first.
        (self.remote, self.left) = (false, None);
        true
    }

    /// Its picture is over the app in front, or will be, and stays for now.
    pub(crate) fn covers(&self, now_ms: u64) -> bool {
        !self.was_fast() && !self.is_leaving(now_ms)
    }

    /// Its app is in front and shows nothing yet. The picture is there at once: below it is
    /// an app, and not the screen of ours that would shine through.
    pub(crate) fn over_an_empty_app(&mut self, now_ms: u64) {
        self.from = now_ms.saturating_sub(motion::OPENING_MS as u64);
        (self.there, self.blank) = (Some(now_ms), true);
    }

    /// Its window is there already, and only has to be uncovered.
    pub(crate) fn uncovers_at_once(&mut self) {
        self.progress = Progress::whole();
    }

    /// The bar stands still at a share, for pictures of the demo.
    pub(crate) fn hold_at(&mut self, share: f32) {
        self.progress = Progress::held(share);
    }

    #[cfg(test)]
    pub(crate) fn bar_at(&self, now_ms: u64) -> f32 {
        self.progress.at(now_ms)
    }

    /// How much one sees of its picture. An app that was fast gets none.
    pub(crate) fn share(&self, now_ms: u64) -> f32 {
        if self.was_fast() {
            0.0
        } else {
            motion::opening(self.from, now_ms)
        }
    }

    fn was_fast(&self) -> bool {
        !self.blank && self.there.is_some_and(|there| there <= self.from)
    }

    /// When the picture begins to go over into the app, ms: the bar is full then, and the
    /// compositor has changed the windows.
    fn goes(&self) -> Option<u64> {
        let there = self.there? + OPENING_HOLD_MS;
        if self.was_fast() {
            return Some(there);
        }
        Some(there.max(self.progress.ends()?))
    }

    /// The app shows through the picture already.
    pub(crate) fn is_leaving(&self, now_ms: u64) -> bool {
        !self.was_fast() && self.goes().is_some_and(|at| now_ms >= at)
    }

    /// How much of the picture is left on its way out.
    fn rest(&self, now_ms: u64) -> f32 {
        let gone = |at| now_ms.saturating_sub(at) as f32 / LEAVE_MS as f32;
        let gone = self.goes().map_or(0.0, gone).clamp(0.0, 1.0);
        // Slow at both ends.
        1.0 - gone * gone * (3.0 - 2.0 * gone)
    }

    /// When all of it is over, ms.
    fn ends(&self) -> Option<u64> {
        let leaves = if self.was_fast() { 0 } else { LEAVE_MS };
        Some(self.goes()? + leaves)
    }

    /// The app has not drawn yet, or draws everything anew, and there is still time for it.
    fn is_blank(&self, state: &ShellState, now_ms: u64) -> bool {
        let android = &state.android;
        [&android.drawing, &android.fitting].contains(&&Some(self.app.clone()))
            && self.there.is_some_and(|t| now_ms < t + DRAW_MS)
    }

    /// Android starts, and the app waits for that. Since when, ms.
    fn android_starts(&self, state: &ShellState) -> Option<u64> {
        let starts = self.app.is_android() && state.android.phase.is_starting();
        (starts && self.there.is_none()).then_some(state.android_since)
    }

    /// Takes in what the daemon says, for the bar and for what is said. `true` when the
    /// picture is over. `external` says that an app shows through.
    pub(crate) fn is_over(
        &mut self,
        state: &ShellState,
        external: bool,
        now_ms: u64,
        usual: &mut Usual,
    ) -> bool {
        let app = &self.app;
        if let Some(there) = self.there {
            let blank = self.is_blank(state, now_ms);
            self.blank |= blank;
            self.failed = None;
            if blank {
                let step = Step::Drawing;
                self.progress.wait_for(step, app, there, now_ms, usual);
            } else {
                self.progress.finish(app, now_ms, usual);
            }
            return !external || (!blank && self.ends().is_some_and(|at| now_ms >= at));
        }
        let (step, began) = match self.android_starts(state) {
            Some(since) => (Step::Android, since),
            None if self.progress.has_begun() => (Step::App, now_ms),
            None => (Step::App, self.since),
        };
        self.progress.wait_for(step, app, began, now_ms, usual);
        if self.does_not_open(state, now_ms).0 {
            self.failed.get_or_insert(now_ms);
        } else {
            self.failed = None;
        }
        if !self.remote {
            return false;
        }
        if now_ms >= self.since + REMOTE_MS {
            return true;
        }
        if state.android.opening.as_ref() == Some(&self.app) {
            self.left = None;
            return false;
        }
        let left = *self.left.get_or_insert(now_ms);
        // One that nobody has seen yet need not come.
        self.share(now_ms) <= 0.0 || now_ms.saturating_sub(left) >= LEFT_MS
    }

    /// The daemon could not open it. `false` when nobody has seen the picture yet: then
    /// it need not come.
    pub(crate) fn refuse(&mut self, why: Option<String>, now_ms: u64) -> bool {
        self.refused = Some(why);
        self.share(now_ms) > 0.0
    }

    /// Whether it failed or is truly stuck, and when that changes if nothing happens, ms.
    fn does_not_open(&self, state: &ShellState, now_ms: u64) -> (bool, Option<u64>) {
        if self.refused.is_some() {
            return (true, None);
        }
        let mut stuck = self.since + STUCK_MS;
        if self.app.is_android() {
            let since = state.android_since;
            match state.android.phase {
                AndroidPhase::Stuck => return (true, None),
                AndroidPhase::Starting | AndroidPhase::Restarting => {
                    stuck = since + ANDROID_STUCK_MS;
                }
                // The time of the app begins when Android is there.
                AndroidPhase::Up => stuck = stuck.max(since + STUCK_MS),
                AndroidPhase::Off => {}
            }
        }
        let over = now_ms >= stuck;
        (over, (!over).then_some(stuck))
    }

    /// How long until something changes on it, ms. `seen`: the car shows our screen;
    /// without that nothing moves.
    pub(crate) fn next_ms(&self, state: &ShellState, now_ms: u64, seen: bool) -> Option<u64> {
        let share = self.share(now_ms);
        let settled = |since: u64| now_ms.saturating_sub(since) >= picture::SETTLE_MS;
        let moves = if !seen || share <= 0.0 || self.failed.is_some_and(settled) {
            None
        } else if self.android_starts(state).is_some() && settled(self.from) {
            Some(CALM_STEP_MS)
        } else {
            Some(STEP_MS)
        };
        let end = self.there.map(|there| {
            if self.is_blank(state, now_ms) {
                return there + DRAW_MS;
            }
            // It is due when it is over.
            let ends = self.ends().into_iter().chain(self.goes());
            ends.filter(|at| *at > now_ms).min().unwrap_or(now_ms)
        });
        let left = self.left.map(|left| (left + LEFT_MS).max(now_ms));
        let stuck = match self.there {
            Some(_) => None,
            None => self.does_not_open(state, now_ms).1,
        };
        let last = (self.remote && self.there.is_none()).then_some(self.since + REMOTE_MS);
        let later = [Some(self.from), stuck, last].into_iter().flatten();
        let next = later.filter(|at| *at > now_ms).chain(end).chain(left).min();
        moves.into_iter().chain(next.map(|at| at - now_ms)).min()
    }
}

impl ShellApp {
    /// Shows the picture of an app that somebody else opens: the assistant, the phone
    /// page, or the start of the drive. Once for each, so that Home and other screens
    /// stay once they were chosen. While another app is in front, or a call is on the
    /// screen, it waits: the app may still be opening after that.
    pub(crate) fn watch_announced(&mut self, now_ms: u64) {
        let Some(app) = self.state.android.opening.clone() else {
            (self.announced, self.noted) = (None, None);
            return;
        };
        if !self.state.ready() || self.announced.as_ref() == Some(&app) {
            return;
        }
        let there = self.state.foreground.as_ref() == Some(&app);
        if there || self.opening.as_ref().is_some_and(|o| o.app == app) {
            self.announced = Some(app);
            return;
        }
        let screen = self.stack.current();
        let calls = screen == Screen::Phone && self.state.call.status != CallStatus::Idle;
        if !self.centre_is_ours() || calls {
            self.announced = None;
            let starts = matches!(
                self.state.android.phase,
                AndroidPhase::Starting | AndroidPhase::Restarting
            );
            // Over another app the daemon says it.
            if self.centre_is_ours() && starts && self.noted.as_ref() != Some(&app) {
                self.noted = Some(app);
                let text = "The app is getting ready. It opens by itself".to_owned();
                self.state.push_toast(ToastLevel::Info, text, now_ms);
            }
            return;
        }
        self.announced = Some(app.clone());
        let mut opening = Opening::new(app, now_ms, screen, &self.state);
        // In place of another one that shows already.
        if let Some(before) = self.opening.as_ref().filter(|o| o.share(now_ms) > 0.0) {
            opening.instead_of(before, now_ms);
        }
        opening.remote = true;
        self.opening = Some(opening);
    }

    /// The driver chose something else: what somebody else opens gets no picture any
    /// more. `true` when it still waited for one.
    pub(crate) fn call_off_announced(&mut self) -> bool {
        let waited =
            self.state.android.opening.is_some() && self.announced != self.state.android.opening;
        self.announced.clone_from(&self.state.android.opening);
        waited
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(phase: AndroidPhase, since: u64) -> ShellState {
        let mut state = ShellState::default();
        (state.android.phase, state.android_since) = (phase, since);
        state
    }

    fn asked(app: AppId, state: &ShellState) -> Opening {
        Opening::new(app, 1_000, Screen::Home, state)
    }

    /// One look at it, as each picture has.
    fn over(opening: &mut Opening, state: &ShellState, external: bool, now: u64) -> bool {
        opening.is_over(state, external, now, &mut Usual::default())
    }

    #[test]
    fn an_app_did_not_open_only_when_it_is_truly_stuck() {
        let s = state(AndroidPhase::Starting, 500);
        let waze = asked(AppId::Waze, &s);
        let stuck = |opening: &Opening, s: &ShellState, now| opening.does_not_open(s, now);
        assert_eq!(stuck(&waze, &s, 1_000), (false, Some(100_500)));
        assert_eq!(stuck(&waze, &s, 100_499), (false, Some(100_500)));
        assert_eq!(stuck(&waze, &s, 100_500), (true, None));
        let s = state(AndroidPhase::Restarting, 500);
        assert!(!stuck(&waze, &s, 100_499).0);
        // The time of the app begins when Android is there.
        let s = state(AndroidPhase::Up, 40_000);
        assert_eq!(stuck(&waze, &s, 40_000), (false, Some(85_000)));
        assert_eq!(stuck(&waze, &s, 85_000), (true, None));
        // The daemon has given Android up.
        let s = state(AndroidPhase::Stuck, 40_000);
        assert_eq!(stuck(&waze, &s, 40_000), (true, None));
        // YouTube does not wait for Android.
        for (app, phase) in [
            (AppId::Waze, AndroidPhase::Up),
            (AppId::Waze, AndroidPhase::Off),
            (AppId::YouTube, AndroidPhase::Starting),
            (AppId::YouTube, AndroidPhase::Stuck),
        ] {
            let s = state(phase, 0);
            let opening = asked(app, &s);
            assert_eq!(stuck(&opening, &s, 45_999), (false, Some(46_000)));
            assert_eq!(stuck(&opening, &s, 46_000), (true, None));
        }
    }

    #[test]
    fn a_failure_is_told_in_plain_words() {
        let s = ShellState::default();
        let says = |app| asked(app, &s).face.failed();
        assert_eq!(says(AppId::Waze), "Waze did not open");
        assert_eq!(says(AppId::YouTube), "YouTube did not open");
        assert_eq!(says(AppId::StarlinkAccount), "Starlink did not open");
        assert_eq!(says(AppId::Browser), "The sign-in page did not open");
        let unknown = AppId::Android("org.example.thing".into());
        assert_eq!(says(unknown), "The app did not open");
    }

    #[test]
    fn an_app_that_comes_after_all_takes_its_failure_back() {
        let s = state(AndroidPhase::Up, 0);
        let mut waze = asked(AppId::Waze, &s);
        assert!(!over(&mut waze, &s, false, 46_000));
        assert!(waze.failed.is_some());
        waze.there = Some(47_000);
        assert!(!over(&mut waze, &s, true, 47_000));
        assert_eq!(waze.failed, None);
        assert!(over(&mut waze, &s, true, 48_000));
        // The daemon says no: the picture says it, if somebody sees it.
        let mut waze = asked(AppId::Waze, &s);
        assert!(!waze.clone().refuse(None, 1_050));
        assert!(waze.refuse(None, 2_000));
        assert!(!over(&mut waze, &s, false, 2_000));
        assert_eq!(waze.failed, Some(2_000));
    }

    #[test]
    fn the_picture_stays_until_the_app_has_drawn_but_not_for_ever() {
        let mut s = state(AndroidPhase::Up, 0);
        let mut waze = asked(AppId::Waze, &s);
        waze.there = Some(1_000);
        // It was fast: no picture, and an end after the usual time.
        assert_eq!(waze.clone().share(1_200), 0.0);
        assert!(!over(&mut waze.clone(), &s, true, 1_249));
        let mut fast = waze.clone();
        assert!(!over(&mut fast, &s, true, 1_000));
        assert!(over(&mut fast, &s, true, 1_250));
        // It shows nothing yet: the picture comes after all.
        s.android.drawing = Some(AppId::Waze);
        assert!(!over(&mut waze, &s, true, 1_250));
        assert!(waze.share(1_300) > 0.0);
        assert!(!over(&mut waze, &s, true, DRAW_MS + 999));
        assert!(waze.progress.at(DRAW_MS + 999) < 1.0);
        assert!(!waze.is_leaving(DRAW_MS + 999));
        assert!(over(&mut waze.clone(), &s, false, 2_000), "it has left");
        // Enough: it goes over into the app, whatever that shows.
        let mut late = waze.clone();
        assert!(!over(&mut late, &s, true, DRAW_MS + 1_000));
        let end = late.ends().unwrap();
        assert!(end < DRAW_MS + 1_800, "{end}");
        assert!(over(&mut late, &s, true, end));
        // Drawn. Another app does not count.
        s.android.drawing = Some(AppId::GoogleMaps);
        assert!(!over(&mut waze, &s, true, 3_000));
        let end = waze.ends().unwrap();
        assert!(over(&mut waze, &s, true, end));
    }

    #[test]
    fn the_bar_is_full_before_the_picture_goes_and_then_it_only_fades() {
        let s = state(AndroidPhase::Up, 0);
        for there in [1_300, 3_000, 20_000] {
            let mut tube = asked(AppId::YouTube, &s);
            assert!(!over(&mut tube, &s, false, 1_000));
            tube.there = Some(there);
            let (mut rest, mut bar) = (1.0, 0.0);
            let mut now = there;
            while !over(&mut tube, &s, true, now) {
                let next = (tube.rest(now), tube.progress.at(now));
                assert!(next.0 <= rest && next.1 >= bar);
                assert_eq!(tube.is_leaving(now), now >= tube.goes().unwrap());
                if tube.is_leaving(now) {
                    assert_eq!(next.1, 1.0, "the bar is not full at {now}");
                } else {
                    assert_eq!(next.0, 1.0);
                }
                (rest, bar) = next;
                now += STEP_MS;
            }
            assert!(now - there < 700, "it holds up the app: {}", now - there);
            assert!(rest < 0.2, "it breaks off: {rest}");
        }
    }

    #[test]
    fn nothing_moves_while_nobody_sees_it() {
        let s = state(AndroidPhase::Up, 0);
        let mut tube = asked(AppId::YouTube, &s);
        over(&mut tube, &s, false, 1_000);
        // Before it comes there is nothing to draw either.
        assert_eq!(tube.next_ms(&s, 1_000, true), Some(OPENING_WAIT_MS));
        assert_eq!(tube.next_ms(&s, 5_000, true), Some(STEP_MS));
        assert_eq!(tube.next_ms(&s, 5_000, false), Some(41_000));
        // A failure stands still.
        over(&mut tube, &s, false, 46_000);
        assert_eq!(tube.next_ms(&s, 46_100, true), Some(STEP_MS));
        assert_eq!(tube.next_ms(&s, 46_000 + picture::SETTLE_MS, true), None);
        // The start of Android gets half the pictures.
        let s = state(AndroidPhase::Starting, 0);
        let mut waze = asked(AppId::Waze, &s);
        over(&mut waze, &s, false, 1_000);
        assert_eq!(waze.next_ms(&s, 5_000, true), Some(CALM_STEP_MS));
    }

    #[test]
    fn an_app_of_somebody_else_goes_when_nobody_opens_it_any_more() {
        let mut s = state(AndroidPhase::Up, 0);
        s.android.opening = Some(AppId::Waze);
        let mut waze = asked(AppId::Waze, &s);
        waze.remote = true;
        assert!(!over(&mut waze, &s, false, 40_000));
        s.android.opening = None;
        // It comes to the front a moment later, or not at all.
        assert!(!over(&mut waze, &s, false, 40_000));
        assert_eq!(waze.next_ms(&s, 40_000, false), Some(LEFT_MS));
        assert!(!over(&mut waze, &s, false, 41_999));
        assert!(over(&mut waze.clone(), &s, false, 42_000));
        s.android.opening = Some(AppId::Waze);
        assert!(!over(&mut waze, &s, false, 42_000));
        assert_eq!(waze.left, None);
        // Word of its end may get lost.
        assert!(!over(&mut waze, &s, false, REMOTE_MS + 999));
        assert_eq!(waze.next_ms(&s, REMOTE_MS + 900, false), Some(100));
        assert!(over(&mut waze.clone(), &s, false, REMOTE_MS + 1_000));
        // Before one sees it, it need not come.
        s.android.opening = None;
        assert!(over(&mut waze, &s, false, 1_100));
    }
}
