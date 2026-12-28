//! Keeps the rest of the daemon shut for people while the pedal is locked. The page on the
//! screen is only the picture of it: here each way in is closed for itself.
//!
//! [`Closed`] stands in front of every service that the screen, the voice, the web page,
//! the wheel and the restored last drive use. It refuses what begins something or tells
//! something, also when the wish came before and its answer would come now. It lets
//! through what only makes things quieter. The table of all ways is in ARCHITECTURE 3.11.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use carlink_apps::PairingManager;
use carlink_core::apps::{PickUp, RepeatMode};
use carlink_core::config::ShellLook;
use carlink_core::ipc::{PairingState, SettingsSnapshot};
use carlink_core::music::{
    Lyrics, MusicDevice, MusicSearches, MusicStatus, PageRequest, PlayOptions, SleepTimer,
    SoundSettings,
};
use carlink_core::nav::{
    Guidance, MapTurn, ReportKind, RouteOption, RoutePreferences, RouteProgress,
};
use carlink_core::{
    AppId, AppInfo, AppLauncher, AssistantUiState, Button, CallState, CallStatus, Contact,
    Destination, FuelQuery, GeoPoint, InputEvent, IntroStep, LinkStatus, MusicItem, MusicKind,
    MusicPage, MusicPlayer, MusicTarget, NavOutcome, NavRequest, NavStatus, Navigator, NowPlaying,
    PedalControl, PedalLevelWish, PedalLockCommand, PedalMode, PedalStatus, PhoneLists, Place,
    PlaceQuery, PlaceSuggestion, SeekTo, ServiceResult, ShellCommand, ShellEvent, Shut, Shutdown,
    Telephony, TextField, TouchPhase, VideoItem, VideoPlayer, VideoStatus, VideoTarget,
    VoiceTrigger,
};
use carlink_phone::BluetoothPairing;
use tokio::sync::{mpsc, watch};

use crate::hub::{Hub, Snapshot};

/// A service that is only there while nothing is locked.
pub struct Closed<T: ?Sized> {
    inner: Arc<T>,
    shut: Shut,
}

impl<T: ?Sized> Closed<T> {
    pub fn new(inner: Arc<T>, shut: Shut) -> Arc<Self> {
        Arc::new(Self { inner, shut })
    }
}

/// `inner.method(args)` while it is open.
macro_rules! open {
    ($self:ident.$method:ident($($arg:expr),*)) => {
        $self.shut.open_for($self.inner.$method($($arg),*)).await
    };
}

#[async_trait]
impl Navigator for Closed<dyn Navigator> {
    async fn navigate(&self, request: NavRequest) -> ServiceResult<NavOutcome> {
        open!(self.navigate(request))
    }
    async fn search_places(&self, query: PlaceQuery) -> ServiceResult<Vec<Place>> {
        open!(self.search_places(query))
    }
    async fn suggest(
        &self,
        text: &str,
        session: &str,
        near: Option<GeoPoint>,
    ) -> ServiceResult<Vec<PlaceSuggestion>> {
        open!(self.suggest(text, session, near))
    }
    async fn resolve_suggestion(
        &self,
        suggestion: &PlaceSuggestion,
        session: &str,
    ) -> ServiceResult<Place> {
        open!(self.resolve_suggestion(suggestion, session))
    }
    async fn find_fuel(&self, query: FuelQuery) -> ServiceResult<Vec<Place>> {
        open!(self.find_fuel(query))
    }
    async fn cancel(&self) -> ServiceResult<()> {
        open!(self.cancel())
    }
    async fn add_stop(&self, stop: Destination) -> ServiceResult<NavOutcome> {
        open!(self.add_stop(stop))
    }
    async fn remove_stops(&self) -> ServiceResult<()> {
        open!(self.remove_stops())
    }
    async fn route_options(&self) -> ServiceResult<Vec<RouteOption>> {
        open!(self.route_options())
    }
    async fn choose_route(&self, number: u8) -> ServiceResult<RouteOption> {
        open!(self.choose_route(number))
    }
    async fn set_route_preferences(&self, roads: RoutePreferences) -> ServiceResult<()> {
        open!(self.set_route_preferences(roads))
    }
    async fn turn_map_with_car(&self) -> ServiceResult<MapTurn> {
        open!(self.turn_map_with_car())
    }
    async fn report(&self, kind: ReportKind) -> ServiceResult<()> {
        open!(self.report(kind))
    }
    async fn progress(&self) -> ServiceResult<RouteProgress> {
        open!(self.progress())
    }
    async fn next_turn(&self) -> ServiceResult<RouteProgress> {
        open!(self.next_turn())
    }
    async fn status(&self) -> ServiceResult<NavStatus> {
        open!(self.status())
    }
    async fn usual_now(&self) -> ServiceResult<Vec<String>> {
        open!(self.usual_now())
    }
    async fn recents(&self, limit: usize) -> ServiceResult<Vec<Destination>> {
        open!(self.recents(limit))
    }
}

