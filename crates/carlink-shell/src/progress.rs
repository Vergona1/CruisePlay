//! How far an app that opens is, for the bar on its picture.
//!
//! The daemon tells few things: the app was asked for, Android starts, the app is in
//! front, it has drawn. Between two of them the time counts that this app usually needs:
//! good first values, and then what the last openings took. So the bar always moves, a
//! little slower the longer it takes. It never goes back, and it is full only when the
//! app is there.
//!
//! Like everything that moves, a place is worked out from the time that has passed.

use std::collections::HashMap;

use carlink_core::AppId;

/// As far as it gets before the app is there.
const LAST: f32 = 0.96;
/// Until this share of the usual time the bar runs evenly, at [`PACE`]; after that it
/// slows down softly.
const EVEN: f32 = 0.7;
const PACE: f32 = 0.95;
/// The bar runs to its end in this time, ms, and a little longer from far away.
const FILL_MS: f32 = 200.0;
const FILL_FAR_MS: f32 = 160.0;
/// An app that is there sooner ran already, ms: that says nothing of a start.
const RAN: u64 = 700;
/// Android is on its way already when the app is asked for: at least this share of its
/// usual time is still expected.
const LEAST_LEFT: u64 = 4;

/// What an app that opens waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Android starts first.
    Android,
    /// The app comes to the front.
    App,
    /// It is in front and draws its first picture.
    Drawing,
}

/// How long the steps take on the Pi, ms.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Usual {
    android: Option<u64>,
    /// Until it is in front, and until it has drawn.
    apps: HashMap<AppId, [Option<u64>; 2]>,
}

/// Good values for the first time, ms.
const fn first(app: &AppId, step: Step) -> u64 {
    match (step, app) {
        (Step::Android, _) => 32_000,
        // The browser starts, then the page loads.
        (Step::App, AppId::YouTube) => 4_000,
        (Step::Drawing, AppId::YouTube) => 2_500,
        (Step::App, AppId::Browser | AppId::StarlinkAccount) => 3_000,
        (Step::App, _) => 2_500,
        (Step::Drawing, AppId::Waze) => 4_000,
        (Step::Drawing, _) => 2_500,
    }
}

impl Usual {
    pub(crate) fn of(&self, app: &AppId, step: Step) -> u64 {
        let known = match step {
            Step::Android => self.android,
            Step::App => self.apps.get(app).and_then(|known| known[0]),
            Step::Drawing => self.apps.get(app).and_then(|known| known[1]),
        };
        known.unwrap_or_else(|| first(app, step))
    }

    /// A step took so long. The last ones count the most, and one that was very slow
    /// does not spoil the next.
    fn learn(&mut self, app: &AppId, step: Step, took: u64) {
        if took < RAN {
            return;
        }
        let first = first(app, step);
        let took = took.clamp(first / 4, first * 3);
        let now = Some((self.of(app, step) + took) / 2);
        match step {
            Step::Android => self.android = now,
            Step::App => self.apps.entry(app.clone()).or_default()[0] = now,
            Step::Drawing => self.apps.entry(app.clone()).or_default()[1] = now,
        }
    }

    /// What is expected after this step.
    fn after(&self, app: &AppId, step: Step) -> u64 {
        match step {
            Step::Android => self.of(app, Step::App) + self.of(app, Step::Drawing),
            Step::App => self.of(app, Step::Drawing),
            Step::Drawing => 0,
        }
    }
}

/// How much of its part of the bar a step has gone after `x` of its usual time. It
/// comes near to the end, and never gets there.
fn gone(x: f32) -> f32 {
    if x <= EVEN {
        return PACE * x;
    }
    let left = 1.0 - PACE * EVEN;
    1.0 - left / (1.0 + (x - EVEN) * PACE / left)
}

/// The bar of one opening.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Progress {
    step: Option<Step>,
    /// When this step really began, ms: for what it took.
    began: u64,
    /// This part of the bar runs from here to there, from `since` on, in about `usual`.
    from: f32,
    to: f32,
    since: u64,
    usual: u64,
    /// Since when the app is there.
    full: Option<u64>,
}

