//! The apps of Android that show the owner's Google account stay closed. Which ones, and
//! whether at all, is decided in [`carlink_core::google`].
//!
//! They get no tile and nothing here opens them. But Google Play has a tile, and with it
//! anybody can install Gmail, or tap "Enable" on one that is switched off, and "Open" right
//! after. So the root helper switches them off after each start of Android, whenever one is
//! in the list of apps, and as soon as one of them runs.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use carlink_core::ServiceError;
use carlink_core::google::GoogleAccount;
use carlink_core::shutdown::Shutdown;
use carlink_core::task::keep_running;

use super::heal::{PREPARE_TRIES, is_too_old, told};
use super::{PRIVATE_APP, Waydroid, valid_package};

/// How often it is looked whether one of them runs. That reads one small file for each
/// program on the Pi, and starts none.
const LOOK: Duration = Duration::from_secs(2);

/// Pause after a try, and after the second and the third one, when an app is still there:
/// Android needs a moment to end it, or it refuses. Each try is a call into Android as root,
/// on a Pi that draws the picture for the car as well.
const PAUSES: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(300),
];

/// What became of it since Android has started.
#[derive(Debug, Default)]
pub(super) struct Closing {
    /// The last answer was good.
    done: bool,
    /// The helper is too old for it.
    never: bool,
    /// How often the timer has tried.
    tries: u32,
    /// Tries one after the other that did not help, and until when nothing is tried again.
    vain: usize,
    next: Option<Instant>,
    /// The apps that were there at these tries. Another one is switched off at once.
    seen: Vec<String>,
}

impl Closing {
    fn is_due(&self, apps: &[String], now: Instant) -> bool {
        let waits = self.next.is_some_and(|next| now < next);
        !self.never && (!waits || apps.iter().any(|app| !self.seen.contains(app)))
    }

    fn was_in_vain(&mut self, apps: Vec<String>, now: Instant) {
        self.next = Some(now + PAUSES[self.vain.min(PAUSES.len() - 1)]);
        self.vain += 1;
        for app in apps {
            if !self.seen.contains(&app) {
                self.seen.push(app);
            }
        }
    }

    /// They are off, and none is there.
    fn has_helped(&mut self) {
        (self.vain, self.next) = (0, None);
        self.seen.clear();
    }
}

