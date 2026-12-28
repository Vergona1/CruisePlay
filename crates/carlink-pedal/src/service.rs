//! Runs the [`Keeper`] with a radio: commands in, state out.
//!
//! [`start`] returns at once and reads its file in a task of its own: the start of CarPlay
//! waits for nothing here. After a panic the task begins from nothing, and since a wish is
//! only in memory nothing is sent then either.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::config::CurrentConfig;
use carlink_core::task::keep_running;
use carlink_core::{
    LockHold, LockUnitState, PedalCommand, PedalControl, PedalLevelWish, PedalMode, PedalStatus,
    ServiceError, ServiceResult, Shutdown,
};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::calm::{Calm, PhoneNow};
use crate::keeper::{Act, Ask, BEGIN, Event, Facts, Failure, Keeper, Listen, PROOF};
use crate::lock::{LockOrder, OTHER_UNIT, is_by_mode, state_of};
use crate::units::{Address, Units};
use crate::wire::{Order, Packet, Places, Wire, looks_like_a_unit};
use crate::writes::Write;

/// The pauses of the phone end without an event.
const LOOK_AT_PHONE: Duration = Duration::from_secs(1);
pub(crate) const STOPPED: &str = "the pedal service stopped";
/// Shown while there is no unit.
const LIST_LOST: &str = "The list of your pedal units was damaged. Add your unit again.";

/// What the radio is to do. The numbers are those of the connections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// Listen for devices that send their name out, or stop that.
    Scan {
        /// What for.
        listen: Listen,
        /// The unit in use. If it is still connected from before, that is told
        /// ([`Heard::StillUp`]), because no search hears it then.
        unit: Option<Address>,
    },
    /// Connect, look for the characteristics and listen to them.
    Connect {
        /// Whom.
        address: Address,
        /// The number of this connection.
        no: u32,
        /// What it needs.
        places: Places,
    },
    /// Give this connection up, also while it is coming up, with everything that was to be
    /// written over it.
    Disconnect(u32),
    /// Write to the unit, unless it is too late for that ([`Write::may_begin`]). No other
    /// job may hold it up.
    Write(Write),
}

/// What the radio tells.
#[derive(Clone, PartialEq, Eq)]
pub enum Heard {
    /// It is on or off. It is never switched here.
    Bluetooth(bool),
    /// A device during a scan.
    Seen {
        /// Who.
        address: Address,
        /// The name it sends out.
        name: String,
        /// dBm.
        strength: i16,
    },
    /// The unit in use is connected, but not by us.
    StillUp(Address),
    /// Everything is there.
    Connected,
    /// It did not come up.
    Failed(Failure),
    /// It broke.
    Lost,
    /// The unit says something.
    Message {
        /// UUID of the characteristic, lower case.
        from: String,
        /// The bytes.
        bytes: Vec<u8>,
    },
    /// The unit has got a packet. Told only for one that it answers.
    Written,
    /// A packet was not written, and will not be.
    NotSent,
}

/// Without names and bytes.
impl std::fmt::Debug for Heard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Bluetooth(true) => "Bluetooth(true)",
            Self::Bluetooth(false) => "Bluetooth(false)",
            Self::Seen { .. } => "Seen",
            Self::StillUp(_) => "StillUp",
            Self::Connected => "Connected",
            Self::Failed(Failure::Away) => "Failed(Away)",
            Self::Failed(Failure::Strange) => "Failed(Strange)",
            Self::Lost => "Lost",
            Self::Message { .. } => "Message",
            Self::Written => "Written",
            Self::NotSent => "NotSent",
        })
    }
}

/// The Bluetooth side.
#[async_trait]
pub trait Radio: Send + Sync {
    /// Works until `stop`. What it tells carries the number of its connection, or 0.
    async fn run(
        &self,
        jobs: &mut mpsc::UnboundedReceiver<Job>,
        heard: mpsc::Sender<(u32, Heard)>,
        stop: Shutdown,
    );
}

