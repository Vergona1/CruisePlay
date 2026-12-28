//! [`AppLauncher`]: brings an app to the front and tracks the screen owner.
//!
//! Shell screens (launcher, search, phone, now playing, ...) are drawn by
//! `carlink-shell`, so launching one only changes the foreground. Waze and
//! Google Maps are Android apps in Waydroid. YouTube is the kiosk browser, and
//! a sign-in page and the Starlink account get browser windows of their own.
//!
//! [`follow_foreground`] is the one place that raises windows: it listens to
//! [`CoreEvent::Foreground`], which the navigation and music services publish
//! as well when they bring their app to the front.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use carlink_core::apps::{AppId, AppInfo, TextField};
use carlink_core::config::Config;
use carlink_core::event::{CoreEvent, EventBus};
use carlink_core::nav::NavApp;
use carlink_core::services::{AppLauncher, VideoPlayer};
use carlink_core::shutdown::Shutdown;
use carlink_core::{ServiceError, ServiceResult, ToastLevel};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::first_paint::{Page, PageMarks, Pages};
use crate::navigation::NavigationService;
use crate::signin::SignInWindow;
use crate::starlink::AccountWindow;
use crate::waydroid::{AndroidHost, PRIVATE_APP, STORE_PACKAGE, valid_package};
use crate::windows::{RAISE_PAUSE, RAISE_TRIES, Window, WindowRaiser};
use crate::youtube::YouTubePlayer;

#[derive(Debug)]
struct State {
    foreground: AppId,
    running: HashSet<AppId>,
}

/// The launcher service.
#[derive(Debug)]
pub struct Launcher {
    cfg: Arc<Config>,
    waydroid: Arc<dyn AndroidHost>,
    youtube: Arc<YouTubePlayer>,
    sign_in: Arc<SignInWindow>,
    account: Arc<AccountWindow>,
    nav: Arc<NavigationService>,
    events: EventBus,
    state: Mutex<State>,
    /// The newest wish for the screen, and how many there were.
    wish: watch::Sender<(u64, AppId)>,
    /// Android apps that somebody waits for.
    opening: AtomicUsize,
    /// The page of the browser that opens, or has nothing to look at yet.
    pages: Pages,
}

/// Counts one of [`Launcher::is_opening`] while it lives.
struct Opening<'a>(&'a AtomicUsize);

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The driver wanted something else before an app had opened.
fn overtaken() -> ServiceError {
    ServiceError::denied("another app was chosen meanwhile")
}

