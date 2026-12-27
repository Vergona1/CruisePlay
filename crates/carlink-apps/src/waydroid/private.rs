//! The apps of Android that show the owner's Google account stay closed. Which ones, and
//! whether at all, is decided in [`carlink_core::google`].
//!
//! They get no tile and nothing here opens them. But Google Play has a tile, and with it
//! anybody can install Gmail, or tap "Enable" on one that is switched off, and "Open" right
//! after. So the root helper switches them off after each start of Android, whenever one is
//! in the list of apps, and as soon as one of them runs.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use carlink_core::ServiceError;
use carlink_core::google::GoogleAccount;
use carlink_core::shutdown::Shutdown;
use carlink_core::task::keep_running;

use super::heal::{PREPARE_TRIES, told};
use super::{PRIVATE_APP, Waydroid, valid_package};

/// How often it is looked whether one of them runs. That reads one small file for each
/// program on the Pi, and starts none.
const LOOK: Duration = Duration::from_secs(2);

/// Pause after one was found: Android needs a moment to end it, or it refuses.
const AGAIN: Duration = Duration::from_secs(5);

impl Waydroid {
    /// Whether the apps of the Google account are open. Private until this is called.
    pub fn set_google_account(&self, account: GoogleAccount) {
        let mut st = self.lock();
        st.google = account;
        (st.private_told, st.private_tries) = (false, 0);
    }

    pub(super) fn google_account(&self) -> GoogleAccount {
        self.lock().google
    }

    /// Before anything of an app is opened, its page in Google Play too.
    pub(super) fn may_open(&self, package: &str) -> Result<(), ServiceError> {
        if !valid_package(package) {
            return Err(ServiceError::invalid("bad Android package name"));
        }
        if self.google_account().may_open(package) {
            return Ok(());
        }
        Err(ServiceError::denied(PRIVATE_APP))
    }

    /// Tells Android once for each of its starts; called on a timer, so no app and no start
    /// waits for it. With the account shared, what we have switched off comes back.
    pub async fn close_private_apps(&self) {
        if !self.recently_ready() {
            return;
        }
        {
            let mut st = self.lock();
            if st.private_told || st.private_tries >= PREPARE_TRIES {
                return;
            }
            st.private_tries += 1;
        }
        self.tell_private().await;
    }

    async fn tell_private(&self) {
        // The helper keeps a note of what it did: two at once could lose a part of it.
        let _one = self.closing.lock().await;
        let word = match self.google_account() {
            GoogleAccount::Private => "on",
            GoogleAccount::Shared => "off",
        };
        let answer = self.help(&["private-apps", word]).await;
        let done = told(&answer, "the apps of the Google account");
        self.lock().private_told = done;
    }

    /// The list of apps was read. It names only those that can be opened.
    pub(super) async fn look_for_private_apps(&self, packages: &[String]) {
        let account = self.google_account();
        if packages.iter().any(|p| !account.may_open(p)) {
            tracing::info!("an app of the Google account can be opened; it is switched off");
            self.tell_private().await;
        }
    }

    /// One of them runs, whoever opened it. `true` when it was switched off.
    async fn end_private_apps(&self, programs: &Path) -> bool {
        let account = self.google_account();
        if account == GoogleAccount::Shared || !self.recently_ready() {
            return false;
        }
        let programs = programs.to_owned();
        let look = move || runs_one(&programs, |name| !account.may_open(name));
        let runs = tokio::task::spawn_blocking(look).await;
        if !runs.unwrap_or(false) {
            return false;
        }
        tracing::info!("an app of the Google account runs; it is switched off");
        self.tell_private().await;
        true
    }
}

/// Watches for them until shutdown.
pub(crate) fn spawn(android: &Arc<Waydroid>, shutdown: &Shutdown) {
    let (android, stop) = (android.clone(), shutdown.clone());
    let work = move || {
        let (android, mut stop) = (android.clone(), stop.clone());
        let watch = async move {
            loop {
                let found = android.end_private_apps(Path::new("/proc")).await;
                tokio::time::sleep(if found { AGAIN } else { LOOK }).await;
            }
        };
        async move {
            tokio::select! {
                () = stop.wait() => {}
                () = watch => {}
            }
        }
    };
    tokio::spawn(keep_running("private apps", shutdown.clone(), work));
}