/// What the unit needs from the rest of the daemon.
#[derive(Clone)]
pub struct PedalDeps {
    /// `[pedal]`, as it is at the moment.
    pub settings: CurrentConfig,
    /// How the unit is spoken to; [`crate::wire::real`] outside of tests and simulator.
    pub wire: Option<Arc<dyn Wire>>,
    /// `None` where there is no Bluetooth.
    pub radio: Option<Arc<dyn Radio>>,
    /// What the phone does.
    pub phone: watch::Receiver<PhoneNow>,
    /// What the pedal lock wants.
    pub hold: watch::Receiver<LockHold>,
}

impl std::fmt::Debug for PedalDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PedalDeps").finish_non_exhaustive()
    }
}

pub(crate) enum Request {
    /// Answered when it is accepted, not when the unit has done it.
    Command(PedalCommand, oneshot::Sender<ServiceResult<()>>),
    /// Answered when the unit has confirmed it.
    Change(Ask, oneshot::Sender<ServiceResult<PedalStatus>>),
    /// The pedal lock wants something of the unit.
    Lock(LockOrder),
    /// The list of units has to be on the card.
    Keep(oneshot::Sender<ServiceResult<()>>),
}

/// The unit, for the daemon. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Pedal {
    pub(crate) requests: mpsc::Sender<Request>,
    status: watch::Receiver<PedalStatus>,
    /// For the pedal lock ([`crate::lock`]).
    pub(crate) lock: watch::Receiver<LockUnitState>,
    pub(crate) wire: Option<Arc<dyn Wire>>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Request")
    }
}

impl Pedal {
    /// Does what the page asks for. `Ok` for a mode or a level means only that it is on its
    /// way: whether the unit did it is in the status.
    pub async fn perform(&self, command: PedalCommand) -> ServiceResult<()> {
        self.request(|reply| Request::Command(command, reply)).await
    }

    /// The state; holds the latest value.
    pub fn watch(&self) -> watch::Receiver<PedalStatus> {
        self.status.clone()
    }

    pub(crate) async fn request<T>(
        &self,
        make: impl FnOnce(oneshot::Sender<ServiceResult<T>>) -> Request,
    ) -> ServiceResult<T> {
        let stopped = || ServiceError::unavailable(STOPPED);
        let (reply, answer) = oneshot::channel();
        let sent = self.requests.send(make(reply)).await;
        sent.map_err(|_| stopped())?;
        answer.await.map_err(|_| stopped())?
    }
}

#[async_trait]
impl PedalControl for Pedal {
    fn status(&self) -> PedalStatus {
        self.status.borrow().clone()
    }

    async fn change(
        &self,
        mode: Option<PedalMode>,
        level: Option<PedalLevelWish>,
    ) -> ServiceResult<PedalStatus> {
        let ask = Ask {
            mode,
            level,
            ..Ask::default()
        };
        self.request(|reply| Request::Change(ask, reply)).await
    }
}

/// Starts the service. It never fails and never waits.
pub fn start(deps: PedalDeps, stop: Shutdown) -> Pedal {
    let (requests, queue) = mpsc::channel(16);
    let (status, seen) = watch::channel(PedalStatus {
        commands_known: deps.wire.is_some(),
        made_up: deps.wire.as_ref().is_some_and(|w| w.is_made_up()),
        ..PedalStatus::default()
    });
    // It outlives a new start of the task: its count of words never goes back.
    let (lock, lock_seen) = watch::channel(LockUnitState::default());
    let wire = deps.wire.clone();
    // There is one receiver, so it stays outside of what is started again.
    let queue = Arc::new(Mutex::new(queue));
    let again = stop.clone();
    tokio::spawn(keep_running("pedal", again, move || {
        let (deps, queue) = (deps.clone(), queue.clone());
        let (status, lock, stop) = (status.clone(), lock.clone(), stop.clone());
        async move {
            let mut queue = queue.lock().await;
            run(deps, &mut queue, status, lock, stop).await;
        }
    }));
    Pedal {
        requests,
        status: seen,
        lock: lock_seen,
        wire,
    }
}

