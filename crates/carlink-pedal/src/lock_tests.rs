//! What the pedal lock gets from the service.

use super::*;
use crate::made_up::MadeUpLock;
use carlink_core::{LockAbility, LockPlace, LockUnit, MayWrite, PedalCurve, UnitLock};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

/// The first unit, with one curve for all modes.
const HERE: LockPlace = LockPlace {
    unit: Some(1),
    mode: None,
};

fn allowed() -> MayWrite {
    MayWrite::new(|| Ok(()))
}

fn wire(lock: MadeUpLock) -> Option<Arc<dyn Wire>> {
    Some(Arc::new(MadeUpWire { lock }))
}

impl Bench {
    async fn lockable(lock: MadeUpLock) -> Self {
        let b = Self::new(wire(lock)).comes().await;
        b.says(UnitLock::Enabled).await;
        b
    }

    fn lock_state(&self) -> LockUnitState {
        *LockUnit::watch(&self.pedal).borrow()
    }

    async fn says(&self, lock: UnitLock) -> LockUnitState {
        let mut state = LockUnit::watch(&self.pedal);
        let seen = state.wait_for(|state| state.lock == lock);
        let seen = tokio::time::timeout(Duration::from_secs(300), seen).await;
        *seen
            .unwrap_or_else(|_| panic!("it stays {:?}", self.lock_state()))
            .unwrap()
    }

    fn hold(&self, change: impl FnOnce(&mut LockHold)) {
        self.hold.send_modify(change);
    }

    /// What was written about the lock, without the questions.
    fn lock_writes(&self) -> Vec<Vec<u8>> {
        let mut orders = self.orders();
        orders.retain(|bytes| matches!(bytes[0], b'x' | b'c'));
        orders
    }
}

#[tokio::test(start_paused = true)]
async fn it_locks_and_unlocks_and_believes_only_the_answer_after_that() {
    for (kind, ability) in [
        (MadeUpLock::AntiTheft, LockAbility::AntiTheft),
        (MadeUpLock::Curve, LockAbility::Curve),
    ] {
        let b = Bench::lockable(kind).await;
        let before = b.lock_state();
        assert_eq!((before.ability, before.unit), (ability, Some(1)));
        assert!(before.made_up);
        assert_eq!(before.plain, ability == LockAbility::Curve);
        let may = allowed();
        b.pedal.lock(HERE, &may).await.unwrap();
        let locked = b.says(UnitLock::Locked).await;
        assert!(locked.word > before.word && may.was_given());
        assert!(b.unit.is_barred());
        // It tells nothing about that by itself: it was asked.
        assert_eq!(b.orders().last().unwrap(), b"?");
        b.pedal.unlock(HERE, None).await.unwrap();
        let works = b.says(UnitLock::Enabled).await;
        assert!(works.word > locked.word && !b.unit.is_barred());
    }
}

#[tokio::test(start_paused = true)]
async fn a_unit_nobody_knows_how_to_lock_gets_nothing() {
    for wire in [wire(MadeUpLock::Unknown), crate::wire::real()] {
        let b = Bench::new(wire);
        b.add(SERIAL).await.unwrap();
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(b.lock_state().ability, LockAbility::Unknown);
        assert!(b.pedal.lock(HERE, &allowed()).await.is_err());
        assert!(b.pedal.unlock(HERE, None).await.is_err());
        assert!(b.pedal.read_curve(HERE).await.is_err());
        assert!(b.orders().is_empty() && !b.unit.is_barred());
    }
}

#[tokio::test(start_paused = true)]
async fn the_permission_is_asked_at_the_write_and_its_no_is_told() {
    let b = Bench::lockable(MadeUpLock::AntiTheft).await;
    let before = b.lock_state().word;
    let may = MayWrite::new(|| Err(ServiceError::denied("not in Park")));
    let e = b.pedal.lock(HERE, &may).await.unwrap_err();
    assert_eq!(e.message(), "not in Park");
    assert!(!may.was_given() && b.lock_writes().is_empty());
    // It is asked all the same how it stands, so that this is known again.
    assert!(b.says(UnitLock::Enabled).await.word > before);

    // It takes a while until the radio is free. Then Park is gone.
    b.unit.stall(Duration::from_millis(1_500));
    let asked = Arc::new(AtomicU32::new(0));
    let (count, begin) = (asked.clone(), Instant::now());
    let may = MayWrite::new(move || {
        count.fetch_add(1, SeqCst);
        let parked = begin.elapsed() < Duration::from_secs(1);
        let gone = ServiceError::denied("not in Park");
        parked.then_some(()).ok_or(gone)
    });
    assert!(b.pedal.lock(HERE, &may).await.is_err());
    assert_eq!(asked.load(SeqCst), 1, "not before its moment");
    assert!(b.lock_writes().is_empty() && !b.unit.is_barred());
}

