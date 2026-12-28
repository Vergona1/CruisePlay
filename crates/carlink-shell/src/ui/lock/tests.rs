//! Tests of the pedal lock: what one sees and what one can touch, with the made-up unit of
//! the demo.

use carlink_core::{
    CallState, CallStatus, IntroStep, LockNote, PedalLockCommand, PedalLockStatus, PedalPin,
    ShellCommand, ShellEvent, ToastLevel,
};
use egui::epaint::ClippedShape;
use egui::{Event, PointerButton, Pos2, Shape, pos2};

use super::pad::Typed;
use super::pages::HOLD_MS as HOLD;
use crate::demo::pedal_lock::special;
use crate::screen::{Screen, SettingsPage};
use crate::ui::testing::screens::{Stage, grounds};
use crate::ui::testing::take_targets;

const SIZES: [(u32, u32); 2] = [(1334, 882), (1920, 882)];

/// Every page while it is locked.
const SHUT: [&str; 14] = [
    "lock",
    "lock-alone",
    "lock-wrong",
    "lock-wait",
    "lock-wait-long",
    "lock-unlocks",
    "lock-silent",
    "lock-other",
    "lock-other-open",
    "lock-curve-lost",
    "lock-gave-up",
    "lock-unsure",
    "lock-no-pin",
    "lock-reset",
];

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// All words of a picture, also those of groups.
fn words(shapes: &[ClippedShape]) -> Vec<(String, bool)> {
    fn add(shape: &Shape, all: &mut Vec<(String, bool)>) {
        match shape {
            Shape::Text(text) => {
                all.push((text.galley.job.text.clone(), text.galley.elided));
            }
            Shape::Vec(shapes) => shapes.iter().for_each(|s| add(s, all)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    shapes.iter().for_each(|s| add(&s.shape, &mut all));
    all
}

fn has(shapes: &[ClippedShape], what: &str) -> bool {
    words(shapes).iter().any(|(words, _)| words.contains(what))
}

/// Everything that takes a tap, beside the side bar and in it.
fn targets(stage: &mut Stage) -> Vec<(egui::Rect, String)> {
    take_targets();
    stage.draw(vec![]);
    take_targets()
}

/// Taps what has this name.
fn tap(stage: &mut Stage, name: &str) {
    let all = targets(stage);
    let found = all.iter().find(|(_, salt)| salt.contains(name));
    let at = found.unwrap_or_else(|| panic!("no {name}: {all:?}")).0;
    stage.tap(at.center());
}

fn type_pin(stage: &mut Stage, digits: &str) {
    for digit in digits.chars() {
        tap(stage, &format!("(\"pad\", {digit})"));
    }
    tap(stage, "pad-done");
}

/// Locked with 2580, one try before a wait.
fn locked(size: (u32, u32)) -> Stage {
    let mut stage = Stage::new(size, |app| {
        app.still_demo();
        app.lock_demo(PedalPin::new("2580"));
    });
    stage.app.sent.clear();
    stage
}

#[test]
fn nothing_of_any_page_is_there_while_it_is_locked() {
    for size in SIZES {
        for (name, set) in grounds() {
            let mut stage = Stage::new(size, set);
            stage.app.still_demo();
            stage.app.lock_demo(PedalPin::new("2580"));
            stage.app.sent.clear();
            let shapes = stage.draw(vec![]);
            for (words, _) in words(&shapes) {
                let ours = [
                    "Pedal disabled",
                    "Enter your PIN to enable it",
                    "Simulated pedal unit",
                ];
                let ours = words.len() == 1 || ours.contains(&&*words);
                assert!(ours, "{name}: {words}");
            }
            let all = targets(&mut stage);
            assert_eq!(all.len(), 12, "{name}");
            assert!(all.iter().all(|(_, salt)| salt.contains("pad")), "{name}");
            assert_eq!(stage.app.stack.current(), Screen::Home, "{name}");
            // A finger all over the screen, also where the side bar was.
            for n in 0..8_u32 {
                let (x, y) = (n % 4 * 2, n / 4);
                let at = pos2(
                    size.0 as f32 * (x as f32 + 0.3) / 7.0,
                    size.1 as f32 * (y as f32 + 0.4) / 2.0,
                );
                stage.tap(at);
            }
            let only_to_us = |c: &ShellCommand| super::is_heard(c);
            assert!(
                stage.app.sent.iter().all(only_to_us),
                "{name} {:?}",
                stage.app.sent
            );
        }
    }
}

#[test]
fn no_notice_comes_through_and_none_is_left_behind() {
    let mut stage = locked(SIZES[0]);
    let app = &mut stage.app;
    app.show_event(ShellEvent::Toast {
        level: ToastLevel::Warning,
        text: "Something private".into(),
    });
    app.show_event(ShellEvent::Call(CallState {
        phone_connected: true,
        status: CallStatus::Incoming,
        name: Some("Alex Demo".into()),
        ..CallState::default()
    }));
    app.show_event(ShellEvent::PlaceCard {
        card: Some(crate::demo::place_card()),
    });
    app.show_event(ShellEvent::Intro(IntroStep::Wait { greet: true }));
    app.show_event(ShellEvent::Intro(IntroStep::Run { since_ms: 0 }));
    let shapes = stage.draw(vec![]);
    for (words, _) in words(&shapes) {
        let ours = ["Pedal disabled", "Enter your PIN", "Simulated"];
        assert!(
            words.len() == 1 || ours.iter().any(|w| words.contains(w)),
            "{words}"
        );
    }
    assert!(stage.app.state.toasts.is_empty());
    assert_eq!(targets(&mut stage).len(), 12);
}

#[test]
fn a_wrong_pin_then_the_wait_then_the_right_one() {
    let mut stage = locked(SIZES[1]);
    type_pin(&mut stage, "2581");
    let shapes = stage.draw(vec![]);
    assert!(has(&shapes, "Try again in 3 seconds"));
    // No key does anything now.
    let sent = stage.app.sent.len();
    for (r, _) in targets(&mut stage) {
        stage.tap(r.center());
    }
    assert_eq!(stage.app.lock.pad.typed.len(), 0);
    assert_eq!(stage.app.sent.len(), sent);
    for left in ["2 seconds", "1 second", "Enter your PIN"] {
        stage.app.tick_demo_lock();
        assert!(has(&stage.draw(vec![]), left), "{left}");
    }
    type_pin(&mut stage, "2580");
    let last = stage.app.sent.last();
    let pin = Some(PedalPin::new("2580"));
    let right = ShellCommand::PedalLock(PedalLockCommand::Disarm { pin });
    assert_eq!(last, Some(&right));
    let shapes = stage.draw(vec![]);
    assert!(has(&shapes, "Unlocking") && stage.app.is_locked());
    // Only the unit opens it.
    stage.app.tick_demo_lock();
    stage.draw(vec![]);
    assert!(!stage.app.is_locked());
    assert_eq!(stage.app.stack.current(), Screen::Home);
    let all = targets(&mut stage);
    assert!(all.iter().all(|(_, salt)| !salt.contains("pad")), "{all:?}");
    assert!(!all.is_empty());
    assert_eq!(stage.app.lock.pad.typed.len(), 0);
}

#[test]
fn a_wrong_pin_makes_no_notice_and_says_how_many_tries_are_left() {
    let mut stage = locked(SIZES[0]);
    stage.app.show_lock_page("lock");
    stage.app.lock.asked = Some((0, 4));
    let refused = |tries_left| PedalLockStatus {
        tries_left,
        trouble: Some(PedalLockStatus::WRONG_PIN.into()),
        ..special("lock").expect("a state")
    };
    stage.app.show_event(ShellEvent::PedalLock(refused(2)));
    stage.app.show_event(ShellEvent::CommandFailed {
        command: "pedal_lock".into(),
        error: carlink_core::ServiceError::denied(PedalLockStatus::WRONG_PIN),
    });
    assert!(has(&stage.draw(vec![]), "Wrong PIN. 2 tries before a wait"));
    assert!(stage.app.state.toasts.is_empty());
    assert!(stage.app.lock.asked.is_none());
}

#[test]
fn a_finger_that_was_down_before_types_nothing() {
    let mut stage = Stage::new(SIZES[1], |app| app.still_demo());
    // Where the 5 will be.
    let mut other = locked(SIZES[1]);
    let all = targets(&mut other);
    let at = all.iter().find(|(_, salt)| salt == "(\"pad\", 5)");
    let at = at.expect("the 5").0.center();
    stage.draw(vec![Event::PointerMoved(at)]);
    stage.draw(vec![button(at, true)]);
    stage.app.state.pedal_lock = special("lock").expect("a state");
    stage.draw(vec![]);
    stage.draw(vec![button(at, false)]);
    stage.draw(vec![]);
    assert_eq!(stage.app.lock.pad.typed.len(), 0);
}

#[test]
fn a_finger_does_not_fall_through_the_page_that_goes() {
    let mut stage = locked(SIZES[1]);
    stage.app.motion.set_instant(false);
    let filter = |stage: &mut Stage, event: Event| stage.app.lock_filters(&event);
    let at = pos2(700.0, 300.0);
    assert!(!filter(&mut stage, button(at, true)), "the pad gets it");
    stage.app.set_clock(100_000);
    stage.draw(vec![]);
    stage.app.state.pedal_lock = PedalLockStatus::default();
    stage.app.set_clock(100_050);
    stage.draw(vec![Event::PointerMoved(at), button(at, true)]);
    assert!(stage.app.lock.is_leaving());
    assert!(
        stage.app.lock.finger,
        "it came in with the picture that opens"
    );
    // Its end and another one while the page goes belong to the page.
    assert!(filter(&mut stage, button(at, false)));
    assert!(filter(&mut stage, button(at, true)));
    assert!(filter(&mut stage, Event::PointerMoved(at)));
    for ms in [100_500, 101_000, 101_300] {
        stage.app.set_clock(ms);
        stage.draw(vec![]);
    }
    assert!(!stage.app.lock.is_leaving());
    // Still down from then: so is its release. The next one is for the home screen.
    assert!(filter(&mut stage, button(at, false)));
    assert!(!filter(&mut stage, button(at, true)));
    assert_eq!(stage.app.stack.current(), Screen::Home);
}

#[test]
fn it_stays_shut_without_a_daemon_and_takes_nothing() {
    let mut stage = locked(SIZES[0]);
    stage.app.state.connected = false;
    assert!(has(&stage.draw(vec![]), "One moment"));
    tap(&mut stage, "(\"pad\", 1)");
    assert_eq!(stage.app.lock.pad.typed.len(), 0);
}

#[test]
fn a_start_with_the_lock_shows_the_whole_page_at_once() {
    let mut stage = Stage::new(SIZES[0], |app| app.still_demo());
    stage.app.motion.set_instant(false);
    stage.app.lock = super::LockView::default();
    stage.app.state.hello = false;
    stage.app.state.pedal_lock = special("lock").expect("a state");
    stage.app.set_clock(50_000);
    stage.app.watch_lock(50_000);
    assert_eq!(stage.app.lock.since, None);
    stage.app.state.hello = true;
    stage.draw(vec![]);
    // Nothing moves at rest.
    stage.app.set_clock(51_000);
    stage.draw(vec![]);
    assert_eq!(stage.app.motion.wait(), None);
    // While the unit is asked there are 30 pictures a second, and after a minute none.
    stage.app.show_lock_page("lock-unlocks");
    stage.draw(vec![]);
    assert_eq!(stage.app.motion.wait(), Some(crate::motion::STEP));
    stage.app.set_clock(51_000 + super::WORKS_FOR_MS);
    for _ in 0..3 {
        stage.draw(vec![]);
    }
    assert_eq!(stage.app.motion.wait(), None);
}

#[test]
fn all_words_have_room_and_only_the_button_opens_without_a_pin() {
    for size in [SIZES[0], SIZES[1], (800, 480), (1920, 720)] {
        for name in SHUT {
            let mut stage = Stage::new(size, |app| app.still_demo());
            stage.app.show_lock_page(name);
            let shapes = stage.draw(vec![]);
            for (words, cut) in words(&shapes) {
                assert!(!cut, "{size:?} {name}: {words}");
            }
            let count = targets(&mut stage).len();
            let want = match name {
                "lock-no-pin" => 0,
                "lock-reset" | "lock-other-open" => 1,
                _ => 12,
            };
            assert_eq!(count, want, "{name}");
        }
    }
    let mut stage = Stage::new(SIZES[0], |app| {
        app.show_lock_page("lock-reset");
    });
    stage.app.sent.clear();
    tap(&mut stage, "pad-enable");
    let open = ShellCommand::PedalLock(PedalLockCommand::Disarm { pin: None });
    assert_eq!(stage.app.sent.first(), Some(&open));
}

#[test]
fn what_was_typed_is_in_no_debug_text() {
    let mut typed = Typed::default();
    for digit in [7, 3, 9, 1, 7, 3, 9, 1, 5] {
        typed.push(digit);
    }
    assert_eq!(typed.len(), PedalPin::MAX, "one too many is not taken");
    let text = format!("{typed:?}");
    assert!(!text.contains(|c: char| c.is_ascii_digit()), "{text}");
    assert_eq!(typed.pin().expose(), "73917391");
}

fn settings() -> Stage {
    Stage::new(SIZES[0], |app| {
        app.still_demo();
        app.open_pedal_lock();
    })
}

fn page(stage: &Stage) -> SettingsPage {
    stage.app.stack.page()
}

#[test]
fn a_pin_is_set_changed_and_removed() {
    let mut stage = settings();
    tap(&mut stage, "Set a PIN");
    assert_eq!(page(&stage), SettingsPage::PedalPin);
    type_pin(&mut stage, "123");
    assert_eq!(stage.app.lock.pad.typed.len(), 3, "too short to go on");
    tap(&mut stage, "pad-delete");
    assert_eq!(stage.app.lock.pad.typed.len(), 2);
    tap(&mut stage, "pad-delete");
    tap(&mut stage, "pad-delete");
    type_pin(&mut stage, "2580");
    type_pin(&mut stage, "2581");
    assert!(has(&stage.draw(vec![]), "Choose a PIN"), "not the same");
    assert!(has(&stage.draw(vec![]), "These two"));
    type_pin(&mut stage, "2580");
    type_pin(&mut stage, "2580");
    assert_eq!(page(&stage), SettingsPage::PedalLock);
    assert!(stage.app.state.pedal_lock.has_pin);

    tap(&mut stage, "Change PIN");
    type_pin(&mut stage, "1111");
    type_pin(&mut stage, "123456");
    type_pin(&mut stage, "123456");
    assert!(
        has(&stage.draw(vec![]), "Wrong PIN"),
        "the old one was wrong"
    );
    assert!(has(&stage.draw(vec![]), "Your PIN"), "from the beginning");
    type_pin(&mut stage, "2580");
    type_pin(&mut stage, "123456");
    type_pin(&mut stage, "123456");
    assert_eq!(page(&stage), SettingsPage::PedalLock);

    tap(&mut stage, "Remove PIN");
    type_pin(&mut stage, "123456");
    assert!(!stage.app.state.pedal_lock.has_pin);
    assert_eq!(page(&stage), SettingsPage::PedalLock);
}

/// Holds the button for so long.
fn hold(stage: &mut Stage, ms: u64) {
    let all = targets(stage);
    let at = all.iter().find(|(_, salt)| salt.contains("hold-to-lock"));
    let at = at.expect("the button").0.center();
    stage.draw(vec![Event::PointerMoved(at)]);
    stage.draw(vec![button(at, true)]);
    let from = stage.app.now_ms();
    // The next picture is so much later by itself.
    stage.app.set_clock(from + ms - 50);
    stage.draw(vec![]);
    stage.draw(vec![button(at, false), Event::PointerGone]);
    stage.draw(vec![]);
}

#[test]
fn the_button_locks_only_when_it_is_held_and_the_pin_is_right() {
    let begin = ShellCommand::PedalLock(PedalLockCommand::BeginArm);
    let cancel = ShellCommand::PedalLock(PedalLockCommand::CancelArm);
    let count =
        |stage: &Stage, what: &ShellCommand| stage.app.sent.iter().filter(|c| *c == what).count();
    let mut stage = settings();
    hold(&mut stage, 5_000);
    assert_eq!(count(&stage, &begin), 0, "no PIN is set");
    tap(&mut stage, "Set a PIN");
    type_pin(&mut stage, "2580");
    type_pin(&mut stage, "2580");
    hold(&mut stage, HOLD - 100);
    assert_eq!(count(&stage, &begin), 0, "too short");
    hold(&mut stage, HOLD);
    assert_eq!(count(&stage, &begin), 1);
    assert_eq!(page(&stage), SettingsPage::PedalPin);
    // Back gives it up.
    stage.app.apply(crate::app::UiAction::Back);
    stage.draw(vec![]);
    stage.draw(vec![]);
    assert_eq!(count(&stage, &cancel), 1);
    assert_eq!(page(&stage), SettingsPage::PedalLock);
    // Leaving the settings too.
    hold(&mut stage, HOLD);
    stage.app.apply(crate::app::UiAction::Home);
    stage.draw(vec![]);
    assert_eq!(count(&stage, &cancel), 2);
    stage.app.open_pedal_lock();
    stage.draw(vec![]);
    hold(&mut stage, HOLD);
    type_pin(&mut stage, "2580");
    stage.app.tick_demo_lock();
    stage.draw(vec![]);
    assert!(stage.app.is_locked());
}

#[test]
fn while_it_unlocks_the_page_says_what_the_daemon_knows() {
    let other = "Another pedal unit is connected";
    for name in ["lock-other", "lock-other-open"] {
        let mut stage = Stage::new(SIZES[1], |app| app.still_demo());
        stage.app.show_lock_page(name);
        assert!(has(&stage.draw(vec![]), other), "{name}");
    }
    let mut stage = Stage::new(SIZES[0], |app| {
        app.show_lock_page("lock-other-open");
    });
    assert!(has(&stage.draw(vec![]), "may stay disabled"));
    stage.app.sent.clear();
    tap(&mut stage, "pad-alone");
    let open = ShellCommand::PedalLock(PedalLockCommand::OpenAlone);
    assert_eq!(stage.app.sent.first(), Some(&open));
}

#[test]
fn a_button_below_the_words_never_covers_them() {
    let lost = PedalLockStatus {
        curve_lost: true,
        made_up: true,
        ..special("lock-reset").expect("a state")
    };
    let alone = PedalLockStatus {
        reset_by_card: true,
        has_pin: false,
        made_up: true,
        ..special("lock-other-open").expect("a state")
    };
    for size in SIZES {
        for status in [&lost, &alone] {
            let mut stage = Stage::new(size, |app| app.still_demo());
            stage.app.state.pedal_lock = status.clone();
            stage.draw(vec![]);
            let all = targets(&mut stage);
            let [(button, _)] = &all[..] else {
                panic!("{all:?}");
            };
            let inside = ["Enable pedal", "Open without the pedal"];
            for shape in stage.draw(vec![]) {
                if let Shape::Text(text) = &shape.shape
                    && !inside.contains(&&*text.galley.job.text)
                {
                    let r = text.visual_bounding_rect();
                    assert!(!r.intersects(*button), "{}", text.galley.job.text);
                    assert!(r.max.y <= size.1 as f32, "{}", text.galley.job.text);
                }
            }
        }
    }
}

#[test]
fn a_trial_does_not_look_like_locking() {
    for size in [SIZES[0], SIZES[1], (800, 480), (1920, 720)] {
        for (name, says) in [
            ("pedal-lock-trial", "Trying"),
            ("pedal-lock-cut", "Put its own one back"),
            ("pedal-lock-left", "still gives no throttle"),
            ("pedal-lock-elsewhere", "says that the pedal is disabled"),
        ] {
            let mut stage = Stage::new(size, |app| app.still_demo());
            stage.app.show_lock_page(name);
            let shapes = stage.draw(vec![]);
            assert!(!has(&shapes, "Locking"), "{name}");
            assert!(has(&shapes, "Hold to lock"), "{name}");
            assert!(has(&shapes, says), "{name}");
            let cut = words(&shapes).into_iter().find(|(_, cut)| *cut);
            assert_eq!(cut, None, "{size:?} {name}");
        }
    }
    let mut stage = settings();
    stage.app.show_lock_page("pedal-lock");
    stage.app.state.pedal_lock.step = carlink_core::LockStep::Locking;
    assert!(has(&stage.draw(vec![]), "Locking"));
}

#[test]
fn after_an_unlocking_that_nobody_confirmed_the_pedal_is_not_called_disabled() {
    let mut stage = locked(SIZES[0]);
    stage.app.show_lock_page("lock-gave-up");
    let shapes = stage.draw(vec![]);
    assert!(has(&shapes, "CruisePlay locked") && has(&shapes, "did not confirm"));
    assert!(!has(&shapes, "Pedal disabled"));
}

#[test]
fn a_trial_that_broke_off_has_a_button_for_just_that() {
    for (name, row) in [("pedal-lock-cut", "Trial"), ("pedal-lock-left", "Curve")] {
        let mut stage = settings();
        stage.app.show_lock_page(name);
        stage.app.sent.clear();
        tap(&mut stage, row);
        let restore = ShellCommand::PedalLock(PedalLockCommand::RestoreCurve);
        assert_eq!(stage.app.sent.first(), Some(&restore), "{name}");
    }
}

#[test]
fn a_note_about_the_pedal_is_told_once_also_when_it_opens() {
    let note = LockNote::OpenedAlone;
    let open = PedalLockStatus {
        note: Some(note),
        ..special("pedal-lock").expect("a state")
    };
    let mut stage = locked(SIZES[0]);
    for _ in 0..2 {
        stage.app.show_event(ShellEvent::PedalLock(open.clone()));
        stage.draw(vec![]);
        assert!(!stage.app.is_locked());
        assert_eq!(stage.app.state.toasts.len(), 1);
    }
    // Each of them has room in the lines of a notice, on the small screen too.
    for note in [
        LockNote::OpenedAlone,
        LockNote::LockedElsewhere,
        LockNote::TrialCurve,
        LockNote::PlainCurve,
        LockNote::NoThrottle,
    ] {
        stage.app.state.toasts.clear();
        stage.app.state.pedal_lock.note = Some(note);
        let now = stage.app.now_ms();
        stage.app.state.tell_lock_note(now);
        let lines = words(&stage.draw(vec![]));
        let shown: Vec<_> = lines.into_iter().map(|(words, _)| words).collect();
        assert!(shown.join(" ").contains(note.words()), "{shown:?}");
    }
}

#[test]
fn before_it_locks_only_the_pin_is_promised_as_the_way_back() {
    let mut stage = settings();
    stage.app.show_lock_page("pedal-lock");
    let shapes = stage.draw(vec![]);
    assert!(has(&shapes, "Your PIN brings both back") && !has(&shapes, "button"));
}
