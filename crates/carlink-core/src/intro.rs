//! The start intro: what the daemon tells the shell about it, when its parts come,
//! and the name it greets.
//!
//! The daemon decides whether it plays, the shell draws it. Both need the time at
//! which the side bar comes: a page of the last drive opens then.

use serde::{Deserialize, Deserializer, Serialize};

/// When the side bar comes, ms after the first picture: without and with a greeting.
pub const BAR_MS: [u64; 2] = [833, 1_400];
/// When the normal screen is there: without and with a greeting.
pub const END_MS: [u64; 2] = [1_400, 1_967];

/// Longest name, in characters and in bytes.
const NAME_CHARS: usize = 24;
const NAME_BYTES: usize = 96;

/// What the daemon tells the shell. A shell that does not know it starts as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum IntroStep {
    /// The car comes: show the plain ground and get everything ready.
    Wait {
        /// A name is set, and this start greets it.
        #[serde(default)]
        greet: bool,
    },
    /// The first picture is on its way to the car.
    Run {
        /// How long ago that was, ms. For a shell that joins late.
        #[serde(default)]
        since_ms: u64,
    },
    /// It ends at once, or does not come.
    Off,
}

/// The name the start intro greets. It stays in this device: `Debug` tells only
/// whether there is one, and there is no `Display`, so that it cannot get into a log.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct GreetName(String);

impl GreetName {
    /// Takes a name as somebody typed it. Signs that are not seen go, also those that
    /// turn the direction of a text; several spaces become one; a long name is cut.
    pub fn new(typed: &str) -> Self {
        let mut name = String::new();
        let mut chars = 0;
        let mut gap = false;
        for c in typed.chars() {
            if c.is_whitespace() {
                gap = !name.is_empty();
                continue;
            }
            if c.is_control() || is_unseen(c) {
                continue;
            }
            let needs = usize::from(gap);
            if chars + needs + 1 > NAME_CHARS || name.len() + needs + c.len_utf8() > NAME_BYTES {
                break;
            }
            if std::mem::take(&mut gap) {
                name.push(' ');
                chars += 1;
            }
            name.push(c);
            chars += 1;
        }
        Self(name)
    }

    /// Nobody is greeted.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The name, to draw it or to save it. Never log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for GreetName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.is_empty() { "empty" } else { "set" })
    }
}

impl<'de> Deserialize<'de> for GreetName {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        // An error of serde may quote the value: it is not passed on.
        let typed = Option::<String>::deserialize(from)
            .map_err(|_| serde::de::Error::custom("the name must be a text"))?;
        Ok(Self::new(typed.as_deref().unwrap_or_default()))
    }
}

/// Signs without a picture: joiners, direction marks, fillers, variants and tags.
fn is_unseen(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_cleaned_and_cut_at_a_whole_sign() {
        for (typed, name) in [
            ("", ""),
            (" \t\r\n ", ""),
            ("Alex", "Alex"),
            ("  Alex \n\t  Example ", "Alex Example"),
            ("Al\u{0}e\u{7}x\u{1b}", "Alex"),
            ("\u{202e}Al\u{200b}ex\u{2069}\u{feff}", "Alex"),
            ("\u{200f}\u{200e}\u{ad}", ""),
            ("Αλέξανδρος", "Αλέξανδρος"),
            ("Алексей", "Алексей"),
        ] {
            assert_eq!(GreetName::new(typed).expose(), name);
        }
        let wide = GreetName::new(&"W".repeat(60));
        assert_eq!(wide.expose(), "W".repeat(24));
        let bytes = GreetName::new(&"\u{1f600}".repeat(60));
        assert!(bytes.expose().len() <= 96 && bytes.expose().chars().count() == 24);
        // A space never stands at the end.
        let cut = GreetName::new(&format!("{} b", "a".repeat(23)));
        assert_eq!(cut.expose(), "a".repeat(23));
        assert_eq!(GreetName::new(wide.expose()), wide, "clean stays as it is");
    }

    #[test]
    fn a_name_is_never_printed() {
        let name = GreetName::new("Alex");
        assert_eq!(format!("{name:?}"), "set");
        assert_eq!(format!("{:?}", GreetName::default()), "empty");
        let read: GreetName = serde_json::from_str("\"  Alex  \"").expect("a name");
        assert_eq!(read, name);
        assert_eq!(serde_json::to_string(&read).expect("text"), "\"Alex\"");
        assert!(
            serde_json::from_str::<GreetName>("null")
                .expect("none")
                .is_empty()
        );
        let wrong = serde_json::from_str::<GreetName>("[\"Alex\"]").expect_err("a list");
        assert!(!wrong.to_string().contains("Alex"));
    }

    #[test]
    fn the_greeting_only_adds_time() {
        assert_eq!(BAR_MS[1] - BAR_MS[0], END_MS[1] - END_MS[0]);
    }
}