impl Waydroid {
    /// Whether the apps of the Google account are open. Private until this is called.
    pub fn set_google_account(&self, account: GoogleAccount) {
        let mut st = self.lock();
        st.google = account;
        st.private = Closing::default();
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
            let closing = &mut self.lock().private;
            if closing.done || closing.never || closing.tries >= PREPARE_TRIES {
                return;
            }
            closing.tries += 1;
        }
        if self.tell_private().await {
            self.lock().private.has_helped();
        }
    }

    /// `true` when Android did it.
    async fn tell_private(&self) -> bool {
        // The helper keeps a note of what it did: two at once could lose a part of it.
        let _one = self.closing.lock().await;
        let word = match self.google_account() {
            GoogleAccount::Private => "on",
            GoogleAccount::Shared => "off",
        };
        let answer = self.help(&["private-apps", word]).await;
        if matches!(&answer, Ok(out) if is_too_old(out)) {
            // The same until the installer has run and Android starts again.
            tracing::warn!("the helper is too old to close the apps of the Google account");
            let closing = &mut self.lock().private;
            (closing.done, closing.never) = (false, true);
            return false;
        }
        let done = told(&answer, "the apps of the Google account");
        let closing = &mut self.lock().private;
        closing.done = done;
        if done {
            closing.tries = 0;
        }
        done
    }

    /// The list of apps was read. It names only those that can be opened.
    pub(super) async fn look_for_private_apps(&self, packages: &[String]) {
        let account = self.google_account();
        let mut apps = packages.to_vec();
        apps.retain(|p| !account.may_open(p));
        if apps.is_empty() || !self.lock().private.is_due(&apps, Instant::now()) {
            return;
        }
        tracing::info!("an app of the Google account can be opened; it is switched off");
        let done = self.tell_private().await;
        let closing = &mut self.lock().private;
        if done {
            closing.has_helped();
        } else {
            closing.was_in_vain(apps, Instant::now());
        }
    }

    /// One of them runs, whoever opened it. `true` when Android was told to end it.
    async fn end_private_apps(&self, programs: &Path) -> bool {
        let account = self.google_account();
        if account == GoogleAccount::Shared || !self.recently_ready() {
            return false;
        }
        let programs = programs.to_owned();
        let look = move || running(&programs, |name| !account.may_open(name));
        let Ok(apps) = tokio::task::spawn_blocking(look).await else {
            return false;
        };
        {
            let closing = &mut self.lock().private;
            if apps.is_empty() {
                if closing.done {
                    closing.has_helped();
                }
                return false;
            }
            if !closing.is_due(&apps, Instant::now()) {
                return false;
            }
        }
        tracing::info!("an app of the Google account runs; it is switched off");
        self.tell_private().await;
        // Whether that helped, the next look shows.
        self.lock().private.was_in_vain(apps, Instant::now());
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
                android.end_private_apps(Path::new("/proc")).await;
                tokio::time::sleep(LOOK).await;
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

/// The programs with such a name that run. Those of the container are among those of the
/// Pi, and Android names each after its package, some with a colon and a part.
fn running(programs: &Path, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(programs) else {
        return Vec::new();
    };
    let name = |entry: std::fs::DirEntry| {
        let number = entry.file_name();
        if !number.as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            return None;
        }
        let line = std::fs::read(entry.path().join("cmdline")).ok()?;
        let end = line.iter().position(|b| matches!(b, 0 | b':'));
        let name = std::str::from_utf8(&line[..end.unwrap_or(line.len())]).ok()?;
        wanted(name).then(|| name.to_owned())
    };
    entries.flatten().filter_map(name).collect()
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

    #[test]
    fn the_pauses_grow_and_another_app_does_not_wait() {
        let mut closing = Closing::default();
        let names = |all: &[&str]| -> Vec<String> { all.iter().map(|&a| a.into()).collect() };
        let start = Instant::now();
        let mut now = start;
        for pause in [5, 30, 300, 300] {
            assert!(closing.is_due(&names(&[GMAIL]), now));
            closing.was_in_vain(names(&[GMAIL]), now);
            now += Duration::from_secs(pause - 1);
            assert!(!closing.is_due(&names(&[GMAIL]), now), "{pause}");
            assert!(closing.is_due(&names(&[GMAIL, DRIVE]), now));
            now += Duration::from_secs(1);
        }
        assert_eq!(now - start, Duration::from_secs(635));
        closing.was_in_vain(names(&[GMAIL]), now);
        closing.has_helped();
        assert!(closing.is_due(&names(&[GMAIL]), now));
        closing.never = true;
        assert!(!closing.is_due(&names(&[GMAIL, DRIVE]), now));
    }

    /// One app that cannot be switched off must not cost a call every few seconds.
    #[tokio::test]
    async fn an_app_that_stays_is_tried_less_and_less_often() {
        for listed in [false, true] {
            let f = Fakes::new();
            let programs = tempfile::tempdir().unwrap();
            let look = async || {
                // The programs here may take their time.
                f.android.mark_ready();
                if listed {
                    f.android.look_for_apps().await;
                } else {
                    f.android.end_private_apps(programs.path()).await;
                }
            };
            let there = |apps: &[&str]| {
                let mut all = vec![STORE];
                all.extend(apps);
                f.installed_now(&all);
                for (number, app) in apps.iter().enumerate() {
                    let dir = programs.path().join(number.to_string());
                    std::fs::create_dir_all(&dir).unwrap();
                    std::fs::write(dir.join("cmdline"), app).unwrap();
                }
            };
            let calls = || f.calls("private-apps").len();
            // That may be longer than the first pause.
            let pause = |on: bool| {
                let next = &mut f.android.lock().private.next;
                assert!(next.is_some());
                let left = Duration::from_secs(if on { 3_600 } else { 0 });
                *next = Some(Instant::now() + left);
            };
            f.android.ensure_ready().await.unwrap();
            f.flag("refuse");
            there(&[DRIVE]);
            for tries in 1..=4 {
                look().await;
                assert_eq!(calls(), tries, "{listed}");
                assert_eq!(f.android.lock().private.vain, tries);
                pause(true);
                look().await;
                look().await;
                assert_eq!(calls(), tries, "{listed}: not before the pause is over");
                pause(false);
            }
            // Another one does not wait for that.
            pause(true);
            there(&[DRIVE, GMAIL]);
            look().await;
            assert_eq!(calls(), 5, "{listed}");
            pause(true);
            look().await;
            assert_eq!(calls(), 5, "{listed}");
            // It worked in the end: the next time it is quick again.
            f.unflag("refuse");
            f.android.mark_ready();
            f.android.close_private_apps().await;
            assert_eq!(calls(), 6);
            look().await;
            assert_eq!(calls(), 7);
            assert!(f.android.lock().private.vain <= 1);
        }
    }

    /// A good answer, and the app runs all the same.
    #[tokio::test]
    async fn an_app_that_runs_on_after_a_good_answer_is_not_told_every_time() {
        let f = Fakes::new();
        let programs = tempfile::tempdir().unwrap();
        let dir = programs.path().join("80");
        std::fs::create_dir(&dir).unwrap();
        let run = |app: &str| std::fs::write(dir.join("cmdline"), app).unwrap();
        let look = async || {
            f.android.mark_ready();
            f.android.end_private_apps(programs.path()).await
        };
        f.android.ensure_ready().await.unwrap();
        run(GMAIL);
        assert!(look().await);
        let pause = |s| {
            let next = Instant::now() + Duration::from_secs(s);
            f.android.lock().private.next = Some(next);
        };
        pause(3_600);
        assert!(!look().await);
        pause(0);
        assert!(look().await);
        assert_eq!(f.android.lock().private.vain, 2);
        // It has gone. When somebody opens it again, it ends at once.
        run("com.waze");
        assert!(!look().await);
        run(GMAIL);
        assert!(look().await);
        assert_eq!(f.calls("private-apps").len(), 3);
    }

    #[tokio::test]
    async fn a_helper_that_is_too_old_is_asked_once_for_each_start() {
        let f = Fakes::new();
        let programs = tempfile::tempdir().unwrap();
        std::fs::create_dir(programs.path().join("80")).unwrap();
        std::fs::write(programs.path().join("80/cmdline"), GMAIL).unwrap();
        f.flag("old");
        f.installed_now(&[STORE, GMAIL]);
        for starts in 1..=2 {
            f.android.ensure_ready().await.unwrap();
            for _ in 0..3 {
                f.android.mark_ready();
                f.android.close_private_apps().await;
                f.android.look_for_apps().await;
                assert!(!f.android.end_private_apps(programs.path()).await);
            }
            assert_eq!(f.calls("private-apps").len(), starts);
            f.android.end_session().await;
        }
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
