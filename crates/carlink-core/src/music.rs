//! What the music player can do beyond playing, and how the screen asks for it.
//!
//! The player finds out for itself what the service allows. [`MusicStatus::can`] says
//! what the screen may offer: a control that is not in there is not drawn. When the
//! service refuses something, that ability goes away until the next sign-in, and the
//! command that ran into it fails once with a reason in plain words.
//!
//! Every state the screen shows comes back from the player or the service. The screen
//! shows a tap at once, as a wish, and goes back to what it was told when nothing comes.
//!
//! Names, ids, searches and the words of a song are never logged: the types that hold
//! them do not print them.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::apps::MusicKind;

/// What the player can do right now. An old daemon tells nothing of it, and then nothing
/// of it is offered.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicAbilities {
    /// It knows what plays next: [`MusicPage::QUEUE`](crate::apps::MusicPage::QUEUE).
    pub up_next: bool,
    /// Songs of the queue can be taken out and moved.
    pub edit_queue: bool,
    /// What can be put into the library, and taken out: a track is liked, an album saved,
    /// an artist, a playlist and a show are followed.
    pub save: Vec<MusicKind>,
    /// Songs can be added to playlists of the owner.
    pub add_to_playlist: bool,
    /// Songs can be taken out of them.
    pub remove_from_playlist: bool,
    /// A radio can start from a song, an album or an artist.
    pub radio: bool,
    /// The words of songs can be asked for. One song may still have none.
    pub lyrics: bool,
    /// The other devices of the account are known, and music can move between them.
    pub devices: bool,
    /// Episodes can play faster and slower.
    pub speed: bool,
    /// The music can stop by itself after a while.
    pub sleep: bool,
}

impl MusicAbilities {
    /// Whether things of this kind can go into the library.
    pub fn saves(&self, kind: MusicKind) -> bool {
        self.save.contains(&kind)
    }
}

/// The state of the player apart from the song. Told on every change and after `Hello`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicStatus {
    /// What may be offered.
    pub can: MusicAbilities,
    /// When the music stops by itself; `None` without a timer.
    pub sleep: Option<SleepLeft>,
    /// The sound the player runs with. It may differ from the settings: they count from
    /// the next start of the player. `None` before the first one.
    pub sound: Option<SoundSettings>,
    /// Grows whenever something else is up next. An open queue page is asked for again.
    pub next_rev: u64,
    /// Grows whenever the library or a playlist changed, here or on another device. The
    /// page that is open is asked for again.
    pub library_rev: u64,
    /// The player here is connected to Spotify, so what did not load can be asked for again.
    /// `None` when that is not known, as without a player here.
    pub online: Option<bool>,
}

/// When the music is to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SleepTimer {
    /// After this time.
    After {
        /// Minutes, 1 to [`SleepTimer::MAX_MINUTES`].
        minutes: u16,
    },
    /// At the end of the song or episode.
    EndOfItem,
}

impl SleepTimer {
    /// The times to choose from, minutes.
    pub const CHOICES: [u16; 4] = [15, 30, 45, 60];
    /// The longest time that is accepted.
    pub const MAX_MINUTES: u16 = 720;
}

/// What is left of a [`SleepTimer`]. A time left and no time of day: the clock of the Pi
/// may be set while it runs. Told again once a minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SleepLeft {
    /// This time.
    After {
        /// Seconds.
        seconds: u32,
    },
    /// Until the end of the song or episode.
    EndOfItem,
}

/// How fast an episode can play, per cent.
pub const SPEEDS: [u16; 6] = [80, 100, 120, 150, 180, 200];

/// The sound of the built-in player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundSettings {
    /// kbit/s: one of [`SoundSettings::QUALITIES`].
    pub quality_kbps: u32,
    /// All songs are about equally loud.
    pub same_loudness: bool,
    /// Similar songs follow when a list is over. In the settings `None` means as the account
    /// says, and in [`MusicStatus::sound`] that this is not known yet.
    #[serde(default)]
    pub similar_songs: Option<bool>,
}

impl SoundSettings {
    /// The qualities that the player has, kbit/s.
    pub const QUALITIES: [u32; 3] = [96, 160, 320];
}

/// How something starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayOptions {
    /// In random order, or not. `None`: as the owner has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shuffle: Option<bool>,
    /// The order the list is shown in, so that what follows is what one sees.
    #[serde(skip_serializing_if = "MusicSort::is_own")]
    pub sort: MusicSort,
}

/// The order of a list or of the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicSort {
    /// The list's own order.
    #[default]
    Own,
    /// By title.
    Title,
    /// By artist, or by the owner of a playlist.
    Artist,
    /// What was added last comes first.
    Added,
}

impl MusicSort {
    /// The list's own order.
    #[allow(clippy::trivially_copy_pass_by_ref)] // For serde.
    pub fn is_own(&self) -> bool {
        *self == Self::Own
    }
}

/// Which part of a page is wanted, and how.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PageRequest {
    /// See [`MusicPage`](crate::apps::MusicPage).
    pub uri: String,
    /// The first song wanted, counted from 0 in the order that is asked for. From 1 on
    /// the answer has only the songs.
    #[serde(skip_serializing_if = "is_zero")]
    pub from: u32,
    /// The order, one of `MusicPage::sorts`.
    #[serde(skip_serializing_if = "MusicSort::is_own")]
    pub sort: MusicSort,
    /// Only what has these words in its title, artist or album. Empty: everything.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub find: String,
    /// Asks the service and takes no page from the memory.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // For serde.
pub(crate) const fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl PageRequest {
    /// The page as it is, from its beginning.
    pub fn of(uri: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            ..Self::default()
        }
    }

    /// Every player that has pages can answer this one.
    pub fn is_plain(&self) -> bool {
        self.from == 0 && self.sort.is_own() && self.find.is_empty()
    }
}

