//! The rules, with a made-up unit and a made-up truck.
#![allow(clippy::unwrap_used)]

use super::made_up::MadeUpUnit;
use super::*;
use carlink_core::ShutdownHandle;
use carlink_core::vehicle::{VehicleReading, VehicleSample};
use std::sync::atomic::Ordering::SeqCst;

const PIN: &str = "4711";

/// One start of the Pi.
struct Start {
    lock: Arc<PedalLock>,
    unit: Arc<MadeUpUnit>,
    truck: VehicleBus,
    hub: Arc<Hub>,
    stop: ShutdownHandle,
    shutdown: Shutdown,
}

fn gear(truck: &VehicleBus, gear: Gear) {
    from(truck, DataSource::Iap2Location, gear);
}

fn from(truck: &VehicleBus, source: DataSource, gear: Gear) {
    truck.apply(&VehicleReading::now(source, VehicleSample::Gear(gear)));
}

fn unit(ability: LockAbility) -> Arc<MadeUpUnit> {
    Arc::new(MadeUpUnit::new(ability, Duration::from_millis(300)))
}

fn start(dir: &Path, unit: &Arc<MadeUpUnit>) -> Start {
    let (hub, truck) = (Hub::new(20), VehicleBus::new(10_000));
    gear(&truck, Gear::Park);
    let file = dir.join("reset.txt");
    let lock = PedalLock::load_as(hub.clone(), truck.clone(), dir, file, || 10);
    lock.attach(unit.clone());
    let (stop, shutdown) = ShutdownHandle::new();
    let unit = unit.clone();
    Start {
        lock,
        unit,
        truck,
        hub,
        stop,
        shutdown,
    }
}

impl Start {
    fn run(self) -> Self {
        tokio::spawn(self.lock.clone().run(self.shutdown.clone()));
        self
    }

    fn status(&self) -> PedalLockStatus {
        self.hub.read(|s| s.pedal_lock.clone())
    }

    fn is_shut(&self) -> bool {
        assert_eq!(self.lock.shut().is_shut(), self.status().shut);
        self.status().shut
    }

    async fn set_pin(&self) {
        self.lock.perform(set(PIN, PIN, None)).await.unwrap();
    }

    async fn arm(&self) -> ServiceResult<()> {
        self.lock.perform(PedalLockCommand::BeginArm).await?;
        self.lock.perform(arm(PIN)).await
    }

    async fn disarm(&self, pin: &str) -> ServiceResult<()> {
        let pin = Some(PedalPin::new(pin));
        self.lock.perform(PedalLockCommand::Disarm { pin }).await
    }

    /// Something has gone out to the unit.
    async fn is_told(&self) {
        for _ in 0..1_000 {
            if !self.unit.told.lock().unwrap().is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("nothing was sent: {:?}", self.status());
    }

    fn told(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.unit.told.lock().unwrap())
    }

    /// The power is cut.
    async fn cut(self) {
        self.stop.trigger();
        tokio::task::yield_now().await;
    }
}

fn set(pin: &str, again: &str, old: Option<&str>) -> PedalLockCommand {
    PedalLockCommand::SetPin {
        pin: PedalPin::new(pin),
        again: PedalPin::new(again),
        old: old.map(PedalPin::new),
    }
}

fn arm(pin: &str) -> PedalLockCommand {
    PedalLockCommand::Arm {
        pin: PedalPin::new(pin),
    }
}

/// Lets the tasks look at the news.
async fn a_moment() {
    tokio::time::sleep(Duration::from_millis(1_500)).await;
}

/// With a PIN and, for curves, with the trial done.
async fn ready(dir: &Path, ability: LockAbility) -> Start {
    let s = start(dir, &unit(ability)).run();
    a_moment().await;
    s.set_pin().await;
    if ability == LockAbility::Curve {
        s.lock.perform(PedalLockCommand::ProveCurve).await.unwrap();
        assert_eq!(s.told(), ["curve", "curve"]);
    }
    s
}

