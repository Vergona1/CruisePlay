//! Decides when the start intro plays. The shell draws it (`carlink-shell/src/ui/intro.rs`).
//!
//! It plays when the car comes to a Pi that has shown it nothing in this boot, or
//! nothing for [`CAR_AWAY`]. Not after a short drop, not when the picture changes its
//! size, and not over a call, the assistant, a card or an app.
//!
//! Nothing waits for any of this: the connection and the first picture go their way,
//! and without a word from here the shell starts with the home screen.
//!
//! Two small files remember what a stopped daemon cannot. `<runtime_dir>/intro` says
//! that the car had a picture in this boot, so that a daemon that starts anew does not
//! play it again. `<data_dir>/intro` lies there for the first seconds after an intro
//! ([`KEEP_UNTIL`]). One that is still there at the next boot means that the power went
//! then: that one start is without the intro, however many attempts it takes.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use carlink_core::fsutil::{self, write_atomic};
use carlink_core::{
    AssistantPhase, CoreEvent, EventBus, IntroStep, LinkPhase, ShellEvent, Shutdown,
};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Instant, sleep_until};

use crate::hub::{Hub, Snapshot};
use crate::resume::CAR_AWAY;
use crate::settings::Settings;

/// Without a picture this long after the stream began the car shows its own screen.
const NO_PICTURE: Duration = Duration::from_secs(3);
/// When the file of an intro that runs is written, and when it goes: the start of the
/// picture has nothing to do with the card, and a drive that is only short is no bad start.
const KEEP_AFTER: Duration = Duration::from_secs(3);
const KEEP_UNTIL: Duration = Duration::from_secs(15);

/// What the rules know. No clock and no file: both come from outside.
#[derive(Debug)]
struct Rules {
    /// The car had a picture in this boot.
    shown: bool,
    /// The power went shortly after the last intro. Counts until the first picture: an
    /// attempt that failed was no start.
    broke_off: bool,
    /// Since when the car has no picture; `None` while it has one.
    away: Option<Instant>,
    /// This connection was decided about.
    decided: bool,
    stage: Stage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Off,
    /// Until then, once the stream runs.
    Waits(Option<Instant>),
    Runs(Instant),
}

/// What is around when the car comes.
#[derive(Debug, Clone, Copy)]
struct Around {
    on: bool,
    greet: bool,
    /// Nothing is in front that is more important.
    quiet: bool,
}

impl Rules {
    fn new(shown: bool, broke_off: bool, now: Instant) -> Self {
        Self {
            shown,
            broke_off,
            away: Some(now),
            decided: false,
            stage: Stage::Off,
        }
    }

    /// Takes an event and says what the shell has to hear.
    fn on(&mut self, event: &CoreEvent, around: Around, now: Instant) -> Option<IntroStep> {
        match event {
            CoreEvent::Link(link) => self.link(link.phase, around, now),
            CoreEvent::PictureStarted => {
                let first = !std::mem::replace(&mut self.shown, true);
                self.broke_off = false;
                if self.away.take().is_some() && first {
                    tracing::debug!("the first picture of this boot");
                }
                if matches!(self.stage, Stage::Waits(_)) {
                    self.stage = Stage::Runs(now);
                    return Some(IntroStep::Run { since_ms: 0 });
                }
                None
            }
            // The car shows its camera, or somebody wants something.
            CoreEvent::ScreenOwned(false)
            | CoreEvent::Button(_)
            | CoreEvent::Knob(_)
            | CoreEvent::Voice(_) => self.stop(now),
            CoreEvent::Call(call) if call.status.is_in_call() => self.stop(now),
            _ => None,
        }
    }

    fn link(&mut self, phase: LinkPhase, around: Around, now: Instant) -> Option<IntroStep> {
        match phase {
            LinkPhase::Idle
            | LinkPhase::GadgetPresented
            | LinkPhase::GadgetConfigured
            | LinkPhase::RoleSwitching
            | LinkPhase::Backoff => {
                self.away.get_or_insert(now);
                self.decided = false;
                return self.stop(now);
            }
            _ => {}
        }
        let mut step = None;
        if !std::mem::replace(&mut self.decided, true) {
            let away = self.away.is_some_and(|at| now - at >= CAR_AWAY);
            if around.on && around.quiet && !self.broke_off && (!self.shown || away) {
                self.stage = Stage::Waits(None);
                let greet = around.greet;
                step = Some(IntroStep::Wait { greet });
            }
        }
        if phase == LinkPhase::Streaming && self.stage == Stage::Waits(None) {
            self.stage = Stage::Waits(Some(now + NO_PICTURE));
        }
        step
    }

