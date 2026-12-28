//! The service with the made-up unit.

#[path = "lock_tests.rs"]
mod lock;

use super::*;
use crate::made_up::{MadeUpUnit, MadeUpWire, WRONG_SERIAL};
use carlink_core::PedalMode::{City, Eco, Sport};
use carlink_core::{
    Config, PedalFavourite, PedalLevel, PedalLink, PedalProof, PedalSerial, ShutdownHandle,
};

const SERIAL: &str = "012345";

struct Bench {
    unit: MadeUpUnit,
    pedal: Pedal,
    settings: watch::Sender<Arc<Config>>,
    phone: watch::Sender<PhoneNow>,
    hold: watch::Sender<LockHold>,
    wire: Option<Arc<dyn Wire>>,
    dir: tempfile::TempDir,
    stop: ShutdownHandle,
}

fn level(n: i8) -> PedalLevel {
    PedalLevel::new(n).unwrap()
}

impl Bench {
    fn new(wire: Option<Arc<dyn Wire>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.pedal.enabled = true;
        cfg.pedal.units_path = dir.path().join("pedal.json");
        let settings = watch::Sender::new(Arc::new(cfg));
        let unit = MadeUpUnit::default();
        let phone = watch::Sender::new(PhoneNow::default());
        let hold = watch::Sender::new(LockHold::default());
        let (stop, shutdown) = ShutdownHandle::new();
        let deps = PedalDeps {
            settings: settings.subscribe().into(),
            wire: wire.clone(),
            radio: Some(Arc::new(unit.clone())),
            phone: phone.subscribe(),
            hold: hold.subscribe(),
        };
        let pedal = start(deps, shutdown);
        Self {
            unit,
            pedal,
            settings,
            phone,
            hold,
            wire,
            dir,
            stop,
        }
    }

    fn made_up() -> Self {
        Self::new(Some(Arc::new(MadeUpWire::default())))
    }

    /// The daemon starts anew with the same files and the same unit.
    fn restarted(mut self) -> Self {
        self.stop.trigger();
        let (stop, shutdown) = ShutdownHandle::new();
        let deps = PedalDeps {
            settings: self.settings.subscribe().into(),
            wire: self.wire.clone(),
            radio: Some(Arc::new(self.unit.clone())),
            phone: self.phone.subscribe(),
            hold: self.hold.subscribe(),
        };
        self.pedal = start(deps, shutdown);
        self.stop = stop;
        self
    }

    async fn until(&self, what: impl Fn(&PedalStatus) -> bool) -> PedalStatus {
        let mut status = self.pedal.watch();
        let seen = tokio::time::timeout(Duration::from_secs(300), status.wait_for(|s| what(s)));
        match seen.await {
            Ok(seen) => seen.unwrap().clone(),
            Err(_) => panic!("it stays {:?}", self.pedal.status()),
        }
    }

