use std::time::Instant;

use carlink_core::config::ThemeMode;
use carlink_core::{DishUpdate, ShellCommand};
use eframe::App as _;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

use super::*;
use crate::demo::dish;
use crate::screen::Screen;
use crate::ui::testing::{demo_sized, take_targets};

const SIZES: [(u32, u32); 2] = [(1334, 882), (1920, 882)];
/// Every state that the page has a look for.
const STATES: [&str; 13] = [
    "starlink-details",
    "starlink-more",
    "starlink-young",
    "starlink-young-details",
    "starlink-roof",
    "starlink-roof-details",
    "starlink-trouble",
    "starlink-trouble-details",
    "starlink-trouble-more",
    "starlink-asking",
    "starlink-asking-details",
    "starlink-off",
    "starlink-new",
];

const ALL_ALERTS: [DishAlert; 22] = [
    DishAlert::MotorsStuck,
    DishAlert::Hot,
    DishAlert::TooHot,
    DishAlert::NotUpright,
    DishAlert::WrongPlace,
    DishAlert::UnexpectedPlace,
    DishAlert::PlaceUnknown,
    DishAlert::SlowCable,
    DishAlert::NoCable,
    DishAlert::UpdateWaiting,
    DishAlert::Heating,
    DishAlert::PowerSupplyHot,
    DishAlert::SavingPower,
    DishAlert::WeakSignal,
    DishAlert::MapReset,
    DishAlert::WaterInDish,
    DishAlert::WaterInRouter,
    DishAlert::SpeedLimited,
    DishAlert::TooFast,
    DishAlert::AccountStopped,
    DishAlert::ServiceOff,
    DishAlert::Other,
];
const ALL_STATES: [DishState; 9] = [
    DishState::Online,
    DishState::Searching,
    DishState::Starting,
    DishState::Obstructed,
    DishState::Stowed,
    DishState::TooHot,
    DishState::Asleep,
    DishState::NoInternet,
    DishState::Unknown,
];

/// The letters of the car, from a variable font file that `SNAPSHOT_INTER` names as for the
/// example "snapshot". Without it the built-in ones are measured.
fn inter() -> Option<egui::FontDefinitions> {
    use egui::epaint::text::VariationCoords;
    use egui::{FontData, FontFamily};
    let file = std::fs::read(std::env::var_os("SNAPSHOT_INTER")?).ok()?;
    let mut fonts = egui::FontDefinitions::default();
    for (family, name, weight) in [
        (FontFamily::Proportional, "medium", 500.0),
        (FontFamily::Name(crate::theme::BOLD.into()), "bold", 700.0),
        (FontFamily::Name(crate::theme::LIGHT.into()), "light", 300.0),
    ] {
        let mut data = FontData::from_owned(file.clone());
        data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
        fonts.font_data.insert(name.to_owned(), data.into());
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.to_owned());
    }
    Some(fonts)
}

/// The whole shell with the page in front.
struct Stage {
    app: ShellApp,
    ctx: egui::Context,
    size: (u32, u32),
    now: u64,
}

impl Stage {
    fn new(size: (u32, u32), name: &str) -> Self {
        let ctx = egui::Context::default();
        if let Some(fonts) = inter() {
            ctx.set_fonts(fonts);
        }
        let mut stage = Self {
            app: demo_sized(&format!("{}x{}", size.0, size.1)),
            ctx,
            size,
            now: 10_000,
        };
        if name == "starlink" {
            stage.app.open(Screen::Starlink);
        } else {
            assert!(stage.app.show_page(name), "{name}");
        }
        stage.draw(vec![]);
        stage.draw(vec![]);
        stage
    }

    fn draw(&mut self, events: Vec<Event>) -> Vec<egui::epaint::ClippedShape> {
        self.now += 50;
        self.app.set_clock(self.now);
        let size = vec2(self.size.0 as f32, self.size.1 as f32);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(self.now as f64 / 1000.0),
            events,
            ..RawInput::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
        out.textures_delta.clear();
        out.shapes
    }

    /// The words beside the side bar, and where they are.
    fn words(&mut self) -> Vec<(String, Rect)> {
        let bar = self.app.layout(self.size.0, self.size.1).dock_w;
        let shapes = self.draw(vec![]).into_iter();
        let words = shapes.filter_map(|s| match &s.shape {
            Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => None,
        });
        words.filter(|(_, r)| r.center().x > bar).collect()
    }

    fn day(&mut self) {
        let settings = self.app.state.settings.as_mut().expect("settings");
        settings.look.theme = ThemeMode::Light;
        let (key, value) = ("shell.theme".into(), "light".into());
        self.app.send(ShellCommand::SetSetting { key, value });
        for _ in 0..12 {
            self.draw(vec![]);
        }
        assert_eq!(self.app.palette().background, Palette::LIGHT.background);
    }