#[async_trait]
impl MusicPlayer for Closed<dyn MusicPlayer> {
    async fn search(
        &self,
        query: &str,
        kinds: &[MusicKind],
        limit: usize,
    ) -> ServiceResult<Vec<MusicItem>> {
        open!(self.search(query, kinds, limit))
    }
    async fn play(&self, target: MusicTarget) -> ServiceResult<MusicItem> {
        open!(self.play(target))
    }
    async fn play_with(
        &self,
        target: MusicTarget,
        options: PlayOptions,
    ) -> ServiceResult<MusicItem> {
        open!(self.play_with(target, options))
    }
    /// Always: it makes quieter.
    async fn pause(&self) -> ServiceResult<()> {
        self.inner.pause().await
    }
    async fn resume(&self) -> ServiceResult<()> {
        open!(self.resume())
    }
    fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }
    fn is_starting(&self) -> bool {
        self.inner.is_starting()
    }
    async fn pick_up(&self, music: PickUp) -> ServiceResult<()> {
        open!(self.pick_up(music))
    }
    async fn restart(&self) -> ServiceResult<Option<PickUp>> {
        open!(self.restart())
    }
    async fn is_online(&self) -> bool {
        self.inner.is_online().await
    }
    async fn next(&self) -> ServiceResult<()> {
        open!(self.next())
    }
    async fn previous(&self) -> ServiceResult<()> {
        open!(self.previous())
    }
    async fn seek(&self, to: SeekTo) -> ServiceResult<()> {
        open!(self.seek(to))
    }
    async fn queue(&self, target: MusicTarget) -> ServiceResult<MusicItem> {
        open!(self.queue(target))
    }
    async fn skip_to(&self, uri: &str, uid: Option<&str>) -> ServiceResult<()> {
        open!(self.skip_to(uri, uid))
    }
    async fn remove_queued(&self, uid: &str) -> ServiceResult<()> {
        open!(self.remove_queued(uid))
    }
    async fn move_queued(&self, uid: &str, before: Option<&str>) -> ServiceResult<()> {
        open!(self.move_queued(uid, before))
    }
    async fn clear_queue(&self) -> ServiceResult<()> {
        open!(self.clear_queue())
    }
    async fn set_volume(&self, percent: u8) -> ServiceResult<()> {
        open!(self.set_volume(percent))
    }
    async fn now_playing(&self) -> ServiceResult<Option<NowPlaying>> {
        open!(self.now_playing())
    }
    async fn set_liked(&self, liked: bool) -> ServiceResult<()> {
        open!(self.set_liked(liked))
    }
    async fn set_saved(&self, uri: &str, on: bool) -> ServiceResult<()> {
        open!(self.set_saved(uri, on))
    }
    async fn add_to_playlist(&self, playlist: &str, uri: &str) -> ServiceResult<String> {
        open!(self.add_to_playlist(playlist, uri))
    }
    async fn remove_from_playlist(
        &self,
        playlist: &str,
        uri: &str,
        uid: Option<&str>,
    ) -> ServiceResult<String> {
        open!(self.remove_from_playlist(playlist, uri, uid))
    }
    async fn set_shuffle(&self, on: bool) -> ServiceResult<()> {
        open!(self.set_shuffle(on))
    }
    async fn set_repeat(&self, mode: RepeatMode) -> ServiceResult<()> {
        open!(self.set_repeat(mode))
    }
    async fn browse(&self, uri: &str) -> ServiceResult<MusicPage> {
        open!(self.browse(uri))
    }
    async fn page(&self, request: &PageRequest) -> ServiceResult<MusicPage> {
        open!(self.page(request))
    }
    async fn lyrics(&self, uri: &str) -> ServiceResult<Lyrics> {
        open!(self.lyrics(uri))
    }
    async fn devices(&self) -> ServiceResult<Vec<MusicDevice>> {
        open!(self.devices())
    }
    async fn play_on(&self, device: &str) -> ServiceResult<()> {
        open!(self.play_on(device))
    }
    async fn take_over(&self) -> ServiceResult<()> {
        open!(self.take_over())
    }
    async fn set_sleep(&self, timer: Option<SleepTimer>) -> ServiceResult<()> {
        open!(self.set_sleep(timer))
    }
    async fn set_speed(&self, percent: u16) -> ServiceResult<()> {
        open!(self.set_speed(percent))
    }
    fn set_sound(&self, sound: SoundSettings) {
        self.inner.set_sound(sound);
    }
    fn music_status(&self) -> MusicStatus {
        self.inner.music_status()
    }
    fn searches(&self) -> MusicSearches {
        self.inner.searches()
    }
    async fn note_search(&self, query: &str) {
        self.inner.note_search(query).await;
    }
    async fn forget_search(&self, query: Option<&str>) -> ServiceResult<()> {
        open!(self.forget_search(query))
    }
    async fn radio(&self, uri: &str) -> ServiceResult<()> {
        open!(self.radio(uri))
    }
    async fn picture(&self, url: &str) -> ServiceResult<Vec<u8>> {
        open!(self.picture(url))
    }
}