async fn run(
    deps: PedalDeps,
    requests: &mut mpsc::Receiver<Request>,
    status: watch::Sender<PedalStatus>,
    lock: watch::Sender<LockUnitState>,
    stop: Shutdown,
) {
    // The connection of a task that broke off is over, and so is what was told over it.
    let nothing = LockUnitState::default();
    lock.send_modify(|state| {
        let word = state.word;
        *state = LockUnitState { word, ..nothing };
    });
    let (jobs, mut jobs_rx) = mpsc::unbounded_channel();
    let (heard_tx, heard) = mpsc::channel(64);
    let radio = deps.radio.clone();
    let radio_stop = stop.clone();
    let radio = async move {
        match radio {
            Some(radio) => radio.run(&mut jobs_rx, heard_tx, radio_stop).await,
            None => std::future::pending().await,
        }
    };
    let path = deps.settings.get().pedal.units_path.clone();
    let from = path.clone();
    let units = tokio::task::spawn_blocking(move || Units::load(&from)).await;
    let (units, lost) = units.unwrap_or_default();
    let facts = deps.wire.as_ref().map(|wire| Facts {
        abilities: wire.abilities(),
        needs_proof: wire.needs_proof(),
        made_up: wire.is_made_up(),
        lock_by_mode: is_by_mode(wire.as_ref()),
    });
    let mut actor = Actor {
        keeper: Keeper::new(facts),
        calm: Calm::default(),
        bluetooth: false,
        units,
        lost,
        unsaved: false,
        path,
        wire: deps.wire,
        jobs,
        waiting: HashMap::new(),
        status,
        lock,
        order: None,
        hold: deps.hold,
    };
    let now = Instant::now().into_std();
    actor.keeper.use_unit(actor.units.address(), now);
    let serve = actor.serve(requests, heard, deps.settings, deps.phone, stop);
    // In one task, so that both end together.
    tokio::join!(radio, serve);
}

struct Actor {
    keeper: Keeper,
    calm: Calm,
    bluetooth: bool,
    units: Units,
    /// There were some, and nobody can read them any more.
    lost: bool,
    /// The card did not take the last change of the list.
    unsaved: bool,
    path: PathBuf,
    wire: Option<Arc<dyn Wire>>,
    jobs: mpsc::UnboundedSender<Job>,
    /// Who waits for the end of a wish, by its ticket.
    waiting: HashMap<u64, oneshot::Sender<ServiceResult<PedalStatus>>>,
    status: watch::Sender<PedalStatus>,
    /// What the unit says about its lock.
    lock: watch::Sender<LockUnitState>,
    /// The wish of the lock that the keeper has.
    order: Option<LockOrder>,
    hold: watch::Receiver<LockHold>,
}