impl Launcher {
    /// Creates the launcher with the home screen in front.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: Arc<Config>,
        waydroid: Arc<dyn AndroidHost>,
        youtube: Arc<YouTubePlayer>,
        sign_in: Arc<SignInWindow>,
        account: Arc<AccountWindow>,
        nav: Arc<NavigationService>,
        events: EventBus,
    ) -> Self {
        let pages = Pages::new(youtube.opens.clone());
        Self {
            cfg,
            waydroid,
            youtube,
            sign_in,
            account,
            nav,
            events,
            state: Mutex::new(State {
                foreground: AppId::Home,
                running: HashSet::new(),
            }),
            wish: watch::Sender::new((0, AppId::Home)),
            opening: AtomicUsize::new(0),
            pages,
        }
    }

    #[cfg(test)]
    pub(crate) fn nav(&self) -> &Arc<NavigationService> {
        &self.nav
    }

    /// Somebody wants this in front. The same again is no new wish. Returns its number.
    fn wish(&self, app: &AppId) -> u64 {
        let mut number = 0;
        self.wish.send_if_modified(|(count, last)| {
            let new = last != app;
            if new {
                *count += 1;
                last.clone_from(app);
            }
            number = *count;
            new
        });
        self.pages.opens.note_wish(app);
        number
    }

    /// How many wishes there were: it tells whether a newer one came.
    pub fn wishes(&self) -> u64 {
        self.wish.borrow().0
    }

    /// An Android app is on its way to the front.
    pub fn is_opening(&self) -> bool {
        self.opening.load(Ordering::SeqCst) > 0
    }

    /// The app from Android that is in front.
    pub fn android_in_front(&self) -> Option<AppId> {
        let front = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let front = front.foreground.clone();
        Self::package_of(&front).is_some().then_some(front)
    }

    /// An app with a window of its own is in front, not the shell.
    fn other_app_in_front(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        !state.foreground.is_shell_screen()
    }

    fn set_foreground(&self, app: AppId) {
        self.note_foreground(&app);
        self.events.publish(CoreEvent::Foreground(app));
    }

    /// The page of the browser that opens, and the one that is in front and has drawn
    /// nothing yet.
    pub(crate) fn page_marks(&self) -> PageMarks {
        self.pages.marks()
    }

    /// Brings an app to the front that has opened, unless there was a newer wish than
    /// `wish` meanwhile. Of a page of the browser it is told whether it is still empty.
    async fn show_page(&self, app: AppId, wish: u64) -> ServiceResult<()> {
        let page = match &app {
            AppId::YouTube => Some(Page::YouTube(self.youtube.clone())),
            AppId::Browser => Some(Page::SignIn(self.sign_in.clone())),
            AppId::StarlinkAccount => Some(Page::Account(self.account.clone())),
            _ => None,
        };
        if let Some(page) = page.filter(|_| self.wishes() == wish) {
            // That may take a moment, and Home may be tapped in it.
            let empty = self.pages.comes(&app, page).await;
            if let Some(number) = empty.filter(|_| self.wishes() != wish) {
                self.pages.forget(number);
            }
        }
        if self.wishes() != wish {
            return Err(overtaken());
        }
        self.set_foreground(app);
        Ok(())
    }

    /// Takes over what is in front, whoever put it there.
    fn note_foreground(&self, app: &AppId) {
        self.pages.note_front(app);
        self.nav.note_front(app);
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if s.foreground != *app || !s.running.contains(app) {
            s.foreground = app.clone();
            s.running.insert(app.clone());
        }
    }

    /// Starts an Android app, or opens its page in Google Play when it is not
    /// installed. Returns the package that is in front then.
    /// It waits for Android as long as nobody wants anything else.
    async fn launch_android(&self, app: &AppId, package: &str) -> ServiceResult<String> {
        self.opening.fetch_add(1, Ordering::SeqCst);
        let _mark = Opening(&self.opening);
        let mut newer = self.wish.subscribe();
        tokio::select! {
            biased;
            _ = newer.wait_for(|(_, last)| last != app) => Err(overtaken()),
            opened = self.open_android(package) => opened,
        }
    }

    async fn open_android(&self, package: &str) -> ServiceResult<String> {
        // Over a screen of ours the opening picture says it.
        if self.cfg.apps.waydroid.enabled
            && self.other_app_in_front()
            && !self.waydroid.is_ready().await
        {
            // A warning, because only those are shown over an app.
            let name = [NavApp::Waze, NavApp::GoogleMaps]
                .into_iter()
                .find(|app| app.package() == package)
                .map_or("The app", |app| app.display_name());
            let text = format!("{name} is getting ready. It opens by itself");
            self.events.toast(ToastLevel::Warning, text);
        }
        match self.waydroid.launch(package).await {
            Err(ServiceError::NotFound(why)) if package != STORE_PACKAGE => {
                self.waydroid.open_store(package).await?;
                let text = format!("{why}. Install it from Google Play");
                self.events.toast(ToastLevel::Info, text);
                Ok(STORE_PACKAGE.to_owned())
            }
            started => started.map(|()| package.to_owned()),
        }
    }

    /// An app that may be opened here at all. Android refuses the others too, but it may
    /// have to start for that.
    fn checked(&self, package: &str) -> ServiceResult<()> {
        if !valid_package(package) {
            return Err(ServiceError::invalid("bad Android package name"));
        }
        if self.cfg.apps.google_account.may_open(package) {
            return Ok(());
        }
        Err(ServiceError::denied(PRIVATE_APP))
    }

    fn package_of(app: &AppId) -> Option<String> {
        match app {
            AppId::Waze => Some(NavApp::Waze.package().to_string()),
            AppId::GoogleMaps => Some(NavApp::GoogleMaps.package().to_string()),
            AppId::Android(pkg) => Some(pkg.clone()),
            _ => None,
        }
    }
}