#[async_trait]
impl VideoPlayer for Closed<dyn VideoPlayer> {
    async fn search(&self, query: &str, limit: usize) -> ServiceResult<Vec<VideoItem>> {
        open!(self.search(query, limit))
    }
    async fn play(&self, target: VideoTarget) -> ServiceResult<VideoItem> {
        open!(self.play(target))
    }
    /// Always: it makes quieter.
    async fn pause(&self) -> ServiceResult<()> {
        self.inner.pause().await
    }
    async fn resume(&self) -> ServiceResult<()> {
        open!(self.resume())
    }
    async fn set_muted(&self, muted: bool) -> ServiceResult<()> {
        open!(self.set_muted(muted))
    }
    async fn set_volume(&self, percent: u8) -> ServiceResult<()> {
        open!(self.set_volume(percent))
    }
    async fn seek(&self, to: SeekTo) -> ServiceResult<()> {
        open!(self.seek(to))
    }
    async fn next(&self) -> ServiceResult<()> {
        open!(self.next())
    }
    async fn previous(&self) -> ServiceResult<()> {
        open!(self.previous())
    }
    async fn back(&self) -> ServiceResult<bool> {
        open!(self.back())
    }
    async fn type_text(&self, text: &str) -> ServiceResult<()> {
        open!(self.type_text(text))
    }
    async fn leave_field(&self) -> ServiceResult<()> {
        open!(self.leave_field())
    }
    async fn set_fullscreen(&self, fullscreen: bool) -> ServiceResult<()> {
        open!(self.set_fullscreen(fullscreen))
    }
    fn set_shorts_autoplay(&self, on: bool) {
        self.inner.set_shorts_autoplay(on);
    }
    async fn close(&self) -> ServiceResult<()> {
        self.inner.close().await
    }
    /// For the hub, which has to see that it plays. What the hub knows does not go to the
    /// screen now; the voice and MCP are shut before they come here.
    async fn status(&self) -> ServiceResult<VideoStatus> {
        self.inner.status().await
    }
}

