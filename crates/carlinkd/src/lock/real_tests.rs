//! The rules together with the real service of the pedal (`carlink-pedal`), which speaks to
//! its made-up unit. Everything between is as in the truck, but for the radio.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::settings::Settings;
use carlink_core::vehicle::{VehicleReading, VehicleSample};
use carlink_core::{
    Config, PedalCommand, PedalControl, PedalFavourite, PedalLevel, PedalLink, PedalMode,
    PedalSerial, ShutdownHandle,
};
use carlink_pedal::made_up::{MadeUpLock, MadeUpUnit, MadeUpWire};
use carlink_pedal::{Pedal, PedalDeps, PhoneNow};

const PIN: &str = "4711";

/// One start of the Pi. The unit and the folder outlive it.
struct Start {
    lock: Arc<PedalLock>,
    pedal: Pedal,
    settings: Arc<Settings>,
    unit: MadeUpUnit,
    kind: MadeUpLock,
    truck: VehicleBus,
    phone: watch::Sender<PhoneNow>,
    hub: Arc<Hub>,
    stop: ShutdownHandle,
}

fn start(dir: &Path, unit: MadeUpUnit, kind: MadeUpLock) -> Start {
    let mut cfg = Config::default();
    cfg.general.data_dir = dir.to_path_buf();
    cfg.pedal.units_path = dir.join("pedal.json");
    cfg.pedal.enabled = true;
    let settings = Arc::new(Settings::new(Arc::new(cfg), Default::default()));
    let (hub, truck) = (Hub::new(20), VehicleBus::new(10_000));
    let (stop, shutdown) = ShutdownHandle::new();
    let file = dir.join("reset.txt");
    let lock = PedalLock::load_as(hub.clone(), truck.clone(), dir, file, || 10, false);
    let phone = watch::Sender::new(PhoneNow::default());
    let deps = PedalDeps {
        settings: settings.watch(),
        wire: Some(Arc::new(MadeUpWire { lock: kind })),
        radio: Some(Arc::new(unit.clone())),
        phone: phone.subscribe(),
        hold: lock.hold(),
    };
    let pedal = carlink_pedal::start(deps, shutdown.clone());
    lock.attach(Arc::new(pedal.clone()));
    tokio::spawn(lock.clone().run(shutdown));
    let start = Start {
        lock,
        pedal,
        settings,
        unit,
        kind,
        truck,
        phone,
        hub,
        stop,
    };
    start.gear(Gear::Park);
    start
}

impl Start {
    fn gear(&self, gear: Gear) {
        let sample = VehicleSample::Gear(gear);
        let reading = VehicleReading::now(DataSource::Iap2Location, sample);
        self.truck.apply(&reading);
    }

    fn status(&self) -> PedalLockStatus {
        self.hub.read(|s| s.pedal_lock.clone())
    }

    async fn until(&self, what: &str, is: impl Fn(&PedalLockStatus) -> bool) -> PedalLockStatus {
        for _ in 0..6_000 {
            let status = self.status();
            if is(&status) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "never {what}: {:?} {:?}",
            self.status(),
            self.pedal.status()
        );
    }

    /// As the screen asks for it.
    async fn ask(&self, command: PedalCommand) -> ServiceResult<()> {
        crate::pedal::perform(&self.pedal, &self.settings, &self.lock, command).await
    }

    async fn remove(&self, id: u32, with_trial: bool) -> ServiceResult<()> {
        self.ask(PedalCommand::Remove { id, with_trial }).await
    }

    async fn arm(&self) -> ServiceResult<()> {
        self.lock.perform(PedalLockCommand::BeginArm).await?;
        let pin = PedalPin::new(PIN);
        self.lock.perform(PedalLockCommand::Arm { pin }).await
    }

    async fn type_pin(&self) {
        let pin = Some(PedalPin::new(PIN));
        let disarm = PedalLockCommand::Disarm { pin };
        self.lock.perform(disarm).await.unwrap();
    }

    /// The power is cut and comes back.
    async fn again(self, dir: &Path) -> Self {
        self.stop.trigger();
        tokio::time::sleep(Duration::from_secs(5)).await;
        start(dir, self.unit, self.kind)
    }

    /// Adds the unit that is found, as the page does.
    async fn add(&self) -> u32 {
        while self.ask(PedalCommand::Look { on: true }).await.is_err() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut status = self.pedal.watch();
        let found = status
            .wait_for(|s| !s.found.is_empty())
            .await
            .unwrap()
            .found[0]
            .id;
        self.ask(PedalCommand::Look { on: false }).await.unwrap();
        let add = PedalCommand::Add {
            found,
            serial: PedalSerial::new("012345"),
            name: "Truck".into(),
        };
        self.ask(add).await.unwrap();
        let ready = status.wait_for(|s| s.link == PedalLink::Ready).await;
        ready.unwrap().units.last().unwrap().id
    }
}

