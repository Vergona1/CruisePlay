//! The throttle controller at the gas pedal: wires `carlink-pedal` to the settings, the
//! phone and the screen. And `carlinkd --pedal-look`, the read-only look at a unit.

use std::sync::Arc;

use carlink_core::ipc::PairingState;
use carlink_core::{CallState, PedalCommand, ServiceResult, ShellEvent, Shutdown, Telephony};
use carlink_pedal::made_up::{MadeUpUnit, MadeUpWire};
use carlink_pedal::service::Radio;
use carlink_pedal::wire::{self, Wire};
use carlink_pedal::{Pedal, PedalDeps, PhoneNow};
use carlink_phone::{BluetoothPairing, PhoneMusic, PhoneMusicState};
use serde_json::Value;
use tokio::sync::watch;

use crate::hub::Hub;
use crate::lock::PedalLock;
use crate::settings::{PEDAL_ENABLED, Settings};

/// Starts it, and gives its connection to the pedal lock. With the made-up car also with a
/// made-up unit.
#[allow(clippy::too_many_arguments)]
pub fn start(
    settings: &Settings,
    telephony: &Arc<dyn Telephony>,
    bluetooth: &BluetoothPairing,
    music: &PhoneMusic,
    lock: &PedalLock,
    simulate: bool,
    stop: &Shutdown,
) -> Pedal {
    let (tell, phone) = watch::channel(PhoneNow::default());
    tokio::spawn(follow_phone(
        telephony.watch_calls(),
        bluetooth.watch(),
        music.watch(),
        tell,
        stop.clone(),
    ));
    let (wire, radio): (Option<Arc<dyn Wire>>, _) = if simulate {
        let unit: Arc<dyn Radio> = Arc::new(MadeUpUnit::default());
        (Some(Arc::new(MadeUpWire::default())), Some(unit))
    } else {
        (wire::real(), radio(&settings.current().phone.adapter))
    };
    let deps = PedalDeps {
        settings: settings.watch(),
        wire,
        radio,
        phone,
        hold: lock.hold(),
    };
    let pedal = carlink_pedal::start(deps, stop.clone());
    lock.attach(Arc::new(pedal.clone()));
    pedal
}

#[cfg(target_os = "linux")]
fn radio(adapter: &str) -> Option<Arc<dyn Radio>> {
    Some(Arc::new(carlink_pedal::linux::Bluez::new(adapter)))
}

#[cfg(not(target_os = "linux"))]
fn radio(_adapter: &str) -> Option<Arc<dyn Radio>> {
    None
}

fn phone_now(call: &CallState, pairing: &PairingState, music: &PhoneMusicState) -> PhoneNow {
    PhoneNow {
        in_call: call.status.is_in_call() || call.waiting.is_some() || call.held.is_some(),
        connected: call.phone_connected,
        expected: !pairing.bluetooth_devices.is_empty(),
        pairing: pairing.bluetooth_discoverable,
        // What counts for the radio is the sound that comes, not what the phone says of it.
        music: music.streaming,
    }
}

