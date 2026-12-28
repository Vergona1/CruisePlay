//! What of the pedal lock outlives a power cut: `<data_dir>/pedal_lock.json` and a second
//! copy beside it, both only for the daemon to read.
//!
//! Each write goes to both, one after the other, with a number that grows. The one with
//! the higher number counts, so a cut between the two loses nothing. They are not among
//! the files that the root helper keeps good copies of: an old copy that came back would
//! give wrong tries back.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use carlink_core::fsutil::{read_optional, write_atomic_private};
use carlink_core::{CoreError, PedalCurve};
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
    version: u32,
    /// Grows with each write.
    number: u64,
    pub pin: Option<PinHash>,
    /// Wrong tries in a row.
    pub wrong: u32,
    pub held: Option<Held>,
    pub curves: BTreeMap<u32, KeptCurve>,
    /// The PIN was reset with the card: the next unlocking needs none.
    pub reset: bool,
    /// The file on the card that did it, so that it counts once.
    pub reset_file: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Page {
    sum: String,
    /// The text that the sum is of.
    kept: String,
}

fn sum(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// `Ok(None)` without a file, `Err` for one that cannot be used.
fn read(path: &Path) -> Result<Option<Kept>, ()> {
    let Some(bytes) = read_optional(path).map_err(drop)? else {
        return Ok(None);
    };
    let page: Page = serde_json::from_slice(&bytes).map_err(drop)?;
    let kept: Kept = serde_json::from_str(&page.kept).map_err(drop)?;
    let whole = page.sum == sum(page.kept.as_bytes()) && kept.version == VERSION;
    whole.then_some(Some(kept)).ok_or(())
}

/// The two files.
#[derive(Debug, Clone)]
pub struct Files {
    first: PathBuf,
    second: PathBuf,
}

impl Files {
    pub fn new(folder: &Path) -> Self {
        Self {
            first: folder.join("pedal_lock.json"),
            second: folder.join("pedal_lock.copy.json"),
        }
    }

    /// What was written last. With both damaged it begins anew, which the log says: then
    /// only the word of the unit tells that it is locked.
    pub fn read(&self) -> Kept {
        let found = [read(&self.first), read(&self.second)];
        let damaged = found.iter().filter(|f| f.is_err()).count();
        let newest = found
            .into_iter()
            .filter_map(|f| f.ok().flatten())
            .max_by_key(|kept| kept.number);
        match (damaged, &newest) {
            (0, _) => {}
            (_, Some(_)) => tracing::warn!("one copy of the pedal lock is damaged"),
            (_, None) => tracing::error!("what was kept of the pedal lock is damaged"),
        }
        newest.unwrap_or_default()
    }

    /// Blocks until it is on the card. One of the two is enough.
    pub fn write(&self, kept: &mut Kept) -> Result<(), CoreError> {
        kept.version = VERSION;
        kept.number += 1;
        let text = serde_json::to_string(kept).map_err(|e| CoreError::Ipc(e.to_string()))?;
        let page = Page {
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
        let files = Files::new(dir.path());
        assert_eq!(files.read(), Kept::default());
        let mut kept = wrong(1);
        files.write(&mut kept).unwrap();
        let old = std::fs::read(&files.second).unwrap();
        kept.wrong = 2;
        files.write(&mut kept).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        // The second write never came.
        std::fs::write(&files.second, &old).unwrap();
        assert_eq!(files.read().wrong, 2);
        // The same with an old copy in the first place.
        files.write(&mut kept).unwrap();
        std::fs::write(&files.first, &old).unwrap();
        assert_eq!(files.read().wrong, 2);
        // The number goes on from the newest.
        let mut kept = files.read();
        kept.wrong = 3;
        files.write(&mut kept).unwrap();
        assert_eq!(files.read(), kept);
    }

    #[test]
    fn one_damaged_copy_is_no_loss_and_two_begin_anew() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::new(dir.path());
        let mut kept = wrong(4);
        files.write(&mut kept).unwrap();
        let text = std::fs::read_to_string(&files.first).unwrap();
        // It still reads, but somebody or something has changed it.
        let changed = text.replace("\\\"wrong\\\":4", "\\\"wrong\\\":0");
        assert_ne!(changed, text);
        std::fs::write(&files.first, changed).unwrap();
        assert_eq!(files.read().wrong, 4);
        std::fs::write(&files.second, vec![0; 200]).unwrap();
        assert_eq!(files.read(), Kept::default());
        // One that cannot be written does not stop the other.
        std::fs::remove_file(&files.first).unwrap();
        std::fs::create_dir(&files.first).unwrap();
        std::fs::write(files.first.join("x"), "x").unwrap();
        files.write(&mut kept).unwrap();
        assert_eq!(files.read().wrong, 4);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_daemon_can_read_them() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let files = Files::new(dir.path());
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