impl Actor {
    /// Follows what the lock wants meanwhile, and says whether somebody waits for the unit.
    fn follow_hold(&mut self, now: Instant) -> LockHold {
        let hold = self.hold.borrow_and_update().clone();
        let now = now.into_std();
        if hold.shut
            && let Some(locked) = hold.locked.first()
            && self.units.is_other(*locked)
            && self.units.choose(*locked).is_ok()
        {
            // Only the locked one opens the screen again. It is saved with the next change.
            self.keeper.use_unit(self.units.address(), now);
        }
        self.keeper.set_hold(hold.shut, hold.busy, now);
        hold
    }
    async fn serve(
        mut self,
        requests: &mut mpsc::Receiver<Request>,
        mut heard: mpsc::Receiver<(u32, Heard)>,
        mut settings: CurrentConfig,
        mut phone: watch::Receiver<PhoneNow>,
        mut stop: Shutdown,
    ) {
        let (mut phone_told, mut hold_told) = (true, true);
        let mut hold_news = self.hold.clone();
        loop {
            let now = Instant::now();
            hold_news.mark_unchanged();
            let hold = self.follow_hold(now);
            // The way back must not hang on a switch that nobody can reach now.
            let enabled = settings.get().pedal.enabled || hold.shut;
            self.keeper.set_enabled(enabled, now.into_std());
            let state = *phone.borrow_and_update();
            let busy = self.calm.is_busy(self.bluetooth, state, now.into_std());
            // Somebody with the right PIN sits there and cannot drive.
            let busy = busy && !hold.urgent;
            self.keeper.set_busy(busy, now.into_std());
            self.keeper.set_music(state.music, now.into_std());
            self.act(now);
            let mut due = self.keeper.due().map(Instant::from_std);
            // Only what may have to wait for the phone is worth waking up for.
            let waits = !self.units.is_empty() || self.status.borrow().looking;
            if busy && self.bluetooth && waits {
                let next = now + LOOK_AT_PHONE;
                due = Some(due.map_or(next, |due| due.min(next)));
            }
            let alarm = async {
                match due {
                    Some(due) => tokio::time::sleep_until(due).await,
                    None => std::future::pending().await,
                }
            };
            let given_up = async {
                match &mut self.order {
                    Some(order) => order.reply.closed().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = stop.wait() => return,
                () = given_up => {
                    self.order = None;
                    self.keeper.drop_lock(Instant::now().into_std());
                }
                changed = hold_news.changed(), if hold_told => hold_told = changed.is_ok(),
                request = requests.recv() => match request {
                    Some(request) => self.request(request).await,
                    None => return,
                },
                Some((no, news)) = heard.recv() => self.heard(no, news),
                () = settings.changed() => {}
                changed = phone.changed(), if phone_told => phone_told = changed.is_ok(),
                () = alarm => {}
            }
        }
    }

    fn heard(&mut self, no: u32, news: Heard) {
        let wire = self.wire.as_ref();
        let event = match news {
            Heard::Bluetooth(on) => {
                self.bluetooth = on;
                Event::Bluetooth(on)
            }
            Heard::Seen {
                address,
                name,
                strength,
            } => Event::Seen {
                likely: wire.map_or_else(|| looks_like_a_unit(&name), |w| w.is_likely(&name)),
                address,
                name,
                strength,
            },
            Heard::StillUp(address) => Event::StillUp(address),
            Heard::Connected => {
                tracing::info!("the pedal unit is connected");
                Event::Connected(no)
            }
            Heard::Failed(why) => {
                tracing::debug!(?why, "the pedal unit was not reached");
                Event::Failed(no, why)
            }
            Heard::Lost => {
                tracing::info!("the pedal unit is gone");
                Event::Lost(no)
            }
            Heard::Message { from, bytes } => {
                let news = wire.map(|w| w.decode(&from, &bytes)).unwrap_or_default();
                if news.is_empty() {
                    // Its length helps to find out more; its content may be private.
                    tracing::debug!(len = bytes.len(), "a message of the pedal unit is unknown");
                }
                Event::News(no, news)
            }
            Heard::Written => Event::Written(no),
            Heard::NotSent => Event::NotSent(no),
        };
        self.keeper.event(event, Instant::now().into_std());
    }

    /// Does what the keeper wants, and shows the state.
    fn act(&mut self, now: Instant) {
        let (mut settled, mut lock_done) = (Vec::new(), None);
        loop {
            let acts = self.keeper.take_acts();
            if acts.is_empty() {
                break;
            }
            for act in acts {
                let job = match act {
                    Act::Scan(listen) => Job::Scan {
                        listen,
                        unit: self.units.address(),
                    },
                    Act::Connect { address, no } => Job::Connect {
                        address,
                        no,
                        places: self.wire.as_ref().map(|w| w.places()).unwrap_or_default(),
                    },
                    Act::Disconnect(no) => Job::Disconnect(no),
                    Act::Prove(no) => match self.proof() {
                        Some(packet) => Job::Write(Write {
                            no,
                            packet,
                            until: now + PROOF,
                            may: None,
                        }),
                        None => continue,
                    },
                    Act::Send(no, order) => match self.packet(order) {
                        Some(packet) => {
                            tracing::info!(?order, "asking the pedal unit");
                            Job::Write(Write {
                                no,
                                packet,
                                until: now + BEGIN,
                                may: None,
                            })
                        }
                        None => {
                            self.keeper.event(Event::NotSent(no), now.into_std());
                            continue;
                        }
                    },
                    Act::SendLock(no) => match &self.order {
                        Some(order) => {
                            tracing::info!(wish = ?order.wish, "the pedal lock asks the unit");
                            Job::Write(Write {
                                no,
                                packet: order.packet.clone(),
                                until: now + BEGIN,
                                may: order.may.clone(),
                            })
                        }
                        // Nobody waits for it any more.
                        None => {
                            self.keeper.event(Event::NotSent(no), now.into_std());
                            continue;
                        }
                    },
                    Act::AskLock(no) => match self.wire.as_ref().and_then(|w| w.ask_lock()) {
                        Some(packet) => Job::Write(Write {
                            no,
                            packet,
                            until: now + BEGIN,
                            may: None,
                        }),
                        None => {
                            self.keeper.event(Event::NotSent(no), now.into_std());
                            continue;
                        }
                    },
                    Act::LockDone(result) => {
                        lock_done = Some(result);
                        continue;
                    }
                    Act::Settled { ticket, result } => {
                        settled.push((ticket, result));
                        continue;
                    }
                };
                // Without a radio Bluetooth is never on, and nothing gets here.
                let _ = self.jobs.send(job);
            }
        }
        let units = &self.units;
        let mut status = self.keeper.status(|address| units.has(address));
        status.units = units.shown();
        if self.lost && units.is_empty() && status.trouble.is_none() {
            status.trouble = Some(LIST_LOST.to_owned());
        }
        self.status.send_if_modified(|old| {
            let changed = *old != status;
            if changed {
                old.clone_from(&status);
            }
            changed
        });
        self.tell_lock();
        if let Some(result) = lock_done
            && let Some(order) = self.order.take()
        {
            let _ = order.reply.send(result);
        }
        for (ticket, result) in settled {
            if let Err(e) = &result {
                tracing::info!(error = %e, "a wish for the pedal unit was not fulfilled");
            }
            if let Some(reply) = self.waiting.remove(&ticket) {
                let _ = reply.send(result.map(|()| status.clone()));
            }
        }
    }

    /// Passes on what the unit says about its lock, and only that.
    fn tell_lock(&mut self) {
        let words = self.keeper.take_lock_words();
        let ready = self.keeper.is_ready();
        let known = state_of(self.wire.as_deref(), &self.units);
        let now = LockUnitState {
            unit: self.units.in_use().filter(|_| ready),
            lock: self.keeper.unit_lock(),
            mode: self.keeper.told_mode().filter(|_| ready && known.by_mode),
            ..known
        };
        self.lock.send_if_modified(|old| {
            let word = old.word + words;
            let new = LockUnitState { word, ..now };
            std::mem::replace(old, new) != new
        });
    }

    fn proof(&self) -> Option<Packet> {
        self.wire.as_ref()?.proof(self.units.serial()?)
    }

    fn packet(&self, order: Order) -> Option<Packet> {
        self.wire.as_ref()?.encode(order)
    }

    async fn request(&mut self, request: Request) {
        let now = Instant::now();
        // As it is at this moment, and not when the request came into the queue.
        let hold = self.follow_hold(now);
        match request {
            Request::Keep(reply) => {
                let done = match self.unsaved {
                    true => self.save().await,
                    false => Ok(()),
                };
                let _ = reply.send(done);
            }
            // Asked here and not before: the unit may be another one since the wish began.
            Request::Lock(order) if order.unit.is_some() && order.unit != self.units.in_use() => {
                let _ = order.reply.send(Err(ServiceError::unavailable(OTHER_UNIT)));
            }
            Request::Lock(order) => {
                if self.order.as_ref().is_some_and(|old| old.reply.is_closed()) {
                    self.order = None;
                    self.keeper.drop_lock(now.into_std());
                    self.act(now);
                }
                match self.keeper.ask_lock(order.wish, now.into_std()) {
                    Ok(()) => self.order = Some(order),
                    Err(e) => {
                        let _ = order.reply.send(Err(e));
                    }
                }
            }
            Request::Change(ask, reply) => {
                let ask = hold
                    .check()
                    .and_then(|()| self.may_go(&hold, ask.mode))
                    .and_then(|()| self.keeper.ask(ask, now.into_std()));
                match ask {
                    Ok(ticket) => {
                        self.waiting.insert(ticket, reply);
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            Request::Command(command, reply) => {
                let done = match hold.check() {
                    Ok(()) => self.command(command, &hold).await,
                    refused => refused,
                };
                // The answer must not come before the state it speaks of.
                self.act(Instant::now());
                let _ = reply.send(done);
            }
        }
    }

    fn may_go(&self, hold: &LockHold, mode: Option<PedalMode>) -> ServiceResult<()> {
        mode.map_or(Ok(()), |mode| hold.may_go(self.units.in_use(), mode))
    }

    async fn command(&mut self, command: PedalCommand, hold: &LockHold) -> ServiceResult<()> {
        let now = Instant::now().into_std();
        let mut ask = Ask::default();
        match command {
            PedalCommand::SetMode { mode } => ask.mode = Some(mode),
            PedalCommand::SetLevel { mode, level } => {
                (ask.on, ask.level) = (Some(mode), Some(PedalLevelWish::To(level)));
            }
            PedalCommand::StepLevel { mode, by } => {
                (ask.on, ask.level) = (Some(mode), Some(PedalLevelWish::By(by)));
            }
            PedalCommand::Apply { favourite } => {
                ask.mode = Some(favourite.mode);
                ask.level = Some(PedalLevelWish::To(favourite.level));
            }
            PedalCommand::SetBrightness { step } => ask.brightness = Some(step),
            PedalCommand::SetControlLock { locked } => ask.control_lock = Some(locked),
            PedalCommand::Seek => {
                self.keeper.seek(now);
                return Ok(());
            }
            PedalCommand::Look { on } => return self.keeper.look(on, now),
            PedalCommand::Add {
                found,
                serial,
                name,
            } => {
                let address = self.keeper.found_address(found);
                let address = address.ok_or_else(|| {
                    ServiceError::not_found("this unit is no longer in the list; look for it again")
                })?;
                self.units.add(address, serial, &name, hold.last)?;
                self.lost = false;
                self.keeper.end_look(now);
                self.keeper.use_unit(self.units.address(), now);
                self.keeper.seek(now);
                return self.save().await;
            }
            PedalCommand::Use { id } => {
                let before = self.units.address();
                self.units.choose(id)?;
                return self.changed_unit(before).await;
            }
            PedalCommand::Remove { id, with_trial } => {
                hold.may_remove(id, with_trial)?;
                let before = self.units.address();
                self.units.remove(id)?;
                return self.changed_unit(before).await;
            }
            PedalCommand::Rename { id, name } => {
                self.units.rename(id, &name)?;
                return self.save().await;
            }
            PedalCommand::AddFavourite { favourite } => {
                self.units.add_favourite(favourite)?;
                return self.save().await;
            }
            PedalCommand::RemoveFavourite { favourite } => {
                self.units.remove_favourite(favourite)?;
                return self.save().await;
            }
            PedalCommand::NameMode { mode, name } => {
                self.units.name_mode(mode, name.as_deref())?;
                return self.save().await;
            }
        }
        self.may_go(hold, ask.mode)?;
        self.keeper.ask(ask, now).map(|_| ())
    }

    async fn changed_unit(&mut self, before: Option<Address>) -> ServiceResult<()> {
        let after = self.units.address();
        if after != before {
            let now = Instant::now().into_std();
            self.keeper.use_unit(after, now);
            self.keeper.seek(now);
        }
        self.save().await
    }

    async fn save(&mut self) -> ServiceResult<()> {
        let (mut units, path) = (self.units.clone(), self.path.clone());
        let saved = tokio::task::spawn_blocking(move || units.save(&path).map(|()| units)).await;
        self.unsaved = !matches!(saved, Ok(Ok(_)));
        match saved {
            Ok(Ok(units)) => {
                self.units = units;
                Ok(())
            }
            failed => {
                if let Ok(Err(e)) = failed {
                    tracing::warn!(error = %e, "the pedal units were not saved");
                }
                Err(ServiceError::Backend(
                    "the change is lost at the next start".into(),
                ))
            }
        }
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
