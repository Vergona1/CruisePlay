//! The start intro on the whole shell, picture by picture.

use carlink_core::config::ThemeMode;
use carlink_core::{
    AppId, AssistantPhase, AssistantUiState, CallStatus, Destination, DestinationSource, GreetName,
    IntroStep, LinkPhase, LinkStatus, SHOWN_NAME, ShellCommand, ShellEvent, ToastLevel,
};
use egui::{Color32, Pos2, Rect, Shape, pos2, vec2};

use super::*;
use crate::app::UiAction;
use crate::screen::SettingsPage;
use crate::state::ShellInput;
use crate::ui::motion_tests::Reel;
use crate::ui::testing::take_targets;

const ALEX: &str = "Alex";

fn set(reel: &mut Reel, key: &str, value: serde_json::Value) {
    let key = key.into();
    reel.app.send(ShellCommand::SetSetting { key, value });
}

/// The home screen of the wide or the small car, by night or by day.
fn home(wide: bool, theme: ThemeMode, name: &str) -> Reel {
    let mut reel = Reel::new();
    if wide {
        reel.grow();
    }
    set(&mut reel, "shell.theme", serde_json::json!(theme));
    set(&mut reel, "shell.greet_name", serde_json::json!(name));
    reel.rest();
    reel
}

fn usual(name: &str) -> Reel {
    home(false, ThemeMode::Dark, name)
}

fn tell(reel: &mut Reel, step: IntroStep) {
    reel.app.show_event(ShellEvent::Intro(step));
}

/// The intro waits for some pictures, and the first one to the car is drawn: 0 ms.
fn start(reel: &mut Reel) {
    let greet = !reel.app.look().greet_name.is_empty();
    tell(reel, IntroStep::Wait { greet });
    for _ in 0..3 {
        reel.step();
        assert!(matches!(reel.app.intro_now, Some(Moment::Ground(1.0))));
    }
    tell(reel, IntroStep::Run { since_ms: 0 });
    reel.step();
}

/// Pictures at 30 a second, until `ms` after the start.
fn go(reel: &mut Reel, from: u64, to: u64) {
    let mut at = from;
    while at < to {
        let ms = (to - at).min(33);
        reel.draw(ms, vec![]);
        at += ms;
    }
}

/// Everything of a picture that is not empty.
fn drawn(reel: &Reel) -> Vec<Shape> {
    fn flat(shape: &Shape, out: &mut Vec<Shape>) {
        match shape {
            Shape::Vec(all) => all.iter().for_each(|s| flat(s, out)),
            Shape::Noop => {}
            other => out.push(other.clone()),
        }
    }
    let mut out = Vec::new();
    reel.shapes.iter().for_each(|s| flat(s, &mut out));
    out
}

/// The rectangle of what is drawn as this text.
fn text_rect(reel: &Reel, words: &str) -> Option<Rect> {
    drawn(reel).iter().find_map(|shape| match shape {
        Shape::Text(t) if t.galley.text() == words => {
            Some(t.galley.mesh_bounds.translate(t.pos.to_vec2()))
        }
        _ => None,
    })
}

#[test]
fn it_ends_in_the_normal_home_screen_on_every_screen() {
    for wide in [false, true] {
        for theme in [ThemeMode::Dark, ThemeMode::Light] {
            for (name, end) in [("", END_MS[0]), (ALEX, END_MS[1])] {
                let mut reel = home(wide, theme, name);
                start(&mut reel);
                // The last picture before that is as good as the normal screen.
                go(&mut reel, 0, end - 2);
                assert!(reel.app.intro.is_some(), "not before its time");
                let lit = reel.app.lit().expect("it still runs");
                // Row and column of the last icon together.
                for (off, share) in [lit.bar(), lit.icon(6)] {
                    assert!(off.length() < 1.0 && share == 1.0, "{off:?} {share}");
                }
                assert!(lit.name() == 0.0 && lit.greeting().is_none());
                reel.draw(2, vec![]);
                assert!(reel.app.intro.is_none(), "{wide} {theme:?} {name}");
                let last = drawn(&reel);
                reel.step();
                assert!(last == drawn(&reel), "{wide} {theme:?} {name}");
                reel.rest();
                assert!(last == drawn(&reel), "{wide} {theme:?} {name}");
            }
        }
    }
}

