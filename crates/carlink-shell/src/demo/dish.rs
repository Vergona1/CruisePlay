//! The Starlink dish of the demo. All of it is invented: no real dish has this direction,
//! this map or these numbers. It moves with the seconds, like a real one.

use carlink_core::{
    DishAim, DishAlert, DishContact, DishGraph, DishPoint, DishSignal, DishState, DishUpdate,
    SkyFrame, StarlinkHistory, StarlinkMap, StarlinkStatus,
};

/// It ran this long when the demo began, seconds.
const RUNS: u64 = 3 * 3600 + 12 * 60;
/// The same steps as the daemon sends.
const STEP: u64 = 5;
const STEPS: u64 = 180;
/// Cells on each side of the map, and the angle at its edge.
const SIDE: u16 = 123;
const EDGE_DEG: f32 = 80.0;
/// Where the demo dish looks to.
const AZIMUTH: f32 = 318.0;
const ELEVATION: f32 = 66.0;

/// A number from 0 to 1 that looks like chance and is the same every time.
fn chance(n: u64, salt: u64) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xD1B5_4A32_D192_ED03);
    x = (x ^ (x >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    ((x ^ (x >> 32)) % 1000) as f32 / 1000.0
}

fn wave(n: u64, every: f32) -> f32 {
    (n as f32 / every).sin()
}

/// One second of the demo dish.
struct Second {
    down_mbps: f32,
    up_mbps: f32,
    latency_ms: Option<f32>,
    drop_pct: f32,
    watts: f32,
}

impl Second {
    fn at(n: u64) -> Self {
        let drop_pct = match n % 700 {
            // Under a bridge.
            300..=305 => 100.0,
            90 | 510 | 511 => 40.0,
            _ => 0.0,
        };
        let on = 1.0 - drop_pct / 100.0;
        // Now and then something large is loaded.
        let load = if chance(n / 24, 1) > 0.8 { 95.0 } else { 0.0 };
        let down = 58.0 + 26.0 * wave(n, 47.0) + 14.0 * wave(n, 11.0) + 22.0 * chance(n, 2) + load;
        let up = 11.0 + 4.0 * wave(n, 31.0) + 5.0 * chance(n, 3);
        let slow = if chance(n / 7, 4) > 0.96 { 34.0 } else { 0.0 };
        let latency = 27.0 + 4.0 * wave(n, 60.0) + 7.0 * chance(n, 5) + slow;
        Self {
            down_mbps: down * on,
            up_mbps: up * on,
            latency_ms: (on > 0.0).then_some(latency),
            drop_pct,
            watts: 58.0 + 9.0 * wave(n, 90.0) + 8.0 * chance(n, 6) + load / 8.0,
        }
    }
}

/// A dish that works well, `t` seconds after the demo began.
pub(super) fn status(t: u64) -> StarlinkStatus {
    let now = Second::at(RUNS + t - 1);
    let gone = now.latency_ms.is_none();
    StarlinkStatus {
        contact: DishContact::Reached,
        state: if gone {
            DishState::Obstructed
        } else {
            DishState::Online
        },
        obstructed: Some(gone),
        obstructed_pct: Some(1.8),
        obstructed_time_pct: Some(0.6),
        watched_s: Some(RUNS + t),
        down_bps: Some(now.down_mbps * 1e6),
        up_bps: Some(now.up_mbps * 1e6),
        latency_ms: now.latency_ms,
        drop_pct: Some(now.drop_pct),
        uptime_s: Some(RUNS + t),
        signal: DishSignal::Good,
        signal_pct: Some(91.0 + 4.0 * wave(t, 20.0)),
        gps_ok: Some(true),
        gps_satellites: Some(13 + (t / 40 % 3) as u32),
        cable_mbps: Some(1000),
        aim: DishAim {
            azimuth: Some(AZIMUTH),
            elevation: Some(ELEVATION),
            tilt: Some(90.0 - ELEVATION),
            wanted_azimuth: Some(AZIMUTH + 9.0),
            wanted_elevation: Some(ELEVATION + 3.0),
            uncertainty: Some(1.2),
            motors: Some(false),
        },
        update: DishUpdate::UpToDate,
        update_pct: None,
        alerts: Vec::new(),
    }
}

/// Its last 15 minutes, in the same steps as those of the daemon.
pub(crate) fn history(t: u64) -> StarlinkHistory {
    history_of(RUNS + t, Second::at)
}

/// The same for a dish that runs for `end` seconds and has these ones.
fn history_of(end: u64, second: fn(u64) -> Second) -> StarlinkHistory {
    let first = end.div_ceil(STEP).saturating_sub(STEPS) * STEP;
    let all: Vec<Second> = (first..end).map(second).collect();
    let graph = |value: fn(&Second) -> Option<f32>| -> DishGraph {
        let steps = all.chunks(STEP as usize).map(|step| {
            let values: Vec<f32> = step.iter().filter_map(value).collect();
            (!values.is_empty()).then(|| DishPoint {
                mean: values.iter().sum::<f32>() / values.len() as f32,
                peak: values.iter().copied().fold(0.0, f32::max),
            })
        });
        steps.collect()
    };
    let sum = |value: fn(&Second) -> f32| all.iter().map(value).map(f64::from).sum::<f64>();
    let bytes = |mbits: f64| Some((mbits * 1e6 / 8.0) as u64);
    let breaks = all.chunk_by(|a, b| (a.drop_pct > 50.0) == (b.drop_pct > 50.0));
    StarlinkHistory {
        step_s: STEP as u32,
        first,
        seconds: (end - first) as u32,
        down_mbps: graph(|s| Some(s.down_mbps)),
        up_mbps: graph(|s| Some(s.up_mbps)),
        latency_ms: graph(|s| s.latency_ms),
        drop_pct: graph(|s| Some(s.drop_pct)),
        watts: graph(|s| Some(s.watts)),
        watts_now: all.last().map(|s| s.watts),
        down_bytes: bytes(sum(|s| s.down_mbps)),
        up_bytes: bytes(sum(|s| s.up_mbps)),
        energy_wh: Some((sum(|s| s.watts) / 3600.0) as f32),
        lost_s: Some((sum(|s| s.drop_pct) / 100.0) as f32),
        breaks: Some(breaks.filter(|run| run[0].drop_pct > 50.0).count() as u32),
    }
}

/// Its map of the sky: a tree in the west and a mast in the east stand in the way.
pub(super) fn map() -> StarlinkMap {
    let towards = |azimuth: f32, from_top: f32| {
        let (azimuth, from_top) = (azimuth.to_radians(), from_top.to_radians());
        let flat = from_top.sin();
        [flat * azimuth.cos(), flat * azimuth.sin(), from_top.cos()]
    };
    let look = towards(AZIMUTH, 90.0 - ELEVATION);
    map_of(|n, azimuth, from_top| {
        // It sees 55 degrees around the direction it looks to, and nothing low.
        let at = towards(azimuth, from_top);
        let beside: f32 = at.iter().zip(look).map(|(a, b)| a * b).sum();
        if from_top > 65.0 || beside < 55_f32.to_radians().cos() {
            return None;
        }
        let crown = 50.0 + 5.0 * (azimuth / 4.0).sin();
        let tree = (244.0..281.0).contains(&azimuth) && from_top > crown;
        let mast = (52.0..57.0).contains(&azimuth) && from_top > 22.0;
        Some(tree || mast).map(|blocked| spot(n, blocked))
    })
}

/// How free a cell is that has something in the way, or not. No two are quite the same.
fn spot(n: u64, blocked: bool) -> f32 {
    if blocked {
        0.25 * chance(n, 7)
    } else if chance(n, 8) > 0.985 {
        0.7
    } else {
        1.0
    }
}

/// A map from what is seen in a direction: the number of the cell, its azimuth and how far
/// it is from straight up, degrees.
fn map_of(seen: impl Fn(u64, f32, f32) -> Option<f32>) -> StarlinkMap {
    let middle = f32::from(SIDE - 1) / 2.0;
    let cell = |row: u16, col: u16| {
        let north = middle - f32::from(row);
        let east = f32::from(col) - middle;
        let from_top = north.hypot(east) / middle * EDGE_DEG;
        let azimuth = east.atan2(north).to_degrees().rem_euclid(360.0);
        let n = u64::from(row) * u64::from(SIDE) + u64::from(col);
        seen(n, azimuth, from_top).map_or(0, StarlinkMap::level)
    };
    StarlinkMap {
        frame: SkyFrame::North,
        rows: SIDE,
        cols: SIDE,
        edge_deg: Some(EDGE_DEG),
        cells: (0..SIDE)
            .flat_map(|row| (0..SIDE).map(move |col| (row, col)))
            .map(|(row, col)| cell(row, col))
            .collect(),
    }
}

/// A dish among trees that has nearly every trouble: what it tells of a second.
fn poor_second(n: u64) -> Second {
    let mut now = Second::at(n);
    let gone = chance(n / 9, 11) > 0.72;
    if gone {
        now = Second {
            down_mbps: 0.0,
            up_mbps: 0.0,
            latency_ms: None,
            drop_pct: 100.0,
            ..now
        };
    } else {
        now.down_mbps *= 0.09;
        now.up_mbps *= 0.05;
        now.latency_ms = now
            .latency_ms
            .map(|ms| ms * if chance(n / 6, 12) > 0.9 { 14.0 } else { 3.0 });
    }
    now
}

/// The states of the page that the demo dish does not have by itself. `None` for a name
/// that is none of them.
pub(crate) fn special(name: &str) -> Option<(StarlinkStatus, StarlinkHistory, StarlinkMap)> {
    let well = || (status(1), history(1), map());
    Some(match name {
        "starlink-off" => without(DishContact::Unreachable),
        "starlink-new" => without(DishContact::Unreadable),
        "starlink-asking" | "starlink-asking-details" => without(DishContact::Asking),
        "starlink-details" | "starlink-more" => well(),
        // One on a mobile plan: the map turns with it, and it lies flat on a roof.
        "starlink-roof" | "starlink-roof-details" => {
            let (mut status, history, mut map) = well();
            map.frame = SkyFrame::Dish;
            status.aim = DishAim {
                azimuth: Some(141.0),
                elevation: Some(87.0),
                tilt: Some(3.0),
                uncertainty: Some(2.0),
                motors: Some(false),
                ..DishAim::default()
            };
            status.watched_s = Some(9 * 3600);
            (status, history, map)
        }
        // It was switched on a few minutes ago.
        "starlink-young" | "starlink-young-details" => {
            let runs = 260;
            let (mut status, _, _) = well();
            status.uptime_s = Some(runs);
            status.watched_s = Some(runs - 70);
            status.obstructed_pct = Some(0.0);
            status.obstructed_time_pct = Some(0.0);
            status.aim.uncertainty = Some(24.0);
            status.alerts = vec![DishAlert::MapReset];
            status.update = DishUpdate::Loading;
            status.update_pct = Some(40.0);
            // The ways of the first satellites.
            let map = map_of(|_, azimuth, from_top| {
                let (sin, cos) = azimuth.to_radians().sin_cos();
                let (x, y) = (from_top * sin, from_top * cos);
                let way = |from: f32, lean: f32| (y - from - lean * x).abs() < 1.6;
                let seen = way(30.0, 0.8) || way(-8.0, -1.3) || way(48.0, 0.1);
                (seen && from_top < 55.0).then_some(1.0)
            });
            (status, history_of(runs, Second::at), map)
        }
        "starlink-trouble" | "starlink-trouble-details" | "starlink-trouble-more" => {
            let status = StarlinkStatus {
                contact: DishContact::Reached,
                state: DishState::Obstructed,
                obstructed: Some(true),
                obstructed_pct: Some(27.0),
                obstructed_time_pct: Some(23.0),
                watched_s: Some(5 * 3600),
                drop_pct: Some(62.0),
                signal: DishSignal::AlwaysWeak,
                signal_pct: Some(18.0),
                gps_ok: Some(false),
                gps_satellites: Some(2),
                cable_mbps: Some(100),
                aim: DishAim {
                    azimuth: Some(204.0),
                    elevation: Some(31.0),
                    tilt: Some(59.0),
                    wanted_azimuth: Some(12.0),
                    wanted_elevation: Some(72.0),
                    uncertainty: Some(4.0),
                    motors: Some(false),
                },
                update: DishUpdate::NeedsRestart,
                down_bps: Some(380_000.0),
                latency_ms: Some(1_240.0),
                uptime_s: Some(100 * 3600),
                alerts: vec![
                    DishAlert::UpdateWaiting,
                    DishAlert::Hot,
                    DishAlert::NotUpright,
                    DishAlert::WeakSignal,
                    DishAlert::SlowCable,
                    DishAlert::SpeedLimited,
                    DishAlert::PowerSupplyHot,
                ],
                ..StarlinkStatus::default()
            };
            // A row of trees from the south to the west, and a roof in the east.
            let map = map_of(|n, azimuth, from_top| {
                if from_top > 63.0 + 2.0 * (azimuth / 9.0).sin() {
                    return None;
                }
                let crown = 30.0 + 9.0 * (azimuth / 5.0).sin() + 4.0 * (azimuth / 2.3).cos();
                let trees = (165.0..292.0).contains(&azimuth) && from_top > crown;
                let roof = (70.0..104.0).contains(&azimuth) && from_top > 47.0;
                Some(spot(n, trees || roof))
            });
            (status, history_of(100 * 3600, poor_second), map)
        }
        _ => return None,
    })
}

fn without(contact: DishContact) -> (StarlinkStatus, StarlinkHistory, StarlinkMap) {
    let status = StarlinkStatus::without_answer(contact);
    (status, StarlinkHistory::default(), StarlinkMap::default())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_dish_moves_like_a_real_one() {
        let (old, new) = (history(20), history(25));
        assert_eq!((old.steps(), new.steps()), (180, 180));
        assert_eq!(new.first, old.first + 5);
        assert_eq!(new.down_mbps[..179], old.down_mbps[1..]);
        assert!(old.breaks >= Some(1) && old.lost_s >= Some(6.0));
        assert!(old.latency_ms.iter().any(Option::is_none), "a gap");
        let watts = old.energy_wh.unwrap() * 4.0;
        assert!((40.0..90.0).contains(&watts), "{watts}");
        assert_ne!(status(1).down_bps, status(2).down_bps);
        let now = history(9).down_mbps[179].unwrap();
        assert!(status(9).down_bps.unwrap() <= now.peak * 1e6 + 1.0);
    }

    #[test]
    fn its_map_has_a_free_sky_and_something_in_the_way() {
        let map = map();
        assert!(map.is_known());
        let clear = |row, col| map.clear(row, col);
        assert_eq!(clear(61, 61), Some(1.0), "straight up");
        assert_eq!((clear(0, 0), clear(122, 122)), (None, None));
        // Up is north and left is west, where the tree is.
        assert!(clear(61, 15).unwrap() < 0.3);
        assert!(clear(18, 61).unwrap() > 0.5);
        let blocked = map
            .cells
            .iter()
            .filter(|cell| (1..8).contains(*cell))
            .count();
        let seen = map.cells.iter().filter(|cell| **cell > 0).count();
        assert!(
            (1..10).contains(&(blocked * 100 / seen)),
            "{blocked} of {seen}"
        );
    }
}
