//! Turns on the car's own displays, and what keeps them from ever costing CarPlay.
//!
//! One truck has taken them once, and other cars may not. So the first ones of each
//! connection are a trial: it is noted on the card *before* they go out, and the note
//! goes away once the car has taken them and CarPlay has gone on for [`TRIAL`]. What
//! happens before that decides about the next connections:
//!
//! - The car itself ends or restarts the link on the road: no turns any more
//!   ([`Mark::Held`]).
//! - Something that ignition off, an engine start or a pulled cable does as well: the
//!   next connection goes without turns, and once that one ran well there is one more
//!   trial. A second break holds them for good.
//! - We stop by ourselves: that says nothing.
//!
//! A car that took the turns for a while has mostly other reasons for a break. So a
//! later one on the road costs the next connection its turns, and only a second one
//! before [`PROVEN`] holds them.
//!
//! Another build of the program and a tap on the switch try again. Nothing here waits
//! for the car or holds anything else up: only the turns wait for the card.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use carlink_core::config::{CurrentConfig, Units};
use carlink_core::nav::Guidance;
use carlink_core::{CoreEvent, EventBus, Gear, LinkPhase, Shutdown, Stamp, VehicleBus, fsutil};
use carlink_iap2::{Iap2Command, LinkDownReason};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::Instant;

use crate::hub::Hub;

/// CarPlay has to go on for this long after the first turns. Also how long a
/// connection without turns must run well before there is another trial.
const TRIAL: Duration = Duration::from_secs(30);
/// After the trial only a break this soon after a turn counts, and only on the road.
const RIGHT_AFTER: Duration = Duration::from_secs(10);
/// Turns that went on for this long make an earlier late break forgotten.
const PROVEN: Duration = Duration::from_secs(600);
/// Faster than this nobody switches the ignition off, m/s.
const ON_THE_ROAD_MPS: f32 = 2.0;
const SPEED_MAX_AGE_MS: u64 = 5_000;
/// How often the guard looks at the time.
const STEP: Duration = Duration::from_secs(1);
/// Places in the queue of commands that turns leave to everything else.
const SPARE: usize = 8;
/// Said once when a route could be told and the driver does not want it.
const SWITCHED_OFF: &str = "a route runs, but turns for the car's displays are switched off in \
                            the settings (iap2.guidance)";

/// What is noted on the card. No note: nothing speaks against turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mark {
    /// A trial runs. Found at a start, the power went away in the middle of it.
    Trying,
    /// The same, after a first break.
    TryingAgain,
    /// The next connection goes without turns.
    Paused,
    /// One more trial.
    OnceMore,
    /// No turns until the program changes or the driver taps the switch.
    Held,
}

#[derive(Serialize, Deserialize)]
struct Note {
    /// The build that wrote it.
    program: String,
    mark: Option<Mark>,
    /// See [`Inner::late`].
    #[serde(default)]
    late: bool,
}

/// How a connection ended, or nearly did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Break {
    /// The car ended or restarted the link itself.
    Refused,
    /// The power, the cable or CarPlay went away.
    Unclear,
}

/// The first turns of a connection.
#[derive(Debug, Default)]
struct Trial {
    first: Option<Instant>,
    last: Option<Instant>,
    passed: bool,
    broken: bool,
}

#[derive(Debug, Default)]
struct Inner {
    mark: Option<Mark>,
    /// The link broke on the road after a passed trial, and turns did not go on for
    /// [`PROVEN`] since.
    late: bool,
    /// The connection of now. What an older one still says does not count.
    connection: u64,
    /// No turns on this connection.
    barred: bool,
    /// The car acknowledged turns on this link.
    taken: bool,
    trial: Option<Trial>,
}

/// See the module documentation.
pub struct Directions {
    file: PathBuf,
    program: String,
    vehicle: VehicleBus,
    /// Asks for a new settings summary.
    refresh: Arc<Notify>,
    stop: Shutdown,
    inner: Mutex<Inner>,
    /// One writer at a time, so an older state never replaces a newer one.
    writing: Arc<tokio::sync::Mutex<()>>,
    /// The driver wants another trial.
    tapped: watch::Sender<()>,
}

/// Tells one build from another, also with the same version.
fn this_program() -> String {
    let file = std::env::current_exe().and_then(std::fs::metadata).ok();
    let written = file
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_secs());
    let bytes = file.map_or(0, |m| m.len());
    format!("{} {bytes} {written}", env!("CARGO_PKG_VERSION"))
}

/// A trial that ends without an answer: as before it.
fn without_trial(mark: Option<Mark>) -> Option<Mark> {
    match mark {
        Some(Mark::Trying) => None,
        Some(Mark::TryingAgain) => Some(Mark::OnceMore),
        other => other,
    }
}