impl Progress {
    /// It is there already.
    pub(crate) fn whole() -> Self {
        Self {
            from: 1.0,
            to: 1.0,
            full: Some(0),
            ..Self::default()
        }
    }

    /// It stays at a share, for pictures.
    pub(crate) fn held(share: f32) -> Self {
        Self {
            from: share,
            to: share,
            step: Some(Step::App),
            ..Self::default()
        }
    }

    /// The opening waits for something already.
    pub(crate) fn has_begun(&self) -> bool {
        self.step.is_some()
    }

    /// How much of the bar is full.
    pub(crate) fn at(&self, now: u64) -> f32 {
        let part = |until: u64| {
            let x = until.saturating_sub(self.since) as f32 / self.usual.max(1) as f32;
            self.from + (self.to - self.from) * gone(x)
        };
        let Some(full) = self.full else {
            return part(now);
        };
        let was = part(full);
        let t = now.saturating_sub(full) as f32 / Self::fill_ms(was);
        if t >= 1.0 {
            1.0
        } else {
            was + (1.0 - was) * (1.0 - (1.0 - t).powi(2))
        }
    }

    fn fill_ms(was: f32) -> f32 {
        FILL_MS + FILL_FAR_MS * (1.0 - was)
    }

    /// When the bar is full, ms; `None` while the app is not there.
    pub(crate) fn ends(&self) -> Option<u64> {
        let full = self.full?;
        let was = Self {
            full: None,
            ..self.clone()
        };
        Some(full + Self::fill_ms(was.at(full)).ceil() as u64)
    }

    /// The opening waits for this now. `began`: since when, which may be before anybody
    /// asked for the app.
    pub(crate) fn wait_for(
        &mut self,
        step: Step,
        app: &AppId,
        began: u64,
        now: u64,
        usual: &mut Usual,
    ) {
        if self.step == Some(step) && self.full.is_none() {
            return;
        }
        self.learn(app, now, usual);
        let from = self.at(now);
        let whole = usual.of(app, step);
        let left = whole
            .saturating_sub(now.saturating_sub(began))
            .max(whole / LEAST_LEFT);
        let weight = left as f32 / (left + usual.after(app, step)) as f32;
        *self = Self {
            step: Some(step),
            began,
            from,
            to: from + (LAST - from).max(0.0) * weight,
            since: now,
            usual: left,
            full: None,
        };
    }

    /// The app is there and has drawn.
    pub(crate) fn finish(&mut self, app: &AppId, now: u64, usual: &mut Usual) {
        if self.full.is_none() {
            self.learn(app, now, usual);
            self.full = Some(now);
        }
    }