/// With the unit, a PIN and, for curves, the trial.
async fn ready(dir: &Path, kind: MadeUpLock) -> Start {
    let s = start(dir, MadeUpUnit::default(), kind);
    s.add().await;
    s.until("works", |s| s.unit == UnitLock::Enabled).await;
    let set = PedalLockCommand::SetPin {
        pin: PedalPin::new(PIN),
        again: PedalPin::new(PIN),
        old: None,
    };
    s.lock.perform(set).await.unwrap();
    if kind == MadeUpLock::Curve {
        s.lock.perform(PedalLockCommand::ProveCurve).await.unwrap();
    }
    s
}

#[tokio::test(start_paused = true)]
async fn it_locks_in_park_and_unlocks_in_any_gear() {
    for kind in [MadeUpLock::AntiTheft, MadeUpLock::Curve] {
        let dir = tempfile::tempdir().unwrap();
        let s = ready(dir.path(), kind).await;
        let own = s.unit.curve();
        for other in [Gear::Drive, Gear::Reverse, Gear::Neutral, Gear::Unknown] {
            s.gear(other);
            assert!(s.arm().await.is_err(), "{other:?}");
        }
        assert!(!s.unit.is_barred() && !s.status().shut);
        s.gear(Gear::Park);
        s.arm().await.unwrap();
        let status = s.status();
        assert!(status.shut && status.confirmed && status.made_up);
        assert_eq!((status.unit, s.unit.is_barred()), (UnitLock::Locked, true));
        s.gear(Gear::Drive);
        s.type_pin().await;
        let status = s.until("open", |s| !s.shut).await;
        assert_eq!(status.unit, UnitLock::Enabled);
        assert_eq!((s.unit.curve(), s.unit.is_barred()), (own, false));
    }
}

#[tokio::test(start_paused = true)]
async fn a_unit_nobody_knows_how_to_lock_stays_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let s = start(dir.path(), MadeUpUnit::default(), MadeUpLock::Unknown);
    s.add().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let status = s.status();
    assert_eq!(status.ability, LockAbility::Unknown);
    let why = status.cannot_arm.unwrap();
    assert!(why.contains("not known yet"), "{why}");
    assert!(s.arm().await.is_err());
    assert!(!s.unit.is_barred());
}

#[tokio::test(start_paused = true)]
async fn park_that_is_lost_on_the_way_to_the_radio_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::AntiTheft).await;
    s.unit.stall(Duration::from_secs(1));
    let away = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        s.gear(Gear::Drive);
    };
    let (done, ()) = tokio::join!(s.arm(), away);
    let e = done.unwrap_err();
    assert!(e.message().contains("Park"), "{e}");
    s.until("open", |s| !s.shut && s.unit == UnitLock::Enabled)
        .await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(!s.unit.is_barred() && !s.status().shut);
}

#[tokio::test(start_paused = true)]
async fn a_lock_that_the_radio_kept_too_long_is_never_delivered() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::AntiTheft).await;
    s.unit.set_air(Duration::from_secs(20));
    assert!(s.arm().await.is_err());
    s.unit.set_air(Duration::from_millis(80));
    s.until("open", |s| !s.shut && s.unit == UnitLock::Enabled)
        .await;
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(!s.unit.is_barred() && !s.status().shut);
}

#[tokio::test(start_paused = true)]
async fn a_locked_unit_that_comes_back_is_still_locked() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::AntiTheft).await;
    s.arm().await.unwrap();
    for _ in 0..2 {
        s.unit.set_awake(false);
        // The connection is over, so nobody knows. The page stays.
        let status = s.until("unknown", |s| s.unit == UnitLock::Unknown).await;
        assert!(status.shut && status.confirmed);
        tokio::time::sleep(Duration::from_secs(300)).await;
        s.unit.set_awake(true);
        let status = s.until("back", |s| s.unit == UnitLock::Locked).await;
        assert!(status.shut);
    }
    // Its own button is another way out.
    s.unit.bar(false);
    s.until("open", |s| !s.shut).await;
}

#[tokio::test(start_paused = true)]
async fn after_a_start_beside_the_music_of_the_phone_the_pin_still_unlocks() {
    for kind in [MadeUpLock::AntiTheft, MadeUpLock::Curve] {
        let dir = tempfile::tempdir().unwrap();
        let s = ready(dir.path(), kind).await;
        let own = s.unit.curve();
        s.arm().await.unwrap();
        s.unit.set_awake(false);
        let s = s.again(dir.path()).await;
        // Before anything is heard of the unit.
        assert!(s.lock.shut().is_shut());
        s.phone.send_replace(PhoneNow {
            music: true,
            connected: true,
            ..PhoneNow::default()
        });
        tokio::time::sleep(Duration::from_secs(200)).await;
        s.unit.set_awake(true);
        s.until("back", |s| s.unit == UnitLock::Locked).await;
        // It is gone again while the PIN is typed: the PIN has it searched at once.
        s.unit.set_awake(false);
        s.until("unknown", |s| s.unit == UnitLock::Unknown).await;
        s.type_pin().await;
        s.until("trying", |s| s.step == LockStep::Unlocking).await;
        s.unit.set_awake(true);
        let begin = Instant::now();
        s.until("open", |s| !s.shut).await;
        assert!(begin.elapsed() < Duration::from_secs(30), "{begin:?}");
        assert_eq!((s.unit.curve(), s.unit.is_barred()), (own, false));
    }
}

