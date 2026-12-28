//! The throttle controller between the gas pedal and the engine computer (a Pedal
//! Commander): what the car screen shows of it, and what it may ask for.
//!
//! What the unit does is only known from the unit. So [`PedalStatus::mode`] and
//! [`PedalStatus::level`] are empty until it has told them, and what was only asked for
//! is marked in [`PedalStatus::asked`]. The serial number goes one way, from the keyboard
//! to the daemon; nothing here can say it.

use std::collections::BTreeMap;
use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::ServiceResult;

/// The four modes of the unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PedalMode {
    /// Softer than the vehicle itself.
    Eco,
    /// A little livelier.
    City,
    /// Lively.
    Sport,
    /// The sharpest.
    SportPlus,
}

impl PedalMode {
    /// All of them, from the softest to the sharpest.
    pub const ALL: [Self; 4] = [Self::Eco, Self::City, Self::Sport, Self::SportPlus];

    /// What stands on the unit.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Eco => "Eco",
            Self::City => "City",
            Self::Sport => "Sport",
            Self::SportPlus => "Sport+",
        }
    }
}

/// How sensitive a mode is set: -4 to +4, 0 is its base. Each mode has its own.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(try_from = "i8", into = "i8")]
pub struct PedalLevel(i8);

impl PedalLevel {
    /// The least sensitive.
    pub const MIN: Self = Self(-4);
    /// The base of the mode.
    pub const BASE: Self = Self(0);
    /// The most sensitive.
    pub const MAX: Self = Self(4);

    /// `None` outside of -4 to +4.
    pub const fn new(level: i8) -> Option<Self> {
        if level >= Self::MIN.0 && level <= Self::MAX.0 {
            Some(Self(level))
        } else {
            None
        }
    }

    /// The number.
    pub const fn get(self) -> i8 {
        self.0
    }

    /// So many steps further, and no further than the ends.
    pub fn step(self, by: i8) -> Self {
        Self(self.0.saturating_add(by).clamp(Self::MIN.0, Self::MAX.0))
    }
}

impl TryFrom<i8> for PedalLevel {
    type Error = &'static str;

    fn try_from(level: i8) -> Result<Self, Self::Error> {
        Self::new(level).ok_or("the level is -4 to 4")
    }
}

impl From<PedalLevel> for i8 {
    fn from(level: PedalLevel) -> Self {
        level.0
    }
}

/// `+2`, `0`, `-1`.
impl fmt::Display for PedalLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            0 => f.write_str("0"),
            level => write!(f, "{level:+}"),
        }
    }
}

/// The six digits on the back of the unit. They have no way into a log: `Debug` hides
/// them, and their memory is wiped.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PedalSerial(String);

impl PedalSerial {
    /// Takes over what was typed.
    pub fn new(typed: impl Into<String>) -> Self {
        Self(typed.into())
    }

    /// Whether it is six digits. Whether it is the one of the unit only the unit knows.
    pub fn is_possible(&self) -> bool {
        self.0.len() == 6 && self.0.bytes().all(|b| b.is_ascii_digit())
    }

    /// The digits. Only for the unit and for the file of the daemon.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PedalSerial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PedalSerial([REDACTED])")
    }
}

impl Drop for PedalSerial {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        // Keep the optimiser from dropping the fill of a buffer about to be freed.
        std::hint::black_box(&bytes);
    }
}

/// Where the connection stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PedalLink {
    /// Bluetooth is off (away from the car, say), or `[pedal]` is.
    Off,
    /// No unit was added yet.
    #[default]
    UnknownDevice,
    /// It is looked for, or that waits for the phone to be done.
    Searching,
    /// It was found.
    Connecting,
    /// It is there, and what it tells is shown.
    Ready,
    /// It was not found or went away. It is looked for again after a pause.
    Gone,
}

/// Whether the serial number is the right one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PedalProof {
    /// The unit has said nothing about it.
    #[default]
    Unknown,
    /// The unit took it.
    Accepted,
    /// The unit turned it down.
    Refused,
}

/// What the unit can do beyond modes and levels. Told by the wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PedalAbilities {
    /// The brightest step of the lights on the unit; they go from 0 to it. 0: the
    /// brightness cannot be set.
    pub brightness_steps: u8,
    /// The buttons on the unit can be switched off.
    pub control_lock: bool,
}

/// What is shown but not confirmed by the unit yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PedalAsked {
    /// The mode.
    pub mode: bool,
    /// The level.
    pub level: bool,
    /// The brightness of the lights.
    pub brightness: bool,
    /// The control lock.
    pub control_lock: bool,
}

impl PedalAsked {
    /// Whether anything is.
    pub fn any(self) -> bool {
        self.mode || self.level || self.brightness || self.control_lock
    }
}