#[tokio::test(start_paused = true)]
async fn an_order_of_the_lock_is_never_delivered_later() {
    for hold_up in [
        |unit: &MadeUpUnit| unit.stall(Duration::from_secs(10)),
        |unit: &MadeUpUnit| unit.set_air(Duration::from_secs(10)),
    ] {
        let b = Bench::lockable(MadeUpLock::AntiTheft).await;
        hold_up(&b.unit);
        assert!(b.pedal.lock(HERE, &allowed()).await.is_err());
        assert_eq!(b.lock_state().lock, UnitLock::Unknown, "nobody knows");
        b.unit.set_air(Duration::from_millis(80));
        b.says(UnitLock::Enabled).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(b.lock_writes().is_empty() && !b.unit.is_barred());
    }
}

#[tokio::test(start_paused = true)]
async fn who_goes_away_leaves_no_order_behind() {
    for hold_up in [
        |unit: &MadeUpUnit| unit.stall(Duration::from_secs(1)),
        |unit: &MadeUpUnit| unit.set_air(Duration::from_secs(1)),
    ] {
        let b = Bench::lockable(MadeUpLock::AntiTheft).await;
        hold_up(&b.unit);
        let may = allowed();
        let gone = tokio::time::timeout(Duration::from_millis(500), b.pedal.lock(HERE, &may));
        assert!(gone.await.is_err());
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(b.lock_writes().is_empty() && !b.unit.is_barred());
        b.unit.set_air(Duration::from_millis(80));
        b.says(UnitLock::Enabled).await;
        b.pedal.lock(HERE, &allowed()).await.unwrap();
        b.says(UnitLock::Locked).await;
    }
}

#[tokio::test(start_paused = true)]
async fn without_a_connection_nothing_is_known_and_the_words_go_on() {
    let b = Bench::lockable(MadeUpLock::AntiTheft).await;
    b.pedal.lock(HERE, &allowed()).await.unwrap();
    let locked = b.says(UnitLock::Locked).await;
    b.unit.set_awake(false);
    let gone = b.says(UnitLock::Unknown).await;
    assert_eq!((gone.unit, gone.word), (None, locked.word));
    assert_eq!(gone.ability, LockAbility::AntiTheft);
    // A lock is not kept for later.
    assert!(b.pedal.lock(HERE, &allowed()).await.is_err());
    b.unit.set_awake(true);
    let again = b.says(UnitLock::Locked).await;
    assert!(again.word > gone.word);
    let writes = b.lock_writes().len();
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(b.lock_writes().len(), writes, "nothing by itself");
}

#[tokio::test(start_paused = true)]
async fn an_unlocking_waits_a_moment_for_a_unit_that_wakes_up() {
    let b = Bench::lockable(MadeUpLock::AntiTheft).await;
    b.pedal.lock(HERE, &allowed()).await.unwrap();
    b.unit.set_awake(false);
    b.says(UnitLock::Unknown).await;
    let e = b.pedal.unlock(HERE, None).await.unwrap_err();
    assert!(e.message().contains("not connected"), "{e}");
    let wakes = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        b.unit.set_awake(true);
    };
    let (done, ()) = tokio::join!(b.pedal.unlock(HERE, None), wakes);
    done.unwrap();
    b.says(UnitLock::Enabled).await;
}