#[test]
fn the_first_picture_is_the_plain_ground() {
    for theme in [ThemeMode::Dark, ThemeMode::Light] {
        let mut reel = home(true, theme, ALEX);
        let ground = reel.app.palette().background;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1_920.0, 882.0));
        // While it waits the ground lies over all of the screen.
        tell(&mut reel, IntroStep::Wait { greet: true });
        reel.step();
        let over = drawn(&reel);
        let Some(Shape::Rect(cover)) = over.last() else {
            panic!("nothing covers the screen");
        };
        assert!(cover.fill == ground && cover.rect.contains_rect(screen));
        // At 0 ms nothing but the ground has any colour.
        tell(&mut reel, IntroStep::Run { since_ms: 0 });
        reel.draw(1, vec![]);
        for shape in drawn(&reel) {
            let clear = match &shape {
                Shape::Rect(r) => {
                    [ground, Color32::TRANSPARENT].contains(&r.fill)
                        && (r.stroke.is_empty() || r.stroke.color == Color32::TRANSPARENT)
                }
                Shape::Mesh(m) => m.vertices.iter().all(|v| v.color == Color32::TRANSPARENT),
                Shape::Text(t) => {
                    let unseen = |v: &egui::epaint::Vertex| v.color == Color32::TRANSPARENT;
                    let rows = &t.galley.rows;
                    t.opacity_factor == 0.0
                        || rows
                            .iter()
                            .all(|r| r.visuals.mesh.vertices.iter().all(unseen))
                }
                Shape::Path(p) => match &p.stroke.color {
                    egui::epaint::ColorMode::Solid(c) => {
                        *c == Color32::TRANSPARENT && p.fill == Color32::TRANSPARENT
                    }
                    egui::epaint::ColorMode::UV(of) => p
                        .points
                        .iter()
                        .filter(|at| at.x >= 0.0)
                        .all(|at| of(p.visual_bounding_rect(), *at) == Color32::TRANSPARENT),
                },
                Shape::Circle(c) => c.fill == Color32::TRANSPARENT,
                _ => true,
            };
            assert!(clear, "{shape:?}");
        }
    }
}

/// Where the icon with this name is.
fn icon(reel: &Reel, name: &str) -> Pos2 {
    let label = text_rect(reel, name).unwrap_or_else(|| panic!("no {name}"));
    label.center() - vec2(0.0, 70.0)
}

#[test]
fn a_touch_ends_it_at_once_and_does_what_it_does_without_it() {
    let nowhere = pos2(1_250.0, 30.0);
    for at in [0, 100, 300, 600, 1_000, 1_500] {
        for (what, words) in [("icon", "Settings"), ("bar", "Phone"), ("ground", "")] {
            let mut reel = usual(ALEX);
            start(&mut reel);
            go(&mut reel, 0, at);
            take_targets();
            reel.step();
            let place = match what {
                "ground" => nowhere,
                // The bar draws first, the icons after it.
                "bar" => {
                    let l = reel.app.layout(1_334, 882);
                    let all = take_targets();
                    let mut bar = all.iter().filter(|(r, _)| r.right() <= l.dock_w + 1.0);
                    let found = bar.find(|(_, name)| name.contains(words));
                    found.unwrap_or_else(|| panic!("{all:?}")).0.center()
                }
                _ => icon(&reel, words),
            };
            reel.finger(place, Some(true));
            assert!(reel.app.intro.is_none() && reel.app.intro_now.is_none());
            assert!(text_rect(&reel, SHOWN_NAME).is_none());
            assert!(text_rect(&reel, "Welcome, Alex").is_none());
            assert!(
                text_rect(&reel, "Settings").is_some(),
                "the icons are there"
            );
            reel.finger(place, Some(false));
            reel.step();
            let wants = match what {
                "icon" => Screen::Settings,
                "bar" => Screen::Phone,
                _ => Screen::Home,
            };
            assert_eq!(reel.app.stack.current(), wants, "{what} at {at}");
        }
    }
}

#[test]
fn a_touch_while_it_waits_gives_the_screen_back() {
    let mut reel = usual("");
    tell(&mut reel, IntroStep::Wait { greet: false });
    reel.step();
    let place = icon(&reel, "Settings");
    reel.finger(place, Some(true));
    assert!(reel.app.intro.is_none());
    reel.finger(place, Some(false));
    reel.step();
    assert_eq!(reel.app.stack.current(), Screen::Settings);
    // A word that comes after that does not bring it back.
    tell(&mut reel, IntroStep::Run { since_ms: 0 });
    reel.step();
    assert!(reel.app.intro.is_none());
}