/// A mode with a level, for one tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedalFavourite {
    /// The mode.
    pub mode: PedalMode,
    /// Its level.
    pub level: PedalLevel,
}

/// A unit that was added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedalUnit {
    /// Ours, not one of the unit.
    pub id: u32,
    /// The name its owner gave it.
    pub name: String,
    /// It is the one in use.
    pub in_use: bool,
    /// For one tap, in the order they were added.
    #[serde(default)]
    pub favourites: Vec<PedalFavourite>,
    /// Own names of modes. A mode that is not here goes by [`PedalMode::name`].
    #[serde(default)]
    pub mode_names: BTreeMap<PedalMode, String>,
}

impl PedalUnit {
    /// The own name of a mode, else the one on the unit.
    pub fn mode_name(&self, mode: PedalMode) -> &str {
        self.mode_names
            .get(&mode)
            .map_or(mode.name(), String::as_str)
    }
}

/// A unit that was heard while its owner adds one. Only in memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedalFound {
    /// For [`PedalCommand::Add`]. Good until the next search.
    pub id: u32,
    /// The name it sends out.
    pub name: String,
    /// How well it is heard, 0 to 4.
    pub bars: u8,
    /// It was added before.
    pub added: bool,
}

/// All that the page shows.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PedalStatus {
    /// Where the connection stands.
    pub link: PedalLink,
    /// The commands of the unit are known here. While this is `false` nothing can be sent
    /// and the page says "not set up yet".
    pub commands_known: bool,
    /// The unit is the made-up one of the simulator.
    pub made_up: bool,
    /// What is asked for, else what the unit told. `None`: not told.
    pub mode: Option<PedalMode>,
    /// The same for the level of this mode.
    pub level: Option<PedalLevel>,
    /// The unit works (`false`: the vehicle responds as from the factory).
    pub on: Option<bool>,
    /// The brightness of its lights.
    pub brightness: Option<u8>,
    /// Its buttons are switched off.
    pub control_lock: Option<bool>,
    /// Which of these wait for the unit.
    pub asked: PedalAsked,
    /// Whether the unit took the serial number.
    pub serial: PedalProof,
    /// What it can do.
    pub abilities: PedalAbilities,
    /// It is not searched for, because music from the phone plays over the same radio.
    /// [`PedalCommand::Seek`] does it all the same.
    pub waits_for_music: bool,
    /// Units are looked for, to add one.
    pub looking: bool,
    /// The likely ones that were heard, in the order they were heard.
    pub found: Vec<PedalFound>,
    /// The units that were added.
    pub units: Vec<PedalUnit>,
    /// Why the last wish or the connection failed, as a sentence for the screen. What is
    /// about a wish goes away by itself.
    pub trouble: Option<String>,
}

impl PedalStatus {
    /// The unit in use.
    pub fn unit(&self) -> Option<&PedalUnit> {
        self.units.iter().find(|unit| unit.in_use)
    }
}

/// What the page may ask for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PedalCommand {
    /// Another mode.
    SetMode {
        /// Which.
        mode: PedalMode,
    },
    /// Another level. It is refused when the mode on the screen was another one: a level
    /// that is mild in one mode is sharp in the next.
    SetLevel {
        /// The mode that was on the screen under the finger.
        mode: PedalMode,
        /// Which.
        level: PedalLevel,
    },
    /// So many steps more or less sensitive. For the plus and minus buttons: quick taps
    /// add up also when the screen is a moment behind.
    StepLevel {
        /// The mode that was on the screen under the finger, as in [`Self::SetLevel`].
        mode: PedalMode,
        /// Steps; negative is less sensitive.
        by: i8,
    },
    /// A mode and its level in one tap.
    Apply {
        /// Both.
        #[serde(flatten)]
        favourite: PedalFavourite,
    },
    /// The lights on the unit, with [`PedalAbilities::brightness_steps`].
    SetBrightness {
        /// 0 to the brightest step.
        step: u8,
    },
    /// Its buttons off or on, with [`PedalAbilities::control_lock`].
    SetControlLock {
        /// `true`: they do nothing.
        locked: bool,
    },
    /// Search for the unit in use now, also beside music from the phone. Nothing is sent
    /// to it.
    Seek,
    /// Start or end looking for units to add. It ends by itself after a while. The units
    /// that were found stay good for [`Self::Add`] after the end.
    Look {
        /// `true` to start.
        on: bool,
    },
    /// Add a unit that was found, and use it.
    Add {
        /// Its [`PedalFound::id`].
        found: u32,
        /// The digits on its back.
        serial: PedalSerial,
        /// The name it gets.
        name: String,
    },
    /// Use another unit.
    Use {
        /// Its [`PedalUnit::id`].
        id: u32,
    },
    /// Give a unit another name.
    Rename {
        /// Its [`PedalUnit::id`].
        id: u32,
        /// The name.
        name: String,
    },
    /// Remove a unit with its serial number, its name and its favourites. One that is locked
    /// stays.
    Remove {
        /// Its [`PedalUnit::id`].
        id: u32,
        /// It may still have the curve of a trial or of the lock
        /// ([`PedalLockStatus::trials`](crate::PedalLockStatus::trials)), and the screen has
        /// said so. Without this such a unit stays.
        #[serde(default)]
        with_trial: bool,
    },
    /// Keep a mode and a level for one tap, for the unit in use.
    AddFavourite {
        /// Both.
        #[serde(flatten)]
        favourite: PedalFavourite,
    },
    /// Take one of them away.
    RemoveFavourite {
        /// Both.
        #[serde(flatten)]
        favourite: PedalFavourite,
    },
    /// An own name for a mode of the unit in use. It stays here; the unit never hears it.
    NameMode {
        /// The mode.
        mode: PedalMode,
        /// `None` or empty: the usual name again.
        #[serde(default)]
        name: Option<String>,
    },
}

