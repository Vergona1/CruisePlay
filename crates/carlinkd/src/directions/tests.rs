use carlink_core::nav::Turn;
use carlink_core::{
    Config, DataSource, LinkStatus, ShellEvent, ShutdownHandle, VehicleReading, VehicleSample,
};

use super::*;

struct Rig {
    dir: tempfile::TempDir,
    vehicle: VehicleBus,
    stop: ShutdownHandle,
    shutdown: Shutdown,
}

impl Rig {
    fn new() -> Self {
        let (stop, shutdown) = ShutdownHandle::new();
        Self {
            dir: tempfile::tempdir().unwrap(),
            vehicle: VehicleBus::new(5_000),
            stop,
            shutdown,
        }
    }

    /// A start of the program `build`.
    fn start(&self, build: &str) -> Arc<Directions> {
        Directions::load_as(
            build.into(),
            self.dir.path(),
            self.vehicle.clone(),
            Arc::default(),
            self.shutdown.clone(),
        )
    }

    fn told(&self, sample: VehicleSample) {
        let reading = VehicleReading::now(DataSource::Iap2Location, sample);
        self.vehicle.apply(&reading);
    }

    /// What is on the card once all is written.
    async fn noted(&self, directions: &Directions) -> Option<Mark> {
        tokio::task::yield_now().await;
        let _one = directions.writing.lock().await;
        let bytes = fsutil::read_optional(&directions.file).unwrap()?;
        serde_json::from_slice::<Note>(&bytes).unwrap().mark
    }
}

/// A connection on which the first turns went out.
async fn trial(directions: &Arc<Directions>) -> u64 {
    let connection = directions.connect();
    assert!(directions.may_tell(connection).await);
    directions.told(connection);
    connection
}

const RESET: LinkDownReason = LinkDownReason::PeerReset;
const GONE: LinkDownReason = LinkDownReason::TransportClosed;

#[tokio::test(start_paused = true)]
async fn a_car_that_refuses_gets_no_turns_until_a_tap_or_another_build() {
    let rig = Rig::new();
    rig.told(VehicleSample::Gear(Gear::Drive));
    let first = rig.start("a");
    let connection = trial(&first).await;
    assert_eq!(rig.noted(&first).await, Some(Mark::Trying), "noted before");
    first.link_down(connection, &RESET);
    assert!(first.held());
    assert!(!first.may_tell(connection).await);
    assert_eq!(rig.noted(&first).await, Some(Mark::Held));

    // Also after a start, and it does not wear off.
    let again = rig.start("a");
    let connection = again.connect();
    assert!(!again.may_tell(connection).await);
    tokio::time::sleep(TRIAL).await;
    again.look(connection, Some(Instant::now() - TRIAL));
    assert!(again.held());

    // Another build may, and so may this one after a tap, at once.
    trial(&rig.start("b")).await;
    let build = rig.start("b");
    assert!(!build.held());
    again.try_again();
    assert!(!again.held());
    assert!(again.may_tell(connection).await);
}