#[tokio::test(start_paused = true)]
async fn the_pin_is_set_twice_and_changed_only_with_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let s = start(dir.path(), &unit(LockAbility::AntiTheft)).run();
    assert!(s.lock.perform(set("123", "123", None)).await.is_err());
    assert!(s.lock.perform(set("1234", "1235", None)).await.is_err());
    assert!(!s.status().has_pin);
    s.set_pin().await;
    assert!(s.status().has_pin);
    assert!(s.lock.perform(set("9999", "9999", None)).await.is_err());
    assert!(
        s.lock
            .perform(set("9999", "9999", Some("0000")))
            .await
            .is_err()
    );
    assert_eq!(s.status().tries_left, 4, "a wrong old PIN is a wrong try");
    s.lock
        .perform(set("9999", "9999", Some(PIN)))
        .await
        .unwrap();
    assert_eq!(s.status().tries_left, 5);
    let remove = |old| PedalLockCommand::RemovePin {
        old: PedalPin::new(old),
    };
    assert!(s.lock.perform(remove(PIN)).await.is_err());
    s.lock.perform(remove("9999")).await.unwrap();
    assert!(!s.status().has_pin);
    assert!(s.arm().await.is_err(), "nothing locks without a PIN");
    // Neither file knows the digits.
    s.set_pin().await;
    for name in ["pedal_lock.json", "pedal_lock.copy.json"] {
        let text = std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert!(!text.contains(&format!("\"{PIN}\"")));
    }
}