#[async_trait]
impl AppLauncher for Closed<dyn AppLauncher> {
    async fn launch(&self, app: AppId) -> ServiceResult<()> {
        open!(self.launch(app))
    }
    async fn open_sign_in_page(&self, url: &str) -> ServiceResult<()> {
        open!(self.open_sign_in_page(url))
    }
    async fn account_back(&self) -> ServiceResult<bool> {
        open!(self.account_back())
    }
    async fn sign_in_field(&self) -> ServiceResult<Option<TextField>> {
        open!(self.sign_in_field())
    }
    async fn type_into_sign_in(&self, text: &str) -> ServiceResult<()> {
        open!(self.type_into_sign_in(text))
    }
    async fn leave_sign_in_field(&self) -> ServiceResult<()> {
        open!(self.leave_sign_in_field())
    }
    async fn close(&self, app: AppId) -> ServiceResult<()> {
        self.inner.close(app).await
    }
    async fn restart(&self, app: AppId) -> ServiceResult<()> {
        open!(self.restart(app))
    }
    async fn restart_all(&self) -> ServiceResult<()> {
        open!(self.restart_all())
    }
    async fn set_zoom(&self, percent: u16) -> ServiceResult<()> {
        open!(self.set_zoom(percent))
    }
    /// Always: the lock page is there.
    async fn go_home(&self) -> ServiceResult<()> {
        self.inner.go_home().await
    }
    async fn foreground(&self) -> ServiceResult<AppId> {
        self.inner.foreground().await
    }
    async fn list(&self) -> ServiceResult<Vec<AppInfo>> {
        self.inner.list().await
    }
}

impl Closed<dyn Telephony> {
    /// A call that runs can be ended: that gives nobody anything. One that rings is left
    /// to the phone.
    fn may_end(&self) -> ServiceResult<()> {
        if !self.shut.is_shut() {
            return Ok(());
        }
        let status = self.inner.watch_calls().borrow().status;
        if status.is_in_call() && status != CallStatus::Incoming {
            return Ok(());
        }
        self.shut.check()
    }
}

#[async_trait]
impl Telephony for Closed<dyn Telephony> {
    async fn dial(&self, number: &str) -> ServiceResult<()> {
        open!(self.dial(number))
    }
    async fn dial_from(&self, phone: u64, number: &str) -> ServiceResult<()> {
        open!(self.dial_from(phone, number))
    }
    async fn answer(&self) -> ServiceResult<()> {
        open!(self.answer())
    }
    async fn hang_up(&self) -> ServiceResult<()> {
        self.may_end()?;
        self.inner.hang_up().await
    }
    async fn reject_waiting(&self) -> ServiceResult<()> {
        open!(self.reject_waiting())
    }
    async fn swap_calls(&self) -> ServiceResult<()> {
        open!(self.swap_calls())
    }
    async fn hang_up_all(&self) -> ServiceResult<()> {
        self.may_end()?;
        self.inner.hang_up_all().await
    }
    async fn send_dtmf(&self, digits: &str) -> ServiceResult<()> {
        open!(self.send_dtmf(digits))
    }
    async fn set_audio_in_car(&self, in_car: bool) -> ServiceResult<()> {
        open!(self.set_audio_in_car(in_car))
    }
    async fn set_muted(&self, muted: bool) -> ServiceResult<()> {
        open!(self.set_muted(muted))
    }
    async fn call_state(&self) -> ServiceResult<CallState> {
        open!(self.call_state())
    }
    /// For the tasks that pass the sound of a call on; see [`VideoPlayer::status`] above.
    fn watch_calls(&self) -> watch::Receiver<CallState> {
        self.inner.watch_calls()
    }
    async fn find_contacts(&self, query: &str, limit: usize) -> ServiceResult<Vec<Contact>> {
        open!(self.find_contacts(query, limit))
    }
    async fn all_contacts(&self) -> ServiceResult<Vec<Contact>> {
        open!(self.all_contacts())
    }
    fn phone_lists(&self) -> Arc<PhoneLists> {
        self.inner.phone_lists()
    }
    async fn read_lists(&self) -> ServiceResult<()> {
        open!(self.read_lists())
    }
}

#[async_trait]
impl PedalControl for Closed<dyn PedalControl> {
    /// Its modes and the names in it belong to the owner.
    fn status(&self) -> PedalStatus {
        if self.shut.is_shut() {
            return PedalStatus::default();
        }
        self.inner.status()
    }
    async fn change(
        &self,
        mode: Option<PedalMode>,
        level: Option<PedalLevelWish>,
    ) -> ServiceResult<PedalStatus> {
        open!(self.change(mode, level))
    }
}