/// The mark of an earlier run, and [`Inner::late`].
fn read(file: &Path, program: &str) -> (Option<Mark>, bool) {
    let bytes = match fsutil::read_optional(file) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return (None, false),
        Err(e) => {
            tracing::warn!(error = %e, "the note about the car's displays is not readable");
            return (Some(Mark::Paused), false);
        }
    };
    let Ok(note) = serde_json::from_slice::<Note>(&bytes) else {
        return (Some(Mark::Paused), false);
    };
    if note.program != program {
        tracing::info!("another build of the program: turns for the car's displays may go out");
        return (None, false);
    }
    let mark = match note.mark {
        Some(Mark::Trying) => {
            tracing::info!(
                "the power went away right after the first turns for the car's displays; \
                 this connection goes without them"
            );
            Some(Mark::Paused)
        }
        Some(Mark::TryingAgain) => {
            tracing::warn!(
                "the power went away twice right after the first turns for the car's \
                 displays; none are sent any more"
            );
            Some(Mark::Held)
        }
        other => other,
    };
    (mark, note.late)
}

impl Directions {
    /// Reads what an earlier run noted in `<data_dir>/car-directions.json`.
    pub fn load(
        data_dir: &Path,
        vehicle: VehicleBus,
        refresh: Arc<Notify>,
        stop: Shutdown,
    ) -> Arc<Self> {
        Self::load_as(this_program(), data_dir, vehicle, refresh, stop)
    }

