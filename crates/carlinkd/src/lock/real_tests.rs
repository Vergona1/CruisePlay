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
/// The ways to lock a unit.
const KINDS: [MadeUpLock; 3] = [
    MadeUpLock::AntiTheft,
    MadeUpLock::Curve,
    MadeUpLock::CurveOfMode,
];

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
    if kind != MadeUpLock::AntiTheft {
        s.lock.perform(PedalLockCommand::ProveCurve).await.unwrap();
    }
    s
}

#[tokio::test(start_paused = true)]
async fn it_locks_in_park_and_unlocks_in_any_gear() {
    for kind in KINDS {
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
        // The unit itself says that this mode works, so nothing is left to do.
        assert_eq!((status.note, status.trials), (None, vec![]));
        assert!(s.lock.live().kept.zeros.is_empty());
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
    for kind in KINDS {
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

const OWN: [u8; 5] = [0, 30, 55, 80, 100];

/// Locked in City by a curve that belongs to that mode, and left with the button on the unit.
async fn left_with_the_button(dir: &Path) -> Start {
    let s = ready(dir, MadeUpLock::CurveOfMode).await;
    s.unit.set_curve(PedalMode::City, OWN);
    s.arm().await.unwrap();
    assert_eq!(s.unit.curve_of(PedalMode::City), [0; 5]);
    s.unit.press(PedalMode::Sport, PedalLevel::BASE);
    s.until("open", |s| !s.shut).await;
    s
}

#[tokio::test(start_paused = true)]
async fn no_mode_keeps_the_curve_of_the_lock_after_the_button_on_the_unit() {
    let dir = tempfile::tempdir().unwrap();
    let s = left_with_the_button(dir.path()).await;
    s.gear(Gear::Drive);
    // As long as that mode gives nothing, no wish leads there.
    let mode = PedalMode::City;
    let favourite = PedalFavourite {
        mode,
        level: PedalLevel::BASE,
    };
    for command in [
        PedalCommand::SetMode { mode },
        PedalCommand::Apply { favourite },
    ] {
        let e = s.ask(command).await.unwrap_err();
        assert!(e.message().contains("no throttle"), "{e}");
    }
    assert!(s.pedal.change(Some(mode), None).await.is_err());
    let status = s.status();
    assert_eq!(status.note, Some(LockNote::NoThrottle));
    assert_eq!(status.trials, [1]);
    s.gear(Gear::Park);
    assert!(
        s.arm().await.is_err(),
        "the saved curve must not be replaced"
    );
    s.gear(Gear::Drive);
    // It gets its own curve back by itself, and the mode that is on is not touched.
    let status = s.until("put back", |s| s.note.is_none()).await;
    assert!(!status.shut && status.trials.is_empty());
    assert_eq!(s.unit.curve_of(mode), OWN);
    assert_eq!(s.unit.state().0, PedalMode::Sport);
    s.pedal.change(Some(mode), None).await.unwrap();
    assert!(!s.unit.is_barred() && !s.status().shut);
    // The next lock in another mode has its own saved curve.
    s.unit.press(PedalMode::Sport, PedalLevel::BASE);
    let sport = s.unit.curve_of(PedalMode::Sport);
    tokio::time::sleep(Duration::from_secs(1)).await;
    s.gear(Gear::Park);
    s.arm().await.unwrap();
    s.type_pin().await;
    s.until("open", |s| !s.shut).await;
    assert_eq!(s.unit.curve_of(PedalMode::Sport), sport);
    assert_eq!(s.unit.curve_of(mode), OWN);
}

#[tokio::test(start_paused = true)]
async fn a_mode_without_throttle_is_remembered_over_a_power_cut() {
    let dir = tempfile::tempdir().unwrap();
    let s = left_with_the_button(dir.path()).await;
    s.unit.set_awake(false);
    let s = s.again(dir.path()).await;
    assert!(!s.status().shut);
    assert_eq!(s.lock.hold().borrow().zeros, [(1, Some(PedalMode::City))]);
    // The saved curve is lost as well: then it gets a plain one, and the owner is told.
    s.lock.live().curves = Curves::default();
    s.unit.set_awake(true);
    let status = s.until("put back", |s| s.trials.is_empty()).await;
    assert_eq!(status.note, Some(LockNote::PlainCurve));
    assert!(s.unit.curve_of(PedalMode::City) != [0; 5]);
    assert_eq!(s.unit.state().0, PedalMode::Sport);
}

#[tokio::test(start_paused = true)]
async fn the_button_back_into_that_mode_shuts_again_and_the_pin_opens() {
    let dir = tempfile::tempdir().unwrap();
    let s = left_with_the_button(dir.path()).await;
    // Before the curve was put back.
    s.unit.press(PedalMode::City, PedalLevel::BASE);
    s.until("shut", |s| s.shut && s.unit == UnitLock::Locked)
        .await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(s.unit.is_barred(), "nobody typed the PIN");
    s.type_pin().await;
    s.until("open", |s| !s.shut).await;
    assert_eq!(s.unit.curve_of(PedalMode::City), OWN);
}

#[tokio::test(start_paused = true)]
async fn a_curve_that_was_chosen_meanwhile_stays() {
    let dir = tempfile::tempdir().unwrap();
    let s = left_with_the_button(dir.path()).await;
    let other = [0, 10, 20, 30, 40];
    s.unit.set_curve(PedalMode::City, other);
    s.until("looked at", |s| s.trials.is_empty()).await;
    assert_eq!(s.unit.curve_of(PedalMode::City), other);
}

#[tokio::test(start_paused = true)]
async fn after_an_unlocking_without_an_answer_the_pedal_is_not_called_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::AntiTheft).await;
    s.arm().await.unwrap();
    s.unit.set_air(Duration::from_millis(500));
    s.type_pin().await;
    while s.unit.is_barred() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    s.unit.set_awake(false);
    tokio::time::sleep(Duration::from_secs(150)).await;
    let status = s.status();
    assert!(status.shut && status.unit == UnitLock::Unknown);
    assert!(!status.confirmed);
    let s = s.again(dir.path()).await;
    assert!(s.status().shut && !s.status().confirmed, "also on the card");
}

#[tokio::test(start_paused = true)]
async fn park_that_is_lost_while_the_lock_is_in_the_air_takes_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::AntiTheft).await;
    s.unit.set_air(Duration::from_millis(2_800));
    let away = async {
        s.until("locking", |s| s.step == LockStep::Locking).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        s.gear(Gear::Drive);
        for _ in 0..1_000 {
            assert!(!s.unit.is_barred(), "locked in Drive");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let (done, ()) = tokio::join!(s.arm(), away);
    let e = done.unwrap_err();
    assert!(e.message().contains("left Park"), "{e}");
    s.until("open", |s| !s.shut && s.unit == UnitLock::Enabled)
        .await;
    assert!(!s.unit.is_barred());
}

#[tokio::test(start_paused = true)]
async fn a_lock_that_landed_when_park_was_lost_is_lifted_by_itself() {
    for kind in KINDS {
        let dir = tempfile::tempdir().unwrap();
        let s = ready(dir.path(), kind).await;
        let own = s.unit.curve();
        s.unit.set_air(Duration::from_millis(400));
        let away = async {
            while !s.unit.is_barred() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // Before the unit has said that it is locked.
            s.gear(Gear::Drive);
            let begin = Instant::now();
            while s.unit.is_barred() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(begin.elapsed() < Duration::from_secs(3), "{begin:?}");
        };
        let (done, ()) = tokio::join!(s.arm(), away);
        assert!(done.unwrap_err().message().contains("left Park"));
        s.until("open", |s| !s.shut).await;
        assert_eq!(s.unit.curve(), own);
    }
}

#[tokio::test(start_paused = true)]
async fn a_trial_changes_no_curve_after_park_was_lost() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::Curve).await;
    let own = s.unit.curve();
    s.unit.set_air(Duration::from_millis(1_000));
    let lock = s.lock.clone();
    let trial = tokio::spawn(async move { lock.perform(PedalLockCommand::ProveCurve).await });
    while s.unit.curve() == own {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let softer = s.unit.curve();
    s.gear(Gear::Drive);
    let e = trial.await.unwrap().unwrap_err();
    assert!(e.message().contains("in Park"), "{e}");
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert_eq!(s.unit.curve(), softer);
    assert_eq!(s.status().note, Some(LockNote::TrialCurve));
    s.gear(Gear::Park);
    s.until("put back", |s| s.trials.is_empty()).await;
    assert_eq!(s.unit.curve(), own);
}

