use carlink_core::config::ThemeMode;
use carlink_core::{ShellEvent, ToastLevel};
use eframe::App as _;
use egui::{Event, PointerButton, Pos2, RawInput, Shape, vec2};

use super::*;
use crate::screen::SettingsPage;
use crate::theme::contrast;
use crate::ui::ink;
use crate::ui::testing::{demo_sized, take_targets};

const SIZES: [(u32, u32); 2] = [(1334, 882), (1920, 882)];
/// Every state that has a look of its own.
const ALL: [&str; 35] = [
    "pedal",
    "pedal-eco",
    "pedal-city",
    "pedal-sport",
    "pedal-plus",
    "pedal-asked",
    "pedal-level-unknown",
    "pedal-silent",
    "pedal-unconfirmed",
    "pedal-off",
    "pedal-searching",
    "pedal-connecting",
    "pedal-gone",
    "pedal-music",
    "pedal-bluetooth",
    "pedal-refused",
    "pedal-new",
    "pedal-bare",
    "pedal-full",
    "pedal-names",
    "pedal-options",
    "pedal-options-new",
    "pedal-devices",
    "pedal-remove",
    "pedal-modes",
    "pedal-about",
    "pedal-help",
    "pedal-find",
    "pedal-find-none",
    "pedal-find-ended",
    "pedal-find-first",
    "pedal-digits",
    "pedal-digits-short",
    "pedal-digits-all",
    "pedal-name",
];