#[tokio::test(start_paused = true)]
async fn locking_and_unlocking_with_each_kind_of_unit() {
    for ability in [LockAbility::AntiTheft, LockAbility::Curve] {
        let dir = tempfile::tempdir().unwrap();
        let s = ready(dir.path(), ability).await;
        let usual = s.unit.read_curve().await.unwrap();
        s.arm().await.unwrap();
        assert!(s.is_shut());
        let now = s.status();
        assert!(now.confirmed && now.unit == UnitLock::Locked && now.trouble.is_none());
        assert!(s.unit.read_curve().await.unwrap().gives_nothing);
        assert_eq!(s.told(), ["lock"]);
        // In any gear.
        gear(&s.truck, Gear::Drive);
        assert!(s.disarm("0000").await.is_err());
        assert!(s.told().is_empty(), "a wrong PIN sends nothing");
        s.disarm(PIN).await.unwrap();
        a_moment().await;
        assert!(!s.is_shut());
        assert_eq!(s.told(), ["unlock"]);
        assert_eq!(s.unit.read_curve().await.unwrap(), usual);
        assert!(s.lock.live().kept.held.is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn the_waits_grow_and_a_right_pin_ends_them() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.arm().await.unwrap();
    for left in (1..5).rev() {
        assert!(s.disarm("0000").await.is_err());
        assert_eq!((s.status().tries_left, s.status().wait_s), (left, None));
    }
    for wait in [30, 60, 300, 900, 3_600, 3_600] {
        assert!(s.disarm("0000").await.is_err());
        assert_eq!(s.status().wait_s, Some(wait));
        assert_eq!(s.status().wait_of_s, Some(wait));
        // The right one does not count either, and none makes it longer.
        let wrong = s.lock.live().kept.wrong;
        assert!(s.disarm(PIN).await.is_err());
        assert!(s.disarm("0000").await.is_err());
        assert_eq!(s.lock.live().kept.wrong, wrong);
        tokio::time::sleep(Duration::from_secs(u64::from(wait) - 1)).await;
        assert!(s.disarm(PIN).await.is_err());
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(s.status().wait_s, None);
    }
    assert!(s.told() == ["lock"] && s.is_shut());
    s.disarm(PIN).await.unwrap();
    a_moment().await;
    assert!(!s.is_shut());
    assert_eq!(s.status().tries_left, 5);
}

#[tokio::test(start_paused = true)]
async fn a_try_is_on_the_card_before_its_answer_and_a_cut_begins_the_wait_again() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.arm().await.unwrap();
    for wrong in 1..=6 {
        // Pulled out as soon as the answer is there: nothing is won with it.
        assert!(s.disarm("0000").await.is_err());
        assert_eq!(Files::new(dir.path()).read().wrong, wrong);
        tokio::time::sleep(Duration::from_secs(u64::from(
            s.status().wait_s.unwrap_or(0),
        )))
        .await;
    }
    s.disarm("0000").await.unwrap_err();
    tokio::time::sleep(Duration::from_secs(200)).await;
    // What is shown is at most a second old.
    assert!(matches!(s.status().wait_s, Some(100 | 101)));
    let unit = s.unit.clone();
    s.cut().await;
    let s = start(dir.path(), &unit).run();
    assert_eq!(s.status().wait_s, Some(300), "from its beginning");
    assert!(s.is_shut() && s.disarm(PIN).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_try_counts_even_when_the_power_goes_while_it_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.arm().await.unwrap();
    // The count goes to the card first; what the hash says comes after it.
    s.lock.save(|kept| kept.wrong += 1).await.unwrap();
    let unit = s.unit.clone();
    s.cut().await;
    assert_eq!(start(dir.path(), &unit).status().tries_left, 4);
}

#[tokio::test(start_paused = true)]
async fn only_a_fresh_park_of_the_truck_itself_locks() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    for other in [Gear::Drive, Gear::Reverse, Gear::Neutral, Gear::Unknown] {
        gear(&s.truck, other);
        let error = s.arm().await.unwrap_err();
        assert!(error.message().contains("Park"), "{error}");
    }
    s.truck.clear_source(DataSource::Iap2Location);
    assert!(s.arm().await.is_err(), "no gear at all");
    for foreign in [DataSource::Obd2, DataSource::Derived, DataSource::Mock] {
        let bus = VehicleBus::new(10_000);
        from(&bus, foreign, Gear::Park);
        assert!(
            bus.read(|v| in_park(v, Stamp::now())).is_err(),
            "{foreign:?}"
        );
    }
    gear(&s.truck, Gear::Park);
    let state = s.truck.snapshot();
    let mut later = Stamp::now();
    assert!(in_park(&state, later).is_ok());
    later.mono_ms += GEAR_AGE_MS + 1;
    assert!(in_park(&state, later).is_err(), "too old");
    // The gear says P and the truck rolls.
    let rolls = VehicleSample::SpeedMps(3.0);
    s.truck
        .apply(&VehicleReading::now(DataSource::Iap2Location, rolls));
    assert!(s.arm().await.is_err());
    assert!(s.told().is_empty() && !s.is_shut());
}

#[tokio::test(start_paused = true)]
async fn park_that_is_lost_between_the_tap_and_the_write_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.lock.perform(PedalLockCommand::BeginArm).await.unwrap();
    let lock = s.lock.clone();
    let armed = tokio::spawn(async move { lock.perform(arm(PIN)).await });
    // The connection to the unit comes up for 0.3 s.
    while s.lock.live().step != LockStep::Locking {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    gear(&s.truck, Gear::Drive);
    assert!(armed.await.unwrap().is_err());
    assert!(s.told().is_empty() && !s.is_shut());
    assert!(s.lock.live().kept.held.is_none());
    // Back in P it does not go out later either.
    gear(&s.truck, Gear::Park);
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert!(s.told().is_empty() && !s.is_shut());
}

#[tokio::test(start_paused = true)]
async fn a_unit_that_comes_too_late_is_not_locked_any_more() {
    let dir = tempfile::tempdir().unwrap();
    let slow = Duration::from_secs(7);
    let unit = Arc::new(MadeUpUnit::new(LockAbility::AntiTheft, slow));
    let s = start(dir.path(), &unit).run();
    a_moment().await;
    s.set_pin().await;
    assert!(s.arm().await.is_err());
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(s.told().is_empty() && !s.is_shut());
}

#[tokio::test(start_paused = true)]
async fn locking_wants_the_button_the_pin_and_a_finger_in_the_truck() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    assert!(
        s.lock.perform(arm(PIN)).await.is_err(),
        "without the button"
    );
    s.lock.perform(PedalLockCommand::BeginArm).await.unwrap();
    assert!(s.status().arming);
    s.lock.perform(PedalLockCommand::CancelArm).await.unwrap();
    assert!(s.lock.perform(arm(PIN)).await.is_err(), "left again");
    s.lock.perform(PedalLockCommand::BeginArm).await.unwrap();
    tokio::time::sleep(ASKED_FOR).await;
    a_moment().await;
    assert!(!s.status().arming);
    assert!(s.lock.perform(arm(PIN)).await.is_err(), "too long ago");
    // A wrong PIN counts, and the button has to be held again.
    s.lock.perform(PedalLockCommand::BeginArm).await.unwrap();
    assert!(s.lock.perform(arm("0000")).await.is_err());
    assert_eq!(s.status().tries_left, 4);
    assert!(s.lock.perform(arm(PIN)).await.is_err());
    // From the web page: shortly before the button, and after it.
    s.lock.touched_from_afar();
    assert!(s.arm().await.is_err());
    tokio::time::sleep(REMOTE).await;
    s.lock.perform(PedalLockCommand::BeginArm).await.unwrap();
    s.lock.touched_from_afar();
    assert!(s.lock.perform(arm(PIN)).await.is_err());
    assert!(s.told().is_empty() && !s.is_shut());
    tokio::time::sleep(REMOTE * 2).await;
    s.arm().await.unwrap();
    assert!(s.is_shut());
}