#[tokio::test(start_paused = true)]
async fn what_ignition_off_does_too_costs_one_connection_and_then_a_second_trial() {
    let rig = Rig::new();
    let directions = rig.start("a");
    for (round, held) in [(1, false), (2, true)] {
        let connection = trial(&directions).await;
        directions.link_down(connection, &GONE);
        directions.broke(connection, Break::Unclear);
        directions.let_go(connection).await;
        assert_eq!(directions.held(), held, "round {round}");
        let mark = if held { Mark::Held } else { Mark::Paused };
        assert_eq!(rig.noted(&directions).await, Some(mark));

        let without = directions.connect();
        assert!(!directions.may_tell(without).await);
        // Too short to say anything.
        directions.look(without, Some(Instant::now()));
        assert_eq!(rig.noted(&directions).await, Some(mark));
        let streams = Some(Instant::now());
        tokio::time::sleep(TRIAL).await;
        directions.look(without, streams);
        assert!(!directions.may_tell(without).await, "from the next one on");
        let mark = if held { Mark::Held } else { Mark::OnceMore };
        assert_eq!(rig.noted(&directions).await, Some(mark));
        directions.let_go(without).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_power_cut_in_the_middle_of_a_trial_is_found_at_the_next_start() {
    let rig = Rig::new();
    trial(&rig.start("a")).await;
    let second = rig.start("a");
    let connection = second.connect();
    assert!(!second.held());
    assert!(!second.may_tell(connection).await);
    let streams = Some(Instant::now());
    tokio::time::sleep(TRIAL).await;
    second.look(connection, streams);
    assert_eq!(rig.noted(&second).await, Some(Mark::OnceMore));
    trial(&rig.start("a")).await;
    assert!(rig.start("a").held());
}

#[tokio::test(start_paused = true)]
async fn our_own_end_of_a_connection_says_nothing() {
    let rig = Rig::new();
    let directions = rig.start("a");
    let connection = trial(&directions).await;
    directions.link_down(connection, &LinkDownReason::Shutdown);
    directions.let_go(connection).await;
    assert_eq!(rig.noted(&directions).await, None);
    // What the old connection still says.
    directions.broke(connection, Break::Refused);
    assert_eq!(rig.noted(&directions).await, None);
    // The whole daemon stops, and CarPlay goes first.
    let connection = trial(&directions).await;
    rig.stop.trigger();
    directions.broke(connection, Break::Unclear);
    directions.let_go(connection).await;
    assert_eq!(rig.noted(&directions).await, None);
}

#[tokio::test(start_paused = true)]
async fn a_trial_is_passed_when_the_car_took_the_turns_and_carplay_goes_on() {
    let rig = Rig::new();
    let directions = rig.start("a");
    let connection = trial(&directions).await;
    tokio::time::sleep(TRIAL).await;
    directions.look(connection, None);
    assert_eq!(rig.noted(&directions).await, Some(Mark::Trying));
    directions.taken(connection);
    directions.look(connection, None);
    assert_eq!(rig.noted(&directions).await, None);

    // Later the ignition goes off, in whatever way.
    directions.told(connection);
    rig.told(VehicleSample::SpeedMps(0.0));
    directions.link_down(connection, &RESET);
    directions.link_down(connection, &GONE);
    assert_eq!(rig.noted(&directions).await, None);
    assert!(directions.may_tell(connection).await);
    // On the road a car that ends the link long after a turn has other reasons.
    rig.told(VehicleSample::Gear(Gear::Drive));
    tokio::time::sleep(RIGHT_AFTER).await;
    directions.link_down(connection, &RESET);
    assert_eq!(rig.noted(&directions).await, None);
    assert!(directions.may_tell(connection).await);
}

/// The trial of `connection` is passed.
async fn pass(directions: &Arc<Directions>, connection: u64) {
    directions.taken(connection);
    tokio::time::sleep(TRIAL).await;
    directions.look(connection, None);
    directions.told(connection);
}

/// A connection without turns that runs well.
async fn without_turns(directions: &Arc<Directions>) {
    let without = directions.connect();
    assert!(!directions.may_tell(without).await);
    let streams = Some(Instant::now());
    tokio::time::sleep(TRIAL).await;
    directions.look(without, streams);
    directions.let_go(without).await;
}

#[tokio::test(start_paused = true)]
async fn a_single_break_on_the_road_after_the_trial_does_not_stop_turns_for_good() {
    let rig = Rig::new();
    rig.told(VehicleSample::Gear(Gear::Drive));
    for proven in [true, false] {
        let mut directions = rig.start(if proven { "a" } else { "b" });
        let connection = trial(&directions).await;
        pass(&directions, connection).await;
        directions.link_down(connection, &RESET);
        // The rest of the same break.
        directions.broke(connection, Break::Unclear);
        directions.link_down(connection, &RESET);
        directions.let_go(connection).await;
        assert!(!directions.held());
        assert_eq!(rig.noted(&directions).await, Some(Mark::Paused));

        without_turns(&directions).await;
        assert_eq!(rig.noted(&directions).await, Some(Mark::OnceMore));
        // The first break is remembered over a start, until turns went on for long.
        directions = rig.start(if proven { "a" } else { "b" });
        let connection = trial(&directions).await;
        pass(&directions, connection).await;
        if proven {
            tokio::time::sleep(PROVEN).await;
            directions.look(connection, None);
            directions.told(connection);
        }
        directions.link_down(connection, &RESET);
        assert_eq!(directions.held(), !proven);
        // The next round has the same file: this one has to be done with it.
        let mark = if proven { Mark::Paused } else { Mark::Held };
        assert_eq!(rig.noted(&directions).await, Some(mark));
    }
}

#[tokio::test(start_paused = true)]
async fn a_car_that_leaves_right_after_a_turn_on_the_road_counts_too() {
    let rig = Rig::new();
    let directions = rig.start("a");
    let connection = trial(&directions).await;
    pass(&directions, connection).await;
    rig.told(VehicleSample::SpeedMps(20.0));
    directions.link_down(connection, &GONE);
    assert_eq!(rig.noted(&directions).await, Some(Mark::Paused));
}

#[tokio::test(start_paused = true)]
async fn a_tap_after_a_break_tries_again_and_can_pass() {
    let rig = Rig::new();
    let directions = rig.start("a");
    let connection = trial(&directions).await;
    // Said once for each link, before CarPlay lost its picture.
    directions.taken(connection);
    directions.broke(connection, Break::Unclear);
    directions.try_again();
    assert!(directions.may_tell(connection).await);
    directions.told(connection);
    tokio::time::sleep(TRIAL).await;
    directions.look(connection, None);
    assert_eq!(rig.noted(&directions).await, None);
}

#[tokio::test(start_paused = true)]
async fn a_link_that_the_car_starts_over_has_a_new_trial() {
    let rig = Rig::new();
    let directions = rig.start("a");
    let connection = trial(&directions).await;
    pass(&directions, connection).await;
    directions.restarted(connection);
    assert!(directions.may_tell(connection).await);
    assert_eq!(rig.noted(&directions).await, Some(Mark::Trying));
    directions.told(connection);
    directions.restarted(connection);
    assert!(!directions.may_tell(connection).await);
    assert_eq!(rig.noted(&directions).await, Some(Mark::Paused));
}

#[tokio::test(start_paused = true)]
async fn a_route_that_ends_while_its_trial_is_noted_was_none() {
    let rig = Rig::new();
    let directions = rig.start("a");
    let connection = directions.connect();
    assert!(directions.may_tell(connection).await);
    directions.untold(connection);
    assert_eq!(rig.noted(&directions).await, None);
    assert!(directions.may_tell(connection).await);
    directions.told(connection);
    directions.untold(connection);
    assert_eq!(rig.noted(&directions).await, Some(Mark::Trying));
}

#[tokio::test(start_paused = true)]
async fn in_park_a_car_that_ends_the_link_may_just_be_switched_off() {
    let rig = Rig::new();
    let directions = rig.start("a");
    rig.told(VehicleSample::Gear(Gear::Park));
    let connection = trial(&directions).await;
    directions.link_down(connection, &RESET);
    assert_eq!(rig.noted(&directions).await, Some(Mark::Paused));
}

#[tokio::test(start_paused = true)]
async fn without_a_note_on_the_card_no_turns_go_out() {
    let rig = Rig::new();
    let file = rig.dir.path().join("file");
    std::fs::write(&file, "").unwrap();
    let vehicle = rig.vehicle.clone();
    let stop = rig.shutdown.clone();
    let directions = Directions::load_as("a".into(), &file, vehicle, Arc::default(), stop);
    let connection = directions.connect();
    assert!(!directions.may_tell(connection).await);
    assert!(!directions.may_tell(connection).await);
    assert!(!directions.held());
}

/// A teller, and everything around it.
struct Telling {
    rig: Rig,
    directions: Arc<Directions>,
    source: watch::Sender<Option<Guidance>>,
    wanted: watch::Sender<bool>,
    settings: watch::Sender<Arc<Config>>,
    events: EventBus,
    hub: Arc<Hub>,
    told: mpsc::Receiver<Iap2Command>,
}

fn link(phase: LinkPhase) -> LinkStatus {
    LinkStatus {
        phase,
        detail: None,
        attempt: 0,
    }
}

impl Telling {
    fn start(demo: bool, room: usize) -> Self {
        let rig = Rig::new();
        let directions = rig.start("a");
        let (source, routes) = watch::channel(None);
        let (wanted, wants) = watch::channel(false);
        let (settings, current) = watch::channel(Arc::new(Config::default()));
        let (commands, told) = mpsc::channel(room);
        let (events, hub) = (EventBus::default(), Hub::new(20));
        let teller = Teller {
            directions: directions.clone(),
            connection: directions.connect(),
            hub: hub.clone(),
            events: events.clone(),
            settings: current.into(),
            demo,
            wanted: wants,
            commands,
        };
        tokio::spawn(teller.run(routes));
        Self {
            rig,
            directions,
            source,
            wanted,
            settings,
            events,
            hub,
            told,
        }
    }

    async fn phase(&self, phase: LinkPhase) {
        // The teller listens before anything is told.
        tokio::time::sleep(Duration::from_millis(10)).await;
        self.hub.show(ShellEvent::Link(link(phase)));
        self.events.publish(CoreEvent::Link(link(phase)));
    }

    /// Every route the car is told in the next moment.
    async fn routes(&mut self) -> Vec<Option<Guidance>> {
        let mut routes = Vec::new();
        let until = Instant::now() + Duration::from_millis(1_500);
        while let Ok(Some(command)) = tokio::time::timeout_at(until, self.told.recv()).await {
            if let Iap2Command::RouteGuidance(route) = command {
                routes.push(route);
            }
        }
        routes
    }
}

fn at(metres: u32) -> Option<Guidance> {
    Some(Guidance {
        turns: vec![Turn::default()],
        metres_to_turn: Some(metres),
        ..Guidance::default()
    })
}

#[tokio::test(start_paused = true)]
async fn turns_go_out_once_carplay_has_a_picture_and_the_car_asks() {
    let mut t = Telling::start(false, 16);
    t.source.send_replace(at(300));
    t.wanted.send_replace(true);
    assert_eq!(t.routes().await, [], "no picture yet");
    assert_eq!(t.rig.noted(&t.directions).await, None);
    t.phase(LinkPhase::Streaming).await;
    assert_eq!(t.routes().await, [at(300)]);
    // An unchanged one keeps the route alive; without the source it is not told.
    t.source.send_replace(at(300));
    assert_eq!(t.routes().await, [at(300)]);
    assert_eq!(t.routes().await, []);
    t.source.send_replace(None);
    assert_eq!(t.routes().await, [None]);
    t.source.send_replace(None);
    assert_eq!(t.routes().await, []);
    t.wanted.send_replace(false);
    t.source.send_replace(at(200));
    assert_eq!(t.routes().await, []);
    t.wanted.send_replace(true);
    assert_eq!(t.routes().await, [at(200)]);
    // The source is gone, for example after a crash.
    drop(std::mem::replace(&mut t.source, watch::Sender::new(None)));
    assert_eq!(t.routes().await, [None]);
}

#[tokio::test(start_paused = true)]
async fn the_switch_works_without_a_restart() {
    let mut t = Telling::start(false, 16);
    t.wanted.send_replace(true);
    t.source.send_replace(at(300));
    t.phase(LinkPhase::Streaming).await;
    assert_eq!(t.routes().await, [at(300)]);
    let mut off = Config::default();
    off.iap2.guidance = false;
    t.settings.send_replace(Arc::new(off));
    assert_eq!(t.routes().await, [None]);
    t.source.send_replace(at(200));
    assert_eq!(t.routes().await, []);
    t.settings.send_replace(Arc::default());
    assert_eq!(t.routes().await, [at(200)]);
    // Other units, also at once.
    let mut metric = Config::default();
    metric.general.units = Units::Metric;
    t.settings.send_replace(Arc::new(metric));
    let first = t.told.recv().await;
    assert!(matches!(first, Some(Iap2Command::MetricUnits(true))));
    // The made-up route has a switch of its own.
    let mut t = Telling::start(true, 16);
    let mut off = Config::default();
    off.iap2.guidance = false;
    t.settings.send_replace(Arc::new(off));
    t.wanted.send_replace(true);
    t.source.send_replace(at(300));
    t.phase(LinkPhase::Streaming).await;
    assert_eq!(t.routes().await, [at(300)]);
}

/// What the log gets on this thread.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn the_log_says_once_that_a_route_is_not_told_because_of_the_switch() {
    let lines = Lines::default();
    let writer = lines.clone();
    let log = tracing_subscriber::fmt().with_writer(move || writer.clone());
    let _log = tracing::subscriber::set_default(log.finish());
    let said = || {
        let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        text.matches(SWITCHED_OFF).count()
    };
    let switched = |on| {
        let mut cfg = Config::default();
        cfg.iap2.guidance = on;
        Arc::new(cfg)
    };

    let mut t = Telling::start(false, 16);
    t.settings.send_replace(switched(false));
    t.wanted.send_replace(true);
    t.phase(LinkPhase::Streaming).await;
    assert_eq!(t.routes().await, []);
    assert_eq!(said(), 0, "there is no route");
    for metres in [300, 200, 100] {
        t.source.send_replace(at(metres));
        assert_eq!(t.routes().await, []);
    }
    assert_eq!(said(), 1);
    assert_eq!(t.rig.noted(&t.directions).await, None, "no trial");
    // Switched on they go out at once, and off again it is news.
    t.settings.send_replace(switched(true));
    assert_eq!(t.routes().await, [at(100)]);
    assert_eq!(said(), 1);
    t.settings.send_replace(switched(false));
    assert_eq!(t.routes().await, [None]);
    assert_eq!(said(), 2);
}

#[tokio::test(start_paused = true)]
async fn carplay_that_ends_right_after_the_first_turns_goes_on_without_them() {
    let mut t = Telling::start(false, 16);
    t.wanted.send_replace(true);
    t.source.send_replace(at(300));
    t.phase(LinkPhase::Streaming).await;
    assert_eq!(t.routes().await, [at(300)]);
    t.phase(LinkPhase::Backoff).await;
    assert_eq!(t.routes().await, [None]);
    assert_eq!(t.rig.noted(&t.directions).await, Some(Mark::Paused));
    t.phase(LinkPhase::Streaming).await;
    t.source.send_replace(at(200));
    assert_eq!(t.routes().await, []);
    // A tap tries again on the same connection.
    t.directions.try_again();
    assert_eq!(t.routes().await, [at(200)]);
    assert_eq!(t.rig.noted(&t.directions).await, Some(Mark::Trying));
}

#[tokio::test(start_paused = true)]
async fn turns_leave_room_in_the_queue_and_are_told_later() {
    let mut t = Telling::start(false, SPARE + 1);
    t.wanted.send_replace(true);
    t.phase(LinkPhase::Streaming).await;
    // The units take the only place that is for turns.
    t.source.send_replace(at(300));
    tokio::time::sleep(5 * STEP).await;
    t.source.send_replace(at(200));
    tokio::time::sleep(5 * STEP).await;
    assert_eq!(t.told.len(), 1);
    assert_eq!(t.routes().await, [at(200)], "only the newest");
}
