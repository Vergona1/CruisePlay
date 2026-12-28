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

use carlink_core::{LockAbility, PedalAbilities, PedalCurve, PedalLevel, PedalMode, PedalSerial};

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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Whether the pedal gives nothing at this moment, whatever does that: its theft
    /// protection, or a curve that stays at zero in the mode that is on. Only what the unit
    /// itself says, never what was written to it. In one message it comes after the mode.
    Locked(bool),
    /// A curve that it has, with its mode if each has one ([`Curves::by_mode`]).
    Curve(Option<PedalMode>, PedalCurve),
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

/// A theft protection that the unit has by itself.
///
/// **Not known** for a real unit: nobody has seen yet whether it has one. If it belongs to
/// what the maker sells for money and the unit does not allow it, it is an ability that the
/// unit does not have. It is not to be got around.
pub trait AntiTheft: Send + Sync {
    /// Locks the pedal, or lets it work again. With an answer of the radio
    /// ([`Packet::answered`]): without one it is not used, because nobody would know
    /// whether it still lies in the radio.
    fn set(&self, locked: bool) -> Packet;
}

/// Curves that the unit takes: how it answers to each position of the pedal.
///
/// **Not known** for a real unit, and the same holds as for [`AntiTheft`]: curves of one's
/// own may be something that the maker sells. Every packet needs [`Packet::answered`].
pub trait Curves: Send + Sync {
    /// Whether each mode has a curve of its own, or the unit one for all.
    ///
    /// If each has one, every packet has to **name its mode**, and `mode` below is always
    /// `Some`. A unit that writes only into the mode that is on has no curves here: a press
    /// of its button at the wrong moment would send the curve of the lock into another mode.
    /// Such a unit also has to tell [`News::Locked`] with or after each new mode; until then
    /// it is not known.
    fn by_mode(&self) -> bool;

    /// Asks for a curve that it has. It answers with [`News::Curve`].
    fn read(&self, mode: Option<PedalMode>) -> Packet;

    /// Writes one. `None` when it does not fit this unit.
    fn write(&self, mode: Option<PedalMode>, curve: &PedalCurve) -> Option<Packet>;

    /// The curve that stays at zero, which is the lock.
    fn nothing(&self) -> PedalCurve;

    /// A curve that gives throttle on every unit of this kind. Only when that was **proven**
    /// with a real one. Without it such a unit is never locked, because the loss of the
    /// saved curve would leave no way back.
    fn plain(&self) -> Option<PedalCurve> {
        None
    }

    /// See [`carlink_core::LockUnit::softer`].
    fn softer(&self, _curve: &PedalCurve) -> Option<PedalCurve> {
        None
    }
}

/// How this unit can be locked, as far as its wire format says. It counts as not known
/// without a way to ask the unit whether it is locked: its own word is all we believe.
pub fn lock_ability(wire: &dyn Wire) -> LockAbility {
    if wire.has_no_lock() {
        LockAbility::None
    } else if wire.ask_lock().is_none() {
        LockAbility::Unknown
    } else if wire.anti_theft().is_some() {
        LockAbility::AntiTheft
    } else if wire.curves().is_some() {
        LockAbility::Curve
    } else {
        LockAbility::Unknown
    }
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

    /// Its theft protection. `None` while nobody knows of one.
    fn anti_theft(&self) -> Option<&dyn AntiTheft> {
        None
    }

    /// Its curves. `None` while nobody knows of any.
    fn curves(&self) -> Option<&dyn Curves> {
        None
    }

    /// Asks whether it is locked; it answers with [`News::Locked`]. That is only a question
    /// and changes nothing. It goes out after each write about the lock. The state at the
    /// beginning of a connection has to come from [`Places::read`].
    fn ask_lock(&self) -> Option<Packet> {
        None
    }

    /// It was found out that this unit has neither of the two.
    fn has_no_lock(&self) -> bool {
        false
    }

    /// What a message says. Empty when it is not understood, never an error: a new
    /// software of the unit may tell more.
    fn decode(&self, from: &str, bytes: &[u8]) -> Vec<News>;
}

/// The format of the real unit. **Not known yet**, see the top of this file.
pub fn real() -> Option<Arc<dyn Wire>> {
    None
}

/// SEEN: one real unit calls itself "PDLCommander". ASSUMED: others may write the word out.
/// A device with another name is not shown when a unit is added.
pub fn looks_like_a_unit(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("pdl") || name.contains("pedal")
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
    fn a_format_that_says_nothing_of_a_lock_leaves_it_unknown() {
        #[derive(Debug)]
        struct Bare(bool);
        impl Wire for Bare {
            fn abilities(&self) -> PedalAbilities {
                PedalAbilities::default()
            }
            fn places(&self) -> Places {
                Places::default()
            }
            fn encode(&self, _order: Order) -> Option<Packet> {
                None
            }
            fn decode(&self, _from: &str, _bytes: &[u8]) -> Vec<News> {
                Vec::new()
            }
            fn has_no_lock(&self) -> bool {
                self.0
            }
        }
        assert_eq!(lock_ability(&Bare(false)), LockAbility::Unknown);
        assert_eq!(lock_ability(&Bare(true)), LockAbility::None);
    }

    #[test]
    fn only_likely_devices_are_shown() {
        for unit in ["PDLCommander", "PEDAL COMMANDER"] {
            assert!(looks_like_a_unit(unit), "{unit}");
        }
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