/// Whether the daemon hears this command of the screen while it is shut.
pub fn hears(command: &ShellCommand) -> bool {
    use ShellCommand as C;
    match command {
        C::Hello { .. }
        | C::Ping
        | C::PedalLock(
            PedalLockCommand::Disarm { .. }
            | PedalLockCommand::StopTrying
            | PedalLockCommand::OpenAlone,
        ) => true,
        // What the shell draws itself; the page is over it.
        C::ScreenChanged { app } => *app == AppId::Home,
        _ => false,
    }
}

/// What the screen may get instead of `event` while it is shut: nothing personal, for
/// whoever stands in front of it.
pub fn shown(event: &ShellEvent) -> Option<ShellEvent> {
    use ShellEvent as E;
    match event {
        E::Hello { .. }
        | E::Pong
        | E::PedalLock(_)
        | E::Display { .. }
        | E::NightMode { .. }
        | E::Gates { .. }
        | E::Foreground { app: AppId::Home } => Some(event.clone()),
        E::Link(link) => Some(E::Link(LinkStatus {
            detail: None,
            ..link.clone()
        })),
        // It greets by name.
        E::Intro(_) => Some(E::Intro(IntroStep::Off)),
        E::Settings(settings) => Some(E::Settings(SettingsSnapshot {
            look: ShellLook {
                greet_name: Default::default(),
                home: Default::default(),
                ..settings.look.clone()
            },
            version: settings.version.clone(),
            ..SettingsSnapshot::default()
        })),
        E::CommandFailed { command, .. } if command == crate::ipc::PEDAL_LOCK => {
            Some(event.clone())
        }
        _ => None,
    }
}

/// The whole state for a screen while it is shut. The page comes first. What the screen
/// has from before is taken away, so that nothing of it can lie over the page.
pub fn state(replay: &[ShellEvent]) -> Vec<ShellEvent> {
    let page = |e: &&ShellEvent| matches!(e, ShellEvent::PedalLock(_));
    let rest = |e: &&ShellEvent| !matches!(e, ShellEvent::PedalLock(_) | ShellEvent::Intro(_));
    let blank = [
        ShellEvent::Intro(IntroStep::Off),
        ShellEvent::Foreground { app: AppId::Home },
        ShellEvent::NowPlaying { now: None },
        ShellEvent::Video(VideoStatus::default()),
        ShellEvent::SignInField { field: None },
        ShellEvent::Nav(NavStatus::default()),
        ShellEvent::Turns { guidance: None },
        ShellEvent::PlaceCard { card: None },
        ShellEvent::Recents { items: Vec::new() },
        ShellEvent::Call(CallState::default()),
        ShellEvent::PhoneLists(PhoneLists::default()),
        ShellEvent::Pedal(PedalStatus::default()),
        ShellEvent::Assistant(AssistantUiState::default()),
        ShellEvent::Pairing(PairingState::default()),
        ShellEvent::Wifi(Default::default()),
    ];
    let page = replay.iter().filter(page).cloned();
    let rest = replay.iter().filter(rest).filter_map(shown);
    page.chain(blank).chain(rest).collect()
}

/// Whether a finger or a button of the truck counts while it is shut. The page is one of
/// our own screens: over a window of another app no finger gets through.
fn passes(event: &InputEvent, ours_in_front: bool) -> bool {
    match event {
        InputEvent::Touch(touch) => {
            // One that goes up is always let go, or the app below would feel it for ever.
            let up = |phase| matches!(phase, TouchPhase::Up | TouchPhase::Cancel);
            ours_in_front || touch.contacts.iter().all(|c| up(c.phase))
        }
        // The red button; the phone looks whether there is a call to end.
        InputEvent::Button(edge) => !edge.pressed || edge.button == Button::PhoneEnd,
        InputEvent::Voice { trigger } => ends(trigger),
        InputEvent::Knob(_) => false,
    }
}

