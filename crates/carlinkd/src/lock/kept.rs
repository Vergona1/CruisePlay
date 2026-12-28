//! What of the pedal lock outlives a power cut, in `<data_dir>` and only for the daemon to
//! read:
//!
//! - `pedal_lock.json`: the hash of the PIN, the wrong tries and whether the pedal is locked;
//! - `pedal_curves.json`: the own curve of each unit. It is a file for itself because it is
//!   written only when a curve changes, and nothing else can bring that one back.
//!
//! Each has a second copy beside it ([`carlink_core::pair`]). The root helper keeps good
//! copies of the curves too, but not of the lock: an old copy that came back would give
//! wrong tries back.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use carlink_core::pair::{Paired, sum};
use carlink_core::{PedalCurve, PedalMode};
use serde::{Deserialize, Serialize};

use super::pin::PinHash;

/// The pedal is locked as far as we know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    /// Which unit; `None` when that was not known.
    pub unit: Option<u32>,
    /// The unit has said so. Before that it was only told to.
    pub confirmed: bool,
}

/// The curve of a unit that it goes back to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptCurve {
    pub curve: PedalCurve,
    /// The mode that it belongs to, for a unit with one for each.
    #[serde(default)]
    pub mode: Option<PedalMode>,
    /// It was tried out that a curve can be put back.
    pub proven: bool,
    /// That trial began and has not ended: another curve may be in the unit.
    pub open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Grows with each write.
    number: u64,
    pub pin: Option<PinHash>,
    /// Wrong tries in a row.
    pub wrong: u32,
    /// The wait after so many of them has ended: a start does not begin it again.
    pub served: u32,
    pub held: Option<Held>,
    /// The units that were sent the curve that gives nothing, with the mode it went to if
    /// each has its own. It stays here until that curve is known to be another one, also when
    /// the pedal works again, for it may only be another mode that is on.
    pub zeros: BTreeMap<u32, Option<PedalMode>>,
    /// The owner opened CruisePlay without this unit. It was locked at that time.
    pub alone: Option<Held>,
    /// Both files were damaged, so there may have been a PIN.
    pub lost: bool,
    /// The PIN was reset with the card: the next unlocking needs none.
    pub reset: bool,
    /// The file on the card that did it, so that it counts once.
    pub reset_file: Option<String>,
}

/// The own curves of the units.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Curves {
    /// Grows with each write.
    number: u64,
    pub of: BTreeMap<u32, KeptCurve>,
}

impl Paired for Kept {
    const NAME: &str = "pedal_lock";
    fn number(&self) -> u64 {
        self.number
    }
    fn count(&mut self) {
        self.number += 1;
    }
}

impl Paired for Curves {
    const NAME: &str = "pedal_curves";
    fn number(&self) -> u64 {
        self.number
    }
    fn count(&mut self) {
        self.number += 1;
    }
}

/// The first line of the file that resets the PIN.
const RESET: &str = "RESET PEDAL PIN";

/// What tells this reset file from an older one. `None` without a file, and with one that
/// says something else.
pub fn reset_file(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let says = text.trim_start_matches('\u{feff}').lines().next()?;
    if !says.trim().eq_ignore_ascii_case(RESET) {
        return None;
    }
    let written = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let written = written.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let secs = written.map_or(0, |at| at.as_secs());
    Some(sum(format!("{secs} {text}").as_bytes()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_words_reset_and_each_file_is_another() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reset.txt");
        assert_eq!(reset_file(&path), None);
        std::fs::write(&path, "").unwrap();
        assert_eq!(reset_file(&path), None);
        std::fs::write(&path, "do not reset").unwrap();
        assert_eq!(reset_file(&path), None);
        // As the editor of Windows may write it.
        std::fs::write(&path, "\u{feff}reset pedal pin \r\n").unwrap();
        let first = reset_file(&path).unwrap();
        assert_eq!(reset_file(&path), Some(first.clone()));
        std::fs::write(&path, "RESET PEDAL PIN\nagain").unwrap();
        assert_ne!(reset_file(&path), Some(first));
    }
}
