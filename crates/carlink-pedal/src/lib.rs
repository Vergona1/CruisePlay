//! The throttle controller between the gas pedal and the engine computer (a Pedal
//! Commander), over Bluetooth Low Energy.
//!
//! * [`keeper`]: decides what is searched, connected, sent and shown. It takes time and
//!   events and gives acts, without any input or output.
//! * [`wire`]: the open place for the bytes. **The commands of the real unit are not
//!   known yet**, so [`wire::real`] gives nothing and nothing is ever sent.
//! * [`made_up`]: a made-up unit with made-up bytes, for the tests and the simulator.
//! * [`units`]: the units that were added, their serial numbers, names and favourites.
//! * [`calm`]: when the radio is left to the phone.
//! * [`writes`]: what waits to be written, and when it is too late for that.
//! * [`service`]: runs the keeper with a radio, and is what the daemon talks to.
//! * `linux`: BlueZ, and the read-only look at a unit.
//! * [`capture`]: turns a recorded Bluetooth log into a list of what was said to one
//!   device, so that the commands can be found.
//!
//! The rules that everything here keeps: only a tap or a spoken wish changes the unit,
//! never a start, a reconnect or a crash; a wish that is some seconds old is never sent;
//! and what was asked counts as set only when the unit says so.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod calm;
pub mod capture;
pub mod keeper;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod lock;
pub mod made_up;
pub mod service;
pub mod units;
pub mod wire;
pub mod writes;

pub use calm::PhoneNow;
pub use service::{Pedal, PedalDeps, start};