    fn load_as(
        program: String,
        data_dir: &Path,
        vehicle: VehicleBus,
        refresh: Arc<Notify>,
        stop: Shutdown,
    ) -> Arc<Self> {
        let file = data_dir.join("car-directions.json");
        let (mark, late) = read(&file, &program);
        let inner = Inner {
            mark,
            late,
            ..Inner::default()
        };
        Arc::new(Self {
            file,
            program,
            vehicle,
            refresh,
            stop,
            inner: Mutex::new(inner),
            writing: Arc::default(),
            tapped: watch::Sender::new(()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Turns are stopped until the driver taps the switch.
    pub fn held(&self) -> bool {
        self.lock().mark == Some(Mark::Held)
    }

    /// The driver switched them on.
    pub fn try_again(self: &Arc<Self>) {
        let cleared = {
            let mut inner = self.lock();
            inner.barred = false;
            inner.trial.take_if(|t| t.broken);
            let late = std::mem::take(&mut inner.late);
            let mark = inner
                .mark
                .take_if(|m| !matches!(m, Mark::Trying | Mark::TryingAgain));
            late || mark.is_some()
        };
        if cleared {
            tracing::info!("turns for the car's displays may go out again: the switch was tapped");
            self.save_soon();
        }
        self.tapped.send_replace(());
    }

    /// A new connection to the car begins.
    pub fn connect(&self) -> u64 {
        let mut inner = self.lock();
        inner.connection += 1;
        inner.trial = None;
        inner.taken = false;
        inner.barred = matches!(inner.mark, Some(Mark::Paused | Mark::Held));
        if inner.barred {
            let why = inner.mark;
            tracing::info!(
                ?why,
                "no turns for the car's displays on this connection: \
                 the link broke right after the first ones"
            );
        }
        inner.connection
    }

    /// Runs `f` for the connection of now.
    fn on<T>(&self, connection: u64, f: impl FnOnce(&mut Inner) -> T) -> Option<T> {
        let mut inner = self.lock();
        (inner.connection == connection).then(|| f(&mut inner))
    }

    /// Turns may go out. The first time on a connection this waits until the trial is
    /// noted on the card.
    async fn may_tell(self: &Arc<Self>, connection: u64) -> bool {
        let begins = self.on(connection, |inner| {
            if inner.barred || inner.trial.is_some() {
                return None;
            }
            let before = inner.mark;
            inner.trial = Some(Trial::default());
            inner.mark = Some(match inner.mark {
                Some(Mark::OnceMore | Mark::TryingAgain) => Mark::TryingAgain,
                _ => Mark::Trying,
            });
            Some(before)
        });
        if let Some(Some(before)) = begins
            && !self.save().await
        {
            self.on(connection, |inner| {
                inner.barred = true;
                inner.trial = None;
                inner.mark = before;
            });
            tracing::warn!("no turns for the car's displays: a break could not be noted");
        }
        self.on(connection, |inner| !inner.barred) == Some(true)
    }

    /// The route ended before anything of it went out: there was no trial.
    fn untold(self: &Arc<Self>, connection: u64) {
        let gone = self.on(connection, |inner| {
            let gone = inner.trial.take_if(|t| t.first.is_none()).is_some();
            if gone {
                inner.mark = without_trial(inner.mark);
            }
            gone
        });
        if gone == Some(true) {
            self.save_soon();
        }
    }

    /// Turns went to the link.
    fn told(&self, connection: u64) {
        self.on(connection, |inner| {
            if let Some(trial) = &mut inner.trial {
                let now = Instant::now();
                trial.first.get_or_insert(now);
                trial.last = Some(now);
            }
        });
    }

    /// The car acknowledged the first turns.
    pub fn taken(&self, connection: u64) {
        self.on(connection, |inner| inner.taken = true);
    }

    /// Looks at the time. `streams` is since when CarPlay has a picture.
    fn look(self: &Arc<Self>, connection: u64, streams: Option<Instant>) {
        let long = |since: Option<Instant>| since.is_some_and(|at| at.elapsed() >= TRIAL);
        let changed = self.on(connection, |inner| match &mut inner.trial {
            Some(trial) if inner.taken && !trial.passed && !trial.broken && long(trial.first) => {
                trial.passed = true;
                inner.mark = None;
                tracing::info!(
                    seconds = TRIAL.as_secs(),
                    "the car took the turns for its displays, and CarPlay still runs"
                );
                true
            }
            Some(trial)
                if inner.late
                    && trial.passed
                    && !trial.broken
                    && trial.first.is_some_and(|at| at.elapsed() >= PROVEN) =>
            {
                inner.late = false;
                true
            }
            None if inner.mark == Some(Mark::Paused) && inner.barred && long(streams) => {
                inner.mark = Some(Mark::OnceMore);
                tracing::info!("a connection without turns runs well: the next one tries again");
                true
            }
            _ => false,
        });
        if changed == Some(true) {
            self.save_soon();
        }
    }

    /// Why the iAP2 link went down.
    pub fn link_down(self: &Arc<Self>, connection: u64, reason: &LinkDownReason) {
        match reason {
            LinkDownReason::Requested | LinkDownReason::Shutdown => {}
            LinkDownReason::TransportClosed
            | LinkDownReason::IdleTimeout
            | LinkDownReason::RetransmitExhausted
            // What a car says when it goes to sleep.
            | LinkDownReason::Sleep => self.broke(connection, Break::Unclear),
            _ => self.broke(connection, Break::Refused),
        }
    }

    /// The car started the link over. What comes now are first turns again.
    pub fn restarted(self: &Arc<Self>, connection: u64) {
        self.broke(connection, Break::Refused);
        self.on(connection, |inner| {
            inner.taken = false;
            inner.trial.take_if(|t| t.passed && !t.broken);
        });
    }

    /// The connection broke. Only the first turns, and on the road also later ones,
    /// can be the reason.
    pub fn broke(self: &Arc<Self>, connection: u64, how: Break) {
        if self.stop.is_triggered() {
            return;
        }
        let (moving, on_the_road) = self.vehicle.read(|v| {
            let now = Stamp::now();
            let moving = v.speed_mps.as_ref().is_some_and(|speed| {
                speed.is_fresh(now, SPEED_MAX_AGE_MS) && speed.value > ON_THE_ROAD_MPS
            });
            let gear = v.gear.as_ref().map(|g| g.value);
            let drives = matches!(gear, Some(Gear::Drive | Gear::Reverse | Gear::Neutral));
            (moving, moving || drives)
        });
        // In Park, or without a gear, the driver may just have switched off.
        let refused = how == Break::Refused && on_the_road;
        let mark = self.on(connection, |inner| {
            let trial = inner.trial.as_mut()?;
            let last = trial.last?;
            let mark = if trial.passed {
                let counts = !trial.broken && last.elapsed() < RIGHT_AFTER;
                if !counts || !(refused || moving) {
                    return None;
                }
                if std::mem::replace(&mut inner.late, true) {
                    Mark::Held
                } else {
                    Mark::Paused
                }
            } else if refused || inner.mark == Some(Mark::TryingAgain) {
                Mark::Held
            } else if trial.broken {
                return None;
            } else {
                Mark::Paused
            };
            trial.broken = true;
            inner.barred = true;
            (inner.mark.replace(mark) != Some(mark)).then_some(mark)
        });
        if let Some(mark) = mark.flatten() {
            tracing::warn!(
                ?how,
                moving,
                on_the_road,
                ?mark,
                "the connection broke right after turns for the car's displays; \
                 the next one goes without them"
            );
            self.save_soon();
            self.refresh.notify_one();
        }
    }

    /// We end this connection ourselves: a trial that still runs says nothing.
    pub async fn let_go(self: &Arc<Self>, connection: u64) {
        let running = self.on(connection, |inner| {
            inner.connection += 1;
            inner.trial = None;
            let mark = without_trial(inner.mark);
            std::mem::replace(&mut inner.mark, mark) != mark
        });
        if running == Some(true) {
            self.save().await;
        }
    }

    fn save_soon(self: &Arc<Self>) {
        let this = self.clone();
        tokio::spawn(async move { this.save().await });
    }

    /// `false` when the card did not take it.
    async fn save(self: &Arc<Self>) -> bool {
        // The writer keeps it, also when nobody waits for the card any more.
        let one = self.writing.clone().lock_owned().await;
        let this = self.clone();
        let written = tokio::task::spawn_blocking(move || {
            let _one = one;
            let (mark, late) = {
                let inner = this.lock();
                (inner.mark, inner.late)
            };
            let program = this.program.clone();
            let note = Note {
                program,
                mark,
                late,
            };
            // Never removed: a power cut could bring a removed file back.
            let text = serde_json::to_vec(&note).map_err(|e| e.to_string())?;
            fsutil::write_atomic(&this.file, &text).map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        written
            .inspect_err(|error| {
                tracing::warn!(error, "the note about the car's displays is not saved");
            })
            .is_ok()
    }
}

/// Tells the turns on one connection.
pub struct Teller {
    pub directions: Arc<Directions>,
    pub connection: u64,
    pub hub: Arc<Hub>,
    pub events: EventBus,
    pub settings: CurrentConfig,
    /// The made-up route: it goes out also while the switch is off.
    pub demo: bool,
    /// The car asks for turns.
    pub wanted: watch::Receiver<bool>,
    pub commands: mpsc::Sender<Iap2Command>,
}

impl Teller {
    /// Passes on each telling of `source`, also an unchanged one: the displays give up
    /// a route that is not told again. A route that is over is told once. Nothing goes
    /// out before CarPlay has a picture.
    pub async fn run(mut self, mut source: watch::Receiver<Option<Guidance>>) {
        let mut bus = self.events.subscribe();
        let mut tapped = self.directions.tapped.subscribe();
        let streaming = |hub: &Hub| hub.read(|s| s.link.phase == LinkPhase::Streaming);
        let mut streams = streaming(&self.hub).then(Instant::now);
        let (mut open, mut asks) = (true, true);
        let mut metric = None;
        // The newest telling is not passed on yet; the car shows a route of ours.
        let (mut news, mut shows) = (true, false);
        // The log has the reason why this route is not told.
        let mut said_off = false;
        loop {
            let cfg = self.settings.get();
            let units = cfg.general.units == Units::Metric;
            if metric != Some(units) && self.pass_on(Iap2Command::MetricUnits(units)) {
                metric = Some(units);
            }
            let could = open
                && streams.is_some()
                && *self.wanted.borrow_and_update()
                && source.borrow().is_some();
            let on = self.demo || cfg.iap2.guidance;
            // Without this line it looks as if no turn was read.
            if could && !on && !said_off {
                tracing::info!("{SWITCHED_OFF}");
            }
            said_off = !on && (said_off || could);
            let may = could && on && self.directions.may_tell(self.connection).await;
            // Read after the card was written: it may have taken a while.
            let route = source.borrow_and_update().clone().filter(|_| may);
            if route.is_none() {
                self.directions.untold(self.connection);
            }
            if (news && route.is_some()) || (shows && route.is_none()) {
                let now = route.is_some();
                if self.pass_on(Iap2Command::RouteGuidance(route)) {
                    (news, shows) = (false, now);
                    if now {
                        self.directions.told(self.connection);
                    }
                }
            }
            self.directions.look(self.connection, streams);

            tokio::select! {
                () = self.commands.closed() => return,
                changed = source.changed(), if open => {
                    open = changed.is_ok();
                    news = true;
                }
                changed = self.wanted.changed(), if asks => {
                    asks = changed.is_ok();
                    news = true;
                }
                () = self.settings.changed() => news = true,
                _ = tapped.changed() => news = true,
                event = bus.recv() => {
                    let now = match event {
                        Ok(CoreEvent::Link(status)) => status.phase == LinkPhase::Streaming,
                        Ok(_) => continue,
                        Err(RecvError::Lagged(_)) => streaming(&self.hub),
                        Err(RecvError::Closed) => return,
                    };
                    if now != streams.is_some() {
                        streams = now.then(Instant::now);
                        news = true;
                        if !now {
                            self.directions.broke(self.connection, Break::Unclear);
                        }
                    }
                }
                () = tokio::time::sleep(STEP) => {}
            }
        }
    }

    /// Never waits, and leaves room for what is more important. `false`: later again.
    fn pass_on(&self, command: Iap2Command) -> bool {
        self.commands.capacity() > SPARE && self.commands.try_send(command).is_ok()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
