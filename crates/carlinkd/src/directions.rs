//! Turns on the car's own displays, and what keeps them from ever costing CarPlay.
//!
//! No car has been seen to take these messages from us. So the first ones of each
//! connection are a trial: it is noted on the card *before* they go out, and the note
//! goes away once the car has taken them and CarPlay has gone on for [`TRIAL`]. What
//! happens before that decides about the next connections:
//!
//! - The car itself ends or restarts the link: no turns any more ([`Mark::Held`]).
//! - Something that ignition off, an engine start or a pulled cable does as well: the
//!   next connection goes without turns, and once that one ran well there is one more
//!   trial. A second break holds them for good.
//! - We stop by ourselves: that says nothing.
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
/// After the trial only a link that the car ends this soon after a turn counts, and
/// only on the road.
const RIGHT_AFTER: Duration = Duration::from_secs(10);
/// Faster than this nobody switches the ignition off, m/s.
const ON_THE_ROAD_MPS: f32 = 2.0;
const SPEED_MAX_AGE_MS: u64 = 5_000;
/// How often the guard looks at the time.
const STEP: Duration = Duration::from_secs(1);
/// Places in the queue of commands that turns leave to everything else.
const SPARE: usize = 8;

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
    mark: Mark,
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
    /// The car acknowledged them.
    taken: bool,
    passed: bool,
    broken: bool,
}

#[derive(Debug, Default)]
struct Inner {
    mark: Option<Mark>,
    /// The connection of now. What an older one still says does not count.
    connection: u64,
    /// No turns on this connection.
    barred: bool,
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
    writing: tokio::sync::Mutex<()>,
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

fn read(file: &Path, program: &str) -> Option<Mark> {
    let bytes = match fsutil::read_optional(file) {
        Ok(bytes) => bytes?,
        Err(e) => {
            tracing::warn!(error = %e, "the note about the car's displays is not readable");
            return Some(Mark::Paused);
        }
    };
    match serde_json::from_slice::<Note>(&bytes) {
        Ok(note) if note.program == program => match note.mark {
            Mark::Trying => {
                tracing::info!(
                    "the power went away right after the first turns for the car's displays; \
                     this connection goes without them"
                );
                Some(Mark::Paused)
            }
            Mark::TryingAgain => {
                tracing::warn!(
                    "the power went away twice right after the first turns for the car's \
                     displays; none are sent any more"
                );
                Some(Mark::Held)
            }
            other => Some(other),
        },
        Ok(_) => {
            tracing::info!("another build of the program: turns for the car's displays may go out");
            None
        }
        Err(_) => Some(Mark::Paused),
    }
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
        let inner = Inner {
            mark: read(&file, &program),
            ..Inner::default()
        };
        Arc::new(Self {
            file,
            program,
            vehicle,
            refresh,
            stop,
            inner: Mutex::new(inner),
            writing: tokio::sync::Mutex::new(()),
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
            inner
                .mark
                .take_if(|m| !matches!(m, Mark::Trying | Mark::TryingAgain))
                .is_some()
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
                return false;
            }
            inner.trial = Some(Trial::default());
            inner.mark = Some(match inner.mark {
                Some(Mark::OnceMore | Mark::TryingAgain) => Mark::TryingAgain,
                _ => Mark::Trying,
            });
            true
        });
        if begins == Some(true) && !self.save().await {
            self.on(connection, |inner| {
                inner.barred = true;
                inner.trial = None;
                inner.mark = None;
            });
            tracing::warn!("no turns for the car's displays: a break could not be noted");
        }
        self.on(connection, |inner| !inner.barred) == Some(true)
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
        self.on(connection, |inner| {
            if let Some(trial) = &mut inner.trial {
                trial.taken = true;
            }
        });
    }

    /// Looks at the time. `streams` is since when CarPlay has a picture.
    fn look(self: &Arc<Self>, connection: u64, streams: Option<Instant>) {
        let long = |since: Option<Instant>| since.is_some_and(|at| at.elapsed() >= TRIAL);
        let changed = self.on(connection, |inner| match &mut inner.trial {
            Some(trial) if trial.taken && !trial.passed && !trial.broken && long(trial.first) => {
                trial.passed = true;
                inner.mark = None;
                tracing::info!(
                    seconds = TRIAL.as_secs(),
                    "the car took the turns for its displays, and CarPlay still runs"
                );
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

    /// The connection broke. Only the first turns, and on the road also later ones,
    /// can be the reason.
    pub fn broke(self: &Arc<Self>, connection: u64, how: Break) {
        if self.stop.is_triggered() {
            return;
        }
        let (moving, in_park) = self.vehicle.read(|v| {
            let now = Stamp::now();
            let moving = v.speed_mps.as_ref().is_some_and(|speed| {
                speed.is_fresh(now, SPEED_MAX_AGE_MS) && speed.value > ON_THE_ROAD_MPS
            });
            let in_park = v.gear.as_ref().is_some_and(|g| g.value == Gear::Park);
            (moving, in_park && !moving)
        });
        // In Park the driver may just have switched off.
        let refused = how == Break::Refused && !in_park;
        let mark = self.on(connection, |inner| {
            let again = inner.mark == Some(Mark::TryingAgain);
            let trial = inner.trial.as_mut()?;
            let last = trial.last?;
            let mark = if trial.passed || trial.broken {
                let counts = trial.broken || (moving && last.elapsed() < RIGHT_AFTER);
                (refused && counts).then_some(Mark::Held)
            } else if refused || again {
                Some(Mark::Held)
            } else {
                Some(Mark::Paused)
            };
            let mark = mark.filter(|m| inner.mark != Some(*m))?;
            trial.broken = true;
            inner.barred = true;
            inner.mark = Some(mark);
            Some(mark)
        });
        if let Some(mark) = mark.flatten() {
            tracing::warn!(
                ?how,
                moving,
                in_park,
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
            let mark = match inner.mark {
                Some(Mark::Trying) => None,
                Some(Mark::TryingAgain) => Some(Mark::OnceMore),
                other => other,
            };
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
        let _one = self.writing.lock().await;
        let this = self.clone();
        let written = tokio::task::spawn_blocking(move || {
            let mark = this.lock().mark;
            let Some(mark) = mark else {
                return fsutil::remove(&this.file).map_err(|e| e.to_string());
            };
            let program = this.program.clone();
            let text = serde_json::to_vec(&Note { program, mark }).map_err(|e| e.to_string())?;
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
        loop {
            let cfg = self.settings.get();
            let units = cfg.general.units == Units::Metric;
            if metric != Some(units) && self.pass_on(Iap2Command::MetricUnits(units)) {
                metric = Some(units);
            }
            let may = (self.demo || cfg.iap2.guidance)
                && open
                && streams.is_some()
                && *self.wanted.borrow_and_update()
                && source.borrow().is_some()
                && self.directions.may_tell(self.connection).await;
            // Read after the card was written: it may have taken a while.
            let route = source.borrow_and_update().clone().filter(|_| may);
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