    fn says(&mut self, what: &str) -> bool {
        self.words().iter().any(|(words, _)| words == what)
    }

    fn tap(&mut self, name: &str) {
        take_targets();
        self.draw(vec![]);
        let all = take_targets();
        let found = all.iter().find(|(_, what)| what.contains(name));
        let pos = found
            .unwrap_or_else(|| panic!("no {name}: {all:?}"))
            .0
            .center();
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.draw(vec![Event::PointerMoved(pos)]);
        self.draw(vec![button(true)]);
        self.draw(vec![button(false), Event::PointerGone]);
        self.draw(vec![]);
    }
}

#[test]
fn numbers_are_short_and_keep_their_unit() {
    let said = [124.3, 9.96, 4.26, 0.94, 0.02, -1.0].map(mbps);
    assert_eq!(said, ["124", "10", "4.3", "0.9", "0", "0"]);
    assert_eq!(speed(998.7), ("999".to_owned(), "Mbps"));
    assert_eq!(speed(999.6), ("1.0".to_owned(), "Gbps"));
    assert_eq!(speed(1_240.0), ("1.2".to_owned(), "Gbps"));
    assert_eq!(delay(31.4), ("31".to_owned(), "ms"));
    assert_eq!(delay(1_240.0), ("1.2".to_owned(), "s"));
    assert_eq!(runs_for(20), "1 min");
    assert_eq!(runs_for(3 * 3600 + 12 * 60), "3 h 12 min");
    assert_eq!(runs_for(26 * 3600), "1 day 2 h");
    assert_eq!(runs_for(49 * 3600), "2 days 1 h");
    // Without a part that is 0.
    assert_eq!(
        [5, 24, 96].map(|h| runs_for(h * 3600)),
        ["5 h", "1 day", "4 days"]
    );
    assert_eq!(runs_for(24 * 3600 + 59 * 60), "1 day");
    let about = [20, 3 * 3600 + 12 * 60, 47 * 3600, 49 * 3600].map(runs_about);
    assert_eq!(about, ["1 min", "3 h", "1 day", "2 days"]);
}

#[test]
fn mere_news_is_not_counted_as_a_warning() {
    let (news, bad) = (DishAlert::UpdateWaiting, DishAlert::Hot);
    assert!(is_mere_news(news) && !is_mere_news(bad));
    assert_eq!(count_words(&[news]), "1 note");
    assert_eq!(count_words(&[news, news]), "2 notes");
    assert_eq!(count_words(&[bad, news]), "1 warning");
    assert_eq!(count_words(&[bad, bad, news]), "2 warnings");
    assert_eq!(count_all(&[bad, bad, news]), "2 warnings, 1 note");
    assert_eq!(count_all(&[bad]), "1 warning");
    assert_eq!(count_all(&[news, news]), "2 notes");
}

#[test]
fn the_words_for_lost_pings_go_with_the_marks() {
    let said = |breaks: Option<u32>, peak: f32| {
        let point = carlink_core::DishPoint { mean: 1.0, peak };
        let history = StarlinkHistory {
            breaks,
            drop_pct: vec![Some(point); 3],
            ..StarlinkHistory::default()
        };
        let (words, mark) = dropouts(&history);
        (words, mark)
    };
    assert_eq!(said(None, 40.0), (String::new(), None));
    assert_eq!(said(Some(0), 5.0), ("No dropouts".to_owned(), None));
    assert_eq!(said(Some(0), 40.0), ("Some loss".to_owned(), Some(false)));
    assert_eq!(said(Some(1), 100.0), ("1 dropout".to_owned(), Some(true)));
    assert_eq!(said(Some(9), 100.0), ("9 dropouts".to_owned(), Some(true)));
}

#[test]
fn a_dish_that_tells_little_is_not_praised() {
    let mut status = StarlinkStatus::without_answer(DishContact::Reached);
    assert_eq!(state_words(&status).2, Mood::Waits);
    status.state = DishState::Online;
    assert_eq!(state_words(&status).2, Mood::Good);
    status.drop_pct = Some(3.0);
    assert_eq!(state_words(&status).2, Mood::Good);
    status.drop_pct = Some(62.0);
    let lossy = ("Online", "Many pings get lost", Mood::Waits);
    assert_eq!(state_words(&status), lossy);
    status.obstructed = Some(true);
    assert_eq!(state_words(&status).2, Mood::Waits, "it is not all well");
}