    fn stop(&mut self, now: Instant) -> Option<IntroStep> {
        let stage = std::mem::replace(&mut self.stage, Stage::Off);
        match stage {
            Stage::Waits(_) => Some(IntroStep::Off),
            Stage::Runs(since) if now - since < KEEP_AFTER => Some(IntroStep::Off),
            _ => None,
        }
    }

    /// When the wait for a picture is over.
    fn until(&self) -> Option<Instant> {
        match self.stage {
            Stage::Waits(until) => until,
            _ => None,
        }
    }
}

/// Nothing that is in front would be covered, such as the page of the pedal lock.
fn is_quiet(now: &Snapshot) -> bool {
    !now.pedal_lock.shut
        && now.front().is_shell_screen()
        && !now.call.status.is_in_call()
        && matches!(
            now.assistant.phase,
            AssistantPhase::Idle | AssistantPhase::Error
        )
        && now.card().is_none()
}

/// See the module documentation.
pub struct Intro {
    hub: Arc<Hub>,
    events: EventBus,
    settings: Arc<Settings>,
    /// The car had a picture in this boot.
    shown: PathBuf,
    /// The first seconds after an intro are not over.
    runs: PathBuf,
    /// From before anything was published; the first run takes it.
    first: Mutex<Option<Receiver<CoreEvent>>>,
}

impl Intro {
    pub fn new(hub: Arc<Hub>, events: &EventBus, settings: Arc<Settings>) -> Arc<Self> {
        let general = &settings.current().general;
        Arc::new(Self {
            hub,
            shown: general.runtime_dir.join("intro"),
            runs: general.data_dir.join("intro"),
            first: Mutex::new(Some(events.subscribe())),
            events: events.clone(),
            settings,
        })
    }

    /// Follows the car until shutdown.
    pub async fn run(self: Arc<Self>, mut stop: Shutdown) {
        let kept = {
            let mut first = self.first.lock().unwrap_or_else(PoisonError::into_inner);
            first.take()
        };
        let mut news = kept.unwrap_or_else(|| self.events.subscribe());
        let (shown, runs) = (self.shown.clone(), self.runs.clone());
        // What cannot be read counts as not there: the intro plays.
        let (shown, broke_off) = tokio::task::spawn_blocking(move || {
            let broke_off = runs.exists();
            if broke_off {
                let _ = fsutil::remove(&runs);
            }
            (shown.exists(), broke_off)
        })
        .await
        .unwrap_or_default();
        let mut rules = Rules::new(shown, broke_off, Instant::now());
        // When the file is written and when it goes.
        let (mut keep, mut drop) = (None, None);
        let mut streams: Option<Instant> = None;
        loop {
            let event = tokio::select! {
                () = stop.wait() => break,
                event = news.recv() => event,
                () = until(rules.until()) => {
                    tracing::info!("no picture went to the car: no intro");
                    let step = rules.stop(Instant::now());
                    self.tell(step);
                    continue;
                }
                () = until(keep) => {
                    keep = None;
                    self.write(self.runs.clone());
                    continue;
                }
                () = until(drop) => {
                    drop = None;
                    self.remove().await;
                    continue;
                }
            };
            let now = Instant::now();
            let event = match event {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => {
                    // What it waits for may be among what was lost.
                    let step = rules.stop(now);
                    self.tell(step);
                    continue;
                }
                Err(RecvError::Closed) => break,
            };
            let shown = rules.shown;
            let step = rules.on(&event, self.around(), now);
            self.tell(step);
            match &event {
                CoreEvent::Link(link) if link.phase == LinkPhase::Streaming => streams = Some(now),
                CoreEvent::PictureStarted => {
                    let after = streams.take().map(|at| (now - at).as_millis() as u64);
                    let intro = matches!(step, Some(IntroStep::Run { .. }));
                    tracing::info!(after_stream_ms = after, intro, "first picture to the car");
                    if !shown {
                        self.write(self.shown.clone());
                    }
                }
                _ => {}
            }
            if matches!(step, Some(IntroStep::Run { .. })) {
                (keep, drop) = (Some(now + KEEP_AFTER), Some(now + KEEP_UNTIL));
            }
        }
        // A regular stop: the power did not go.
        if drop.is_some() && keep.is_none() {
            self.remove().await;
        }
    }

