//! The page of the start intro in the settings: its switch, the name it greets and a
//! look at it.
//!
//! The name goes to the daemon to be saved, and nowhere else. No log has it.

use carlink_core::GreetName;
use serde_json::json;

use crate::app::{ShellApp, UiAction};
use crate::keyboard::Keyboard;
use crate::layout::Layout;
use crate::screen::grid::{Pen, area, letters};
use crate::screen::{Screen, SettingsPage};
use crate::sizes::{BODY, frame, playing};
use crate::ui::intro::can_draw;
use crate::ui::search::rows;
use crate::ui::settings::{Button, End, FIRST, Group, set};
use crate::ui::widgets;
use crate::ui::wifi::{FIELD_HIGH, field};

const STAYS: &str = "Shown at the start. It stays in this car.";
const NOT_SHOWN: &str = "This name can't be shown on the car screen";

impl ShellApp {
    pub(crate) fn draw_startup(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>) {
        let look = self.look();
        let mut group = Group::new(pen, FIRST, 3);
        let hint = Some("When the truck starts");
        if group.row(
            pen,
            "Startup animation",
            hint,
            End::Switch(look.intro),
            true,
        ) {
            a.push(set("shell.intro", json!(!look.intro)));
        }
        let name = &look.greet_name;
        let (hint, value) = if name.is_empty() {
            (STAYS, "None")
        } else if can_draw(&pen.painter, name) {
            (STAYS, name.expose())
        } else {
            (NOT_SHOWN, "")
        };
        let keys = self.state.gates.keyboard_allowed;
        if group.row(pen, "Your name", Some(hint), End::Leads(value), keys) {
            name.expose().clone_into(&mut self.typed_name);
            self.keyboard = Keyboard::new();
            self.repeat.release();
            self.stack.open_page(SettingsPage::GreetName);
        }
        if group.button(pen, None, "Play it now", None, Button::Does("Play")) {
            a.push(UiAction::PlayIntro);
        }
    }

    /// The name, with our keyboard. Saved without one nobody is greeted.
    pub(crate) fn draw_greet_name(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        let geometry = rows::field_screen(l);
        let bar = pen.g.back(geometry.field);
        let left = playing::BACK_C.x + playing::BACK / 2.0 + 24.0;
        let (top, width) = (playing::BACK_C.y - FIELD_HIGH / 2.0, bar.right() - left);
        let shown = area(left, top, width, FIELD_HIGH);
        field(pen, shown, &self.typed_name, "Your name", true);
        let keyboard = pen.g.back(geometry.keyboard);
        let words = area(bar.left(), frame::TOP, bar.width(), 60.0);
        if keyboard.top() - words.top() >= 50.0 {
            let shows = can_draw(&pen.painter, &GreetName::new(&self.typed_name));
            let (hint, ink) = if shows {
                (STAYS, pen.p.text_dim)
            } else {
                (NOT_SHOWN, pen.p.warning)
            };
            pen.paragraph(words, hint, BODY, ink);
        }
        (self.keyboard.confirm, self.keyboard.ready) = ("Save", true);
        let had = self.typed_name.clone();
        let out = widgets::gated_keyboard(
            pen.ui,
            geometry.keyboard,
            &letters(l),
            &pen.p,
            self.state.gates.keyboard_allowed,
            &mut self.keyboard,
            &mut self.repeat,
            &mut self.typed_name,
            now_ms,
        );
        // Longer than what is kept: the key does nothing.
        let kept = GreetName::new(&self.typed_name);
        if self.typed_name.trim().chars().count() > kept.expose().chars().count()
            && self.typed_name.len() > had.len()
            && GreetName::new(&had) == kept
        {
            self.typed_name = had;
        }
        if out.submit {
            a.push(set("shell.greet_name", json!(kept.expose())));
            a.push(UiAction::Back);
        }
    }