#[async_trait]
impl AppLauncher for Launcher {
    async fn launch(&self, app: AppId) -> ServiceResult<()> {
        let wish = self.wish(&app);
        // The browser takes seconds to start.
        let _told = matches!(app, AppId::YouTube | AppId::StarlinkAccount)
            .then(|| self.pages.opens.announce(&app));
        match &app {
            AppId::YouTube => self.youtube.open().await?,
            // Only `open_sign_in_page` opens it; this brings it back.
            AppId::Browser if !self.sign_in.is_open() => {
                return Err(ServiceError::invalid("no sign-in page is open"));
            }
            AppId::StarlinkAccount => self.account.show().await?,
            AppId::Android(pkg) => {
                self.checked(pkg)?;
                let front = self.launch_android(&app, pkg).await?;
                if front != *pkg {
                    self.set_foreground(AppId::Android(front));
                    return Ok(());
                }
            }
            AppId::Waze | AppId::GoogleMaps => {
                let pkg = Self::package_of(&app).unwrap_or_default();
                let front = self.launch_android(&app, &pkg).await?;
                if front != pkg {
                    self.set_foreground(AppId::Android(front));
                    return Ok(());
                }
            }
            _ => {}
        }
        self.show_page(app, wish).await
    }

    async fn close(&self, app: AppId) -> ServiceResult<()> {
        match &app {
            AppId::YouTube => VideoPlayer::close(self.youtube.as_ref()).await?,
            AppId::Waze | AppId::GoogleMaps | AppId::Android(_) => {
                if let Some(pkg) = Self::package_of(&app) {
                    self.waydroid.force_stop(&pkg).await?;
                }
                if let Some(nav_app) = app.nav_app() {
                    // Closing a navigation app ends its guidance.
                    self.nav.note_app_closed(nav_app);
                }
            }
            AppId::Browser => self.sign_in.close().await,
            AppId::StarlinkAccount => self.account.close().await,
            _ => {}
        }
        let was_foreground = {
            let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
            s.running.remove(&app);
            s.foreground == app
        };
        if was_foreground {
            self.go_home().await?;
        }
        Ok(())
    }

    async fn restart(&self, app: AppId) -> ServiceResult<()> {
        let Some(package) = Self::package_of(&app) else {
            return match app {
                AppId::YouTube => {
                    let wish = self.wish(&app);
                    let _told = self.pages.opens.announce(&app);
                    self.youtube.restart().await?;
                    self.show_page(app, wish).await
                }
                // The page of ours stays; what it opens starts anew.
                AppId::Starlink | AppId::StarlinkAccount => {
                    self.wish(&AppId::Starlink);
                    self.set_foreground(AppId::Starlink);
                    self.account.close().await;
                    Ok(())
                }
                _ => Err(ServiceError::not_supported(
                    "this app has nothing to restart",
                )),
            };
        };
        self.checked(&package)?;
        self.wish(&app);
        // Before it ends: with the app its route goes.
        let route = app.nav_app().and_then(|nav| self.nav.take_route(nav));
        tracing::info!(package, route = route.is_some(), "an app starts anew");
        let stopped = self.waydroid.force_stop(&package).await;
        // Also when it could not be stopped it comes to the front, with its route.
        match route {
            Some(route) => self.nav.bring_back(route).await?,
            None => self.launch(app).await?,
        }
        stopped
    }

    async fn restart_all(&self) -> ServiceResult<()> {
        if self.cfg.apps.waydroid.enabled {
            self.waydroid.restart()?;
        }
        if self.foreground().await? == AppId::StarlinkAccount {
            self.set_foreground(AppId::Starlink);
        }
        self.account.close().await;
        if self.foreground().await? == AppId::YouTube {
            return self.youtube.restart().await;
        }
        self.youtube.end().await;
        Ok(())
    }

    async fn open_sign_in_page(&self, url: &str) -> ServiceResult<()> {
        let wish = self.wish(&AppId::Browser);
        let _told = self.pages.opens.announce(&AppId::Browser);
        self.sign_in.show(url).await?;
        self.show_page(AppId::Browser, wish).await
    }

    async fn account_back(&self) -> ServiceResult<bool> {
        self.account.back().await
    }

    async fn sign_in_field(&self) -> ServiceResult<Option<TextField>> {
        match self.foreground().await? {
            AppId::StarlinkAccount => self.account.field().await,
            _ => self.sign_in.field().await,
        }
    }

    async fn type_into_sign_in(&self, text: &str) -> ServiceResult<()> {
        match self.foreground().await? {
            AppId::StarlinkAccount => self.account.type_text(text).await,
            _ => self.sign_in.type_text(text).await,
        }
    }

    async fn leave_sign_in_field(&self) -> ServiceResult<()> {
        match self.foreground().await? {
            AppId::StarlinkAccount => self.account.leave_field().await,
            _ => self.sign_in.leave_field().await,
        }
    }

