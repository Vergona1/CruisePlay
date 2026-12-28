//! A read-only look at one device: which services and characteristics it has.
//!
//! This is what is used first in the truck. It connects, lists and lets go again. It
//! writes nothing, listens to nothing and reads no value: a value may be the serial
//! number. (BlueZ itself reads general information when it connects, such as the name and
//! the battery of the device.)

use std::collections::BTreeMap;
use std::time::Duration;

use carlink_core::{ServiceError, ServiceResult};
use zbus::Connection;

use super::{
    ADAPTER, Bluez, CHARACTERISTIC, DESCRIPTOR, DEVICE, EXCHANGE, SERVICE, bounded, connect,
    disconnect, flag, objects, scan, strength, text,
};
use crate::keeper::Listen;
use crate::units::tidy;
use crate::wire::looks_like_a_unit;

/// How long it listens for devices.
const LISTEN: Duration = Duration::from_secs(12);

/// A device that was heard. It has no address on purpose: the list is shown on a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Find {
    /// The name it sends out.
    pub name: String,
    /// dBm.
    pub strength: i16,
}

/// Listens for devices, lets `choose` pick one by its place in the list and returns the
/// lines to print about it. With `all` also those whose name does not speak of a pedal.
pub async fn look(
    radio: &Bluez,
    all: bool,
    choose: impl AsyncFnOnce(&[Find]) -> Option<usize>,
) -> ServiceResult<Vec<String>> {
    let conn = bounded(EXCHANGE, Connection::system()).await?;
    let adapter = radio.adapter.as_str();
    if !flag(&conn, adapter, ADAPTER, "Powered").await? {
        return Err(ServiceError::unavailable(
            "Bluetooth is off; it runs while the car is connected",
        ));
    }
    scan(&conn, adapter, Listen::ForUnit).await?;
    tokio::time::sleep(LISTEN).await;
    let heard = objects(&conn).await;
    let _ = scan(&conn, adapter, Listen::No).await;
    let mut found: Vec<(String, Find)> = heard?
        .iter()
        .filter(|(path, _)| path.as_str().starts_with(adapter))
        .filter_map(|(path, ifaces)| {
            let props = ifaces.get(DEVICE)?;
            let find = Find {
                name: tidy(&text(props, "Name").unwrap_or_default()),
                strength: strength(props)?,
            };
            let shown = all || looks_like_a_unit(&find.name);
            shown.then(|| (path.as_str().to_owned(), find))
        })
        .collect();
    found.sort_by_key(|(_, find)| std::cmp::Reverse(find.strength));
    let (paths, finds): (Vec<String>, Vec<Find>) = found.into_iter().unzip();
    let Some(device) = choose(&finds).await.and_then(|n| paths.get(n)) else {
        return Ok(Vec::new());
    };
    // The connection of the daemon, if it has one, is not ours to end.
    let was_up = flag(&conn, device, DEVICE, "Connected").await?;
    let lines = async {
        connect(&conn, device).await?;
        list(&conn, device).await
    };
    let lines = lines.await;
    if !was_up {
        disconnect(&conn, device).await;
    }
    lines
}

/// The services, characteristics and descriptors in the order of their handles, which are
/// a part of their paths.
async fn list(conn: &Connection, device: &str) -> ServiceResult<Vec<String>> {
    let below = format!("{device}/");
    let objects = objects(conn).await?;
    let mut lines = BTreeMap::new();
    for (path, ifaces) in &objects {
        let Some(place) = path.as_str().strip_prefix(&below) else {
            continue;
        };
        for (iface, what) in [
            (SERVICE, "service"),
            (CHARACTERISTIC, "  characteristic"),
            (DESCRIPTOR, "    descriptor"),
        ] {
            let Some(props) = ifaces.get(iface) else {
                continue;
            };
            let uuid = text(props, "UUID").unwrap_or_default();
            let flags = props.get("Flags").cloned();
            let flags = flags.and_then(|f| Vec::<String>::try_from(f).ok());
            let flags = flags.unwrap_or_default().join(", ");
            // `service0010/char0011/desc0013`
            let number = place.rsplit('/').next().unwrap_or(place);
            let line = format!("{what} {uuid} {number} {flags}");
            lines.insert(place.to_owned(), line.trim_end().to_owned());
        }
    }
    Ok(lines.into_values().collect())
}