/// Stands between the car and the touch layer.
pub async fn fingers(
    shut: Shut,
    hub: Arc<Hub>,
    mut from: mpsc::Receiver<InputEvent>,
    to: mpsc::Sender<InputEvent>,
    mut stop: Shutdown,
) {
    loop {
        let event = tokio::select! {
            () = stop.wait() => return,
            event = from.recv() => event,
        };
        let Some(event) = event else { return };
        if shut.is_shut() && !passes(&event, hub.read(|s| s.front().is_shell_screen())) {
            continue;
        }
        if to.send(event).await.is_err() {
            return;
        }
    }
}

/// Whether a press of the voice button only ends something.
pub fn ends(trigger: &VoiceTrigger) -> bool {
    matches!(trigger, VoiceTrigger::Cancel)
}

/// The next turn for the car's own displays, without one while it is shut.
pub fn turns(
    shut: Shut,
    mut from: watch::Receiver<Option<Guidance>>,
    mut stop: Shutdown,
) -> watch::Receiver<Option<Guidance>> {
    let (to, out) = watch::channel(None);
    tokio::spawn(async move {
        loop {
            let is_shut = shut.is_shut();
            let now = from.borrow_and_update().clone().filter(|_| !is_shut);
            to.send_replace(now);
            tokio::select! {
                () = stop.wait() => return,
                () = shut.until(!is_shut) => {}
                changed = from.changed() => if changed.is_err() { return },
            }
        }
    });
    out
}

/// What [`keep`] makes quiet.
pub struct Quiet {
    pub shut: Shut,
    pub hub: Arc<Hub>,
    pub music: Arc<dyn MusicPlayer>,
    pub video: Arc<dyn VideoPlayer>,
    pub launcher: Arc<dyn AppLauncher>,
    pub pairing: PairingManager,
    pub bluetooth: BluetoothPairing,
}

/// How often it is looked whether something came to the front or plays again. Another
/// device of the account can start music here.
const LOOK: Duration = Duration::from_secs(1);

fn plays_here(state: &Snapshot) -> bool {
    // The phone may play for its owner at home: it is only not heard here.
    let phone = state.phone.is_some();
    !phone && (state.now.as_ref()).is_some_and(|n| n.playing && !n.out_of_reach)
}

async fn quiet(what: &str, work: impl Future<Output = ServiceResult<()>>) {
    // One that hangs is asked again.
    if let Ok(Err(e)) = tokio::time::timeout(Duration::from_secs(5), work).await {
        tracing::debug!(what, kind = e.kind(), "not done while it is shut");
    }
}