    async fn set_zoom(&self, percent: u16) -> ServiceResult<()> {
        let percent = percent.clamp(50, 200);
        match self.foreground().await? {
            AppId::YouTube => self.youtube.set_zoom(percent).await,
            AppId::Browser => self.sign_in.set_zoom(percent).await,
            AppId::StarlinkAccount => self.account.set_zoom(percent).await,
            _ => self.waydroid.set_zoom(percent).await,
        }
    }

    async fn go_home(&self) -> ServiceResult<()> {
        self.wish(&AppId::Home);
        self.set_foreground(AppId::Home);
        Ok(())
    }

    async fn foreground(&self) -> ServiceResult<AppId> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .foreground
            .clone())
    }

    async fn list(&self) -> ServiceResult<Vec<AppInfo>> {
        let running = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .running
            .clone();
        let apps = &self.cfg.apps;
        let mut out = vec![
            entry(AppId::Home, "Home", true, &running),
            entry(AppId::Search, "Search", true, &running),
            entry(AppId::Waze, "Waze", apps.waydroid.enabled, &running),
            entry(
                AppId::GoogleMaps,
                "Google Maps",
                apps.waydroid.enabled,
                &running,
            ),
            entry(AppId::Spotify, "Spotify", apps.spotify.enabled, &running),
            entry(AppId::YouTube, "YouTube", apps.youtube.enabled, &running),
            entry(AppId::Phone, "Phone", self.cfg.phone.enabled, &running),
            entry(AppId::NowPlaying, "Now Playing", true, &running),
            entry(AppId::Assistant, "Assistant", true, &running),
            entry(AppId::Settings, "Settings", true, &running),
            entry(AppId::Starlink, "Starlink", apps.starlink.enabled, &running),
        ];
        let configured = &apps.waydroid.extra_apps;
        let mut installed = self.waydroid.tiles();
        installed.retain(|(pkg, _)| !configured.iter().any(|(p, _)| p == pkg));
        for (pkg, title) in configured.iter().chain(&installed) {
            if valid_package(pkg) && apps.google_account.may_open(pkg) {
                out.push(entry(
                    AppId::Android(pkg.clone()),
                    title,
                    apps.waydroid.enabled,
                    &running,
                ));
            }
        }
        Ok(out)
    }
}

/// Keeps the launcher's idea of the screen true and raises the window that
/// belongs in front, until shutdown. `events` must have been subscribed
/// before anything could publish. Noting and raising go on side by side: a
/// compositor that takes its time must not make the launcher act on an old
/// foreground, or show an app as running that was closed meanwhile.
pub async fn follow_foreground(
    launcher: Arc<Launcher>,
    raiser: Arc<dyn WindowRaiser>,
    events: Receiver<CoreEvent>,
    mut stop: Shutdown,
) {
    let (front, wanted) = watch::channel(Window::Shell);
    tokio::select! {
        _ = stop.wait() => {}
        _ = note_events(&launcher, events, front) => {}
        _ = keep_raised(raiser.as_ref(), wanted) => {}
    }
}

