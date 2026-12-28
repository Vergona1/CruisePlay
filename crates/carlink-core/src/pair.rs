//! A small file that must not be lost, kept as two copies side by side.
//!
//! A write goes to both, one after the other, with a number that grows and a sum over the
//! text. The one with the higher number counts, so a power cut between the two loses
//! nothing, and a copy that was damaged is not used. When neither can be used the caller
//! is told so: that is not the same as an empty one.

use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::CoreError;
use crate::fsutil::{read_optional, remove, write_atomic_private};

const VERSION: u32 = 1;

/// What is kept in a pair of files.
pub trait Paired: Default + Serialize + DeserializeOwned {
    /// The name of the first file, without its ending.
    const NAME: &str;
    /// Grows with each write. It has to be a field that is kept.
    fn number(&self) -> u64;
    /// One more.
    fn count(&mut self);
    /// The content of a file from before there were two copies.
    fn from_older(_bytes: &[u8]) -> Option<Self> {
        None
    }
}

#[derive(Serialize, Deserialize)]
struct Page {
    version: u32,
    sum: String,
    /// The text that the sum is of.
    kept: String,
}

/// SHA-256 as text.
pub fn sum(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// `Ok(None)` without a file, `Err` for one that cannot be used.
fn read<T: Paired>(path: &Path) -> Result<Option<T>, ()> {
    let Some(bytes) = read_optional(path).map_err(drop)? else {
        return Ok(None);
    };
    let Ok(page) = serde_json::from_slice::<Page>(&bytes) else {
        return T::from_older(&bytes).map(Some).ok_or(());
    };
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
    /// `NAME.json` and `NAME.copy.json` in `folder`.
    pub fn new(folder: &Path) -> Self {
        Self::at(&folder.join(format!("{}.json", T::NAME)))
    }

    /// The first file, and `.copy.json` beside it.
    pub fn at(first: &Path) -> Self {
        Self {
            first: first.to_owned(),
            second: first.with_extension("copy.json"),
            of: PhantomData,
        }
    }

    /// Where the two are.
    pub fn paths(&self) -> [&Path; 2] {
        [&self.first, &self.second]
    }

    /// Nothing of it stays. `empty` goes on from the number that was written last: so after
    /// a power cut in the middle it reads as empty, and an older copy does not come back.
    pub fn clear(&self, empty: &mut T) -> Result<(), CoreError> {
        self.write(empty)?;
        remove(&self.second)?;
        remove(&self.first)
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(default)]
    struct Kept {
        number: u64,
        wrong: u32,
    }

    impl Paired for Kept {
        const NAME: &str = "made_up";
        fn number(&self) -> u64 {
            self.number
        }
        fn count(&mut self) {
            self.number += 1;
        }
        fn from_older(bytes: &[u8]) -> Option<Self> {
            serde_json::from_slice(bytes).ok()
        }
    }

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
    fn a_file_from_before_is_read_and_a_cleared_one_does_not_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.json");
        let files = Files::<Kept>::at(&path);
        std::fs::write(&path, r#"{"wrong":7}"#).unwrap();
        let (mut kept, lost) = files.read();
        assert_eq!((kept.wrong, lost), (7, false));
        files.write(&mut kept).unwrap();
        let old = std::fs::read(&files.second).unwrap();
        assert_eq!(files.paths()[1], dir.path().join("other.copy.json"));
        kept.wrong = 0;
        files.clear(&mut kept).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        // The power went before the second copy was reached.
        files.write(&mut kept).unwrap();
        std::fs::write(&files.second, old).unwrap();
        assert_eq!(files.read().0.wrong, 0);
    }
}