#[tokio::test(start_paused = true)]
async fn the_right_pin_goes_before_a_call() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::AntiTheft).await;
    s.arm().await.unwrap();
    s.unit.set_awake(false);
    s.until("unknown", |s| s.unit == UnitLock::Unknown).await;
    s.phone.send_replace(PhoneNow {
        in_call: true,
        connected: true,
        ..PhoneNow::default()
    });
    s.unit.set_awake(true);
    s.type_pin().await;
    s.until("open", |s| !s.shut).await;
}

#[tokio::test(start_paused = true)]
async fn while_it_is_locked_no_wish_reaches_the_unit() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::AntiTheft).await;
    s.arm().await.unwrap();
    let mode = PedalMode::Sport;
    let favourite = PedalFavourite {
        mode,
        level: PedalLevel::new(2).unwrap(),
    };
    let before = s.unit.state();
    for command in [
        PedalCommand::SetMode { mode },
        PedalCommand::Apply { favourite },
        PedalCommand::Seek,
        PedalCommand::Look { on: true },
        PedalCommand::Use { id: 1 },
        PedalCommand::AddFavourite { favourite },
    ] {
        assert!(s.ask(command.clone()).await.is_err(), "{command:?}");
    }
    // What the assistant has.
    let inner: Arc<dyn PedalControl> = Arc::new(s.pedal.clone());
    let assistant = people::Closed::new(inner, s.lock.shut());
    assert!(assistant.change(Some(mode), None).await.is_err());
    assert_eq!(assistant.status(), Default::default());
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(s.unit.state(), before);
    s.type_pin().await;
    s.until("open", |s| !s.shut).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(s.unit.state(), before, "nothing comes later either");
    assistant.change(Some(mode), None).await.unwrap();
    assert_eq!(s.unit.state().0, mode);
}

#[tokio::test(start_paused = true)]
async fn a_tap_while_it_is_being_locked_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::AntiTheft).await;
    let before = s.unit.state();
    s.unit.stall(Duration::from_millis(800));
    let mode = PedalMode::Sport;
    let tap = async {
        s.until("locking", |s| s.step == LockStep::Locking).await;
        s.ask(PedalCommand::SetMode { mode }).await
    };
    let (locked, tapped) = tokio::join!(s.arm(), tap);
    locked.unwrap();
    assert!(tapped.is_err());
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!((s.unit.state(), s.unit.is_barred()), (before, true));
}

#[tokio::test(start_paused = true)]
async fn a_locked_unit_stays_in_the_list_and_a_removed_one_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::Curve).await;
    s.arm().await.unwrap();
    assert_eq!(s.status().locked_units, [1]);
    assert!(s.remove(1, true).await.is_err());
    // The list is damaged and nobody can read it: the unit is still known from the copy.
    std::fs::write(dir.path().join("pedal.json"), b"?").unwrap();
    let s = s.again(dir.path()).await;
    s.until("back", |s| s.unit == UnitLock::Locked).await;
    s.type_pin().await;
    s.until("open", |s| !s.shut).await;
    assert!(s.lock.live().curves.of.contains_key(&1));
    s.remove(1, false).await.unwrap();
    assert!(s.lock.live().curves.of.is_empty());
    assert_eq!(s.pedal.status().units, []);
}

#[tokio::test(start_paused = true)]
async fn a_unit_with_the_curve_of_a_trial_is_removed_only_on_purpose() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::Curve).await;
    // The power goes in the middle of a trial.
    s.unit.set_air(Duration::from_millis(400));
    let lock = s.lock.clone();
    let trial = tokio::spawn(async move { lock.perform(PedalLockCommand::ProveCurve).await });
    let open = |lock: &PedalLock| lock.live().curves.of.values().any(|c| c.open);
    while !open(&s.lock) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    s.unit.set_awake(false);
    let _ = trial.await.unwrap();
    let s = s.again(dir.path()).await;
    assert_eq!(s.status().trials, [1]);
    // The service has read its list.
    let mut status = s.pedal.watch();
    let listed = status.wait_for(|s| !s.units.is_empty()).await;
    drop(listed.unwrap());
    let e = s.remove(1, false).await.unwrap_err();
    assert!(e.message().contains("trial"), "{e}");
    s.remove(1, true).await.unwrap();
    assert!(s.status().trials.is_empty());
    s.unit.set_air(Duration::from_millis(80));
    s.unit.set_awake(true);
    // The next one gets a number of its own.
    assert_eq!(s.add().await, 2);
}