/// Ends what goes on when it is shut, and again when something begins anyway. Nothing of
/// it comes back by itself when it is open again.
pub async fn keep(q: Quiet, mut stop: Shutdown) {
    let work = async {
        loop {
            q.shut.until(true).await;
            // Nobody may join in the minutes that a code is open.
            q.pairing.cancel_pairing().await;
            tokio::join!(
                quiet("home", q.launcher.go_home()),
                quiet("music", q.music.pause()),
                quiet("video", q.video.pause()),
                quiet("pairing", q.bluetooth.cancel_pairing()),
            );
            while q.shut.is_shut() {
                tokio::select! {
                    () = q.shut.until(false) => break,
                    () = tokio::time::sleep(LOOK) => {}
                }
                let (away, music, video) = q.hub.read(|s| {
                    let video = s.video.open && s.video.playing;
                    (s.front() != AppId::Home, plays_here(s), video)
                });
                if away {
                    quiet("home", q.launcher.go_home()).await;
                }
                if music {
                    quiet("music", q.music.pause()).await;
                }
                if video {
                    quiet("video", q.video.pause()).await;
                }
            }
        }
    };
    tokio::select! {
        () = stop.wait() => {}
        () = work => {}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use carlink_core::{ButtonEvent, PedalLockStatus, PedalPin, TouchEvent};

    fn button(button: Button, pressed: bool) -> InputEvent {
        InputEvent::Button(ButtonEvent {
            button,
            pressed,
            time_ms: 0,
        })
    }

    #[test]
    fn only_unlocking_is_heard() {
        let pin = PedalPin::new("4711");
        let lock = ShellCommand::PedalLock;
        assert!(hears(&ShellCommand::Ping));
        assert!(hears(&lock(PedalLockCommand::Disarm { pin: None })));
        assert!(hears(&lock(PedalLockCommand::StopTrying)));
        assert!(hears(&lock(PedalLockCommand::OpenAlone)));
        for no in [
            lock(PedalLockCommand::BeginArm),
            lock(PedalLockCommand::RestoreCurve),
            lock(PedalLockCommand::Arm { pin }),
            ShellCommand::GoHome,
            ShellCommand::GetSettings,
            ShellCommand::GetRecents,
            ShellCommand::Assistant { start: true },
            ShellCommand::Pedal(carlink_core::PedalCommand::Seek),
            ShellCommand::Launch { app: AppId::Waze },
            ShellCommand::ScreenChanged { app: AppId::Phone },
            ShellCommand::Call(carlink_core::ipc::CallCommand::Answer),
        ] {
            assert!(!hears(&no), "{no:?}");
        }
    }

    #[test]
    fn the_screen_gets_the_page_first_and_nothing_personal() {
        let hub = Hub::new(20);
        // Made up.
        hub.show(ShellEvent::Call(CallState {
            status: CallStatus::Active,
            name: Some("Example Person".into()),
            ..CallState::default()
        }));
        let pedal = PedalStatus {
            trouble: Some("Example trouble".into()),
            ..PedalStatus::default()
        };
        hub.show(ShellEvent::Pedal(pedal.clone()));
        assert!(shown(&ShellEvent::Pedal(pedal)).is_none());
        hub.show(ShellEvent::Foreground { app: AppId::Waze });
        hub.show(ShellEvent::Intro(IntroStep::Wait { greet: true }));
        hub.show(ShellEvent::PedalLock(PedalLockStatus {
            shut: true,
            ..PedalLockStatus::default()
        }));
        let state = state(&hub.attach().0);
        assert!(matches!(&state[0], ShellEvent::PedalLock(s) if s.shut));
        let text = format!("{state:?}");
        assert!(!text.contains("Example") && !text.contains("Waze"));
        assert!(!text.contains("greet: true"));
        // What the screen has of the pedal is taken away.
        let blank =
            |e: &&ShellEvent| matches!(e, ShellEvent::Pedal(p) if *p == PedalStatus::default());
        assert_eq!(state.iter().filter(blank).count(), 1);
    }

    #[test]
    fn fingers_reach_the_page_and_no_app_below_it() {
        let touch = |phase| InputEvent::Touch(TouchEvent::single(0, 1, 1, phase, 0));
        assert!(passes(&touch(TouchPhase::Down), true));
        assert!(!passes(&touch(TouchPhase::Down), false));
        assert!(passes(&touch(TouchPhase::Up), false));
        for key in [
            Button::Play,
            Button::Next,
            Button::PhoneAccept,
            Button::Home,
            Button::Back,
        ] {
            assert!(!passes(&button(key, true), true), "{key:?}");
            assert!(passes(&button(key, false), true));
        }
        assert!(passes(&button(Button::PhoneEnd, true), true));
        let voice = |trigger| InputEvent::Voice { trigger };
        assert!(!passes(&voice(VoiceTrigger::Activate), true));
        assert!(!passes(&voice(VoiceTrigger::Prewarm), true));
        assert!(passes(&voice(VoiceTrigger::Cancel), true));
    }

    #[tokio::test]
    async fn the_car_shows_no_turn_while_it_is_shut() {
        let (switch, shut) = Shut::new(false);
        let (turn, from) = watch::channel(Some(Guidance::default()));
        let (_stop, shutdown) = carlink_core::ShutdownHandle::new();
        let mut out = turns(shut, from, shutdown);
        out.wait_for(Option::is_some).await.unwrap();
        switch.send_replace(true);
        out.wait_for(Option::is_none).await.unwrap();
        turn.send_replace(Some(Guidance::default()));
        tokio::task::yield_now().await;
        assert!(out.borrow().is_none());
        switch.send_replace(false);
        out.wait_for(Option::is_some).await.unwrap();
    }
}