#[test]
fn what_is_wanted_now_ends_it_with_the_next_picture() {
    let assistant = |phase| {
        ShellEvent::Assistant(AssistantUiState {
            phase,
            ..AssistantUiState::default()
        })
    };
    let arrival = ShellEvent::Arrival {
        destination: Destination::from_query("Lakeside Park", DestinationSource::Shortcut),
        timeout_s: 60,
    };
    type Way = Box<dyn Fn(&mut Reel)>;
    let ways: Vec<(&str, Way)> = vec![
        ("call", Box::new(|r| r.call(CallStatus::Incoming))),
        (
            "assistant",
            Box::new(move |r| {
                r.app.show_event(assistant(AssistantPhase::Listening));
            }),
        ),
        ("card", Box::new(move |r| r.app.show_event(arrival.clone()))),
        (
            "map",
            Box::new(|r| {
                r.app
                    .show_event(ShellEvent::Foreground { app: AppId::Waze });
            }),
        ),
        ("off", Box::new(|r| tell(r, IntroStep::Off))),
        (
            "phone page",
            Box::new(|r| {
                r.app.open(Screen::Settings);
                r.app.apply(UiAction::PhoneSetup(true));
            }),
        ),
    ];
    for (what, way) in ways {
        for at in [None, Some(100), Some(1_200)] {
            let mut reel = usual(ALEX);
            match at {
                Some(at) => {
                    start(&mut reel);
                    go(&mut reel, 0, at);
                }
                None => {
                    tell(&mut reel, IntroStep::Wait { greet: true });
                    reel.step();
                }
            }
            assert!(reel.app.intro.is_some());
            way(&mut reel);
            reel.step();
            assert!(reel.app.intro.is_none(), "{what} at {at:?}");
            assert!(reel.app.intro_now.is_none(), "{what} at {at:?}");
            // And it does not begin over it.
            tell(&mut reel, IntroStep::Wait { greet: true });
            reel.step();
            assert_eq!(reel.app.intro.is_some(), what == "off", "{what}");
        }
    }
}

#[test]
fn a_note_lets_it_go_softly_to_its_end() {
    let mut reel = usual("");
    start(&mut reel);
    go(&mut reel, 0, 400);
    reel.app.show_event(ShellEvent::Toast {
        level: ToastLevel::Info,
        text: "Made-up note".into(),
    });
    reel.step();
    assert!(reel.app.intro.is_some());
    go(&mut reel, 0, 66);
    let half = reel.app.lit().expect("on its way");
    assert!(half.settle > 0.3 && half.settle < 0.7, "{half:?}");
    go(&mut reel, 0, 67);
    assert!(reel.app.intro.is_none());
}

#[test]
fn a_new_size_goes_on_from_the_same_moment() {
    for at in [180, 500, 830, 1_500] {
        let mut reel = usual(ALEX);
        start(&mut reel);
        go(&mut reel, 0, at);
        reel.grow();
        reel.step();
        let lit = reel.app.lit().expect("it goes on");
        assert_eq!(lit.ms, (at + 33) as f32);
        let wide = |s: &Shape| matches!(s, Shape::Rect(r) if r.rect.width() == 1_920.0);
        assert!(drawn(&reel).iter().any(wide), "drawn for the new size");
        go(&mut reel, at + 33, END_MS[1]);
        assert!(reel.app.intro.is_none());
        let last = drawn(&reel);
        reel.step();
        assert!(last == drawn(&reel));
    }
}

#[test]
fn what_moves_goes_in_small_steps_and_never_back() {
    let mut last: Option<[Vec2; 4]> = None;
    let first: Vec<Vec2> = (0..=60)
        .map(|i| {
            let lit = Lit {
                ms: i as f32 * 1_000.0 / 30.0,
                times: GREETS,
                settle: 0.0,
                palette: Palette::DARK,
            };
            let now = [
                lit.bar().0,
                lit.icon(0).0,
                lit.icon(5).0,
                vec2(0.0, lit.greeting().map_or(0.0, |(below, _)| below)),
            ];
            if let Some(before) = last.replace(now) {
                for (n, (now, before)) in now.iter().zip(before).enumerate() {
                    let step = (*now - before).length();
                    // The greeting is not there before it comes.
                    if n < 3 || before.y > 0.0 {
                        assert!(step <= 16.0, "{n} at {i}: {step}");
                        assert!(now.length() <= before.length(), "{n} goes back");
                    }
                }
            }
            now[0]
        })
        .collect();
    assert!(first[0].length() <= motion::MOST);
}