    fn learn(&self, app: &AppId, now: u64, usual: &mut Usual) {
        if let Some(step) = self.step.filter(|_| self.full.is_none()) {
            usual.learn(app, step, now.saturating_sub(self.began));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPS: [AppId; 5] = [
        AppId::YouTube,
        AppId::Waze,
        AppId::GoogleMaps,
        AppId::StarlinkAccount,
        AppId::Home,
    ];

    /// The bar of an opening whose steps begin at these times, every 33 ms.
    fn film(app: &AppId, steps: &[(u64, Step)], there: Option<u64>, until: u64) -> Vec<f32> {
        let (mut usual, mut bar) = (Usual::default(), Progress::default());
        (0..until)
            .step_by(33)
            .map(|now| {
                match there {
                    Some(there) if now >= there => bar.finish(app, now, &mut usual),
                    _ => {
                        let (began, step) = steps.iter().rfind(|(at, _)| *at <= now).unwrap();
                        bar.wait_for(*step, app, *began, now, &mut usual);
                    }
                }
                bar.at(now)
            })
            .collect()
    }

    #[test]
    fn the_bar_never_goes_back_and_is_full_only_when_the_app_is_there() {
        use Step::{Android, App, Drawing};
        for app in &APPS {
            for steps in [
                vec![(0, App)],
                vec![(0, App), (900, Drawing)],
                vec![(0, App), (20_000, Drawing)],
                vec![(0, Android), (30_000, App), (33_000, Drawing)],
                // Android starts anew, and the app was in front for a moment.
                vec![(0, App), (2_000, Drawing), (4_000, Android), (9_000, App)],
            ] {
                for there in [400, 3_000, 12_000, 41_000] {
                    let bar = film(app, &steps, Some(there), there + 500);
                    for pair in bar.windows(2) {
                        assert!(pair[1] >= pair[0], "{app:?} {steps:?}: {pair:?}");
                        assert!(pair[1] - pair[0] < 0.4, "it jumps: {pair:?}");
                    }
                    let before = there.div_ceil(33) as usize;
                    assert!(bar[..before].iter().all(|share| *share <= LAST));
                    assert_eq!(bar.last(), Some(&1.0), "{app:?} {steps:?} {there}");
                }
            }
        }
    }

    #[test]
    fn a_slow_app_slows_the_bar_down_and_does_not_stop_it() {
        let bar = film(&AppId::YouTube, &[(0, Step::App)], None, 45_000);
        let at = |ms: usize| bar[ms / 33];
        // The usual time: most of its part is done, and the rest is for the drawing.
        assert!(at(4_000) > 0.4 && at(4_000) < 0.6, "{}", at(4_000));
        let speed = |ms: usize| at(ms + 1_000) - at(ms);
        for second in 0..43 {
            let (now, next) = (speed(second * 1_000), speed((second + 1) * 1_000));
            assert!(next <= now + 1e-4, "it gets faster after {second} s");
            assert!(next > 0.0, "it stands still after {second} s");
        }
        // It stays below its part of the bar: the page still has to draw.
        assert!(at(44_000) < 0.62, "{}", at(44_000));
    }

    #[test]
    fn what_is_known_moves_the_bar_on() {
        let slow = film(&AppId::Waze, &[(0, Step::App)], None, 5_000);
        let known = film(
            &AppId::Waze,
            &[(0, Step::App), (1_000, Step::Drawing)],
            None,
            5_000,
        );
        assert_eq!(slow[..30], known[..30]);
        assert!(known[150] > slow[150] + 0.15);
        // Android needs the longest: the app after it has only a small part.
        let start = film(&AppId::Waze, &[(0, Step::Android)], None, 33_000);
        assert!(start[990] > 0.6, "{}", start[990]);
    }

    #[test]
    fn the_last_openings_tell_how_long_the_next_one_takes() {
        let (app, mut usual) = (AppId::YouTube, Usual::default());
        let open = |usual: &mut Usual, took: u64| {
            let mut bar = Progress::default();
            bar.wait_for(Step::App, &app, 0, 0, usual);
            let early = bar.at(1_000);
            bar.finish(&app, took, usual);
            early
        };
        let before = open(&mut usual, 8_000);
        assert_eq!(usual.of(&app, Step::App), 6_000);
        assert!(open(&mut usual, 300) < before, "it is slower than thought");
        assert_eq!(usual.of(&app, Step::App), 6_000, "it ran already");
        for _ in 0..20 {
            open(&mut usual, 600_000);
        }
        assert!(usual.of(&app, Step::App) <= 12_000, "one that hung");
        // Another app has its own time.
        assert_eq!(usual.of(&AppId::Waze, Step::App), 2_500);
    }

    #[test]
    fn an_android_that_started_before_the_tap_needs_less() {
        let share = |began| {
            let mut bar = Progress::default();
            let now = 30_000;
            bar.wait_for(
                Step::Android,
                &AppId::Waze,
                began,
                now,
                &mut Usual::default(),
            );
            bar.at(now + 4_000)
        };
        assert!(share(2_000) > share(30_000) * 2.0);
    }
}