/// Whether a program with such a name runs. The programs of the container are among those
/// of the Pi, and Android names each after its package, some with a colon and a part.
fn runs_one(programs: &Path, wanted: impl Fn(&str) -> bool) -> bool {
    let Ok(entries) = std::fs::read_dir(programs) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        if !name.as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            return false;
        }
        let Ok(line) = std::fs::read(entry.path().join("cmdline")) else {
            return false;
        };
        let end = line.iter().position(|b| matches!(b, 0 | b':'));
        let name = std::str::from_utf8(&line[..end.unwrap_or(line.len())]);
        name.is_ok_and(&wanted)
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fakes;
    use super::*;

    const GMAIL: &str = "com.google.android.gm";
    const DRIVE: &str = "com.google.android.apps.docs";
    const STORE: &str = "com.android.vending";

    impl Fakes {
        fn installed_now(&self, packages: &[&str]) {
            let line = |p: &&str| format!("Name: Name of {p}\npackageName: {p}\n");
            let list: String = packages.iter().map(line).collect();
            std::fs::write(self.dir.path().join("apps"), list).unwrap();
        }
    }

    #[tokio::test]
    async fn they_go_off_once_for_each_start_and_hold_up_no_app() {
        let f = Fakes::new();
        f.android.close_private_apps().await;
        assert!(f.calls("").is_empty(), "Android does not run");
        f.android.launch("com.waze").await.unwrap();
        assert!(f.calls("private-apps").is_empty(), "the app waited for it");
        f.android.close_private_apps().await;
        f.android.close_private_apps().await;
        assert_eq!(f.calls("private-apps"), ["private-apps on"]);
        f.android.end_session().await;
        f.android.ensure_ready().await.unwrap();
        f.android.close_private_apps().await;
        assert_eq!(f.calls("private-apps").len(), 2);
    }

    #[tokio::test]
    async fn an_android_that_refuses_is_not_asked_for_ever() {
        let f = Fakes::new();
        f.android.ensure_ready().await.unwrap();
        f.flag("refuse");
        for _ in 0..PREPARE_TRIES + 2 {
            f.android.close_private_apps().await;
        }
        assert_eq!(f.calls("private-apps").len(), PREPARE_TRIES as usize);
    }

    #[tokio::test]
    async fn nothing_opens_them() {
        let f = Fakes::new();
        for app in [GMAIL, DRIVE, "com.android.chrome"] {
            for refused in [
                f.android.launch(app).await,
                f.android.launch_behind(app).await,
                f.android.open_store(app).await,
            ] {
                assert!(matches!(refused, Err(ServiceError::Denied(_))), "{app}");
            }
        }
        assert!(f.calls("").is_empty(), "Android was started for it");
        assert!(f.android.opening.borrow().is_none());
        // Others are not concerned.
        f.android.launch("org.example.zoo").await.unwrap();
        f.android.launch(STORE).await.unwrap();
    }

    #[tokio::test]
    async fn one_that_was_installed_gets_no_tile_and_goes_off() {
        let f = Fakes::new();
        f.android.ensure_ready().await.unwrap();
        f.installed_now(&[STORE, "org.example.zoo"]);
        f.android.look_for_apps().await;
        assert!(f.calls("private-apps").is_empty());
        // Tapping "Enable" in Google Play looks the same.
        for times in 1..=2 {
            f.installed_now(&[STORE, "org.example.zoo", GMAIL]);
            f.android.look_for_apps().await;
            assert_eq!(f.calls("private-apps on").len(), times);
            let tiles = f.android.tiles();
            let packages: Vec<&str> = tiles.iter().map(|(p, _)| p.as_str()).collect();
            assert_eq!(packages, [STORE, "org.example.zoo"]);
        }
    }

    /// The list that an older version has stored may name them.
    #[test]
    fn a_stored_tile_does_not_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("apps.json");
        let stored = format!(r#"[["{GMAIL}","Gmail"],["org.example.zoo","Zoo"]]"#);
        std::fs::write(&file, stored).unwrap();
        let f = Fakes::new();
        f.android.keep_tiles_in(file.clone());
        assert_eq!(f.android.tiles().len(), 1);
        f.android.set_google_account(GoogleAccount::Shared);
        f.android.keep_tiles_in(file);
        assert_eq!(f.android.tiles().len(), 2);
    }

    #[tokio::test]
    async fn one_that_runs_ends_at_once() {
        let f = Fakes::new();
        let programs = tempfile::tempdir().unwrap();
        let run = |number: &str, line: &str| {
            let dir = programs.path().join(number);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("cmdline"), line).unwrap();
        };
        let look = async || f.android.end_private_apps(programs.path()).await;
        run("1", "/sbin/init\0splash\0");
        run("2", "");
        run("70", "com.google.android.gms\0");
        // A name among the arguments is not the program.
        run("71", "sh\0com.google.android.gm\0");
        run("self", "com.google.android.gm\0");
        run("80", "com.google.android.gm:sync\0\0\0");
        assert!(!look().await, "Android does not run");
        f.android.ensure_ready().await.unwrap();
        assert!(look().await);
        assert_eq!(f.calls("private-apps"), ["private-apps on"]);
        run("80", "com.waze\0");
        assert!(!look().await);
        run("80", "com.google.android.gm\0");
        f.android.set_google_account(GoogleAccount::Shared);
        assert!(!look().await);
        assert_eq!(f.calls("private-apps").len(), 1);
    }

    #[tokio::test]
    async fn a_shared_account_opens_everything_again() {
        let f = Fakes::new();
        f.android.set_google_account(GoogleAccount::Shared);
        f.android.launch(GMAIL).await.unwrap();
        f.android.close_private_apps().await;
        f.installed_now(&[STORE, GMAIL]);
        f.android.look_for_apps().await;
        assert_eq!(f.calls("private-apps"), ["private-apps off"]);
        assert_eq!(f.android.tiles().len(), 2);
    }
}