#[test]
fn the_parts_are_seen_well_before_they_are_in_their_places() {
    for times in [FULL, GREETS] {
        let at = |ms: f32| Lit {
            ms,
            times,
            settle: 0.0,
            palette: Palette::DARK,
        };
        // A picture where they are clearly there has still some way to go.
        let (off, share) = at(times.bar + 100.0).bar();
        assert!(share > 0.8 && off.length() > 8.0, "{off:?} {share}");
        let (off, share) = at(times.screen + 100.0).icon(0);
        assert!(share > 0.8 && off.length() > 6.0, "{off:?} {share}");
        // One text goes as the other comes: no picture is empty, and they do not mix.
        let last = times.greets.map_or(times.name_goes, |(_, goes)| goes);
        for ms in (700..=last as u32).step_by(5) {
            let lit = at(ms as f32);
            let seen = lit.name() + lit.greeting().map_or(0.0, |(_, share)| share);
            assert!((0.05..=1.0).contains(&seen), "{seen} at {ms}");
        }
    }
}

#[test]
fn a_slow_pi_sees_the_same_end_at_the_same_time() {
    // 30 and 15 pictures a second, and one gap that is too long.
    for steps in [vec![33], vec![66], vec![33, 33, 100, 33, 33, 33]] {
        for (name, end) in [("", END_MS[0]), (ALEX, END_MS[1])] {
            let mut reel = usual(name);
            start(&mut reel);
            let mut at = 0;
            for ms in steps.iter().cycle() {
                if at >= end {
                    break;
                }
                assert!(reel.app.intro.is_some(), "it ended at {at}");
                let ms = (*ms).min(end - at);
                reel.draw(ms, vec![]);
                at += ms;
            }
            assert!(reel.app.intro.is_none());
            let last = drawn(&reel);
            reel.rest();
            assert!(last == drawn(&reel));
        }
    }
}

#[test]
fn two_long_gaps_at_the_start_end_it() {
    let mut reel = usual(ALEX);
    start(&mut reel);
    reel.draw(150, vec![]);
    assert_eq!(reel.app.lit().map(|lit| lit.settle), Some(0.0));
    reel.draw(150, vec![]);
    go(&mut reel, 0, 134);
    assert!(reel.app.intro.is_none());
}

#[test]
fn reduced_motion_only_fades() {
    let mut reel = usual(ALEX);
    reel.reduce();
    reel.rest();
    start(&mut reel);
    let mut last = 1.1;
    for _ in 0..6 {
        let Some(Moment::Ground(share)) = reel.app.intro_now else {
            panic!("no fade: {:?}", reel.app.intro_now);
        };
        assert!(share < last);
        last = share;
        assert!(text_rect(&reel, SHOWN_NAME).is_none());
        assert!(text_rect(&reel, "Welcome, Alex").is_none());
        reel.step();
    }
    reel.step();
    assert!(reel.app.intro.is_none());
}

#[test]
fn over_a_page_of_ours_it_is_short_and_greets_nobody() {
    let mut reel = usual(ALEX);
    reel.app.open(Screen::Settings);
    reel.rest();
    start(&mut reel);
    for _ in 0..27 {
        if reel.app.intro.is_none() {
            break;
        }
        assert!(text_rect(&reel, "Welcome, Alex").is_none());
        reel.step();
    }
    go(&mut reel, 0, 33);
    assert!(reel.app.intro.is_none());
    assert_eq!(reel.app.stack.current(), Screen::Settings);
}

#[test]
fn the_last_page_is_where_it_lands() {
    for (name, bar, end) in [("", BAR_MS[0], END_MS[0]), (ALEX, BAR_MS[1], END_MS[1])] {
        let mut reel = usual(name);
        start(&mut reel);
        go(&mut reel, 0, bar);
        reel.app.open(Screen::NowPlaying);
        reel.step();
        let lit = reel.app.lit().expect("it goes on");
        assert_eq!(lit.settle, 0.0, "the page is its end");
        assert!(lit.page() < 0.01, "the page comes after the words");
        go(&mut reel, bar + 33, end);
        assert!(reel.app.intro.is_none());
        assert_eq!(reel.app.stack.current(), Screen::NowPlaying);
    }
    // One that comes long before that ends it softly.
    let mut reel = usual("");
    start(&mut reel);
    go(&mut reel, 0, 300);
    reel.app.open(Screen::NowPlaying);
    go(&mut reel, 0, 200);
    assert!(reel.app.intro.is_none());
}