#[tokio::test(start_paused = true)]
async fn a_unit_that_cannot_be_locked_says_so() {
    for (ability, says) in [
        (LockAbility::None, "cannot be locked"),
        (LockAbility::Unknown, "not known yet"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let s = ready(dir.path(), ability).await;
        assert!(s.arm().await.unwrap_err().message().contains(says));
        assert!(s.status().cannot_arm.unwrap().contains(says));
        assert!(s.told().is_empty() && !s.is_shut());
    }
    // Without any unit it is the same.
    let dir = tempfile::tempdir().unwrap();
    let truck = VehicleBus::new(10_000);
    gear(&truck, Gear::Park);
    let lock = PedalLock::load_as(Hub::new(20), truck, dir.path(), "none".into(), || 10);
    lock.perform(set(PIN, PIN, None)).await.unwrap();
    assert!(lock.perform(PedalLockCommand::BeginArm).await.is_err());
    assert!(lock.perform(arm(PIN)).await.is_err());
    assert!(!lock.shut().is_shut());
}

#[tokio::test(start_paused = true)]
async fn a_curve_has_to_come_back_once_before_it_is_taken_away() {
    let dir = tempfile::tempdir().unwrap();
    let s = start(dir.path(), &unit(LockAbility::Curve)).run();
    a_moment().await;
    s.set_pin().await;
    assert!(s.arm().await.unwrap_err().message().contains("try out"));
    gear(&s.truck, Gear::Drive);
    assert!(s.lock.perform(PedalLockCommand::ProveCurve).await.is_err());
    assert!(s.told().is_empty(), "the trial wants P too");
    gear(&s.truck, Gear::Park);
    // It does not take curves as they are sent: that is no unit to lock.
    let own = s.unit.read_curve().await.unwrap();
    s.unit.bends.store(true, SeqCst);
    assert!(s.lock.perform(PedalLockCommand::ProveCurve).await.is_err());
    assert!(!s.status().curve_proven && s.arm().await.is_err());
    s.unit.bends.store(false, SeqCst);
    s.lock.perform(PedalLockCommand::ProveCurve).await.unwrap();
    assert!(s.status().curve_proven);
    assert_eq!(s.unit.read_curve().await.unwrap(), own);
    // Another unit has to show it for itself.
    s.unit.say(|u| u.unit = Some(2));
    a_moment().await;
    assert!(!s.status().curve_proven && s.arm().await.is_err());
    s.unit.say(|u| u.unit = Some(1));
    a_moment().await;
    s.arm().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_trial_that_the_power_ends_gives_the_own_curve_back() {
    let dir = tempfile::tempdir().unwrap();
    let s = start(dir.path(), &unit(LockAbility::Curve)).run();
    a_moment().await;
    s.set_pin().await;
    let own = s.unit.read_curve().await.unwrap();
    let lock = s.lock.clone();
    tokio::spawn(async move { lock.prove().await });
    s.is_told().await;
    // The softer one is in. What the trial would do now, nobody does.
    let softer = s.unit.softer(&own).unwrap();
    s.unit.gone.store(true, SeqCst);
    tokio::time::sleep(Duration::from_secs(60)).await;
    let unit = s.unit.clone();
    s.cut().await;
    unit.gone.store(false, SeqCst);
    assert_eq!(unit.read_curve().await.unwrap(), softer);
    let s = start(dir.path(), &unit).run();
    a_moment().await;
    assert!(!s.status().curve_proven && s.arm().await.is_err());
    s.lock.perform(PedalLockCommand::ProveCurve).await.unwrap();
    assert_eq!(unit.read_curve().await.unwrap(), own);
    let kept = Files::new(dir.path()).read();
    assert_eq!(kept.curves[&1].curve, own, "the softer one was never kept");
}

#[tokio::test(start_paused = true)]
async fn the_page_is_there_at_once_after_a_start_and_the_unit_has_the_last_word() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.arm().await.unwrap();
    let unit = s.unit.clone();
    s.cut().await;
    // Out of reach: it stays, and does not say that the pedal is off now.
    unit.say(|u| *u = LockUnitState::default());
    let s = start(dir.path(), &unit);
    assert!(s.is_shut(), "before anything has run");
    assert_eq!(s.status().unit, UnitLock::Unknown);
    let s = s.run();
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert!(s.is_shut() && s.status().confirmed);
    // Its own button had been pressed.
    unit.say(|u| (u.unit, u.lock) = (Some(1), UnitLock::Enabled));
    a_moment().await;
    assert!(!s.is_shut());
    assert!(s.told() == ["lock"], "nothing is sent for that");
    s.cut().await;
    assert!(!start(dir.path(), &unit).is_shut());
    // And the other way round: locked by somebody else.
    unit.say(|u| u.lock = UnitLock::Locked);
    let s = start(dir.path(), &unit).run();
    a_moment().await;
    assert!(s.is_shut());
}

#[tokio::test(start_paused = true)]
async fn another_unit_does_not_open_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.arm().await.unwrap();
    s.told();
    s.unit
        .say(|u| (u.unit, u.lock) = (Some(2), UnitLock::Enabled));
    a_moment().await;
    assert!(s.is_shut());
    s.disarm(PIN).await.unwrap();
    a_moment().await;
    assert!(s.is_shut() && s.told().is_empty());
    assert!(s.status().trouble.unwrap().contains("Another"));
    s.unit
        .say(|u| (u.unit, u.lock) = (Some(1), UnitLock::Locked));
    a_moment().await;
    a_moment().await;
    assert!(!s.is_shut(), "the PIN was right a moment ago");
}