/// Where the song that plays came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicOrigin {
    /// The list that was started.
    List,
    /// The driver added it to the queue.
    Queue,
    /// The list is over, and the service goes on with something like it. Shuffle and
    /// repeat do nothing then: they are dim, and a tap counts for the next list.
    Similar,
}

/// The words of a song. They are kept nowhere and written into no log.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Lyrics {
    /// The song.
    pub uri: String,
    /// The lines, top to bottom.
    pub lines: Vec<LyricLine>,
    /// The lines know when they are sung.
    pub timed: bool,
    /// Who the words come from. It has to be shown with them.
    pub provider: Option<String>,
}

impl fmt::Debug for Lyrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lyrics")
            .field("lines", &self.lines.len())
            .field("timed", &self.timed)
            .finish_non_exhaustive()
    }
}

impl Lyrics {
    /// The line that is sung at a place in the song, when the lines are timed.
    pub fn line_at(&self, position_ms: u64) -> Option<usize> {
        let begun = |line: &LyricLine| line.at_ms.is_some_and(|at| at <= position_ms);
        self.timed
            .then(|| self.lines.iter().rposition(begun))
            .flatten()
    }
}

/// One line of [`Lyrics`].
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricLine {
    /// When it begins, ms from the start of the song.
    pub at_ms: Option<u64>,
    /// The words; empty while only the instruments play.
    pub text: String,
}

impl fmt::Debug for LyricLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LyricLine")
            .field("at_ms", &self.at_ms)
            .finish_non_exhaustive()
    }
}

/// What kind of thing plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    /// A car.
    Car,
    /// A phone.
    Phone,
    /// A tablet.
    Tablet,
    /// A computer.
    Computer,
    /// A speaker or a receiver.
    Speaker,
    /// A television or something connected to one.
    Tv,
    /// Anything else, also one that this version does not know.
    #[default]
    #[serde(other)]
    Other,
}

/// A device of the account that can play.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicDevice {
    /// For [`MusicCommand::PlayOn`](crate::ipc::MusicCommand::PlayOn).
    pub id: String,
    /// The name its owner gave it.
    pub name: String,
    /// What it is.
    pub kind: DeviceKind,
    /// It has the music now, playing or paused.
    pub active: bool,
    /// It is the player here.
    pub here: bool,
}

impl fmt::Debug for MusicDevice {
    /// Never prints the name: people name their devices after themselves.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MusicDevice")
            .field("kind", &self.kind)
            .field("active", &self.active)
            .field("here", &self.here)
            .finish_non_exhaustive()
    }
}

/// What was searched for last on the screen, newest first.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicSearches {
    /// The words as they were typed, none of them twice.
    pub items: Vec<String>,
}

impl MusicSearches {
    /// Most that are kept.
    pub const MAX: usize = 10;
}

impl fmt::Debug for MusicSearches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MusicSearches({})", self.items.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_offered_that_was_not_told() {
        let status: MusicStatus = serde_json::from_str("{}").unwrap();
        assert_eq!(status, MusicStatus::default());
        assert!(!status.can.up_next && !status.can.saves(MusicKind::Album));
        let status: MusicStatus =
            serde_json::from_str(r#"{"can":{"save":["album"],"later":1}}"#).unwrap();
        assert!(status.can.saves(MusicKind::Album) && !status.can.saves(MusicKind::Artist));
    }

    #[test]
    fn a_plain_request_is_as_short_as_before() {
        let page = PageRequest::of("spotify:home");
        assert!(page.is_plain());
        let line = serde_json::to_string(&page).unwrap();
        assert_eq!(line, r#"{"uri":"spotify:home"}"#);
        assert_eq!(serde_json::from_str::<PageRequest>(&line).unwrap(), page);
        let fresh = PageRequest {
            fresh: true,
            ..page.clone()
        };
        assert!(fresh.is_plain(), "the page is the same");
        let part = PageRequest { from: 200, ..page };
        assert!(!part.is_plain());
        let line = serde_json::to_string(&PlayOptions::default()).unwrap();
        assert_eq!(line, "{}");
    }

    #[test]
    fn the_line_that_is_sung() {
        let line = |at_ms, text: &str| LyricLine {
            at_ms,
            text: text.into(),
        };
        let mut words = Lyrics {
            uri: "spotify:track:made-up".into(),
            lines: vec![line(Some(2_000), "A made-up line"), line(Some(5_000), "")],
            timed: true,
            provider: None,
        };
        assert_eq!(words.line_at(1_999), None, "before the first one");
        assert_eq!(words.line_at(2_000), Some(0));
        assert_eq!(words.line_at(60_000), Some(1));
        words.timed = false;
        assert_eq!(words.line_at(60_000), None);
    }

    #[test]
    fn private_words_are_never_printed() {
        let words = Lyrics {
            uri: "spotify:track:secret".into(),
            lines: vec![LyricLine {
                at_ms: Some(1),
                text: "secret".into(),
            }],
            timed: true,
            provider: Some("secret".into()),
        };
        let device = MusicDevice {
            id: "secret".into(),
            name: "secret".into(),
            ..MusicDevice::default()
        };
        let searches = MusicSearches {
            items: vec!["secret".into()],
        };
        let all = format!("{words:?} {:?} {device:?} {searches:?}", words.lines);
        assert!(!all.contains("secret"), "{all}");
    }

    #[test]
    fn a_device_of_a_new_kind_is_still_a_device() {
        let text = r#"{"id":"a","name":"Kitchen","kind":"fridge","active":true}"#;
        let device: MusicDevice = serde_json::from_str(text).unwrap();
        assert_eq!(device.kind, DeviceKind::Other);
        assert!(device.active && !device.here);
    }
}