/// Passes on what the phone does, so that the radio is left to it.
async fn follow_phone(
    mut calls: watch::Receiver<CallState>,
    mut pairing: watch::Receiver<PairingState>,
    mut music: watch::Receiver<PhoneMusicState>,
    tell: watch::Sender<PhoneNow>,
    mut stop: Shutdown,
) {
    loop {
        let now = phone_now(
            &calls.borrow_and_update(),
            &pairing.borrow_and_update(),
            &music.borrow_and_update(),
        );
        tell.send_if_modified(|old| std::mem::replace(old, now) != now);
        // A source that ended says nothing new any more.
        let calls = async {
            if calls.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        let pairing = async {
            if pairing.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        let music = async {
            if music.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            () = stop.wait() => return,
            () = music => {}
            () = calls => {}
            () = pairing => {}
        }
    }
}

/// Shows its state on the car screen.
pub async fn show(hub: Arc<Hub>, pedal: Pedal, mut stop: Shutdown) {
    let mut status = pedal.watch();
    loop {
        let now = status.borrow_and_update().clone();
        hub.show(ShellEvent::Pedal(now));
        tokio::select! {
            () = stop.wait() => return,
            changed = status.changed() => if changed.is_err() {
                return;
            },
        }
    }
}

/// Does what the page asks for. A unit that is added switches `pedal.enabled` on. Off again
/// it goes only in the settings: the page must not vanish under the finger that removed the
/// last unit. Of a unit that is removed the lock keeps nothing either.
pub async fn perform(
    pedal: &Pedal,
    settings: &Settings,
    lock: &PedalLock,
    command: PedalCommand,
) -> ServiceResult<()> {
    let adds = matches!(command, PedalCommand::Add { .. });
    let removes = match command {
        PedalCommand::Remove { id, .. } => Some(id),
        _ => None,
    };
    let done = pedal.perform(command).await;
    // Also when only the file was not saved: here it is gone.
    let listed = |id| {
        pedal
            .watch()
            .borrow()
            .units
            .iter()
            .any(|unit| unit.id == id)
    };
    if let Some(id) = removes.filter(|id| !listed(*id)) {
        lock.forget_unit(id).await;
    }
    if adds && done.is_ok() && !settings.current().pedal.enabled {
        settings.set(PEDAL_ENABLED, Value::Bool(true)).await?;
    }
    done
}

/// `carlinkd --pedal-look`: lists the services of one unit that the owner picks, and
/// changes nothing. The daemon may run beside it.
#[cfg(target_os = "linux")]
#[allow(clippy::print_stdout)]
pub async fn look(adapter: &str, all: bool) -> ServiceResult<()> {
    use std::io::BufRead;

    use carlink_pedal::linux::{Bluez, Find};

    println!("Listening for 12 seconds. Do not do this during a call.");
    let choose = async |found: &[Find]| {
        if found.is_empty() {
            println!("No unit was heard. Is the vehicle on? --pedal-look-all lists everything.");
            return None;
        }
        for (n, find) in found.iter().enumerate() {
            let name = if find.name.is_empty() {
                "(no name)"
            } else {
                &find.name
            };
            println!("{:>3}  {name}  {} dBm", n + 1, find.strength);
        }
        println!("Number of the unit (Enter alone ends):");
        let line = tokio::task::spawn_blocking(|| {
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line).map(|_| line)
        });
        let line = line.await.ok()?.ok()?;
        line.trim().parse::<usize>().ok()?.checked_sub(1)
    };
    let lines = carlink_pedal::linux::look(&Bluez::new(adapter), all, choose).await?;
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// Only the Pi has BlueZ.
#[cfg(not(target_os = "linux"))]
pub async fn look(_adapter: &str, _all: bool) -> ServiceResult<()> {
    Err(carlink_core::ServiceError::not_supported(
        "this works only on the Pi",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use carlink_core::{CallStatus, PedalSerial, PedalStatus, WaitingCall};

    #[test]
    fn the_phone_is_seen_as_it_is() {
        let mut call = CallState::default();
        let mut pairing = PairingState::default();
        let mut music = PhoneMusicState::default();
        assert_eq!(phone_now(&call, &pairing, &music), PhoneNow::default());
        call.phone_connected = true;
        call.waiting = Some(WaitingCall::default());
        pairing.bluetooth_devices = vec![("02:00:00:00:00:09".into(), "Phone".into())];
        let now = phone_now(&call, &pairing, &music);
        assert!(now.in_call && now.connected && now.expected && !now.pairing && !now.music);
        call = CallState::default();
        call.status = CallStatus::Incoming;
        pairing.bluetooth_discoverable = true;
        music.streaming = true;
        let now = phone_now(&call, &pairing, &music);
        assert!(now.in_call && now.pairing && !now.connected && now.music);
    }

    #[tokio::test]
    async fn the_music_of_the_phone_is_passed_on() {
        let (player, state, _keys) = PhoneMusic::channel();
        let (tell, mut told) = watch::channel(PhoneNow::default());
        let (_calls, calls) = watch::channel(CallState::default());
        let (_pairing, pairing) = watch::channel(PairingState::default());
        let (stop, shutdown) = carlink_core::ShutdownHandle::new();
        let follows = tokio::spawn(follow_phone(calls, pairing, player.watch(), tell, shutdown));
        for streams in [true, false] {
            state.send_modify(|music| music.streaming = streams);
            told.wait_for(|now| now.music == streams).await.unwrap();
        }
        stop.trigger();
        follows.await.unwrap();
    }

    async fn until(pedal: &Pedal, what: impl Fn(&PedalStatus) -> bool) -> PedalStatus {
        let mut status = pedal.watch();
        let seen = status.wait_for(|status| what(status));
        let seen = tokio::time::timeout(std::time::Duration::from_secs(30), seen).await;
        seen.expect("in time").unwrap().clone()
    }

    #[tokio::test]
    async fn a_unit_that_is_added_switches_the_service_on() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = crate::ipc::tests::services(dir.path()).await;
        let (pedal, settings) = (&to.pedal, &to.settings);
        let ask = |command| perform(pedal, settings, &to.lock, command);
        assert!(!settings.current().pedal.enabled);
        while ask(PedalCommand::Look { on: true }).await.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let found = until(pedal, |s| !s.found.is_empty()).await.found[0].id;
        // As the page does when a unit is chosen.
        ask(PedalCommand::Look { on: false }).await.unwrap();
        let add = |serial| PedalCommand::Add {
            found,
            serial: PedalSerial::new(serial),
            name: "Truck".into(),
        };
        assert!(ask(add("12")).await.is_err());
        assert!(!settings.current().pedal.enabled);
        ask(add("012345")).await.unwrap();
        assert!(settings.current().pedal.enabled);
        let status = until(pedal, |s| s.link == carlink_core::PedalLink::Ready).await;
        assert!(status.made_up);
        let id = status.units[0].id;
        let with_trial = false;
        ask(PedalCommand::Remove { id, with_trial }).await.unwrap();
        assert!(settings.current().pedal.enabled, "its page stays");
        assert!(!dir.path().join("pedal.json").exists());
    }
}