#[tokio::test(start_paused = true)]
async fn nothing_is_called_locked_or_unlocked_that_the_unit_has_not_said() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    // It got the message and does nothing.
    s.unit.stubborn.store(true, SeqCst);
    assert!(
        s.arm()
            .await
            .unwrap_err()
            .message()
            .contains("did not lock")
    );
    assert!(!s.is_shut() && s.lock.live().kept.held.is_none());
    s.unit.stubborn.store(false, SeqCst);
    s.arm().await.unwrap();
    // The other way round it stays shut, says so and goes on.
    s.unit.stubborn.store(true, SeqCst);
    s.told();
    s.disarm(PIN).await.unwrap();
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(s.is_shut() && s.told().len() >= 3);
    assert!(s.status().trouble.unwrap().contains("button"));
    assert_eq!(s.status().step, LockStep::Unlocking);
    s.unit.stubborn.store(false, SeqCst);
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert!(!s.is_shut());
}

#[tokio::test(start_paused = true)]
async fn a_unit_that_vanishes_while_it_is_locked_leaves_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.unit.silent.store(true, SeqCst);
    s.lock.perform(PedalLockCommand::BeginArm).await.unwrap();
    let lock = s.lock.clone();
    let armed = tokio::spawn(async move { lock.perform(arm(PIN)).await });
    s.is_told().await;
    assert!(
        Files::new(dir.path()).read().held.is_some(),
        "before the write"
    );
    s.unit.say(|u| u.lock = UnitLock::Unknown);
    assert!(armed.await.unwrap().is_err());
    let now = s.status();
    assert!(s.is_shut() && !now.confirmed && now.trouble.is_some());
    let unit = s.unit.clone();
    s.cut().await;
    // The same after a cut right behind the write.
    let s = start(dir.path(), &unit).run();
    assert!(s.is_shut() && !s.status().confirmed);
    unit.silent.store(false, SeqCst);
    s.disarm(PIN).await.unwrap();
    a_moment().await;
    assert!(!s.is_shut());
}