#[tokio::test(start_paused = true)]
async fn a_curve_is_read_changed_and_put_back() {
    let b = Bench::lockable(MadeUpLock::Curve).await;
    let own = b.pedal.read_curve(HERE).await.unwrap();
    let softer = b.pedal.softer(&own).unwrap();
    assert!(softer != own && !softer.gives_nothing);
    b.pedal
        .write_curve(HERE, &softer, &allowed())
        .await
        .unwrap();
    assert_eq!(b.pedal.read_curve(HERE).await.unwrap(), softer);
    b.pedal.lock(HERE, &allowed()).await.unwrap();
    b.says(UnitLock::Locked).await;
    assert!(b.pedal.read_curve(HERE).await.unwrap().gives_nothing);
    let nothing = b.pedal.read_curve(HERE).await.unwrap();
    let e = b.pedal.write_curve(HERE, &nothing, &allowed()).await;
    assert!(e.is_err(), "that is a lock, not a curve");
    assert!(b.pedal.unlock(HERE, Some(&nothing)).await.is_err());
    b.pedal.unlock(HERE, Some(&own)).await.unwrap();
    b.says(UnitLock::Enabled).await;
    assert_eq!(b.pedal.read_curve(HERE).await.unwrap(), own);
    let odd = PedalCurve {
        bytes: vec![1],
        gives_nothing: false,
    };
    assert!(b.pedal.write_curve(HERE, &odd, &allowed()).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn no_mode_and_no_level_comes_between_the_lock() {
    let b = Bench::lockable(MadeUpLock::AntiTheft).await;
    // Tapped a moment before: it is dropped, and does not come after the lock either.
    let mode = Sport;
    b.pedal
        .perform(PedalCommand::SetMode { mode })
        .await
        .unwrap();
    b.pedal.lock(HERE, &allowed()).await.unwrap();
    b.says(UnitLock::Locked).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(b.unit.state().0, City);

    b.pedal.unlock(HERE, None).await.unwrap();
    // One that is on its way is waited for, and one from now on is refused.
    let change = b.pedal.change(Some(Sport), None);
    let lock = async {
        tokio::time::sleep(Duration::from_millis(260)).await;
        b.hold(|hold| hold.busy = true);
        let may = allowed();
        let (done, e) = tokio::join!(
            b.pedal.lock(HERE, &may),
            b.pedal.perform(PedalCommand::SetMode { mode: Eco })
        );
        assert!(e.unwrap_err().message().contains("at work"));
        done
    };
    let (changed, locked) = tokio::join!(change, lock);
    changed.unwrap();
    locked.unwrap();
    let orders = b.orders();
    assert_eq!(
        orders[orders.len() - 3..],
        [vec![b'm', 2], vec![b'x', 1], b"?".to_vec()]
    );
}

#[tokio::test(start_paused = true)]
async fn while_it_is_shut_every_command_is_refused() {
    let b = Bench::lockable(MadeUpLock::AntiTheft).await;
    b.hold(|hold| (hold.shut, hold.locked) = (true, vec![1]));
    let favourite = PedalFavourite {
        mode: Eco,
        level: level(1),
    };
    let name = Some("x".to_owned());
    let before = b.pedal.status();
    for command in [
        PedalCommand::SetMode { mode: Eco },
        PedalCommand::StepLevel { mode: City, by: 1 },
        PedalCommand::Apply { favourite },
        PedalCommand::SetBrightness { step: 1 },
        PedalCommand::SetControlLock { locked: true },
        PedalCommand::Seek,
        PedalCommand::Look { on: true },
        PedalCommand::Use { id: 1 },
        PedalCommand::Rename {
            id: 1,
            name: "x".into(),
        },
        PedalCommand::Remove {
            id: 1,
            with_trial: true,
        },
        PedalCommand::AddFavourite { favourite },
        PedalCommand::NameMode { mode: Eco, name },
    ] {
        let e = b.pedal.perform(command.clone()).await.unwrap_err();
        assert_eq!(e.kind(), "denied", "{command:?}");
    }
    assert!(b.pedal.change(Some(Eco), None).await.is_err());
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(b.pedal.status(), before);
    assert!(b.orders().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_locked_unit_is_searched_beside_music_and_with_the_switch_off() {
    let b = Bench::lockable(MadeUpLock::AntiTheft).await;
    b.pedal.lock(HERE, &allowed()).await.unwrap();
    b.hold(|hold| (hold.shut, hold.locked) = (true, vec![1]));
    b.phone.send_replace(PhoneNow {
        music: true,
        ..PhoneNow::default()
    });
    let mut cfg = Config::clone(&b.settings.borrow());
    cfg.pedal.enabled = false;
    b.settings.send_replace(Arc::new(cfg));
    let b = b.restarted();
    b.unit.set_awake(false);
    tokio::time::sleep(Duration::from_secs(400)).await;
    b.unit.set_awake(true);
    b.says(UnitLock::Locked).await;

    // During a call the radio is the phone's, until somebody has typed the right PIN.
    b.phone.send_replace(PhoneNow {
        in_call: true,
        connected: true,
        ..PhoneNow::default()
    });
    b.unit.set_awake(false);
    b.says(UnitLock::Unknown).await;
    b.unit.set_awake(true);
    let before = b.unit.connections();
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(b.unit.connections(), before);
    b.hold(|hold| hold.urgent = true);
    b.pedal.unlock(HERE, None).await.unwrap();
    b.says(UnitLock::Enabled).await;
}

#[tokio::test(start_paused = true)]
async fn a_unit_that_is_or_may_be_locked_is_not_removed() {
    let b = Bench::lockable(MadeUpLock::Curve).await;
    let remove = |with_trial| PedalCommand::Remove { id: 1, with_trial };
    b.hold(|hold| hold.locked = vec![1]);
    for with_trial in [false, true] {
        let e = b.pedal.perform(remove(with_trial)).await.unwrap_err();
        assert!(e.message().contains("locked"), "{e}");
    }
    b.hold(|hold| (hold.locked, hold.trials) = (vec![], vec![1]));
    let e = b.pedal.perform(remove(false)).await.unwrap_err();
    assert!(e.message().contains("trial"), "{e}");
    assert_eq!(b.pedal.status().units.len(), 1);
    b.pedal.perform(remove(true)).await.unwrap();
    assert!(b.pedal.status().units.is_empty());
    // Whatever is still kept for number 1 is not of the next one.
    b.hold(|hold| hold.last = 6);
    b.add(SERIAL).await.unwrap();
    assert_eq!(b.pedal.status().units[0].id, 7);
}

#[tokio::test(start_paused = true)]
async fn a_damaged_list_comes_from_its_copy_and_a_lost_one_is_said() {
    let b = Bench::lockable(MadeUpLock::AntiTheft).await;
    let path = b.dir.path().join("pedal.json");
    std::fs::write(&path, b"{\"units\":").unwrap();
    let b = b.restarted();
    b.says(UnitLock::Enabled).await;
    std::fs::write(&path, b"{\"units\":").unwrap();
    std::fs::write(b.dir.path().join("pedal.copy.json"), b"").unwrap();
    let b = b.restarted();
    let status = b.until(|s| s.trouble.is_some()).await;
    assert!(status.units.is_empty());
    assert!(status.trouble.unwrap().contains("damaged"));
    b.add(SERIAL).await.unwrap();
    let status = b.until(|s| s.link == PedalLink::Ready).await;
    assert_eq!(status.trouble, None);
}

#[tokio::test(start_paused = true)]
async fn an_order_for_another_unit_is_not_sent() {
    let b = Bench::lockable(MadeUpLock::Curve).await;
    let other = LockPlace {
        unit: Some(2),
        mode: None,
    };
    let own = b.pedal.read_curve(HERE).await.unwrap();
    assert!(b.pedal.lock(other, &allowed()).await.is_err());
    assert!(b.pedal.unlock(other, Some(&own)).await.is_err());
    let e = b.pedal.write_curve(other, &own, &allowed()).await;
    assert!(e.unwrap_err().message().contains("another"));
    assert!(b.pedal.read_curve(other).await.is_err());
    assert!(b.lock_writes().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_curve_of_a_mode_goes_only_there_and_the_lock_is_told_for_the_mode_that_is_on() {
    let b = Bench::lockable(MadeUpLock::CurveOfMode).await;
    let state = b.lock_state();
    assert!(state.by_mode && state.mode == Some(City));
    // Without its mode nobody knows where it would go.
    assert!(b.pedal.lock(HERE, &allowed()).await.is_err());
    let city = LockPlace {
        mode: Some(City),
        ..HERE
    };
    let own = b.pedal.read_curve(city).await.unwrap();
    b.pedal.lock(city, &allowed()).await.unwrap();
    b.says(UnitLock::Locked).await;
    b.unit.press(Sport, level(0));
    assert_eq!(b.says(UnitLock::Enabled).await.mode, Some(Sport));
    assert!(b.pedal.read_curve(city).await.unwrap().gives_nothing);
    b.pedal.unlock(city, Some(&own)).await.unwrap();
    assert_eq!(b.pedal.read_curve(city).await.unwrap(), own);
    assert_eq!(b.unit.state().0, Sport);
}

#[tokio::test(start_paused = true)]
async fn no_wish_leads_to_the_mode_that_gives_nothing() {
    let b = Bench::lockable(MadeUpLock::CurveOfMode).await;
    b.hold(|hold| hold.zeros = vec![(1, Some(Eco))]);
    let favourite = PedalFavourite {
        mode: Eco,
        level: level(1),
    };
    for command in [
        PedalCommand::SetMode { mode: Eco },
        PedalCommand::Apply { favourite },
    ] {
        assert!(b.pedal.perform(command).await.is_err());
    }
    assert!(b.pedal.change(Some(Eco), None).await.is_err());
    b.pedal.change(Some(Sport), None).await.unwrap();
    assert_eq!(b.unit.state().0, Sport);
}
