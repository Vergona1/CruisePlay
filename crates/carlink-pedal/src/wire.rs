//! The open place for the bytes that go to the unit and come from it.
//!
//! **The commands of a real unit are not known yet.** They are to be recorded from the
//! app of the maker with the owner's own unit. Until then [`real`] gives `None`, the
//! daemon says "not set up yet", connects to nothing and sends nothing.
//!
//! How to fill it (the README has the whole way):
//!
//! 1. `carlinkd --pedal-look` lists the services and characteristics of the unit.
//! 2. `cargo run -p carlink-pedal --example pedal_log` lists what the app wrote and what
//!    the unit answered, from a recording.
//! 3. Write a type in a module of its own that implements [`Wire`], with made-up numbers in
//!    its tests, and only what was seen in a recording: a command that is guessed is worse
//!    than none, because the unit sits between the gas pedal and the engine.
//! 4. Return it from [`real`].

use std::fmt;
use std::sync::Arc;

use carlink_core::{PedalAbilities, PedalLevel, PedalMode, PedalSerial};

/// One thing the unit is told to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Go to this mode.
    Mode(PedalMode),
    /// Set the mode that is on to this level.
    Level(PedalMode, PedalLevel),
    /// The lights, 0 to [`PedalAbilities::brightness_steps`].
    Brightness(u8),
    /// The buttons on the unit off (`true`) or on.
    ControlLock(bool),
}

/// One thing the unit has told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// The mode that is on.
    Mode(PedalMode),
    /// The level of that mode. In one message it comes after the mode.
    Level(PedalLevel),
    /// It works, or it is off and the vehicle responds as from the factory.
    On(bool),
    /// The lights.
    Brightness(u8),
    /// Its buttons do nothing.
    ControlLock(bool),
    /// It took the serial number, or not.
    Serial(bool),
}

/// Bytes for a characteristic.
#[derive(Clone, PartialEq, Eq)]
pub struct Packet {
    /// UUID of the characteristic.
    pub to: String,
    /// What is written.
    pub bytes: Vec<u8>,
    /// With an answer of the radio ("write request"), or without ("write command").
    pub answered: bool,
}

/// Without the bytes: they may hold the serial number.
impl fmt::Debug for Packet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Packet")
            .field("len", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

/// The characteristics that a connection needs, as UUIDs in lower case. A unit without
/// one of them is not taken for ours.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Places {
    /// Written to.
    pub write: Vec<String>,
    /// They tell by themselves.
    pub notify: Vec<String>,
    /// Read once after connecting, for the state at that moment.
    pub read: Vec<String>,
}

/// How the unit is spoken to.
pub trait Wire: Send + Sync + fmt::Debug {
    /// `true` only for the made-up one.
    fn is_made_up(&self) -> bool {
        false
    }

    /// What the unit can do beyond modes and levels. The page shows only that.
    fn abilities(&self) -> PedalAbilities;

    /// What a connection needs.
    fn places(&self) -> Places;

    /// Whether a device with this name may be a unit.
    fn is_likely(&self, name: &str) -> bool {
        looks_like_a_unit(name)
    }

    /// What proves the serial number after connecting.
    ///
    /// **Open:** whether the serial number is sent to the unit at all, and how, is not
    /// known. `None` means that nothing is sent for it and that a connection counts at
    /// once. With `Some` it counts when the unit tells [`News::Serial`]. It must never be
    /// something that changes how the unit works.
    fn proof(&self, _serial: &PedalSerial) -> Option<Packet> {
        None
    }

    /// Whether [`Wire::proof`] gives something.
    fn needs_proof(&self) -> bool {
        false
    }

    /// The bytes of an order, or `None` when the unit has no such command.
    fn encode(&self, order: Order) -> Option<Packet>;

    /// What a message says. Empty when it is not understood, never an error: a new
    /// software of the unit may tell more.
    fn decode(&self, from: &str, bytes: &[u8]) -> Vec<News>;
}

/// The format of the real unit. **Not known yet**, see the top of this file.
pub fn real() -> Option<Arc<dyn Wire>> {
    None
}

/// ASSUMED: the name a real unit sends out was not seen yet. A device whose name does not
/// speak of a pedal is not shown when a unit is added.
pub fn looks_like_a_unit(name: &str) -> bool {
    name.to_ascii_lowercase().contains("pedal")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_pretends_to_know_the_real_commands() {
        // Whoever fills it in changes this test, with the recording beside it.
        assert!(real().is_none());
    }

    #[test]
    fn only_likely_devices_are_shown() {
        assert!(looks_like_a_unit("PEDAL COMMANDER"));
        for other in ["", "Alex's iPhone", "TV", "PC-7"] {
            assert!(!looks_like_a_unit(other), "{other}");
        }
    }

    #[test]
    fn a_packet_does_not_print_its_bytes() {
        let packet = Packet {
            to: "x".into(),
            bytes: b"012345".to_vec(),
            answered: true,
        };
        assert_eq!(format!("{packet:?}"), "Packet { len: 6, .. }");
    }
}