/// Another level, said in one of two ways.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PedalLevelWish {
    /// This one.
    To(PedalLevel),
    /// So many steps more (or less) sensitive.
    By(i8),
}

/// The unit for the assistant.
#[async_trait]
pub trait PedalControl: Send + Sync {
    /// What is known now.
    fn status(&self) -> PedalStatus;

    /// Asks for a mode, a level or both. `Ok` only after the unit has confirmed all of
    /// it, with what it told; an error in every other case. A wish never waits for a
    /// connection. Steps count from the level that the unit tells for `mode`.
    async fn change(
        &self,
        mode: Option<PedalMode>,
        level: Option<PedalLevelWish>,
    ) -> ServiceResult<PedalStatus>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_stay_between_their_ends() {
        assert_eq!(PedalLevel::new(5), None);
        assert_eq!(PedalLevel::new(-5), None);
        assert_eq!(PedalLevel::MAX.step(1), PedalLevel::MAX);
        assert_eq!(PedalLevel::BASE.step(i8::MIN), PedalLevel::MIN);
        assert_eq!(PedalLevel::BASE.step(2).to_string(), "+2");
        assert_eq!(PedalLevel::MIN.to_string(), "-4");
        assert_eq!(PedalLevel::BASE.to_string(), "0");
        assert!(serde_json::from_str::<PedalLevel>("5").is_err());
        assert_eq!(serde_json::from_str::<PedalLevel>("-3").unwrap().get(), -3);
    }

    #[test]
    fn a_serial_number_is_six_digits_and_never_printed() {
        assert!(PedalSerial::new("012345").is_possible());
        for wrong in ["", "12345", "1234567", "12345a", "12 345", "١٢٣"] {
            assert!(!PedalSerial::new(wrong).is_possible(), "{wrong}");
        }
        let add = PedalCommand::Add {
            found: 1,
            serial: PedalSerial::new("012345"),
            name: "Truck".into(),
        };
        assert!(!format!("{add:?}").contains("012345"));
    }

    #[test]
    fn commands_have_a_stable_form() {
        let apply = PedalCommand::Apply {
            favourite: PedalFavourite {
                mode: PedalMode::SportPlus,
                level: PedalLevel::MIN,
            },
        };
        let text = r#"{"op":"apply","mode":"sport_plus","level":-4}"#;
        assert_eq!(serde_json::to_string(&apply).unwrap(), text);
        assert_eq!(serde_json::from_str::<PedalCommand>(text).unwrap(), apply);
        let step = PedalCommand::StepLevel {
            mode: PedalMode::Eco,
            by: -1,
        };
        let text = r#"{"op":"step_level","mode":"eco","by":-1}"#;
        assert_eq!(serde_json::to_string(&step).unwrap(), text);
    }

    #[test]
    fn nothing_is_known_before_the_unit_has_told_it() {
        let status: PedalStatus = serde_json::from_str("{}").unwrap();
        assert_eq!(status, PedalStatus::default());
        assert_eq!((status.mode, status.level, status.on), (None, None, None));
        assert_eq!(status.link, PedalLink::UnknownDevice);
        assert!(!status.commands_known);
    }

    #[test]
    fn a_mode_goes_by_its_own_name_if_it_has_one() {
        let unit: PedalUnit = serde_json::from_str(
            r#"{"id":1,"name":"Truck","in_use":true,"mode_names":{"eco":"Trail"}}"#,
        )
        .unwrap();
        assert_eq!(unit.mode_name(PedalMode::Eco), "Trail");
        assert_eq!(unit.mode_name(PedalMode::SportPlus), "Sport+");
    }
}