    /// Leaves the keyboard when it may not be used.
    pub(crate) fn watch_greet_name(&mut self) {
        let typing = |app: &Self| {
            app.stack.current() == Screen::Settings && app.stack.page() == SettingsPage::GreetName
        };
        if typing(self) && !self.state.gates.keyboard_allowed {
            self.stack.open_page(SettingsPage::Startup);
        }
        if !typing(self) {
            self.typed_name.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::testing::{demo, take_targets, tap};
    use carlink_core::ShellCommand;
    use egui::pos2;

    fn draw(app: &mut ShellApp, l: &Layout, at: egui::Pos2) -> Vec<UiAction> {
        let palette = app.palette();
        take_targets();
        tap(l, at, |ui, a| app.draw_settings(ui, l, &palette, a))
    }

    /// Taps what `target` names and carries it out.
    fn press(app: &mut ShellApp, l: &Layout, target: &str) -> Vec<UiAction> {
        let _ = draw(app, l, pos2(-9.0, -9.0));
        let all = take_targets();
        let found = all.iter().find(|(_, name)| name.contains(target));
        let at = found.unwrap_or_else(|| panic!("no {target}: {all:?}"));
        let actions = draw(app, l, at.0.center());
        for action in actions.clone() {
            app.apply(action);
        }
        app.pump(app.now_ms());
        actions
    }

    #[test]
    fn the_name_is_typed_saved_and_taken_away() {
        let mut app = demo();
        for size in [(1334, 882), (1920, 882)] {
            let l = app.layout(size.0, size.1);
            app.open(Screen::Settings);
            app.stack.open_page(SettingsPage::Startup);
            press(&mut app, &l, "Your name");
            assert_eq!(app.stack.page(), SettingsPage::GreetName);
            // Q, and the key to save.
            press(&mut app, &l, "(\"key\", 0)");
            press(&mut app, &l, "(\"key\", 32)");
            assert_eq!(app.stack.page(), SettingsPage::Startup);
            assert_eq!(app.look().greet_name.expose().to_lowercase(), "q");
            press(&mut app, &l, "Your name");
            assert_eq!(app.typed_name.to_lowercase(), "q");
            press(&mut app, &l, "(\"key\", 27)");
            press(&mut app, &l, "(\"key\", 32)");
            assert!(app.look().greet_name.is_empty(), "nobody is greeted");
            assert!(app.typed_name.is_empty());
        }
    }

    #[test]
    fn the_switch_and_the_look_work_and_the_keyboard_goes_with_its_gate() {
        let mut app = demo();
        let l = app.layout(1334, 882);
        app.open(Screen::Settings);
        app.stack.open_page(SettingsPage::Startup);
        press(&mut app, &l, "Startup animation");
        assert!(!app.look().intro);
        let actions = press(&mut app, &l, "Play it now");
        assert_eq!(actions, [UiAction::PlayIntro], "also when it is off");
        assert!(app.intro.is_some());
        app.stack.open_page(SettingsPage::GreetName);
        app.typed_name = "Alex".into();
        app.state.gates.keyboard_allowed = false;
        app.pump(app.now_ms());
        assert_eq!(app.stack.page(), SettingsPage::Startup);
        assert!(app.typed_name.is_empty());
        let saved = |c: &ShellCommand| matches!(c, ShellCommand::SetSetting { key, .. } if key == "shell.greet_name");
        assert!(!app.sent.iter().any(saved));
    }

    #[test]
    fn a_long_name_stops_at_its_limit() {
        let mut app = demo();
        let l = app.layout(1334, 882);
        app.open(Screen::Settings);
        app.stack.open_page(SettingsPage::GreetName);
        app.typed_name = "w".repeat(23);
        for _ in 0..3 {
            press(&mut app, &l, "(\"key\", 0)");
        }
        assert_eq!(app.typed_name.chars().count(), 24);
        press(&mut app, &l, "(\"key\", 27)");
        assert_eq!(
            app.typed_name.chars().count(),
            23,
            "a sign can be taken away"
        );
    }
}