#[tokio::test(start_paused = true)]
async fn the_curve_of_the_locked_unit_goes_to_no_other_one() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), MadeUpLock::Curve).await;
    s.arm().await.unwrap();
    s.unit.set_awake(false);
    s.stop.trigger();
    tokio::time::sleep(Duration::from_secs(5)).await;
    // An older list came back, with another unit only.
    let list = serde_json::json!({ "in_use": 2, "last_id": 2, "units": [
        { "id": 2, "address": "02:00:00:00:00:01", "serial": "012345", "name": "Other" }
    ]});
    std::fs::write(dir.path().join("pedal.json"), list.to_string()).unwrap();
    std::fs::remove_file(dir.path().join("pedal.copy.json")).unwrap();
    let other = MadeUpUnit::default();
    other.set_curve(PedalMode::City, OWN);
    other.set_awake(false);
    let s = start(dir.path(), other, MadeUpLock::Curve);
    s.gear(Gear::Drive);
    s.type_pin().await;
    // It wakes up in the middle of a try.
    tokio::time::sleep(Duration::from_millis(6_500)).await;
    s.unit.set_awake(true);
    let said = |s: &PedalLockStatus| s.trouble.as_deref() == Some(OTHER_UNIT);
    s.until("another one", said).await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(s.unit.curve_of(PedalMode::City), OWN);
    assert!(s.unit.written().iter().all(|bytes| bytes[0] != b'c'));
}

