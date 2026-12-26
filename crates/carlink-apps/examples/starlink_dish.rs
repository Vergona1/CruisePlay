//! Asks a real Starlink dish once, with the code of the daemon, and says what came back.
//! It only reads: status, history and map of the sky.
//!
//! `cargo run -p carlink-apps --example starlink_dish [ADDRESS] [--json]`
//!
//! The usual output has no direction and no map, because both say something about the
//! place of the dish. `--json` prints everything that the screen gets: keep that private.

#![allow(clippy::print_stdout)]

use std::time::Instant;

use carlink_apps::starlink::dish::Dish;
use carlink_core::{DishContact, ShellEvent};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let addr = words.iter().find(|word| !word.starts_with('-'));
    let addr = addr.map_or("192.168.100.1:9200", String::as_str);
    let mut dish = Dish::new(addr);

    let begin = Instant::now();
    let status = dish.status().await;
    let status_ms = begin.elapsed().as_millis();
    if status.contact != DishContact::Reached {
        println!("no status: {:?}", status.contact);
        std::process::exit(1);
    }
    let begin = Instant::now();
    let history = dish.history().await.unwrap_or_default();
    let history_ms = begin.elapsed().as_millis();
    let begin = Instant::now();
    let map = dish.map().await.unwrap_or_default();
    let map_ms = begin.elapsed().as_millis();

    if words.iter().any(|word| word == "--json") {
        for event in [
            ShellEvent::Starlink(status),
            ShellEvent::StarlinkHistory(history),
            ShellEvent::StarlinkMap(map),
        ] {
            match carlink_core::ipc::encode_line(&event) {
                Ok(line) => print!("{line}"),
                Err(error) => println!("{error}"),
            }
        }
        return;
    }

    println!("status in {status_ms} ms: {:?}", status.state);
    println!(
        "  down {:?} bps, up {:?} bps, delay {:?} ms, lost {:?} %",
        status.down_bps, status.up_bps, status.latency_ms, status.drop_pct
    );
    println!(
        "  blocked {:?} % of the view and {:?} % of the time, now: {:?}",
        status.obstructed_pct, status.obstructed_time_pct, status.obstructed
    );
    println!(
        "  signal {:?} {:?} %, GPS {:?} with {:?} satellites, cable {:?} Mbps",
        status.signal, status.signal_pct, status.gps_ok, status.gps_satellites, status.cable_mbps
    );
    println!(
        "  update {:?} {:?}, warnings {:?}",
        status.update, status.update_pct, status.alerts
    );
    let aim = &status.aim;
    println!(
        "  direction told: {}, tilt told: {}, wanted direction told: {}, motors: {:?}",
        aim.azimuth.is_some() && aim.elevation.is_some(),
        aim.tilt.is_some(),
        aim.wanted_azimuth.is_some() && aim.wanted_elevation.is_some(),
        aim.motors
    );
    println!(
        "history in {history_ms} ms: {} s in {} steps of {} s",
        history.seconds,
        history.steps(),
        history.step_s
    );
    println!(
        "  down {:?} bytes, up {:?} bytes, {:?} Wh, now {:?} W",
        history.down_bytes, history.up_bytes, history.energy_wh, history.watts_now
    );
    println!(
        "  {:?} s without internet, {:?} breaks",
        history.lost_s, history.breaks
    );
    let seen = map.cells.iter().filter(|cell| **cell > 0).count();
    println!(
        "map in {map_ms} ms: {} x {} cells, {seen} seen, frame {:?}, edge {:?} degrees",
        map.rows, map.cols, map.frame, map.edge_deg
    );
}