#[tokio::test(start_paused = true)]
async fn the_unit_is_tried_only_while_somebody_waits() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.arm().await.unwrap();
    s.unit.gone.store(true, SeqCst);
    s.told();
    s.disarm(PIN).await.unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    s.lock.stop_trying();
    s.unit.gone.store(false, SeqCst);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(s.is_shut() && s.told().is_empty(), "the page was left");
    s.unit.gone.store(true, SeqCst);
    s.disarm(PIN).await.unwrap();
    tokio::time::sleep(TRY_FOR + ORDER + ANSWER).await;
    assert!(s.status().trouble.unwrap().contains("again"));
    s.unit.gone.store(false, SeqCst);
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert!(s.is_shut() && s.told().is_empty(), "nor much later");
}

#[tokio::test(start_paused = true)]
async fn while_it_is_shut_nothing_but_unlocking_is_heard() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::Curve).await;
    s.arm().await.unwrap();
    s.told();
    for command in [
        set("0000", "0000", Some(PIN)),
        PedalLockCommand::RemovePin {
            old: PedalPin::new(PIN),
        },
        PedalLockCommand::BeginArm,
        arm(PIN),
        PedalLockCommand::ProveCurve,
        PedalLockCommand::Disarm { pin: None },
    ] {
        assert!(s.lock.perform(command).await.is_err());
    }
    a_moment().await;
    assert!(s.is_shut() && s.told().is_empty());
    assert_eq!(s.status().tries_left, 5);
}

#[tokio::test(start_paused = true)]
async fn a_file_on_the_card_is_the_way_back_and_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.arm().await.unwrap();
    for _ in 0..5 {
        assert!(s.disarm("0000").await.is_err());
    }
    let file = dir.path().join("reset.txt");
    std::fs::write(&file, "RESET PEDAL PIN").unwrap();
    tokio::time::sleep(LOOK_AT_CARD * 2).await;
    let now = s.status();
    assert!(now.shut, "the unit still says that it is locked");
    assert!(now.reset_by_card && !now.has_pin && now.wait_s.is_none());
    s.lock
        .perform(PedalLockCommand::Disarm { pin: None })
        .await
        .unwrap();
    a_moment().await;
    assert!(!s.is_shut() && !s.status().reset_by_card);
    // It lies there still, and does not take the next PIN away.
    s.set_pin().await;
    let unit = s.unit.clone();
    s.cut().await;
    let s = start(dir.path(), &unit).run();
    tokio::time::sleep(LOOK_AT_CARD * 2).await;
    assert!(s.status().has_pin);
}

#[tokio::test(start_paused = true)]
async fn the_owner_gets_in_with_a_card_that_takes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let s = ready(dir.path(), LockAbility::AntiTheft).await;
    s.arm().await.unwrap();
    for name in ["pedal_lock.json", "pedal_lock.copy.json"] {
        let path = dir.path().join(name);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(path.join("x")).unwrap();
    }
    assert!(s.disarm("0000").await.is_err());
    assert_eq!(s.status().wait_s, Some(30), "stricter than usual");
    tokio::time::sleep(NO_CARD).await;
    s.disarm(PIN).await.unwrap();
    a_moment().await;
    assert!(!s.is_shut());
}