#[tokio::test(start_paused = true)]
async fn a_unit_that_is_not_on_the_card_is_not_locked() {
    let dir = tempfile::tempdir().unwrap();
    let s = start(dir.path(), MadeUpUnit::default(), MadeUpLock::AntiTheft);
    let files = ["pedal.json", "pedal.copy.json"].map(|name| dir.path().join(name));
    // A folder of that name takes no file.
    let block = || {
        for file in &files {
            std::fs::create_dir(file).unwrap();
            std::fs::write(file.join("x"), "x").unwrap();
        }
    };
    let free = || {
        files
            .iter()
            .for_each(|f| std::fs::remove_dir_all(f).unwrap())
    };
    while s.ask(PedalCommand::Look { on: true }).await.is_err() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut seen = s.pedal.watch();
    let found = seen.wait_for(|s| !s.found.is_empty()).await.unwrap().found[0].id;
    block();
    let add = PedalCommand::Add {
        found,
        serial: PedalSerial::new("012345"),
        name: "Truck".into(),
    };
    assert!(s.ask(add).await.is_err());
    s.until("works", |s| s.unit == UnitLock::Enabled).await;
    let set = PedalLockCommand::SetPin {
        pin: PedalPin::new(PIN),
        again: PedalPin::new(PIN),
        old: None,
    };
    s.lock.perform(set).await.unwrap();
    let e = s.arm().await.unwrap_err();
    assert_eq!(e.message(), NOT_SAVED);
    assert!(!s.unit.is_barred() && !s.status().shut);
    // The card takes it again: it is saved first, and then locked.
    free();
    s.arm().await.unwrap();
    let s = s.again(dir.path()).await;
    s.until("back", |s| s.unit == UnitLock::Locked).await;
    s.type_pin().await;
    s.until("open", |s| !s.shut).await;
    assert!(!s.unit.is_barred());
}

#[tokio::test(start_paused = true)]
async fn without_a_pin_nobody_wants_the_lock_and_the_mode_gets_its_curve_back() {
    let dir = tempfile::tempdir().unwrap();
    let s = left_with_the_button(dir.path()).await;
    let old = PedalPin::new(PIN);
    let remove = PedalLockCommand::RemovePin { old };
    s.lock.perform(remove).await.unwrap();
    s.unit.press(PedalMode::City, PedalLevel::BASE);
    s.until("locked", |s| s.unit == UnitLock::Locked).await;
    assert_eq!(s.status().note, Some(LockNote::NoThrottle));
    s.until("put back", |s| s.unit == UnitLock::Enabled).await;
    assert!(!s.status().shut);
    assert_eq!(s.unit.curve_of(PedalMode::City), OWN);
}