    /// In the order of the page: the search has ended long before the number is typed.
    async fn add(&self, serial: &str) -> ServiceResult<()> {
        // The radio is there a moment after the start.
        while let Err(e) = self.pedal.perform(PedalCommand::Look { on: true }).await {
            assert!(e.message().contains("Bluetooth is off"), "{e}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let found = self.until(|s| !s.found.is_empty()).await.found.remove(0);
        self.pedal.perform(PedalCommand::Look { on: false }).await?;
        self.until(|s| !s.looking).await;
        tokio::time::sleep(Duration::from_secs(40)).await;
        let add = PedalCommand::Add {
            found: found.id,
            serial: PedalSerial::new(serial),
            name: "Truck".into(),
        };
        self.pedal.perform(add).await
    }

    async fn ready() -> Self {
        Self::made_up().comes().await
    }

    async fn comes(self) -> Self {
        let bench = self;
        bench.add(SERIAL).await.unwrap();
        bench
            .until(|s| s.link == PedalLink::Ready && s.level.is_some())
            .await;
        bench
    }

    /// What was written beside the serial number.
    fn orders(&self) -> Vec<Vec<u8>> {
        let mut written = self.unit.written();
        written.retain(|bytes| bytes[0] != b's');
        written
    }

    fn file(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join("pedal.json")).ok()
    }
}

#[tokio::test(start_paused = true)]
async fn a_unit_is_added_with_its_serial_number_and_then_works() {
    let b = Bench::made_up();
    assert_eq!(b.pedal.status().link, PedalLink::UnknownDevice);
    b.add(SERIAL).await.unwrap();
    let status = b.until(|s| s.link == PedalLink::Ready).await;
    assert_eq!(status.serial, PedalProof::Accepted);
    assert!(status.made_up && !status.looking && status.found.is_empty());
    let unit = status.unit().unwrap();
    assert_eq!((unit.name.as_str(), unit.in_use), ("Truck", true));
    let text = serde_json::to_string(&status).unwrap();
    assert!(!text.contains(SERIAL) && !text.contains("02:00"), "{text}");
    assert!(b.file().unwrap().contains(SERIAL), "for the next start");
    assert!(b.orders().is_empty());

    let done = b.pedal.change(Some(Sport), None).await.unwrap();
    assert_eq!((done.mode, done.asked.any()), (Some(Sport), false));
    assert_eq!(b.unit.state().0, Sport);
    let step = Some(PedalLevelWish::By(1));
    let done = b.pedal.change(None, step).await.unwrap();
    assert_eq!(done.level, Some(level(1)));
}

#[tokio::test(start_paused = true)]
async fn a_wrong_serial_number_is_refused_here_or_by_the_unit() {
    let b = Bench::made_up();
    let e = b.add("12345").await.unwrap_err();
    assert!(e.message().contains("six digits"));
    assert!(b.pedal.status().units.is_empty() && b.file().is_none());
    b.add(WRONG_SERIAL).await.unwrap();
    let status = b.until(|s| s.serial == PedalProof::Refused).await;
    assert!(status.trouble.unwrap().contains("serial number"));
    assert!(b.pedal.change(Some(Eco), None).await.is_err());
    // Typed again, now the right one.
    b.add(SERIAL).await.unwrap();
    b.until(|s| s.link == PedalLink::Ready).await;
    assert_eq!(b.pedal.status().units.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn quick_taps_reach_the_unit_as_one() {
    let b = Bench::ready().await;
    for _ in 0..3 {
        b.pedal
            .perform(PedalCommand::StepLevel { mode: City, by: 1 })
            .await
            .unwrap();
    }
    let status = b.pedal.status();
    assert_eq!((status.level, status.asked.level), (Some(level(3)), true));
    b.until(|s| !s.asked.any()).await;
    assert_eq!(b.orders(), [vec![b'l', 3]]);
}

#[tokio::test(start_paused = true)]
async fn a_unit_that_does_not_answer_is_no_success() {
    let b = Bench::ready().await;
    b.unit.set_mute(true);
    let e = b.pedal.change(Some(Sport), None).await.unwrap_err();
    assert_eq!(e.kind(), "timeout");
    let status = b.pedal.status();
    assert_eq!((status.mode, status.asked.any()), (Some(City), false));
    assert!(status.trouble.is_some());
}

/// The screen says after three seconds that it failed. Nothing may change after that.
#[tokio::test(start_paused = true)]
async fn an_order_that_failed_never_reaches_the_unit_later() {
    for hold_up in [
        // The radio is busy with something else.
        |unit: &MadeUpUnit| unit.stall(Duration::from_secs(10)),
        // The order has begun, and hangs.
        |unit: &MadeUpUnit| unit.set_air(Duration::from_secs(10)),
    ] {
        let b = Bench::ready().await;
        hold_up(&b.unit);
        let e = b.pedal.change(Some(Sport), None).await.unwrap_err();
        assert_eq!(e.kind(), "timeout");
        tokio::time::sleep(Duration::from_secs(60)).await;
        b.unit.set_air(Duration::from_millis(80));
        let ready = b.until(|s| s.link == PedalLink::Ready && s.mode.is_some());
        assert_eq!(ready.await.mode, Some(City));
        assert_eq!(b.unit.state().0, City);
        assert!(b.orders().is_empty(), "{:?}", b.orders());
        // It works again.
        b.pedal.change(Some(Sport), None).await.unwrap();
        assert_eq!(b.unit.state().0, Sport);
    }
}

#[tokio::test(start_paused = true)]
async fn a_unit_left_connected_by_a_killed_daemon_is_found() {
    let b = Bench::ready().await.restarted();
    b.unit.hold();
    let before = b.unit.connections();
    b.until(|s| s.link == PedalLink::Ready).await;
    assert_eq!(b.unit.connections(), before + 1);
    assert!(b.orders().is_empty());
}

#[tokio::test(start_paused = true)]
async fn beside_music_the_unit_is_searched_only_when_the_owner_wants_it() {
    let b = Bench::ready().await;
    b.phone.send_replace(PhoneNow {
        music: true,
        ..PhoneNow::default()
    });
    b.unit.set_awake(false);
    b.until(|s| s.waits_for_music).await;
    b.unit.set_awake(true);
    let before = b.unit.connections();
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(b.unit.connections(), before);
    b.pedal.perform(PedalCommand::Seek).await.unwrap();
    b.until(|s| s.link == PedalLink::Ready).await;
}

#[tokio::test(start_paused = true)]
async fn a_unit_that_is_off_gets_no_order() {
    let b = Bench::ready().await;
    b.unit.switch(false);
    b.until(|s| s.on == Some(false)).await;
    let e = b.pedal.change(Some(Sport), None).await.unwrap_err();
    assert!(e.message().contains("is off"), "{e}");
    assert!(b.orders().is_empty());
}

#[tokio::test(start_paused = true)]
async fn another_mode_and_a_bit_more_works_in_one_wish() {
    let b = Bench::ready().await;
    let step = Some(PedalLevelWish::By(1));
    let done = b.pedal.change(Some(Sport), step).await.unwrap();
    assert_eq!((done.mode, done.level), (Some(Sport), Some(level(1))));
    assert_eq!(b.unit.state(), (Sport, level(1)));
}

#[tokio::test(start_paused = true)]
async fn the_button_on_the_unit_changes_the_state() {
    let b = Bench::ready().await;
    b.unit.press(Eco, level(-2));
    let status = b.until(|s| s.mode == Some(Eco)).await;
    assert_eq!(status.level, Some(level(-2)));
    assert!(b.orders().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_restart_and_a_lost_connection_send_nothing() {
    let mut b = Bench::ready().await;
    b.pedal.change(Some(Sport), None).await.unwrap();
    let before = b.orders().len();
    // Changed on the unit while nobody was connected.
    for round in 0..3 {
        b.unit.set_awake(false);
        b.until(|s| s.link == PedalLink::Gone).await;
        assert_eq!(b.pedal.status().mode, None, "nothing is assumed");
        b.unit.press(Eco, level(round));
        b.unit.set_awake(true);
        b.until(|s| s.level == Some(level(round))).await;
        b = b.restarted();
        b.until(|s| s.level == Some(level(round))).await;
    }
    assert!(b.unit.connections() >= 7);
    assert_eq!(b.orders().len(), before);
    assert_eq!(b.unit.state().0, Eco);
}

#[tokio::test(start_paused = true)]
async fn no_search_disturbs_the_phone() {
    let b = Bench::ready().await;
    let calls = PhoneNow {
        in_call: true,
        connected: true,
        ..PhoneNow::default()
    };
    b.phone.send_replace(calls);
    // The unit goes and comes back during the call.
    b.unit.set_awake(false);
    b.until(|s| s.link == PedalLink::Gone).await;
    b.unit.set_awake(true);
    let before = b.unit.connections();
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(b.unit.connections(), before);
    let e = b.pedal.change(Some(Sport), None).await.unwrap_err();
    assert!(e.message().contains("phone"), "{e}");
    b.phone.send_replace(PhoneNow {
        in_call: false,
        ..calls
    });
    b.until(|s| s.link == PedalLink::Ready).await;
    assert!(b.orders().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_removed_unit_leaves_nothing() {
    let b = Bench::ready().await;
    let favourite = PedalFavourite {
        mode: Sport,
        level: level(2),
    };
    let name = Some("Trail".to_owned());
    for command in [
        PedalCommand::AddFavourite { favourite },
        PedalCommand::NameMode { mode: Eco, name },
    ] {
        b.pedal.perform(command).await.unwrap();
    }
    assert_eq!(b.pedal.status().units[0].favourites, [favourite]);
    b.pedal
        .perform(PedalCommand::Apply { favourite })
        .await
        .unwrap();
    b.until(|s| !s.asked.any() && s.mode == Some(Sport)).await;
    assert_eq!(b.unit.state(), (Sport, level(2)));
    let id = b.pedal.status().units[0].id;
    let with_trial = false;
    b.pedal
        .perform(PedalCommand::Remove { id, with_trial })
        .await
        .unwrap();
    let status = b.pedal.status();
    assert!(status.units.is_empty() && status.mode.is_none());
    assert_eq!(status.link, PedalLink::UnknownDevice);
    assert_eq!(b.file(), None);
    assert!(!b.dir.path().join("pedal.copy.json").exists());
}

#[tokio::test(start_paused = true)]
async fn switched_off_it_leaves_the_unit_alone() {
    let b = Bench::ready().await;
    let mut cfg = Config::clone(&b.settings.borrow());
    cfg.pedal.enabled = false;
    b.settings.send_replace(Arc::new(cfg));
    b.until(|s| s.link == PedalLink::Off).await;
    let before = b.unit.connections();
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(b.unit.connections(), before);
    assert_eq!(b.pedal.status().units.len(), 1, "it is still known");
}

#[tokio::test(start_paused = true)]
async fn without_the_real_commands_a_unit_can_be_added_and_is_not_touched() {
    let b = Bench::new(crate::wire::real());
    b.add(SERIAL).await.unwrap();
    tokio::time::sleep(Duration::from_secs(600)).await;
    let status = b.pedal.status();
    assert!(!status.commands_known && status.mode.is_none());
    assert_eq!(status.units.len(), 1);
    let e = b.pedal.change(Some(Sport), None).await.unwrap_err();
    assert!(e.message().contains("not set up yet"));
    assert_eq!(b.unit.connections(), 0);
    assert!(b.unit.written().is_empty());
}

#[tokio::test(start_paused = true)]
async fn without_a_radio_it_says_so() {
    let b = Bench::made_up();
    b.unit.set_bluetooth(false);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let look = b.pedal.perform(PedalCommand::Look { on: true }).await;
    assert!(look.unwrap_err().message().contains("Bluetooth is off"));
    b.stop.trigger();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(b.pedal.change(Some(Sport), None).await.is_err());
}
