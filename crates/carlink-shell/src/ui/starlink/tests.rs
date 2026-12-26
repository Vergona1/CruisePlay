use std::time::Instant;

use carlink_core::ShellCommand;
use carlink_core::config::ThemeMode;
use eframe::App as _;
use egui::{Event, PointerButton, Pos2, RawInput, Shape, vec2};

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

/// The whole shell with the page in front.
struct Stage {
    app: ShellApp,
    ctx: egui::Context,
    size: (u32, u32),
    now: u64,
}

impl Stage {
    fn new(size: (u32, u32), name: &str) -> Self {
        let mut stage = Self {
            app: demo_sized(&format!("{}x{}", size.0, size.1)),
            ctx: egui::Context::default(),
            size,
            now: 10_000,
        };
        assert!(stage.app.show_page(name), "{name}");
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

/// All words, whole, on the page and none over another.
#[test]
fn no_words_are_cut_or_lie_over_others_in_any_state() {
    let mut wrong = Vec::new();
    for size in SIZES {
        for name in STATES {
            let mut stage = Stage::new(size, name);
            let words = stage.words();
            assert!(words.len() >= 3, "{name}");
            for (n, (word, r)) in words.iter().enumerate() {
                if word.contains('…') {
                    wrong.push(format!("{size:?} {name}: {word}"));
                }
                if r.right() > size.0 as f32 - 32.0 || r.bottom() > 850.0 {
                    wrong.push(format!("{size:?} {name}: {word} at {r:?}"));
                }
                for (other, by) in &words[..n] {
                    let shared = r.intersect(*by);
                    if shared.width() > 0.0 && shared.height() > 0.0 {
                        wrong.push(format!("{size:?} {name}: {word} over {other}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The largest numbers and those of a dish that has just started.
#[test]
fn rare_numbers_have_room_too() {
    for size in SIZES {
        for name in ["starlink-trouble", "starlink-trouble-details"] {
            for more_lines in [false, true] {
                let mut stage = Stage::new(size, name);
                stage.app.starlink_view.more_lines = more_lines;
                let state = &mut stage.app.state;
                let (status, history) = (&mut state.starlink, &mut state.starlink_history);
                (status.down_bps, status.up_bps) = (Some(8.4e9), Some(999e6));
                history.down_mbps[9] = Some([90.0, 1_240.0].into());
                history.up_mbps[9] = Some([90.0, 1_240.0].into());
                (history.watts_now, history.energy_wh) = (Some(137.0), Some(36.9));
                history.watts[9] = Some([90.0, 137.0].into());
                history.breaks = Some(450);
                (history.down_bytes, history.up_bytes) = (Some(123_000_000_000), Some(990_000_000));
                history.lost_s = Some(899.0);
                let words = stage.words();
                for (n, (word, r)) in words.iter().enumerate() {
                    assert!(!word.contains('…'), "{size:?} {name}: {word}");
                    for (other, by) in &words[..n] {
                        let shared = r.intersect(*by);
                        let over = shared.width() > 0.0 && shared.height() > 0.0;
                        assert!(!over, "{size:?} {name}: {word} over {other}");
                    }
                }
                let said = |what: &str| words.iter().any(|(words, _)| words == what);
                assert!(name.ends_with("details") || said("Peak 1.2 Gbps") && said("Gbps"));
            }
        }
    }
}

/// The small picture has all that the wide one says, on the second side of its list.
#[test]
fn every_line_of_the_wide_picture_can_be_reached_in_the_small_one() {
    let mut wide = Stage::new(SIZES[1], "starlink-trouble-details");
    let names = [
        "Pings lost now",
        "Signal",
        "GPS",
        "Cable",
        "Software",
        "Running",
        "View blocked",
        "Time blocked",
        "Sky watched for",
        "Best aim",
        "Tilt of the dish",
        "Accuracy",
        "Turned",
    ];
    assert!(names.iter().all(|name| wide.says(name)));
    let mut small = Stage::new(SIZES[0], "starlink-trouble-details");
    let mut seen: Vec<&str> = names.into_iter().filter(|name| small.says(name)).collect();
    assert!(small.says("Downloaded, 15 min"));
    small.tap("more lines");
    assert!(!small.says("Downloaded, 15 min") && small.says("27%"));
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
    let alerts = [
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
    let states = [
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
    for size in SIZES {
        let mut stage = Stage::new(size, "starlink-details");
        for details in [false, true] {
            stage.app.starlink_view.details = details;
            for (n, alert) in alerts.into_iter().enumerate() {
                stage.app.state.starlink.state = states[n % states.len()];
                stage.app.state.starlink.alerts = vec![alert];
                let words = stage.words();
                let cut = words.iter().find(|(word, _)| word.contains('…'));
                assert_eq!(cut, None, "{size:?} {alert:?}");
                assert!(!details || words.iter().any(|(w, _)| w == warning_words(alert)));
            }
        }
    }
}

#[test]
fn the_tabs_and_the_line_of_warnings_lead_to_the_details() {
    for size in SIZES {
        let mut stage = Stage::new(size, "starlink-trouble");
        assert!(stage.says("Download") && !stage.says("Power now"));
        stage.tap("\"Details\"");
        assert!(stage.says("Power now") && !stage.says("Download"));
        stage.tap("\"Overview\"");
        assert!(stage.says("Download"));
        stage.tap("\"warnings\"");
        assert!(stage.says("Power now"));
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
                let words = stage.words();
                let figures = |word: &str| word.chars().all(|c| c.is_ascii_digit() || c == '.');
                // This one says another number itself, and keeps its right end.
                let words = words.into_iter().map(|(word, r)| match word.as_str() {
                    day if day.ends_with("kWh a day") => (String::new(), r.with_min_x(0.0)),
                    _ => (word, r),
                });
                let words = words.filter(|(word, _)| word.is_empty() || !figures(word));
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
                assert_eq!(first, next, "{size:?} {name}: {watts} W, {energy} Wh");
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
            view.graphs.each_ref().map(|graph| graph.made),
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
    // Day and night only dye the map. The graphs hold their colours and are made again.
    let settings = stage.app.state.settings.as_mut().expect("settings");
    settings.look.theme = ThemeMode::Light;
    let (key, value) = ("shell.theme".into(), "light".into());
    stage.app.send(ShellCommand::SetSetting { key, value });
    for _ in 0..12 {
        stage.draw(vec![]);
    }
    assert_eq!(stage.app.palette().background, Palette::LIGHT.background);
    let (maps, graphs) = made(&stage);
    assert_eq!(maps, 1);
    assert!(graphs[0] > 2, "it is day");
}

/// The worst case is not an empty graph.
#[test]
fn a_quarter_of_an_hour_without_internet_is_one_full_block() {
    for size in SIZES {
        let mut stage = Stage::new(size, "starlink-young");
        let made = stage.app.starlink_view.graphs[2].made;
        let history = &mut stage.app.state.starlink_history;
        history.latency_ms.fill(None);
        history.drop_pct.fill(Some([100.0, 100.0].into()));
        let warning = stage.app.palette().warning;
        let steps = stage.app.state.starlink_history.steps() as f32;
        let shapes = stage.draw(vec![]);
        assert_eq!(stage.app.starlink_view.graphs[2].made, made + 1);
        let blocks: Vec<Rect> = shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Rect(r) if r.fill == warning && r.rect.height() > 60.0 => Some(r.rect),
                _ => None,
            })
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
}