/// Takes over every published foreground and says which window it needs.
async fn note_events(
    launcher: &Launcher,
    mut events: Receiver<CoreEvent>,
    front: watch::Sender<Window>,
) {
    loop {
        match events.recv().await {
            Ok(CoreEvent::Foreground(app)) => {
                launcher.note_foreground(&app);
                front.send_replace(Window::of(&app));
            }
            Ok(_) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

/// Raises the newest wanted window. One that is only just opening is looked
/// for a few times; a newer one ends that search.
async fn keep_raised(raiser: &dyn WindowRaiser, mut wanted: watch::Receiver<Window>) {
    while wanted.changed().await.is_ok() {
        let mut window = wanted.borrow_and_update().clone();
        let mut left = RAISE_TRIES;
        while !raiser.raise(window.clone()).await {
            left -= 1;
            if left == 0 {
                break;
            }
            tokio::select! {
                biased;
                changed = wanted.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    window = wanted.borrow_and_update().clone();
                    left = RAISE_TRIES;
                }
                _ = tokio::time::sleep(RAISE_PAUSE) => {}
            }
        }
    }
}

fn entry(id: AppId, title: &str, available: bool, running: &HashSet<AppId>) -> AppInfo {
    AppInfo {
        running: running.contains(&id),
        id,
        title: title.to_string(),
        available,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn packages_of_android_apps() {
        assert_eq!(
            Launcher::package_of(&AppId::Waze).as_deref(),
            Some("com.waze")
        );
        assert_eq!(
            Launcher::package_of(&AppId::GoogleMaps).as_deref(),
            Some("com.google.android.apps.maps")
        );
        assert_eq!(Launcher::package_of(&AppId::Home), None);
    }

    pub(crate) fn launcher(dir: &std::path::Path, events: &EventBus) -> Arc<Launcher> {
        launcher_on(
            dir,
            events,
            Arc::new(crate::testkit::RecordingHost::ready()),
        )
    }

    pub(crate) fn launcher_on(
        dir: &std::path::Path,
        events: &EventBus,
        host: Arc<dyn AndroidHost>,
    ) -> Arc<Launcher> {
        launcher_with(crate::testkit::config_in(dir), events, host)
    }

    fn launcher_with(
        mut cfg: Config,
        events: &EventBus,
        host: Arc<dyn AndroidHost>,
    ) -> Arc<Launcher> {
        cfg.apps.youtube.chromium_command = "carlink-test-no-such-browser".into();
        let cfg = Arc::new(cfg);
        let nav = Arc::new(NavigationService::new(
            cfg.clone(),
            carlink_core::vehicle::VehicleBus::new(5_000),
            events.clone(),
            host.clone(),
            Arc::new(crate::geocode::GeocoderChain::new(Vec::new(), 3)),
            None,
        ));
        let env = crate::process::ChildEnv::inherit();
        let youtube = Arc::new(YouTubePlayer::new(
            cfg.apps.youtube.clone(),
            env.clone(),
            events.clone(),
        ));
        let sign_in = Arc::new(SignInWindow::new(
            cfg.apps.youtube.clone(),
            env.clone(),
            vec![crate::signin::SPOTIFY_ACCOUNTS_HOST.into()],
            Vec::new(),
        ));
        let account = Arc::new(AccountWindow::new(
            cfg.apps.starlink.clone(),
            cfg.apps.youtube.clone(),
            env,
            events.clone(),
        ));
        Arc::new(Launcher::new(
            cfg,
            host,
            youtube,
            sign_in,
            account,
            nav,
            events.clone(),
        ))
    }

    #[tokio::test]
    async fn the_browser_opens_only_for_a_sign_in_page() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let l = launcher(dir.path(), &events);
        assert!(matches!(
            l.launch(AppId::Browser).await,
            Err(ServiceError::InvalidArgument(_))
        ));
        assert!(matches!(
            l.open_sign_in_page("https://www.example.com/").await,
            Err(ServiceError::Denied(_))
        ));
        assert_eq!(l.foreground().await.unwrap(), AppId::Home);
        assert!(
            !l.list()
                .await
                .unwrap()
                .iter()
                .any(|a| a.id == AppId::Browser)
        );
    }

    /// Not from the screen, not by voice, not from the page on a phone: all of them come
    /// through here. Not even when the owner gave it a tile.
    #[tokio::test]
    async fn an_app_of_the_google_account_has_no_tile_and_does_not_open() {
        use carlink_core::google::GoogleAccount;
        let dir = tempfile::tempdir().unwrap();
        let gmail = AppId::Android("com.google.android.gm".into());
        for account in [GoogleAccount::Private, GoogleAccount::Shared] {
            let events = EventBus::new(16);
            let mut cfg = crate::testkit::config_in(dir.path());
            cfg.apps.google_account = account;
            cfg.apps.waydroid.extra_apps = vec![
                ("com.google.android.gm".into(), "Gmail".into()),
                ("org.example.zoo".into(), "Zoo".into()),
            ];
            let host = Arc::new(crate::testkit::RecordingHost::ready());
            let l = launcher_with(cfg, &events, host.clone());
            let open = account == GoogleAccount::Shared;
            let apps = l.list().await.unwrap();
            assert_eq!(apps.iter().any(|a| a.id == gmail), open);
            assert!(apps.iter().any(|a| a.title == "Zoo"));
            for result in [
                l.launch(gmail.clone()).await,
                l.restart(gmail.clone()).await,
            ] {
                match result {
                    Ok(()) => assert!(open),
                    Err(e) => assert_eq!((open, e), (false, ServiceError::denied(PRIVATE_APP))),
                }
            }
            assert_eq!(l.foreground().await.unwrap() == gmail, open);
            assert_eq!(host.steps().is_empty(), !open);
        }
    }

    /// The window of the browser is there before its page: the screen is told that.
    #[tokio::test]
    async fn an_empty_page_in_front_is_named_until_it_has_drawn() {
        use crate::first_paint::PAINTED_JS;
        use std::sync::atomic::AtomicBool;
        let painted = Arc::new(AtomicBool::new(false));
        let seen = painted.clone();
        let page = move |method: &str, params: &serde_json::Value| {
            let value = match params["expression"].as_str() {
                _ if method != "Runtime.evaluate" => return serde_json::json!({}),
                Some(PAINTED_JS) => seen.load(Ordering::SeqCst),
                _ => false,
            };
            serde_json::json!({"result": {"value": value}})
        };
        let browser = crate::testkit::FakeBrowser::start(Box::new(page)).await;
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(64);
        let mut cfg = crate::testkit::config_in(dir.path());
        cfg.apps.youtube.devtools_port = browser.port();
        let host = Arc::new(crate::testkit::RecordingHost::ready());
        let l = launcher_with(cfg, &events, host);
        let mut drawing = l.page_marks().drawing;
        l.launch(AppId::YouTube).await.unwrap();
        assert_eq!(l.foreground().await.unwrap(), AppId::YouTube);
        let named = |mark: &crate::first_paint::Mark| mark.as_ref().map(|(_, app)| app.clone());
        assert_eq!(named(&drawing.borrow_and_update()), Some(AppId::YouTube));
        painted.store(true, Ordering::SeqCst);
        let over = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            drawing.wait_for(Option::is_none),
        );
        assert!(over.await.is_ok());
        // The next time it is there at once.
        l.go_home().await.unwrap();
        l.launch(AppId::YouTube).await.unwrap();
        assert!(!drawing.has_changed().unwrap());
    }

    /// A player on a made-up browser, which does this at each question of the player.
    async fn with_browser(
        dir: &std::path::Path,
        at_each: impl Fn(&str) + Send + Sync + 'static,
    ) -> (Arc<Launcher>, crate::testkit::FakeBrowser) {
        let page = move |method: &str, params: &serde_json::Value| {
            at_each(params["expression"].as_str().unwrap_or_default());
            match method {
                "Runtime.evaluate" => serde_json::json!({"result": {"value": false}}),
                _ => serde_json::json!({}),
            }
        };
        let browser = crate::testkit::FakeBrowser::start(Box::new(page)).await;
        let mut cfg = crate::testkit::config_in(dir);
        cfg.apps.youtube.devtools_port = browser.port();
        let host = Arc::new(crate::testkit::RecordingHost::ready());
        (launcher_with(cfg, &EventBus::new(64), host), browser)
    }

    /// The start of the browser takes the longest: the car screen shows that it opens, also
    /// when nobody tapped it there.
    #[tokio::test]
    async fn a_page_is_announced_while_the_browser_opens_it() {
        use carlink_core::apps::VideoTarget;
        let dir = tempfile::tempdir().unwrap();
        let marks = Arc::new(std::sync::OnceLock::<PageMarks>::new());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (look, note) = (marks.clone(), seen.clone());
        let at_each = move |_: &str| {
            let mark = look.get().and_then(|m| m.opening.borrow().clone());
            note.lock().unwrap().push(mark.map(|(_, app)| app));
        };
        let (l, _browser) = with_browser(dir.path(), at_each).await;
        marks.set(l.page_marks()).unwrap();
        let took = || std::mem::take(&mut *seen.lock().unwrap());
        // The assistant starts a video, and brings it to the front after that.
        let id = "dQw4w9WgXcQ".into();
        let play = l.youtube.play(VideoTarget::Id { id });
        let _ = tokio::time::timeout(std::time::Duration::from_millis(500), play).await;
        let asked = took();
        assert!(!asked.is_empty() && asked.iter().all(|a| *a == Some(AppId::YouTube)));
        assert!(l.page_marks().opening.borrow().is_none(), "given up");
        l.launch(AppId::YouTube).await.unwrap();
        assert_eq!(took().first(), Some(&Some(AppId::YouTube)));
        assert!(l.page_marks().opening.borrow().is_none());

        // One that cannot start does not stay.
        let events = EventBus::new(16);
        let l = launcher(dir.path(), &events);
        let mut opening = l.page_marks().opening;
        assert!(l.launch(AppId::YouTube).await.is_err());
        assert!(opening.has_changed().unwrap());
        assert!(opening.borrow_and_update().is_none());
    }

    /// The last look at a page takes up to half a second. Home counts in it too.
    #[tokio::test]
    async fn home_during_the_last_look_at_a_page_keeps_it_away() {
        use crate::first_paint::PAINTED_JS;
        let dir = tempfile::tempdir().unwrap();
        let cell = Arc::new(std::sync::OnceLock::<Arc<Launcher>>::new());
        let launcher = cell.clone();
        let at_each = move |script: &str| {
            if let Some(l) = launcher.get().filter(|_| script == PAINTED_JS) {
                l.wish(&AppId::Home);
                l.set_foreground(AppId::Home);
            }
        };
        let (l, _browser) = with_browser(dir.path(), at_each).await;
        cell.set(l.clone()).unwrap();
        assert_eq!(l.launch(AppId::YouTube).await, Err(overtaken()));
        assert_eq!(l.foreground().await.unwrap(), AppId::Home);
        let marks = l.page_marks();
        assert!(marks.drawing.borrow().is_none() && marks.opening.borrow().is_none());
    }

    /// While Android starts, the newest wish is the one that is carried out.
    #[tokio::test]
    async fn a_newer_wish_or_home_ends_the_wait_for_android() {
        use crate::testkit::RecordingHost;
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(64);
        let host = Arc::new(RecordingHost::ready());
        host.hold_launches(true);
        let l = launcher_on(dir.path(), &events, host.clone());
        let start = |app: AppId| {
            let l = l.clone();
            tokio::spawn(async move { l.launch(app).await })
        };
        let waze = start(AppId::Waze);
        while l.wishes() < 1 {
            tokio::task::yield_now().await;
        }
        let maps = start(AppId::GoogleMaps);
        assert!(matches!(waze.await.unwrap(), Err(ServiceError::Denied(_))));
        // The same app again, from somewhere else, ends nothing.
        let again = start(AppId::GoogleMaps);
        host.hold_launches(false);
        maps.await.unwrap().unwrap();
        again.await.unwrap().unwrap();
        assert_eq!(l.foreground().await.unwrap(), AppId::GoogleMaps);
        host.hold_launches(true);
        let waze = start(AppId::Waze);
        while l.wishes() < 3 {
            tokio::task::yield_now().await;
        }
        l.go_home().await.unwrap();
        assert!(waze.await.unwrap().is_err());
        host.hold_launches(false);
        assert_eq!(l.foreground().await.unwrap(), AppId::Home);
    }

    #[tokio::test]
    async fn a_restarted_app_is_stopped_first_and_comes_to_the_front() {
        use crate::testkit::RecordingHost;
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(64);
        let host = Arc::new(RecordingHost::ready());
        let l = launcher_on(dir.path(), &events, host.clone());
        for app in [AppId::GoogleMaps, AppId::Android("org.example.app".into())] {
            l.restart(app.clone()).await.unwrap();
            assert_eq!(l.foreground().await.unwrap(), app);
        }
        let maps = "com.google.android.apps.maps";
        assert_eq!(
            host.steps(),
            [
                format!("stop {maps}"),
                format!("launch {maps}"),
                "stop org.example.app".into(),
                "launch org.example.app".into()
            ]
        );
        assert!(l.restart(AppId::Home).await.is_err());
        assert!(l.restart(AppId::Android("bad".into())).await.is_err());
        assert!(l.restart(AppId::Search).await.is_err());
        let mut seen = events.subscribe();
        l.restart_all().await.unwrap();
        assert_eq!(host.steps().last().unwrap(), "restart");
        // YouTube ends too, and nothing opens by itself.
        let ended = std::iter::from_fn(|| seen.try_recv().ok());
        let ended: Vec<_> = ended.collect();
        assert!(matches!(ended.as_slice(), [CoreEvent::Video(v)] if !v.playing));
    }

    #[tokio::test]
    async fn the_route_of_a_restarted_app_goes_on() {
        use crate::testkit::RecordingHost;
        use carlink_core::nav::{Destination, DestinationSource, GeoPoint, NavAction, NavRequest};
        use carlink_core::services::Navigator;
        for app in [NavApp::Waze, NavApp::GoogleMaps] {
            let dir = tempfile::tempdir().unwrap();
            let events = EventBus::new(64);
            let host = Arc::new(RecordingHost::ready());
            let l = launcher_on(dir.path(), &events, host.clone());
            let lake = Destination::from_coords(
                "Lake",
                GeoPoint::new(30.5, -97.5),
                DestinationSource::Screen,
            );
            let drive = NavRequest {
                destination: lake,
                app: Some(app),
                action: NavAction::Navigate,
                replace_active: false,
            };
            l.nav().navigate(drive).await.unwrap();
            let links = host.fired().len();
            // The other one has no part in it.
            let other = match app {
                NavApp::Waze => AppId::GoogleMaps,
                NavApp::GoogleMaps => AppId::Waze,
            };
            l.restart(other).await.unwrap();
            assert_eq!(host.fired().len(), links);
            assert!(l.nav().is_navigating());
            l.restart(AppId::from_nav_app(app)).await.unwrap();
            assert_eq!(host.fired().len(), links + 1, "{app:?}");
            assert_eq!(host.fired().last().unwrap().0, app);
            assert!(l.nav().is_navigating());
            let status = l.nav().status().await.unwrap();
            assert_eq!(status.destination.unwrap().label, "Lake");
        }
    }

    /// Finds a window only at the given try, and records every call.
    #[derive(Debug)]
    struct SlowWindows {
        found_at: usize,
        raised: Mutex<Vec<Window>>,
    }

    #[async_trait]
    impl WindowRaiser for SlowWindows {
        async fn raise(&self, window: Window) -> bool {
            let mut raised = self.raised.lock().unwrap();
            raised.push(window);
            raised.len() >= self.found_at
        }
    }

    /// A compositor that needs two seconds for every request.
    #[derive(Debug)]
    struct Sluggish;

    #[async_trait]
    impl WindowRaiser for Sluggish {
        async fn raise(&self, _: Window) -> bool {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            true
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_compositor_does_not_bring_a_closed_app_back() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let l = launcher(dir.path(), &events);
        let (_handle, stop) = carlink_core::ShutdownHandle::new();
        tokio::spawn(follow_foreground(
            l.clone(),
            Arc::new(Sluggish),
            events.subscribe(),
            stop,
        ));
        let pause = std::time::Duration::from_millis(100);
        events.publish(CoreEvent::Foreground(AppId::YouTube));
        tokio::time::sleep(pause).await;
        // While that window is being raised, Waze comes and goes.
        events.publish(CoreEvent::Foreground(AppId::Waze));
        tokio::time::sleep(pause).await;
        assert_eq!(l.foreground().await.unwrap(), AppId::Waze);
        l.close(AppId::Waze).await.unwrap();
        tokio::time::sleep(pause * 100).await;
        assert_eq!(l.foreground().await.unwrap(), AppId::Home);
        let apps = l.list().await.unwrap();
        assert!(!apps.iter().any(|a| a.id == AppId::Waze && a.running));
    }

    #[tokio::test(start_paused = true)]
    async fn windows_follow_the_foreground_of_every_service() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventBus::new(16);
        let l = launcher(dir.path(), &events);
        let windows = Arc::new(SlowWindows {
            found_at: 3,
            raised: Mutex::default(),
        });
        let (handle, stop) = carlink_core::ShutdownHandle::new();
        let task = tokio::spawn(follow_foreground(
            l.clone(),
            windows.clone(),
            events.subscribe(),
            stop,
        ));
        // Published by the navigation service, not by the launcher.
        events.publish(CoreEvent::Foreground(AppId::Waze));
        tokio::time::sleep(RAISE_PAUSE * 10).await;
        assert_eq!(l.foreground().await.unwrap(), AppId::Waze);
        assert_eq!(
            *windows.raised.lock().unwrap(),
            vec![Window::of(&AppId::Waze); 3]
        );
        let apps = l.list().await.unwrap();
        assert!(apps.iter().any(|a| a.id == AppId::Waze && a.running));
        // Closing it goes home, and the shell comes to the front.
        l.close(AppId::Waze).await.unwrap();
        tokio::time::sleep(RAISE_PAUSE).await;
        assert_eq!(l.foreground().await.unwrap(), AppId::Home);
        assert_eq!(windows.raised.lock().unwrap().last(), Some(&Window::Shell));
        handle.trigger();
        task.await.unwrap();
    }
}
