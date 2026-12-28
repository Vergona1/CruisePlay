//! Lists what an app and one Bluetooth device said to each other, from a recording.
//!
//! ```text
//! cargo run -p carlink-pedal --example pedal_log -- btsnoop_hci.log
//! cargo run -p carlink-pedal --example pedal_log -- btsnoop_hci.log 3
//! ```
//!
//! The first form lists the connections in the file, the second what was said over number
//! 3. The list can hold the serial number of the unit: keep it like the recording, outside
//! of the repository.

#![allow(clippy::print_stdout)]

use std::process::ExitCode;

use carlink_pedal::capture::{Chosen, connections, report};

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: pedal_log FILE [NUMBER OF THE CONNECTION]";
    let path = args.next().ok_or(usage)?;
    let number: Option<usize> = match args.next() {
        Some(text) => Some(text.parse().map_err(|_| usage)?),
        None => None,
    };
    let file = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let Some(number) = number else {
        for link in connections(&file).map_err(|e| e.to_string())? {
            let name = link.name.as_deref().unwrap_or("(no name in the file)");
            let (seconds, messages) = (link.at_ms / 1000, link.messages);
            println!(
                "{:>3}  after {seconds} s, {messages} messages  {name}",
                link.number
            );
        }
        println!("Choose the unit: pedal_log FILE NUMBER");
        return Ok(());
    };
    let report = report(&file, &Chosen::Number(number)).map_err(|e| e.to_string())?;
    for (handle, place) in &report.places {
        let (uuid, properties) = (&place.uuid, place.properties);
        println!("{handle:#06x}  {uuid}  properties {properties:#04x}");
    }
    println!();
    for line in &report.lines {
        println!("{line}");
    }
    if report.cut {
        println!("The file ends in the middle of a packet.");
    }
    if report.missing > 0 {
        println!(
            "WARNING: {} messages are marked CUT: the recording has only a part of them. The \
             list is not complete. Record again with the complete log, not the filtered one.",
            report.missing
        );
    }
    println!("This list can hold the serial number of the unit: keep it private.");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