    fn around(&self) -> Around {
        let cfg = self.settings.current();
        Around {
            on: cfg.shell.intro,
            greet: !cfg.shell.greet_name.is_empty() && !cfg.shell.reduce_motion,
            quiet: self.hub.read(is_quiet),
        }
    }

    fn tell(&self, step: Option<IntroStep>) {
        if let Some(step) = step {
            self.hub.show(ShellEvent::Intro(step));
        }
    }

    /// Writes one of the marks beside everything else.
    fn write(&self, path: PathBuf) {
        tokio::task::spawn_blocking(move || {
            if let Err(e) = write_atomic(&path, b"1\n") {
                tracing::debug!(error = %e, "the mark of the intro was not written");
            }
        });
    }

    async fn remove(&self) {
        let path = self.runs.clone();
        let _ = tokio::task::spawn_blocking(move || fsutil::remove(&path)).await;
    }
}

async fn until(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use carlink_core::{
        AppId, AssistantUiState, CallState, CallStatus, Config, Destination, DestinationSource,
        LinkStatus, ShutdownHandle, VoiceTrigger,
    };
    use tokio::time::sleep;

    fn link(phase: LinkPhase) -> CoreEvent {
        CoreEvent::Link(LinkStatus {
            phase,
            ..LinkStatus::default()
        })
    }

    struct Bench {
        dir: tempfile::TempDir,
        hub: Arc<Hub>,
        events: EventBus,
        settings: Arc<Settings>,
        stop: Option<ShutdownHandle>,
        task: Option<tokio::task::JoinHandle<()>>,
    }

    impl Bench {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut cfg = Config::default();
            cfg.general.data_dir = dir.path().join("data");
            cfg.general.runtime_dir = dir.path().join("run");
            Self {
                hub: Hub::new(20),
                events: EventBus::default(),
                settings: Arc::new(Settings::new(Arc::new(cfg), Default::default())),
                dir,
                stop: None,
                task: None,
            }
        }

        /// Another start of the daemon; also of the Pi with `boot`.
        async fn start(&mut self, boot: bool) {
            // The power goes: nothing gets to clean up.
            if let Some(task) = self.task.take() {
                task.abort();
                let _ = task.await;
            }
            if boot {
                let _ = std::fs::remove_dir_all(self.dir.path().join("run"));
            }
            self.hub = Hub::new(20);
            self.events = EventBus::default();
            let intro = Intro::new(self.hub.clone(), &self.events, self.settings.clone());
            let (stop, shutdown) = ShutdownHandle::new();
            self.stop = Some(stop);
            self.task = Some(tokio::spawn(intro.run(shutdown)));
            settle().await;
        }

        async fn publish(&self, event: CoreEvent) {
            self.hub.on_core(event.clone());
            self.events.publish(event);
            settle().await;
        }

        /// The car comes and gets a picture: whether the intro plays.
        async fn connect(&self) -> bool {
            self.publish(link(LinkPhase::HostAttached)).await;
            self.publish(link(LinkPhase::Streaming)).await;
            sleep(Duration::from_millis(200)).await;
            self.publish(CoreEvent::PictureStarted).await;
            self.runs()
        }

        fn runs(&self) -> bool {
            self.hub
                .read(|s| s.intro.is_some_and(|intro| intro.since.is_some()))
        }

        fn waits(&self) -> bool {
            self.hub
                .read(|s| s.intro.is_some_and(|intro| intro.since.is_none()))
        }

        fn kept(&self) -> bool {
            self.dir.path().join("data/intro").exists()
        }

        async fn part(&self) {
            self.publish(link(LinkPhase::Backoff)).await;
        }
    }

    /// Lets the task and its file work through what was published.
    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(1));
        }
        sleep(Duration::from_millis(5)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_plays_at_a_fresh_connection_and_not_after_a_short_drop() {
        let mut bench = Bench::new();
        bench.start(true).await;
        assert!(bench.connect().await, "a fresh start");
        // Another size of the picture is no new session, and tells nothing.
        bench.part().await;
        sleep(Duration::from_secs(5)).await;
        assert!(!bench.connect().await, "a short drop");
        bench.part().await;
        sleep(CAR_AWAY).await;
        assert!(bench.connect().await, "the car was away");
        // The daemon starts anew, the Pi does not.
        sleep(KEEP_UNTIL).await;
        settle().await;
        bench.start(false).await;
        assert!(!bench.connect().await, "a new daemon");
        bench.part().await;
        bench.start(true).await;
        assert!(bench.connect().await, "the next drive");
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_that_broke_off_leaves_it_out_once() {
        let mut bench = Bench::new();
        bench.start(true).await;
        assert!(bench.connect().await);
        assert!(!bench.kept(), "the start of the picture writes nothing");
        sleep(KEEP_AFTER).await;
        settle().await;
        assert!(bench.kept());
        bench.start(true).await;
        assert!(
            !bench.connect().await,
            "the power went in the first seconds"
        );
        assert!(!bench.kept());
        bench.start(true).await;
        assert!(bench.connect().await, "only once");
        sleep(KEEP_UNTIL).await;
        settle().await;
        assert!(!bench.kept(), "it went well");
        bench.start(true).await;
        assert!(bench.connect().await);
        sleep(KEEP_AFTER).await;
        settle().await;
        // A regular stop.
        bench.stop.take().unwrap().trigger();
        bench.task.take().unwrap().await.unwrap();
        assert!(!bench.kept());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_attempt_does_not_bring_the_intro_back_after_a_power_cut() {
        let mut bench = Bench::new();
        bench.start(true).await;
        assert!(bench.connect().await);
        sleep(KEEP_AFTER).await;
        settle().await;
        bench.start(true).await;
        bench.publish(link(LinkPhase::HostAttached)).await;
        bench.publish(link(LinkPhase::Connecting)).await;
        bench.part().await;
        assert!(!bench.connect().await, "the start after the cut");
        bench.part().await;
        sleep(CAR_AWAY).await;
        assert!(bench.connect().await, "only that start");
    }

    #[tokio::test(start_paused = true)]
    async fn it_does_not_play_over_anything() {
        let call = CoreEvent::Call(CallState {
            status: CallStatus::Incoming,
            ..CallState::default()
        });
        let speaks = CoreEvent::Assistant(Arc::new(AssistantUiState {
            phase: AssistantPhase::Listening,
            ..AssistantUiState::default()
        }));
        let to = Destination::from_query("Camp", DestinationSource::Shortcut);
        for before in [
            call.clone(),
            speaks,
            CoreEvent::Foreground(AppId::Waze),
            CoreEvent::DestinationArrived(Arc::new(to)),
        ] {
            let mut bench = Bench::new();
            bench.start(true).await;
            bench.publish(before.clone()).await;
            assert!(!bench.connect().await, "{before:?}");
        }
        // What comes later ends it, while it waits and while it runs.
        for after in [
            call,
            CoreEvent::Voice(VoiceTrigger::Activate),
            CoreEvent::ScreenOwned(false),
            link(LinkPhase::Backoff),
        ] {
            let mut bench = Bench::new();
            bench.start(true).await;
            assert!(bench.connect().await);
            bench.publish(after.clone()).await;
            assert!(!bench.runs(), "{after:?}");

            bench.start(true).await;
            bench.publish(link(LinkPhase::HostAttached)).await;
            assert!(bench.waits());
            bench.publish(after.clone()).await;
            assert!(!bench.waits(), "{after:?}");
        }
        // One of our own pages leaves it alone: the shell then plays the short form.
        let mut bench = Bench::new();
        bench.start(true).await;
        bench.publish(CoreEvent::Foreground(AppId::Settings)).await;
        assert!(bench.connect().await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_car_that_keeps_its_screen_gets_no_intro() {
        let mut bench = Bench::new();
        bench.start(true).await;
        bench.publish(link(LinkPhase::HostAttached)).await;
        bench.publish(link(LinkPhase::Streaming)).await;
        assert!(bench.waits());
        sleep(NO_PICTURE).await;
        settle().await;
        assert!(!bench.waits());
        bench.publish(CoreEvent::PictureStarted).await;
        assert!(!bench.runs(), "the camera was there for longer");
    }

    #[tokio::test(start_paused = true)]
    async fn the_switch_and_the_name_count_at_once() {
        let mut bench = Bench::new();
        let set = |key: &'static str, value: serde_json::Value| {
            let settings = bench.settings.clone();
            async move { settings.set(key, value).await.unwrap() }
        };
        set("shell.intro", false.into()).await;
        set("shell.greet_name", "Alex".into()).await;
        bench.start(true).await;
        assert!(!bench.connect().await);
        let settings = bench.settings.clone();
        settings.set("shell.intro", true.into()).await.unwrap();
        bench.start(true).await;
        bench.publish(link(LinkPhase::HostAttached)).await;
        assert!(bench.hub.read(|s| s.intro.unwrap().greet));
    }
}