#[test]
fn it_begins_alone_waits_for_no_car_and_a_late_one_only_fades() {
    let streaming = || {
        ShellEvent::Link(LinkStatus {
            phase: LinkPhase::Streaming,
            ..LinkStatus::default()
        })
    };
    // Nobody says that the picture is on its way.
    let mut reel = usual("");
    tell(&mut reel, IntroStep::Wait { greet: false });
    reel.app.show_event(streaming());
    reel.step();
    go(&mut reel, 0, 594);
    assert!(matches!(reel.app.intro_now, Some(Moment::Ground(_))));
    go(&mut reel, 0, 66);
    assert!(reel.app.lit().is_some());
    // The word comes after all: the car has not seen the beginning.
    tell(&mut reel, IntroStep::Run { since_ms: 0 });
    reel.step();
    assert_eq!(reel.app.lit().map(|lit| lit.ms), Some(0.0));

    // No car comes, and none is there any more.
    let mut reel = usual("");
    reel.app.show_event(ShellEvent::Link(LinkStatus {
        phase: LinkPhase::Iap2Negotiating,
        ..LinkStatus::default()
    }));
    tell(&mut reel, IntroStep::Wait { greet: false });
    reel.step();
    reel.draw(9_900, vec![]);
    assert!(reel.app.intro.is_some());
    reel.draw(200, vec![]);
    assert!(reel.app.intro.is_none());

    // The shell joins later than the picture.
    for (since_ms, lit) in [(200, true), (900, false)] {
        let mut reel = usual("");
        tell(&mut reel, IntroStep::Wait { greet: false });
        tell(&mut reel, IntroStep::Run { since_ms });
        reel.step();
        assert_eq!(reel.app.lit().map(|lit| lit.ms), lit.then_some(200.0));
        assert!(reel.app.intro_now.is_some());
    }
    // Without a wait before it nothing plays.
    let mut reel = usual("");
    tell(&mut reel, IntroStep::Run { since_ms: 0 });
    reel.step();
    assert!(reel.app.intro.is_none());
}

#[test]
fn a_daemon_that_is_gone_leaves_no_intro_behind() {
    let mut reel = usual("");
    let now = reel.now;
    // All of it between two pictures.
    tell(&mut reel, IntroStep::Wait { greet: false });
    let state = &mut reel.app.state;
    state.apply(ShellInput::Disconnected("eof".into()), now);
    state.apply(ShellInput::Connected, now);
    let hello = ShellEvent::Hello {
        version: carlink_core::ipc::IPC_VERSION,
    };
    state.apply(ShellInput::Event(Box::new(hello)), now);
    reel.step();
    assert!(reel.app.intro.is_none() && reel.app.intro_now.is_none());
    // What the new one says counts.
    tell(&mut reel, IntroStep::Wait { greet: false });
    reel.step();
    assert!(reel.app.intro.is_some());
}

#[test]
fn it_plays_from_the_settings_and_comes_back_to_them() {
    let mut reel = usual(ALEX);
    set(&mut reel, "shell.intro", false.into());
    reel.app.open(Screen::Settings);
    reel.app.stack.open_page(SettingsPage::Startup);
    reel.rest();
    reel.app.apply(UiAction::PlayIntro);
    reel.step();
    assert_eq!(reel.app.lit().map(|lit| lit.ms), Some(0.0));
    go(&mut reel, 0, 1_200);
    assert!(text_rect(&reel, "Welcome, Alex").is_some());
    go(&mut reel, 1_200, END_MS[1]);
    assert!(reel.app.intro.is_none());
    assert_eq!(reel.app.stack.page(), SettingsPage::Startup);
}

/// The lines of the greeting, or of the project, on a screen.
fn words(wide: bool, draw: impl Fn(&Painter, &Layout) -> Vec<Line>) -> (Vec<Line>, Layout) {
    let width = if wide { 1_920 } else { 1_334 };
    let app = crate::ui::testing::demo_sized(&format!("{width}x882"));
    let l = app.layout(width, 882);
    assert_eq!(l.screen().size(), vec2(width as f32, 882.0));
    let ctx = egui::Context::default();
    let mut lines = Vec::new();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        lines = draw(ui.painter(), &l)
    });
    out.textures_delta.clear();
    (lines, l)
}

