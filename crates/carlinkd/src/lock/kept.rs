//! What of the pedal lock outlives a power cut, in `<data_dir>` and only for the daemon to
//! read:
//!
//! - `pedal_lock.json`: the hash of the PIN, the wrong tries and whether the pedal is locked;
//! - `pedal_curves.json`: the own curve of each unit. It is a file for itself because it is
//!   written only when a curve changes, and nothing else can bring that one back.
//!
//! Each has a second copy beside it. A write goes to both, one after the other, with a
//! number that grows. The one with the higher number counts, so a cut between the two loses
//! nothing. The root helper keeps good copies of the curves too, but not of the lock: an
//! old copy that came back would give wrong tries back.

use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use carlink_core::fsutil::{read_optional, write_atomic_private};
use carlink_core::{CoreError, PedalCurve};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::pin::PinHash;

const VERSION: u32 = 1;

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

/// What is kept in a pair of files.
pub trait Paired: Default + Serialize + DeserializeOwned {
    /// The name of the first file, without its ending.
    const NAME: &str;
    fn number(&self) -> u64;
    fn count(&mut self);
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

#[derive(Serialize, Deserialize)]
struct Page {
    version: u32,
    sum: String,
    /// The text that the sum is of.
    kept: String,
}

fn sum(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// `Ok(None)` without a file, `Err` for one that cannot be used.
fn read<T: Paired>(path: &Path) -> Result<Option<T>, ()> {
    let Some(bytes) = read_optional(path).map_err(drop)? else {
        return Ok(None);
    };
    let page: Page = serde_json::from_slice(&bytes).map_err(drop)?;
    let kept: T = serde_json::from_str(&page.kept).map_err(drop)?;
    let whole = page.sum == sum(page.kept.as_bytes()) && page.version == VERSION;
    whole.then_some(Some(kept)).ok_or(())
}

/// The two files of one kind.
#[derive(Debug)]
pub struct Files<T> {
    first: PathBuf,
    second: PathBuf,
    of: PhantomData<fn() -> T>,
}

impl<T> Clone for Files<T> {
    fn clone(&self) -> Self {
        Self {
            first: self.first.clone(),
            second: self.second.clone(),
            of: PhantomData,
        }
    }
}

impl<T: Paired> Files<T> {
    pub fn new(folder: &Path) -> Self {
        Self {
            first: folder.join(format!("{}.json", T::NAME)),
            second: folder.join(format!("{}.copy.json", T::NAME)),
            of: PhantomData,
        }
    }

    /// What was written last, and whether that is lost: then it begins anew, which the log
    /// says.
    pub fn read(&self) -> (T, bool) {
        let found = [read::<T>(&self.first), read::<T>(&self.second)];
        let damaged = found.iter().filter(|f| f.is_err()).count();
        let newest = found
            .into_iter()
            .filter_map(|f| f.ok().flatten())
            .max_by_key(|kept| kept.number());
        match (damaged, &newest) {
            (0, _) => {}
            (_, Some(_)) => tracing::warn!(file = T::NAME, "one copy is damaged"),
            (_, None) => tracing::error!(file = T::NAME, "both copies are damaged"),
        }
        let lost = damaged > 0 && newest.is_none();
        (newest.unwrap_or_default(), lost)
    }

    /// Blocks until it is on the card. One of the two is enough.
    pub fn write(&self, kept: &mut T) -> Result<(), CoreError> {
        kept.count();
        let text = serde_json::to_string(kept).map_err(|e| CoreError::Ipc(e.to_string()))?;
        let page = Page {
            version: VERSION,
            sum: sum(text.as_bytes()),
            kept: text,
        };
        let page = serde_json::to_vec(&page).map_err(|e| CoreError::Ipc(e.to_string()))?;
        let first = write_atomic_private(&self.first, &page);
        let second = write_atomic_private(&self.second, &page);
        first.or(second)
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

    fn wrong(n: u32) -> Kept {
        Kept {
            wrong: n,
            ..Kept::default()
        }
    }

    #[test]
    fn a_cut_between_the_two_copies_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::<Kept>::new(dir.path());
        assert_eq!(files.read().0, Kept::default());
        let mut kept = wrong(1);
        files.write(&mut kept).unwrap();
        let old = std::fs::read(&files.second).unwrap();
        kept.wrong = 2;
        files.write(&mut kept).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        // The second write never came.
        std::fs::write(&files.second, &old).unwrap();
        assert_eq!(files.read().0.wrong, 2);
        // The same with an old copy in the first place.
        files.write(&mut kept).unwrap();
        std::fs::write(&files.first, &old).unwrap();
        assert_eq!(files.read().0.wrong, 2);
        // The number goes on from the newest.
        let mut kept = files.read().0;
        kept.wrong = 3;
        files.write(&mut kept).unwrap();
        assert_eq!(files.read().0, kept);
    }

    #[test]
    fn one_damaged_copy_is_no_loss_and_two_begin_anew() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::<Kept>::new(dir.path());
        let mut kept = wrong(4);
        files.write(&mut kept).unwrap();
        let text = std::fs::read_to_string(&files.first).unwrap();
        // It still reads, but somebody or something has changed it.
        let changed = text.replace("\\\"wrong\\\":4", "\\\"wrong\\\":0");
        assert_ne!(changed, text);
        std::fs::write(&files.first, changed).unwrap();
        assert_eq!(files.read().0.wrong, 4);
        std::fs::write(&files.second, vec![0; 200]).unwrap();
        assert_eq!(files.read(), (Kept::default(), true));
        // One that cannot be written does not stop the other.
        std::fs::remove_file(&files.first).unwrap();
        std::fs::create_dir(&files.first).unwrap();
        std::fs::write(files.first.join("x"), "x").unwrap();
        files.write(&mut kept).unwrap();
        assert_eq!(files.read().0.wrong, 4);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_daemon_can_read_them() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let files = Files::<Kept>::new(dir.path());
        files.write(&mut wrong(1)).unwrap();
        for path in [&files.first, &files.second] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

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