/// What is wrong with the words on the page: cut, over another, or outside of it.
fn wrong_words(stage: &mut Stage, name: &str) -> Vec<String> {
    /// Content ends 32 px before the edge. The box around a line can go on for so much,
    /// because its last letter has soft edges.
    const SOFT: f32 = 1.0;
    /// The last words stand on 842 and 848, and a "g" hangs 8 px below that.
    const LOWEST: f32 = 848.0 + 8.0;
    let (size, words) = (stage.size, stage.words());
    let mut wrong = Vec::new();
    for (n, (word, r)) in words.iter().enumerate() {
        if word.contains('…') {
            wrong.push(format!("{size:?} {name}: {word}"));
        }
        if r.right() > size.0 as f32 - 32.0 + SOFT || r.bottom() > LOWEST {
            wrong.push(format!("{size:?} {name}: {word} at {r:?}"));
        }
        for (other, by) in &words[..n] {
            let shared = r.intersect(*by);
            if shared.width() > 0.0 && shared.height() > 0.0 {
                wrong.push(format!("{size:?} {name}: {word} over {other}"));
            }
        }
    }
    wrong
}

/// All words, whole, on the page and none over another.
#[test]
fn no_words_are_cut_or_lie_over_others_in_any_state() {
    let mut wrong = Vec::new();
    for size in SIZES {
        for name in STATES {
            let mut stage = Stage::new(size, name);
            assert!(stage.words().len() >= 3, "{name}");
            wrong.extend(wrong_words(&mut stage, name));
            stage.day();
            wrong.extend(wrong_words(&mut stage, &format!("{name} by day")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The largest numbers, the longest words, and those of a dish that has just started.
#[test]
fn rare_numbers_have_room_too() {
    type Change = fn(&mut StarlinkStatus, &mut StarlinkHistory);
    let cases: [(&str, Change); 9] = [
        ("fast", |status, history| {
            (status.down_bps, status.up_bps) = (Some(8.4e9), Some(999e6));
            history.down_mbps[9] = Some([90.0, 1_240.0].into());
            history.up_mbps[9] = Some([90.0, 1_240.0].into());
            (history.watts_now, history.energy_wh) = (Some(137.0), Some(36.9));
            history.watts[9] = Some([90.0, 137.0].into());
            history.breaks = Some(450);
            (history.down_bytes, history.up_bytes) = (Some(123_000_000_000), Some(990_000_000));
            history.lost_s = Some(899.0);
        }),
        ("full", |status, history| {
            (status.down_bps, status.up_bps) = (Some(888e6), Some(888e6));
            history.down_mbps[9] = Some([90.0, 1_240.0].into());
            history.up_mbps[9] = Some([90.0, 1_240.0].into());
            (status.obstructed_pct, status.obstructed_time_pct) = (Some(100.0), Some(100.0));
            (status.signal_pct, status.signal) = (Some(100.0), carlink_core::DishSignal::Good);
            status.latency_ms = Some(888.0);
            history.breaks = Some(12);
        }),
        ("too hot", |status, _| {
            status.state = DishState::TooHot;
            status.uptime_s = Some(12 * 86_400 + 22 * 3600);
        }),
        ("starts", |status, _| {
            status.state = DishState::Starting;
            (status.uptime_s, status.watched_s) = (Some(40), Some(40));
        }),
        ("searches", |status, _| {
            status.state = DishState::Searching;
            (status.gps_ok, status.gps_satellites) = (Some(false), Some(13));
        }),
        ("in the way", |status, _| {
            status.state = DishState::Online;
            status.obstructed = Some(true);
            status.uptime_s = Some(12 * 86_400 + 22 * 3600);
            status.watched_s = status.uptime_s;
        }),
        ("update", |status, _| {
            status.update = DishUpdate::Installing;
            status.update_pct = Some(100.0);
            status.alerts = vec![DishAlert::NoCable];
        }),
        ("weak", |status, _| {
            status.alerts = vec![DishAlert::NoCable, DishAlert::UnexpectedPlace];
            status.signal = carlink_core::DishSignal::AlwaysWeak;
        }),
        ("nothing", |status, history| {
            let alerts = std::mem::take(&mut status.alerts);
            *status = StarlinkStatus::without_answer(DishContact::Reached);
            status.alerts = alerts;
            *history = StarlinkHistory::default();
        }),
    ];
    let mut wrong = Vec::new();
    for size in SIZES {
        for name in ["starlink-trouble", "starlink-trouble-details"] {
            for (case, change) in cases {
                for more_lines in [false, true] {
                    let mut stage = Stage::new(size, name);
                    stage.app.starlink_view.more_lines = more_lines;
                    let state = &mut stage.app.state;
                    change(&mut state.starlink, &mut state.starlink_history);
                    let what = format!("{name} {case}");
                    wrong.extend(wrong_words(&mut stage, &what));
                    let details = name.ends_with("details");
                    if case == "fast" && !details {
                        assert!(stage.says("Peak 1.2 Gbps") && stage.says("Gbps"));
                    }
                    if case == "nothing" && details {
                        let zero = |word: &str| word.starts_with('0') || word.starts_with("±0");
                        let words = stage.words();
                        let made_up = words.iter().find(|(word, _)| zero(word));
                        assert_eq!(made_up, None, "nobody said that it is 0");
                    }
                }
            }
        }
    }
    wrong.sort();
    wrong.dedup();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Words and signs on the grounds of this page, which are not those of the others.
#[test]
fn every_word_is_readable_on_the_grounds_of_the_page() {
    use crate::theme::{PRESS_CONTRAST, contrast};
    for (p, ground, alarm) in [
        (ink::NIGHT, ink::GROUND[0], ALARM[0]),
        (ink::DAY, ink::GROUND[1], ALARM[1]),
    ] {
        for ground in ground.into_iter().chain([p.surface, p.surface_hi, alarm]) {
            assert!(contrast(p.text, ground) >= 7.0, "text on {ground:?}");
        }
        for ground in ground.into_iter().chain([p.surface]) {
            assert!(contrast(p.text_dim, ground) >= 4.5, "dim on {ground:?}");
        }
        // Signs, which are no words.
        for ground in ground.into_iter().chain([alarm]) {
            assert!(contrast(p.warning, ground) >= 3.0, "warning on {ground:?}");
        }
        assert!(contrast(p.ok, ground[0]) >= 3.0 && contrast(p.ok, ground[1]) >= 3.0);
        for ground in ground.into_iter().chain([p.surface, alarm]) {
            let pressed = ground.blend(p.pressed_on(ground));
            assert!(contrast(pressed, ground) >= PRESS_CONTRAST, "{ground:?}");
        }
        // It is the page's own set of colours for that of the others.
        let others = if p == ink::NIGHT {
            Palette::DARK
        } else {
            Palette::LIGHT
        };
        assert_eq!(ink::palette(&others), p);
    }
}

/// What says something about directions is there only when somebody knows them.
#[test]
fn letters_and_the_aim_need_a_map_that_lies_to_the_north() {
    for size in SIZES {
        let wide = size == SIZES[1];
        for (name, letters, aim) in [
            ("starlink", true, true),
            ("starlink-young", true, true),
            ("starlink-roof", false, false),
            ("starlink-asking", false, false),
        ] {
            let mut stage = Stage::new(size, name);
            for letter in ["N", "E", "S", "W"] {
                assert_eq!(stage.says(letter), letters, "{size:?} {name} {letter}");
            }
            assert_eq!(stage.says("Dish aim"), aim && wide, "{size:?} {name}");
        }
        // North is known, and where the dish looks is not.
        let mut stage = Stage::new(size, "starlink");
        stage.app.state.starlink.aim.azimuth = None;
        assert!(stage.says("N") && !stage.says("Dish aim"));
    }
}

/// The needles go on their way, and then the page is quiet.
#[test]
fn needles_come_to_rest() {
    let mut stage = Stage::new(SIZES[1], "starlink-details");
    let form = |stage: &Stage| stage.app.starlink_view.dials.made();
    let before = form(&stage);
    stage.app.state.starlink_history.watts_now = Some(20.0);
    stage.app.state.starlink.aim.azimuth = Some(2.0);
    for _ in 0..12 {
        stage.draw(vec![]);
    }
    let after = form(&stage);
    assert!(after[0] > before[0] && after[1] > before[1], "{after:?}");
    for _ in 0..12 {
        stage.draw(vec![]);
    }
    assert_eq!(form(&stage), after, "nothing moves without an end");
}

/// The small picture has all that the wide one says, on the second side of its list.
#[test]
fn every_line_of_the_wide_picture_can_be_reached_in_the_small_one() {
    let mut wide = Stage::new(SIZES[1], "starlink-trouble-details");
    let names = [
        "Pings lost now",
        "GPS",
        "Cable",
        "Software",
        "Running",
        "View blocked",
        "Time blocked",
        "Sky watched",
        "Dish tilt",
        "Accuracy",
        "Turned",
    ];
    assert!(names.iter().all(|name| wide.says(name)));
    let best = "Best N 12°, 72° up";
    assert!(wide.says(best) && wide.says("Too weak") && wide.says("18%"));
    let mut small = Stage::new(SIZES[0], "starlink-trouble-details");
    let mut seen: Vec<&str> = names.into_iter().filter(|name| small.says(name)).collect();
    assert!(small.says("Downloaded, 15 min"));
    small.tap("more lines");
    assert!(!small.says("Downloaded, 15 min") && small.says("27%"));
    assert!(small.says("Best aim") && best.ends_with("N 12°, 72° up"));
    assert!(small.says("N 12°, 72° up") && small.says("Too weak") && small.says("18%"));
    seen.extend(names.into_iter().filter(|name| small.says(name)));
    assert_eq!(seen, names);
    small.tap("more lines");
    assert!(small.says("Downloaded, 15 min"));
    // Opened again it begins with the first side.
    small.tap("more lines");
    small.tap("\"Overview\"");
    small.tap("\"Details\"");
    assert!(small.says("Downloaded, 15 min"));
}

/// Right after a start the dish says 0 for all that it does not know yet.
#[test]
fn a_sky_that_nobody_has_seen_is_not_praised() {
    for size in SIZES {
        let mut stage = Stage::new(size, "starlink-young");
        let state = &mut stage.app.state;
        state.starlink.watched_s = Some(0);
        state.starlink_map.cells.fill(0);
        assert!(stage.says("Sky view") && !stage.says("Clear so far"));
        stage.tap("\"Details\"");
        stage.app.starlink_view.more_lines = true;
        let unknown = stage.words().iter().filter(|(w, _)| w == NOTHING).count();
        assert_eq!(unknown, 3, "view, time and how long");
    }
}

/// Every warning alone in the line of the state, and in the list of the details.
#[test]
fn every_warning_and_every_state_has_room() {
    for size in SIZES {
        let mut stage = Stage::new(size, "starlink-details");
        for details in [false, true] {
            stage.app.starlink_view.details = details;
            for (n, alert) in ALL_ALERTS.into_iter().enumerate() {
                stage.app.state.starlink.state = ALL_STATES[n % ALL_STATES.len()];
                stage.app.state.starlink.alerts = vec![alert];
                let words = stage.words();
                let cut = words.iter().find(|(word, _)| word.contains('…'));
                assert_eq!(cut, None, "{size:?} {alert:?}");
                assert!(!details || words.iter().any(|(w, _)| w == warning_words(alert)));
            }
        }
    }
}

/// How long it runs never lies on the scale of the dome, in one line or below two.
#[test]
fn a_long_time_ends_before_the_scale_of_the_dome() {
    let long = 128 * 86_400 + 22 * 3600;
    for state in ALL_STATES {
        for uptime in [long, 23 * 3600 + 59 * 60] {
            let mut stage = Stage::new(SIZES[1], "starlink");
            let status = &mut stage.app.state.starlink;
            (status.state, status.uptime_s) = (state, Some(uptime));
            let dome = Place {
                c: [776.0, 462.0],
                radius: 292.0,
                points: 0,
            };
            let words = stage.words();
            let runs = words.iter().find(|(word, _)| word.starts_with("Running"));
            let (word, r) = runs.expect("how long it runs");
            let free = dome.scale_at(r.bottom()) - r.right();
            assert!(
                free >= 12.0,
                "{state:?}: {word} is {free} px from the scale"
            );
            stage.tap("\"Details\"");
            assert!(stage.says(&runs_for(uptime)), "the details have all of it");
        }
    }
}

/// The small picture has no room for a name in the round sign, so it stands below. Notes
/// beside warnings are told there too.
#[test]
fn the_small_first_view_names_a_warning_and_the_notes() {
    let mut named = 0;
    for alert in ALL_ALERTS {
        let mut stage = Stage::new(SIZES[0], "starlink-roof");
        stage.app.state.starlink.alerts = vec![alert];
        named += usize::from(stage.says(warning_words(alert)));
        assert_eq!(wrong_words(&mut stage, "one"), Vec::<String>::new());
    }
    // With the built-in letters, which are wider, some fewer.
    let least = if inter().is_some() { 14 } else { 9 };
    assert!(named >= least, "{named} have room");
    let mut stage = Stage::new(SIZES[0], "starlink-trouble");
    assert!(stage.says("5 warnings") && stage.says("2 notes"));
}

/// The two lists at the bottom of the small picture stand on the same lines.
#[test]
fn both_lists_of_the_small_picture_share_their_lines() {
    let mut stage = Stage::new(SIZES[0], "starlink-trouble-details");
    let words = stage.words();
    let place = |what: &str| {
        let found = words.iter().find(|(word, _)| word == what);
        found.unwrap_or_else(|| panic!("no {what}")).1.center().y
    };
    // Of words with letters of the same height.
    for (left, right) in [
        ("The dish is not upright", "Cable"),
        ("2 more, 2 notes", "Sky, aim and more"),
    ] {
        let (left, right) = (place(left), place(right));
        assert!((left - right).abs() < 5.0, "{left} {right}");
    }
}

fn gauge_at(size: (u32, u32)) -> ([f32; 2], f32) {
    let end = size.0 as f32 - 32.0;
    if size == SIZES[1] {
        ([end - 132.0, 330.0], 124.0)
    } else {
        ([end - 121.0, 306.0], 112.0)
    }
}

/// The words in the ring of a gauge keep clear of its ticks.
#[test]
fn the_word_for_the_signal_is_clear_of_the_ticks() {
    use carlink_core::DishSignal;
    for size in SIZES {
        for (signal, word) in [
            (DishSignal::AlwaysWeak, "Too weak"),
            (DishSignal::Weak, "Weak"),
            (DishSignal::Good, "Good"),
        ] {
            let mut stage = Stage::new(size, "starlink-trouble-details");
            stage.app.state.starlink.signal = signal;
            let words = stage.words();
            let (_, r) = words.iter().find(|(w, _)| w == word).expect(word);
            let (c, radius) = gauge_at(size);
            for n in 0..=60 {
                let deg = -135.0 + 4.5 * n as f32;
                let long = if n % 6 == 0 { 20.0 } else { 14.0 };
                for by in 0..=long as usize {
                    let [x, y] = ink::on_circle(c, radius - by as f32, deg);
                    let far = r.distance_to_pos(Pos2::new(x, y));
                    assert!(far >= 6.0, "{size:?} {word}: {far} px to the tick at {deg}");
                }
            }
        }
    }
}

/// The word and the percentage are two fields of the answer: one can be there alone.
#[test]
fn a_bad_signal_has_its_sign_without_a_percentage_too() {
    for size in SIZES {
        let mut signs = [0, 0];
        for (n, signal) in [
            carlink_core::DishSignal::Good,
            carlink_core::DishSignal::AlwaysWeak,
        ]
        .into_iter()
        .enumerate()
        {
            let mut stage = Stage::new(size, "starlink-roof-details");
            let status = &mut stage.app.state.starlink;
            (status.signal, status.signal_pct) = (signal, None);
            let (c, radius) = gauge_at(size);
            let inside = Rect::from_center_size(c.into(), vec2(radius, radius * 1.6));
            let amber = ink::NIGHT.warning;
            let shapes = stage.draw(vec![]);
            let found = shapes.iter().filter(|s| {
                let r = s.shape.visual_bounding_rect();
                inside.contains_rect(r) && format!("{:?}", s.shape).contains(&format!("{amber:?}"))
            });
            signs[n] = found.count();
        }
        assert!(signs[0] == 0 && signs[1] > 0, "{size:?}: {signs:?}");
    }
}

/// The letters of the compass, wherever the dish looks and wherever it should.
#[test]
fn the_letters_of_the_compass_stand_free() {
    for size in SIZES {
        let (c, radius) = if size == SIZES[1] {
            ([1089.0, 330.0], 124.0)
        } else {
            ([588.0, 306.0], 112.0)
        };
        for deg in [0.0, 90.0, 180.0, 270.0] {
            let mut stage = Stage::new(size, "starlink-trouble-details");
            stage.app.starlink_view.more_lines = true;
            let aim = &mut stage.app.state.starlink.aim;
            (aim.azimuth, aim.wanted_azimuth) = (Some(deg), Some(deg + 180.0));
            for _ in 0..12 {
                stage.draw(vec![]);
            }
            let words = stage.words();
            let number = format!("{deg:.0}°");
            let (_, number) = words.iter().find(|(word, _)| *word == number).expect("it");
            for letter in ["N", "E", "S", "W"] {
                let near = |r: &Rect| r.center().distance(c.into()) > radius * 0.7;
                let here = words.iter().filter(|(word, r)| word == letter && near(r));
                let (_, r) = here
                    .min_by(|(_, a), (_, b)| {
                        let far = |r: &Rect| r.center().distance(c.into());
                        far(a).total_cmp(&far(b))
                    })
                    .expect(letter);
                // All arcs and the tip of the needle begin 1 px outside or more.
                let corners = [
                    r.left_top(),
                    r.right_top(),
                    r.left_bottom(),
                    r.right_bottom(),
                    r.center_top(),
                    r.center_bottom(),
                ];
                let far = corners.map(|at| at.distance(c.into()));
                let far = far.into_iter().fold(0.0, f32::max);
                assert!(far <= radius + 0.5, "{size:?} {letter}: {far} of {radius}");
                let beside = (r.left() - number.right()).max(number.left() - r.right());
                let over = (r.top() - number.bottom()).max(number.top() - r.bottom());
                let free = beside.max(over);
                assert!(free >= 10.0, "{size:?} {letter}: {free} px to the number");
            }
        }
    }
}

/// The page is left, or the dish is lost: its map stays nowhere.
#[test]
fn the_map_is_forgotten_with_the_page() {
    let mut stage = Stage::new(SIZES[1], "starlink");
    assert!(stage.app.starlink_view.sky.picture().is_some());
    stage.app.open(Screen::Home);
    stage.app.state.starlink_map = carlink_core::StarlinkMap::default();
    stage.draw(vec![]);
    let view = &mut stage.app.starlink_view;
    assert!(view.sky.picture().is_none() && !view.sky.is_north());
    assert!(!view.sky.forget(), "nothing is left to forget");
}

/// A new answer within the same five seconds is no new step.
#[test]
fn the_light_of_now_flares_for_a_new_step_only() {
    let mut stage = Stage::new(SIZES[1], "starlink-roof");
    let mut since = |t: u64| {
        stage.app.state.starlink_history = dish::history(t);
        stage.draw(vec![]);
        stage.app.starlink_view.graphs[0].newest
    };
    let first = since(1);
    assert!(first.is_some());
    assert_eq!(since(4), first);
    assert_ne!(since(6), first);
}

#[test]
fn the_tabs_and_the_line_of_warnings_lead_to_the_details() {
    for size in SIZES {
        let mut stage = Stage::new(size, "starlink-trouble");
        assert!(stage.says("Download") && !stage.says("Power"));
        stage.tap("\"Details\"");
        assert!(stage.says("Power") && !stage.says("Download"));
        stage.tap("\"Overview\"");
        assert!(stage.says("Download"));
        stage.tap("\"warnings\"");
        assert!(stage.says("Power"));
        // Opened again it begins with the sky.
        stage.app.open(Screen::Home);
        stage.app.open(Screen::Starlink);
        assert!(!stage.app.starlink_view.details);
    }
    // Without a warning the line is no button.
    let mut stage = Stage::new(SIZES[0], "starlink-roof");
    take_targets();
    stage.draw(vec![]);
    assert!(
        !take_targets()
            .iter()
            .any(|(_, what)| what.contains("warnings"))
    );
}

#[test]
fn every_warning_can_be_reached() {
    for size in SIZES {
        let mut stage = Stage::new(size, "starlink-trouble-details");
        let all = stage.app.state.starlink.alerts.clone();
        let mut seen = Vec::new();
        for _ in 0..all.len() {
            for alert in &all {
                if !seen.contains(alert) && stage.says(warning_words(*alert)) {
                    seen.push(*alert);
                }
            }
            stage.tap("more warnings");
        }
        assert_eq!(seen.len(), all.len(), "{size:?}: {seen:?}");
        // The dish takes some of them back while the last ones are shown.
        stage.app.starlink_view.warnings_from = 6;
        stage.app.state.starlink.alerts.truncate(1);
        assert!(stage.says(warning_words(all[0])));
    }
}

#[test]
fn the_account_can_be_opened_whatever_the_dish_says() {
    for size in SIZES {
        for name in STATES {
            let mut stage = Stage::new(size, name);
            let before = stage.app.sent.len();
            stage.tap("Open account");
            let sent = format!("{:?}", &stage.app.sent[before..]);
            assert!(sent.contains("StarlinkAccount"), "{size:?} {name}: {sent}");
        }
    }
}

/// Between two answers only the figures change: no other word gets another place.
#[test]
fn new_numbers_move_nothing() {
    for size in SIZES {
        for name in ["starlink-roof", "starlink-roof-details"] {
            let mut stage = Stage::new(size, name);
            let mut places = |down: f32, ms: f32, watts: f32, energy: f32| {
                let state = &mut stage.app.state;
                state.starlink.down_bps = Some(down * 1e6);
                state.starlink.latency_ms = Some(ms);
                state.starlink_history.watts_now = Some(watts);
                state.starlink_history.energy_wh = Some(energy);
                let figures = |word: &str| word.chars().all(|c| c.is_ascii_digit() || c == '.');
                let words = stage.words().into_iter().filter(|(word, _)| !figures(word));
                // These say another number themselves, and their units stay in their place.
                let units = [" kWh a day", " Wh"];
                let words =
                    words.map(
                        |(word, r)| match units.iter().find(|unit| word.ends_with(**unit)) {
                            Some(unit) => ((*unit).to_owned(), r.right()),
                            None => (format!("{word} {r:?}"), 0.0),
                        },
                    );
                words.collect::<Vec<_>>()
            };
            let first = places(54.0, 31.0, 65.0, 17.0);
            for [down, ms, watts, energy] in [
                [212.0, 128.0, 61.0, 16.0],
                [4.3, 9.0, 99.0, 5.1],
                [98.0, 24.0, 137.0, 36.9],
                [54.0, 31.0, 22.0, 5.5],
            ] {
                let next = places(down, ms, watts, energy);
                let what = format!("{size:?} {name}: {watts} W, {energy} Wh");
                assert_eq!(first.len(), next.len(), "{what}");
                for ((word, end), (new, new_end)) in first.iter().zip(&next) {
                    // The places of letters are rounded.
                    assert!(
                        word == new && (end - new_end).abs() < 0.5,
                        "{what}: {word} {new}"
                    );
                }
            }
        }
    }
}

/// The map and the graphs are worked out when their data comes, and not for a number.
#[test]
fn nothing_is_worked_out_twice() {
    let mut stage = Stage::new(SIZES[1], "starlink-roof");
    let made = |stage: &Stage| {
        let view = &stage.app.starlink_view;
        (
            view.sky.made,
            view.graphs.each_ref().map(|graph| graph.form.made),
        )
    };
    assert_eq!(made(&stage), (1, [1, 1, 1, 0]));
    for n in 0..20 {
        stage.app.state.starlink.down_bps = Some(n as f32 * 7e6);
        stage.draw(vec![]);
    }
    assert_eq!(made(&stage), (1, [1, 1, 1, 0]));
    stage.app.state.starlink_history = dish::history(4);
    stage.draw(vec![]);
    assert_eq!(made(&stage), (1, [2, 2, 2, 0]));
    let dome = stage.app.starlink_view.dome.made();
    stage.draw(vec![]);
    assert_eq!(stage.app.starlink_view.dome.made(), dome);
    // Day and night have other colours: the light of the dome is in its picture.
    stage.day();
    let (maps, graphs) = made(&stage);
    assert_eq!(
        (maps, graphs),
        (2, [3, 3, 3, 0]),
        "once, and not for each picture"
    );
}

/// The worst case is not an empty graph.
#[test]
fn a_quarter_of_an_hour_without_internet_is_one_full_block() {
    for size in SIZES {
        let mut stage = Stage::new(size, "starlink-young");
        let made = stage.app.starlink_view.graphs[2].form.made;
        let history = &mut stage.app.state.starlink_history;
        history.latency_ms.fill(None);
        history.drop_pct.fill(Some([100.0, 100.0].into()));
        let warning = graph::lost_ink(ink::Ink { day: false }, true);
        let steps = stage.app.state.starlink_history.steps() as f32;
        let shapes = stage.draw(vec![]);
        assert_eq!(stage.app.starlink_view.graphs[2].form.made, made + 1);
        let blocks: Vec<Rect> = shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            })
            .flat_map(|mesh| mesh.vertices.as_chunks::<4>().0)
            .filter(|four| four.iter().all(|v| v.color == warning))
            .map(|four| Rect::from_min_max(four[0].pos, four[3].pos))
            .filter(|r| r.height() > 60.0)
            .collect();
        let [block] = blocks.as_slice() else {
            panic!("{size:?}: {blocks:?}");
        };
        // All of the short time that the dish runs.
        assert!(block.width() > steps, "{size:?}: {block:?}");
    }
}

/// `cargo test --release -p carlink-shell --lib time_to_draw_starlink -- --ignored --nocapture`
#[test]
#[ignore = "only measures"]
#[allow(clippy::print_stdout)]
fn time_to_draw_starlink() {
    let middle = |mut runs: Vec<f64>| {
        runs.sort_by(f64::total_cmp);
        runs[runs.len() / 2]
    };
    let ms = |start: Instant| start.elapsed().as_secs_f64() * 1000.0;
    for size in SIZES {
        for name in [
            "starlink-roof",
            "starlink-trouble",
            "starlink-trouble-details",
        ] {
            let mut stage = Stage::new(size, name);
            let mut time = |change: &mut dyn FnMut(&mut ShellApp, u64)| {
                let runs = (0..60).map(|n| {
                    change(&mut stage.app, n);
                    let start = Instant::now();
                    let shapes = stage.draw(vec![]);
                    let drawn = ms(start);
                    let start = Instant::now();
                    std::hint::black_box(stage.ctx.tessellate(shapes, 1.0));
                    (drawn, ms(start))
                });
                let (drawn, forms): (Vec<f64>, Vec<f64>) = runs.unzip();
                format!("{:.2} + {:.2} ms", middle(drawn), middle(forms))
            };
            let still = time(&mut |_, _| {});
            let graphs = time(&mut |app, n| {
                app.state.starlink_history = dish::history(4 + n * 4);
            });
            let map = time(&mut |app, n| {
                app.state.starlink_map.cells[0] = (n % 2) as u8;
            });
            println!(
                "{size:?} {name}: drawn and tessellated: still {still}, new graphs {graphs}, new map {map}"
            );
        }
    }
    // The demo waits for the picture of a map. In the car it is made beside the drawing.
    let (ctx, mut sky) = (egui::Context::default(), Sky::default());
    let map = |n: u8| {
        let (_, _, mut map) = dish::special("starlink-trouble").expect("a map");
        map.cells[0] = n;
        map
    };
    let calls = (0..10).flat_map(|n| {
        let (map, made) = (map(n), sky.made);
        let mut calls = Vec::new();
        while sky.made == made {
            let start = Instant::now();
            sky.follow(&ctx, &map, false, false);
            calls.push(ms(start));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        calls
    });
    let longest = calls.fold(0.0, f64::max);
    println!("a new map holds up a picture by {longest:.2} ms at most");
}
