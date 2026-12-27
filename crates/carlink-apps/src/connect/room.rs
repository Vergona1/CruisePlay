//! Where the loaded songs lie, and how much room they get.
//!
//! They stay in memory: they are never written to the card, and they are gone after a start.

use std::path::{Path, PathBuf};

use librespot_playback::player::AheadLimits;

/// Its own directory, so that what a crash left behind is found again.
const NAME: &str = "cruiseplay-music";

/// Songs after the one that plays: as many as Spotify names.
const SONGS: usize = 50;
/// So many when they would lie on the card.
const SONGS_ON_CARD: usize = 2;

/// The directory for the songs, and whether it is in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Room {
    pub dir: PathBuf,
    pub in_memory: bool,
}

impl Room {
    /// Finds the room and empties it. A missing one costs only the hour ahead.
    pub fn find(runtime_dir: Option<&Path>) -> Self {
        let temp = std::env::temp_dir();
        if !cfg!(target_os = "linux") {
            return Self {
                dir: temp,
                in_memory: true,
            };
        }
        let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        // The one of the service first: nobody else sees it, and nobody clears it.
        let of_service = std::env::var_os("RUNTIME_DIRECTORY").map(PathBuf::from);
        let of_user = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let of_user = runtime_dir.map(Path::to_owned).or(of_user);
        let dirs = [of_service, of_user, Some(temp.clone())];
        for dir in dirs.into_iter().flatten() {
            if is_memory(&mounts, &dir)
                && let Ok(dir) = emptied(&dir.join(NAME))
            {
                return Self {
                    dir,
                    in_memory: true,
                };
            }
        }
        tracing::warn!("no directory in memory for the songs ahead: only a few are loaded");
        Self {
            dir: temp,
            in_memory: false,
        }
    }

    /// What the settings and the room allow.
    pub fn limits(&self, minutes: u32, max_mb: u32) -> AheadLimits {
        let tracks = match (minutes, self.in_memory) {
            // Only the next one, shortly before it is needed.
            (0, _) => 1,
            (_, true) => SONGS,
            (_, false) => SONGS_ON_CARD,
        };
        AheadLimits {
            minutes: minutes.max(1),
            tracks,
            bytes: u64::from(max_mb) << 20,
            memory: cfg!(target_os = "linux").then(|| Box::new(free_memory) as Box<_>),
        }
    }
}

/// A directory of our own with nothing in it.
fn emptied(dir: &Path) -> std::io::Result<PathBuf> {
    match std::fs::symlink_metadata(dir) {
        Ok(there) if there.is_dir() => std::fs::remove_dir_all(dir)?,
        Ok(_) => std::fs::remove_file(dir)?,
        Err(_) => {}
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut new = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
    // Fails when somebody else was faster.
    new.create(dir)?;
    Ok(dir.to_owned())
}

/// Whether this directory lies in memory, by the text of `/proc/self/mounts`.
fn is_memory(mounts: &str, dir: &Path) -> bool {
    // A path with a space has another spelling there, and none of ours has one.
    let dir = dir.to_string_lossy();
    let below = |at: &str| {
        let rest = dir.strip_prefix(at.trim_end_matches('/'));
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let mounted = mounts.lines().filter_map(|line| {
        let mut words = line.split(' ').skip(1);
        let (at, kind) = (words.next()?, words.next()?);
        below(at).then_some((at.len(), kind))
    });
    // The last one of the same place lies on top.
    let nearest = mounted.max_by_key(|(length, _)| *length);
    nearest.is_some_and(|(_, kind)| kind == "tmpfs")
}

/// The memory that programs can still get, bytes.
fn free_memory() -> Option<u64> {
    free_in(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

fn free_in(meminfo: &str) -> Option<u64> {
    let mut lines = meminfo.lines();
    let kb = lines.find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kb: u64 = kb.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_memory_counts_as_memory() {
        let mounts = "/dev/mmcblk0p2 / ext4 rw 0 0\n\
                      tmpfs /run tmpfs rw,size=800000k 0 0\n\
                      /dev/sda1 /run/disk ext4 rw 0 0\n\
                      tmpfs /tmp tmpfs rw 0 0\n\
                      /dev/sda2 /tmp ext4 rw 0 0\n";
        for (dir, wanted) in [
            ("/run/carlink", true),
            ("/run", true),
            ("/run/disk/x", false),
            ("/running", false),
            ("/var/tmp", false),
            ("/tmp", false),
        ] {
            assert_eq!(is_memory(mounts, Path::new(dir)), wanted, "{dir}");
        }
        assert!(!is_memory("", Path::new("/run")));
    }

    #[test]
    fn the_free_memory_is_read() {
        let text = "MemTotal: 8000000 kB\nMemFree: 1 kB\nMemAvailable:    2048 kB\n";
        assert_eq!(free_in(text), Some(2048 * 1024));
        assert_eq!(free_in("MemTotal: 8 kB\n"), None);
    }

    #[test]
    fn what_was_left_behind_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let songs = dir.path().join("songs");
        std::fs::create_dir(&songs).unwrap();
        std::fs::write(songs.join("old"), "x").unwrap();
        assert_eq!(emptied(&songs).unwrap(), songs);
        assert_eq!(std::fs::read_dir(&songs).unwrap().count(), 0);
        // Not what a link names.
        std::fs::remove_dir(&songs).unwrap();
        std::fs::write(&songs, "a file").unwrap();
        assert!(emptied(&songs).unwrap().is_dir());
    }

    #[test]
    fn the_card_and_a_setting_of_zero_get_few_songs() {
        let room = |in_memory| Room {
            dir: PathBuf::new(),
            in_memory,
        };
        assert_eq!(room(true).limits(60, 256).tracks, SONGS);
        assert_eq!(room(true).limits(60, 256).bytes, 256 << 20);
        assert_eq!(room(false).limits(60, 256).tracks, SONGS_ON_CARD);
        assert_eq!(room(true).limits(0, 256).tracks, 1);
    }
}