#[test]
fn every_name_fits_or_is_left_out() {
    let p = &Palette::DARK;
    let wide_letters = "W".repeat(24);
    for (name, shown) in [
        ("", false),
        ("   ", false),
        (ALEX, true),
        (wide_letters.as_str(), true),
        ("Alexandra-Maximiliane W", true),
        ("\u{391}\u{3bb}\u{3ad}\u{3be}\u{3b7}\u{3c2}", true),
        ("\u{410}\u{43b}\u{435}\u{43a}\u{441}\u{435}\u{439}", true),
        ("\u{627}\u{644}\u{643}\u{633}", false),
        ("\u{30a2}\u{30ec}\u{30af}\u{30b9}", false),
        ("\u{5d0}\u{5dc}\u{5db}\u{5e1}", false),
        ("\u{0}\u{202e}\u{200f}\n", false),
        ("Al\u{202e}ex\u{7}", true),
    ] {
        let name = GreetName::new(name);
        for wide in [false, true] {
            let (lines, l) = words(wide, |painter, l| greeting(painter, l, &name, p));
            let screen = l.screen();
            let texts: Vec<&str> = lines.iter().map(|line| line.galley.text()).collect();
            assert!(texts[0].starts_with("Welcome"), "{texts:?}");
            if !shown {
                assert_eq!(texts, ["Welcome"]);
            }
            for line in &lines {
                let size = line.galley.size();
                assert!(size.x <= widest(&l) + 0.5, "{texts:?} {size:?}");
                assert_eq!(line.galley.rows.len(), 1);
                let middle = line.at.x + size.x / 2.0;
                assert!((middle - screen.center().x).abs() < 1.0);
            }
            if let [word, below] = lines.as_slice() {
                let bounds = |l: &Line| l.galley.mesh_bounds.translate(l.at.to_vec2());
                assert!(bounds(word).bottom() < bounds(below).top(), "{texts:?}");
            }
        }
    }
}

#[test]
fn the_name_of_the_project_comes_from_one_place_and_fits() {
    let mut reel = usual("");
    start(&mut reel);
    go(&mut reel, 0, 800);
    let seen = text_rect(&reel, SHOWN_NAME).expect("the name");
    let size = vec2(1_334.0, 882.0);
    assert!((seen.center().x - size.x / 2.0).abs() < 8.0, "{seen:?}");
    assert!((seen.center().y - size.y * TEXT_Y).abs() < 14.0, "{seen:?}");
    let p = &Palette::DARK;
    for other in ["Pi", "A project with quite a long name of its own"] {
        for wide in [false, true] {
            let (lines, l) = words(wide, |painter, l| vec![shown_name(painter, l, other, p)]);
            assert!(lines[0].galley.size().x <= widest(&l) + 0.5);
        }
    }
}

#[test]
fn the_words_stand_clear_of_the_lines() {
    // Further away hardly anything is left of the shine of the light.
    const CLEAR: f32 = 24.0;
    let mut close = Vec::new();
    for wide in [false, true] {
        for name in [
            "",
            ALEX,
            "Alexandra-Maximiliane W",
            "Alexandra-Maximiliane Gy",
        ] {
            let name = GreetName::new(name);
            let p = &Palette::DARK;
            let (lines, l) = words(wide, |painter, l| {
                let mut all = greeting(painter, l, &name, p);
                all.push(shown_name(painter, l, SHOWN_NAME, p));
                all
            });
            for line in &lines {
                let bounds = line.galley.mesh_bounds.translate(line.at.to_vec2());
                for (curve, below) in [(0, false), (NAME_CURVE, true)] {
                    let points = background::points(curve, l.screen());
                    for at in &points {
                        let beside = at.x < bounds.left() || at.x > bounds.right();
                        let its_side = (at.y > bounds.center().y) == below;
                        assert!(beside || its_side, "{wide} {curve} {at:?} {bounds:?}");
                    }
                    let far = points.iter().map(|at| bounds.distance_to_pos(*at));
                    let far = far.fold(f32::MAX, f32::min);
                    let text = line.galley.text();
                    if far < CLEAR {
                        close.push(format!("{wide} {curve} {far:.1} {text}"));
                    }
                }
            }
        }
    }
    assert!(close.is_empty(), "{close:?}");
}

#[test]
fn the_cover_is_silent_only_at_the_very_start() {
    let mut app = crate::ui::testing::demo();
    app.state.hello_count = 0;
    assert!(app.cover_is_quiet(100));
    assert!(!app.cover_is_quiet(QUIET_COVER_MS));
    app.state.hello_count = 1;
    assert!(
        !app.cover_is_quiet(100),
        "a lost connection is said at once"
    );
}