/// The whole shell with the app in front.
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
        // Taps are answered by the tests, not by the demo.
        stage.app.still_demo();
        assert!(stage.app.show_page(name), "{name}");
        stage.draw(vec![]);
        stage.draw(vec![]);
        stage.app.sent.clear();
        stage
    }

    fn draw(&mut self, events: Vec<Event>) -> Vec<egui::epaint::ClippedShape> {
        self.now += 40;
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

    /// The words beside the side bar, and where one sees them.
    fn words(&mut self) -> Vec<(String, Rect)> {
        let bar = self.app.layout(self.size.0, self.size.1).dock_w;
        let shapes = self.draw(vec![]).into_iter();
        let words = shapes.filter_map(|s| match &s.shape {
            Shape::Text(t) if !t.galley.text().trim().is_empty() => {
                Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
            }
            _ => None,
        });
        words.filter(|(_, r)| r.center().x > bar).collect()
    }

    fn says(&mut self, what: &str) -> bool {
        self.words().iter().any(|(words, _)| words.contains(what))
    }

    fn target(&mut self, name: &str) -> Option<Pos2> {
        take_targets();
        self.draw(vec![]);
        let all = take_targets();
        let found = all.iter().find(|(_, what)| what.contains(name));
        found.map(|(r, _)| r.center())
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn tap(&mut self, name: &str) {
        let pos = self.target(name).unwrap_or_else(|| panic!("no {name}"));
        self.draw(vec![Event::PointerMoved(pos)]);
        self.draw(vec![Self::button(pos, true)]);
        self.draw(vec![Self::button(pos, false), Event::PointerGone]);
        self.draw(vec![]);
    }

    /// What was asked of the unit since the last time.
    fn asked(&mut self) -> Vec<PedalCommand> {
        let sent = std::mem::take(&mut self.app.sent).into_iter();
        let asked = sent.filter_map(|command| match command {
            ShellCommand::Pedal(command) => Some(command),
            _ => None,
        });
        asked.collect()
    }

    fn page(&self) -> PedalPage {
        self.app.pedal_view.page
    }

    fn tell(&mut self, change: impl FnOnce(&mut PedalStatus)) {
        let mut status = self.app.state.pedal.clone();
        change(&mut status);
        self.app.show_pedal(status);
        self.draw(vec![]);
    }

    fn day(&mut self) {
        let settings = self.app.state.settings.as_mut().expect("settings");
        settings.look.theme = ThemeMode::Light;
        for _ in 0..14 {
            self.draw(vec![]);
        }
    }
}

fn to(level: i8) -> PedalLevel {
    PedalLevel::new(level).expect("a level")
}

#[test]
fn a_tap_is_enough_for_everything() {
    for size in SIZES {
        let mut stage = Stage::new(size, "pedal-sport");
        stage.app.state.pedal.units[0].favourites = vec![PedalFavourite {
            mode: PedalMode::Eco,
            level: to(-2),
        }];
        let now = PedalFavourite {
            mode: PedalMode::Sport,
            level: to(-1),
        };
        let step = |by| PedalCommand::StepLevel {
            mode: PedalMode::Sport,
            by,
        };
        for (target, wanted) in [
            (
                "(\"pedal-mode\", \"City\")",
                PedalCommand::SetMode {
                    mode: PedalMode::City,
                },
            ),
            (
                "(\"pedal-level\", 3)",
                PedalCommand::SetLevel {
                    mode: PedalMode::Sport,
                    level: to(3),
                },
            ),
            ("(\"pedal-step\", -1)", step(-1)),
            ("(\"pedal-step\", 1)", step(1)),
            ("pedal-star", PedalCommand::AddFavourite { favourite: now }),
            (
                "pedal-chip",
                PedalCommand::Apply {
                    favourite: PedalFavourite {
                        mode: PedalMode::Eco,
                        level: to(-2),
                    },
                },
            ),
        ] {
            let before = stage.app.state.pedal.clone();
            stage.tap(target);
            assert_eq!(stage.asked(), [wanted], "{size:?} {target}");
            stage.app.show_pedal(before);
        }
        stage.tell(|s| s.units[0].favourites = vec![now]);
        stage.tap("pedal-star");
        let removed = PedalCommand::RemoveFavourite { favourite: now };
        assert_eq!(stage.asked(), [removed]);
    }
}

#[test]
fn a_finger_that_moves_over_the_levels_asks_once_where_it_is_lifted() {
    let mut stage = Stage::new(SIZES[1], "pedal-city");
    let [from, end] = ["(\"pedal-level\", 0)", "(\"pedal-level\", 3)"]
        .map(|name| stage.target(name).expect("a level"));
    stage.draw(vec![Event::PointerMoved(from)]);
    stage.draw(vec![Stage::button(from, true)]);
    for n in 1..=6 {
        stage.draw(vec![Event::PointerMoved(from.lerp(end, n as f32 / 6.0))]);
    }
    assert_eq!(stage.app.pedal_view.drag, Some(to(3)));
    assert_eq!(stage.asked(), []);
    stage.draw(vec![Stage::button(end, false), Event::PointerGone]);
    stage.draw(vec![]);
    let mode = PedalMode::City;
    let wanted = PedalCommand::SetLevel { mode, level: to(3) };
    assert_eq!(stage.asked(), [wanted]);
    assert_eq!(stage.app.pedal_view.drag, None);
}

/// +4 of a soft mode must not land in a sharp one, whatever the finger is doing.
#[test]
fn a_finger_on_the_levels_is_for_the_mode_it_came_down_in() {
    let sharp = |s: &mut PedalStatus| s.mode = Some(PedalMode::SportPlus);
    for (from, to_level) in [
        // It moves over the levels, it only taps, it is on the plus.
        ("(\"pedal-level\", 0)", Some("(\"pedal-level\", 3)")),
        ("(\"pedal-level\", 3)", None),
        ("(\"pedal-step\", 1)", None),
    ] {
        let mut stage = Stage::new(SIZES[1], "pedal-city");
        let start = stage.target(from).expect("a place");
        let end = to_level.map_or(start, |name| stage.target(name).expect("a place"));
        stage.draw(vec![Event::PointerMoved(start)]);
        stage.draw(vec![Stage::button(start, true)]);
        for n in 1..=3 {
            stage.draw(vec![Event::PointerMoved(start.lerp(end, n as f32 / 3.0))]);
        }
        assert_eq!(stage.app.pedal_view.drag.is_some(), to_level.is_some());
        stage.tell(sharp);
        assert_eq!(stage.app.pedal_view.drag, None);
        // Also when the mode of before comes back.
        stage.tell(|s| s.mode = Some(PedalMode::City));
        stage.draw(vec![Event::PointerMoved(end)]);
        assert_eq!(stage.app.pedal_view.drag, None);
        stage.draw(vec![Stage::button(end, false), Event::PointerGone]);
        stage.draw(vec![]);
        assert_eq!(stage.asked(), [], "{from}");
        // The next touch counts.
        stage.tap("(\"pedal-level\", 3)");
        assert_eq!(stage.asked().len(), 1);
    }
}

#[test]
fn a_unit_out_of_reach_can_be_looked_for() {
    for (name, title) in [
        ("pedal-gone", "Out of reach"),
        ("pedal-music", "Not connected"),
    ] {
        let mut stage = Stage::new(SIZES[0], name);
        assert!(stage.says(title));
        stage.tap("Look for it now");
        assert_eq!(stage.asked(), [PedalCommand::Seek]);
        // Opening the page does the same, but not when the unit is there.
        stage.app.apply(UiAction::Home);
        stage.app.open(Screen::Pedal);
        assert_eq!(stage.asked(), [PedalCommand::Seek]);
    }
    let mut stage = Stage::new(SIZES[0], "pedal-city");
    stage.app.apply(UiAction::Home);
    stage.app.open(Screen::Pedal);
    assert_eq!(stage.asked(), []);
}

/// The numbers of the last search are good for nothing.
#[test]
fn units_of_the_last_search_are_not_offered() {
    let mut stage = Stage::new(SIZES[0], "pedal-devices");
    let heard = crate::demo::pedal::special("-find").expect("a state").found;
    stage.tell(|s| s.found = heard.clone());
    stage.app.pedal_open(PedalPage::Find);
    stage.draw(vec![]);
    assert!(stage.target("pedal-found").is_none());
    stage.tell(|s| (s.looking, s.found) = (true, heard));
    stage.draw(vec![]);
    assert!(stage.target("pedal-found").is_some());
}

/// Without the unit nothing is asked of it, and the page says why.
#[test]
fn a_unit_that_is_not_there_is_asked_nothing() {
    for (name, title) in [
        ("pedal-off", "The unit is off"),
        ("pedal-searching", "Looking for it"),
        ("pedal-connecting", "Connecting"),
        ("pedal-gone", "Out of reach"),
        ("pedal-bluetooth", "Bluetooth is off"),
        ("pedal-refused", "Check the number"),
        ("pedal-new", "Not ready yet"),
    ] {
        let mut stage = Stage::new(SIZES[0], name);
        assert!(stage.says(title), "{name}");
        for target in ["mode", "level", "step", "star", "chip"] {
            let there = stage.target(&format!("pedal-{target}"));
            assert!(there.is_none(), "{name}: {target}");
        }
        // The way on is there all the same.
        stage.tap("Options");
        assert_eq!(stage.page(), PedalPage::Options, "{name}");
    }
}

#[test]
fn the_page_tells_what_was_asked_from_what_holds() {
    let mut stage = Stage::new(SIZES[1], "pedal-asked");
    assert!(stage.says("Asking") && stage.says("City"));
    stage.tell(|s| s.asked = Default::default());
    assert!(stage.says("Ready") && !stage.says("Asking"));
    stage.tell(|s| s.trouble = Some("The unit did not confirm it.".into()));
    assert!(stage.says("did not confirm") && stage.says("Lift off"));
}

#[test]
fn lights_and_the_lock_are_there_only_when_the_unit_can_do_them() {
    let mut stage = Stage::new(SIZES[0], "pedal-options");
    assert!(stage.says("Lights on the unit") && stage.says("Control lock"));
    stage.tap("(\"pedal-light\", true)");
    stage.tap("Control lock");
    let wanted = [
        PedalCommand::SetBrightness { step: 4 },
        PedalCommand::SetControlLock { locked: true },
    ];
    assert_eq!(stage.asked(), wanted);
    stage.tell(|s| s.abilities = Default::default());
    assert!(!stage.says("Lights") && !stage.says("Control lock"));
    let mut stage = Stage::new(SIZES[0], "pedal-options-new");
    assert!(!stage.says("Lights") && !stage.says("Control lock"));
}

/// The first page is one tap away, and Back goes one step at a time to it.
#[test]
fn no_page_is_a_dead_end() {
    for name in [
        "pedal-options",
        "pedal-devices",
        "pedal-modes",
        "pedal-mode-name",
        "pedal-rename",
        "pedal-about",
        "pedal-help",
        "pedal-find",
    ] {
        let mut stage = Stage::new(SIZES[0], name);
        stage.tap("pedal-close");
        assert_eq!(stage.page(), PedalPage::Main, "{name}");
        let mut stage = Stage::new(SIZES[0], name);
        for _ in 0..4 {
            if stage.page() != PedalPage::Main {
                stage.tap("back-circle");
            }
        }
        assert_eq!(stage.page(), PedalPage::Main, "{name}");
        stage.app.apply(UiAction::Back);
        assert_ne!(stage.app.stack.current(), Screen::Pedal);
    }
}

#[test]
fn a_unit_is_added_in_three_steps_and_back_keeps_what_was_typed() {
    let mut stage = Stage::new(SIZES[0], "pedal");
    stage.app.apply(UiAction::Home);
    stage.tell(|s| s.units.clear());
    // Without a unit the app opens here, and looks at once.
    stage.app.sent.clear();
    stage.app.open(Screen::Pedal);
    stage.draw(vec![]);
    assert_eq!(stage.page(), PedalPage::Find);
    assert_eq!(stage.asked(), [PedalCommand::Look { on: true }]);
    assert!(
        stage.target("back-circle").is_none(),
        "there is nothing behind"
    );
    let heard = crate::demo::pedal::special("-find").expect("a state").found;
    stage.tell(|s| (s.looking, s.found) = (true, heard.clone()));
    stage.tap("(\"pedal-found\", 1)");
    assert_eq!(stage.page(), PedalPage::Digits);
    assert_eq!(stage.asked(), [PedalCommand::Look { on: false }]);

    for digit in ["1", "2", "3"] {
        stage.tap(&format!("(\"dial-key\", \"{digit}\")"));
    }
    stage.tap("Next");
    assert_eq!(stage.page(), PedalPage::Digits, "three are not enough");
    assert!(stage.says("3 digits are missing"));
    stage.tap("back-circle");
    stage.tell(|s| (s.looking, s.found) = (true, heard.clone()));
    stage.tap("(\"pedal-found\", 1)");
    // They are still there, and a seventh one is not taken.
    for digit in ["4", "9", "5", "6", "7"] {
        stage.tap(&format!("(\"dial-key\", \"{digit}\")"));
        if digit == "9" {
            stage.tap("pedal-delete");
        }
    }
    assert!(stage.says("All six digits"));
    let shown = format!("{:?}", stage.app.pedal_view);
    assert!(!shown.contains("123456") && shown.contains("REDACTED"));
    stage.tap("Next");
    assert_eq!(stage.page(), PedalPage::Name);
    stage.tap("back-circle");
    stage.tap("Next");
    stage.app.pedal_view.name = "Truck".into();
    stage.app.sent.clear();
    // The last key of the keyboard.
    stage.tap("(\"key\", 32)");
    let wanted = PedalCommand::Add {
        found: 1,
        serial: PedalSerial::new("123456"),
        name: "Truck".into(),
    };
    assert_eq!(stage.asked(), [wanted]);
    stage.draw(vec![]);
    assert_eq!(stage.page(), PedalPage::Main);
    assert_eq!(stage.app.pedal_view.serial, PedalSerial::default());
}

#[test]
fn what_was_typed_stays_when_the_daemon_refuses_the_unit() {
    let mut stage = Stage::new(SIZES[0], "pedal-adding");
    let error = carlink_core::ServiceError::not_found("this unit is no longer in the list");
    let command = "pedal".to_owned();
    stage
        .app
        .show_event(ShellEvent::CommandFailed { command, error });
    stage.draw(vec![]);
    assert_eq!(stage.page(), PedalPage::Name);
    assert!(stage.app.pedal_view.adding.is_none());
    assert_eq!(stage.app.pedal_view.serial, PedalSerial::new("123456"));
    let toasts = stage.app.state.toasts.iter();
    assert!(toasts.clone().any(|t| t.level == ToastLevel::Error));
}

#[test]
fn a_unit_goes_only_after_a_second_tap_and_the_last_one_leads_to_adding() {
    let mut stage = Stage::new(SIZES[1], "pedal-devices");
    let remove = "(\"pedal-pill\", true, 1)";
    stage.tap(remove);
    assert_eq!(stage.asked(), []);
    assert!(stage.says("Tap again"));
    for _ in 0..12 {
        stage.draw(vec![]);
    }
    stage.tap(remove);
    let (id, with_trial) = (1, false);
    assert_eq!(stage.asked(), [PedalCommand::Remove { id, with_trial }]);
    stage.tell(|s| s.units.clear());
    assert_eq!(stage.page(), PedalPage::Find);
    assert!(stage.app.pedal_view.first);
}

#[test]
fn a_unit_that_is_or_may_be_locked_cannot_be_removed() {
    let mut stage = Stage::new(SIZES[0], "pedal-devices");
    stage.app.state.pedal_lock.locked_units = vec![1];
    stage.app.state.pedal_lock.trials = vec![2];
    assert!(stage.says("Locked, or may be"));
    assert!(stage.target("(\"pedal-pill\", true, 1)").is_none());
    assert!(stage.target("(\"pedal-pill\", false, 1)").is_some());
    // The other one can, and it is said what comes with it.
    assert!(stage.says("not have its own curve"));
    let remove = "(\"pedal-pill\", true, 2)";
    stage.tap(remove);
    assert!(stage.asked().is_empty() && stage.says("not have its own curve"));
    for _ in 0..12 {
        stage.draw(vec![]);
    }
    stage.tap(remove);
    let (id, with_trial) = (2, true);
    assert_eq!(stage.asked(), [PedalCommand::Remove { id, with_trial }]);
}

#[test]
fn the_options_lead_to_the_lock_and_back() {
    for size in SIZES {
        for name in ["pedal-options", "pedal-options-new"] {
            let mut stage = Stage::new(size, name);
            assert!(stage.says(stage.app.pedal_lock_says()));
            stage.tap("Pedal lock");
            assert_eq!(stage.app.stack.current(), Screen::Settings);
            assert_eq!(stage.app.stack.page(), SettingsPage::PedalLock);
            stage.app.apply(UiAction::Back);
            stage.draw(vec![]);
            assert_eq!(stage.app.stack.current(), Screen::Pedal);
            assert_eq!(stage.page(), PedalPage::Options);
        }
    }
}

/// Whatever page of the app is open: the lock covers it, and nothing typed is left.
#[test]
fn the_lock_covers_every_page_and_leaves_nothing_of_it() {
    for size in SIZES {
        for name in ALL {
            let mut stage = Stage::new(size, name);
            stage.app.state.pedal_lock = crate::demo::pedal_lock::special("lock").expect("one");
            for _ in 0..30 {
                stage.draw(vec![]);
            }
            for words in ["Truck", "truck", "pickup", "Sport", "Snow", "Options"] {
                assert!(!stage.says(words), "{name}: {words}");
            }
            for what in ["pedal-", "Pedal lock"] {
                assert!(stage.target(what).is_none(), "{name}: {what}");
            }
            assert_eq!(stage.page(), PedalPage::Main, "{name}");
            assert_eq!(stage.app.pedal_view.seen().1, 0, "{name}");
            assert!(stage.app.pedal_view.name.is_empty() && stage.app.pedal_view.text.is_empty());
        }
    }
}

#[test]
fn another_unit_is_one_tap_away() {
    let mut stage = Stage::new(SIZES[0], "pedal-devices");
    stage.tap("(\"pedal-unit\", 2)");
    assert_eq!(stage.asked(), [PedalCommand::Use { id: 2 }]);
    assert_eq!(stage.page(), PedalPage::Main);
    assert!(stage.says("The old pickup"));
}

/// The tile comes and goes with the switch in the settings.
#[test]
fn the_switch_brings_the_tile() {
    let mut stage = Stage::new(SIZES[1], "vehicle");
    let tiles = |app: &ShellApp| crate::tiles::launcher_tiles(&app.state.apps).len();
    let before = tiles(&stage.app);
    stage.tap("Pedal Commander");
    assert_eq!(tiles(&stage.app), before + 1);
    stage.tap("Pedal Commander");
    assert_eq!(tiles(&stage.app), before);
}

/// The curve goes its way, and then nothing is worked out any more.
#[test]
fn the_curve_comes_to_rest() {
    let mut stage = Stage::new(SIZES[1], "pedal-eco");
    stage.app.motion.set_instant(false);
    stage.draw(vec![]);
    let before = stage.app.pedal_view.curve.made();
    stage.tell(|s| (s.mode, s.level) = (Some(PedalMode::SportPlus), Some(to(4))));
    for _ in 0..12 {
        stage.draw(vec![]);
    }
    let after = stage.app.pedal_view.curve.made();
    assert!(after >= before + 4, "it glides: {}", after - before);
    for _ in 0..5 {
        stage.draw(vec![]);
    }
    assert_eq!(stage.app.pedal_view.curve.made(), after);
    assert!(stage.app.motion.wait().is_none(), "no more pictures");

    // With less motion it is there at once.
    let settings = stage.app.state.settings.as_mut().expect("settings");
    settings.look.reduce_motion = true;
    stage.draw(vec![]);
    let before = stage.app.pedal_view.curve.made();
    stage.tell(|s| (s.mode, s.level) = (Some(PedalMode::Eco), Some(to(0))));
    stage.draw(vec![]);
    assert_eq!(stage.app.pedal_view.curve.made(), before + 1);
}

/// Words neither leave the screen nor lie on each other, by night and by day, also with
/// names as long as they can be.
#[test]
fn words_have_room() {
    let mut wrong = Vec::new();
    for size in SIZES {
        for name in ALL {
            for long in [false, true] {
                let mut stage = Stage::new(size, name);
                if long {
                    let wide = "W".repeat(MAX_NAME);
                    for unit in &mut stage.app.state.pedal.units {
                        unit.name.clone_from(&wide);
                        for mode in PedalMode::ALL {
                            unit.mode_names.insert(mode, wide.clone());
                        }
                    }
                }
                let words = stage.words();
                let screen = Rect::from_min_size(Pos2::ZERO, vec2(size.0 as f32, size.1 as f32));
                for (i, (what, r)) in words.iter().enumerate() {
                    if !screen.contains_rect(r.shrink(1.0)) {
                        wrong.push(format!("{size:?} {name}: {what} leaves the screen"));
                    }
                    for (other, by) in &words[..i] {
                        let shared = r.intersect(*by);
                        if shared.width() > 2.0 && shared.height() > 2.0 {
                            wrong.push(format!("{size:?} {name}: {what} lies on {other}"));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_colour_of_a_mode_is_readable_where_it_stands() {
    for (day, p, ground) in [
        (false, ink::NIGHT, ink::GROUND[0]),
        (true, ink::DAY, ink::GROUND[1]),
    ] {
        for n in 0..4 {
            let [r, g, b] = curve::rgb(n as f32, day);
            let mode = Color32::from_rgb(r, g, b);
            for ground in ground.into_iter().chain([p.key]) {
                assert!(contrast(mode, ground) >= 4.5, "mode {n} on {ground:?}");
            }
            // Words on the mark of what is chosen, and the level on its favourite.
            let mark = |share: f32| p.key.blend(mode.gamma_multiply(share));
            let [thumb, chip] = if day { [0.20, 0.16] } else { [0.30, 0.24] }.map(mark);
            assert!(contrast(p.text, thumb) >= 7.0, "mode {n}");
            assert!(
                contrast(mode, chip) >= 4.5,
                "mode {n}: {}",
                contrast(mode, chip)
            );
        }
    }
}

#[test]
fn the_page_follows_night_and_day() {
    let mut stage = Stage::new(SIZES[0], "pedal");
    stage.day();
    assert_eq!(stage.app.palette().background, Palette::LIGHT.background);
    assert!(stage.says("Sport"));
}

#[test]
fn a_minus_is_as_wide_as_a_plus() {
    assert_eq!(signed(to(-3)), "\u{2212}3");
    assert_eq!((signed(to(0)), signed(to(4))), ("0".into(), "+4".into()));
}
