//! What the Starlink page shows: the state of the dish, read from the dish itself.
//!
//! Three messages, because they change at a different pace: [`StarlinkStatus`] every two
//! seconds, [`StarlinkHistory`] with the graphs every few, and [`StarlinkMap`] rarely.
//!
//! Only what the driver has a use for. Ids, serial numbers, routers and the position are
//! never read, so there is no place for them here. The direction and the map of a dish say
//! something about where it stands: they are shown, and never logged or stored.

use serde::{Deserialize, Serialize};

/// Whether the dish was reached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DishContact {
    /// It was not asked yet, or the first answer is still on its way.
    #[default]
    Asking,
    /// It answered.
    Reached,
    /// Nobody answered at its address.
    Unreachable,
    /// Somebody answered, but not with a state that this version can read.
    Unreadable,
}

/// What the dish is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DishState {
    /// It has internet.
    Online,
    /// It looks for satellites, or waits for one.
    Searching,
    /// It is starting.
    Starting,
    /// Something is in its view, and it has no internet for that.
    Obstructed,
    /// It is folded for a transport.
    Stowed,
    /// It turned itself off until it is cooler.
    TooHot,
    /// It sleeps to save power.
    Asleep,
    /// It has satellites but no internet.
    NoInternet,
    /// It did not say.
    #[default]
    #[serde(other)]
    Unknown,
}

/// What the dish complains about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DishAlert {
    /// It cannot turn itself.
    MotorsStuck,
    /// It is hot and works slower.
    Hot,
    /// It is too hot and turned itself off.
    TooHot,
    /// It does not stand upright.
    NotUpright,
    /// It is not where its plan allows it.
    WrongPlace,
    /// It is not where it is expected.
    UnexpectedPlace,
    /// It does not know where it is, and has no service for that.
    PlaceUnknown,
    /// Its cable is slow.
    SlowCable,
    /// Nothing answers at the other end of its cable.
    NoCable,
    /// An update waits for a restart.
    UpdateWaiting,
    /// It melts snow.
    Heating,
    /// Its power supply is hot.
    PowerSupplyHot,
    /// It works less to save power.
    SavingPower,
    /// Its signal is weaker than was predicted.
    WeakSignal,
    /// It started its map of the sky anew.
    MapReset,
    /// There is water in the dish.
    WaterInDish,
    /// There is water in the router.
    WaterInRouter,
    /// The speed is limited, by the plan or by the owner.
    SpeedLimited,
    /// It moves too fast for its plan.
    TooFast,
    /// The account does not let it work: no plan, or its data is used up.
    AccountStopped,
    /// The service is off for another reason.
    ServiceOff,
    /// A message of a newer version.
    #[serde(other)]
    Other,
}

/// How well it hears the satellites.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DishSignal {
    /// Well enough.
    Good,
    /// Not above the noise right now.
    Weak,
    /// Too weak for a longer time.
    AlwaysWeak,
    /// A message of a newer version.
    #[default]
    #[serde(other)]
    Unknown,
}

/// What the software of the dish is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DishUpdate {
    /// Nothing is waiting.
    UpToDate,
    /// It loads a new version.
    Loading,
    /// It checks or writes the new version.
    Installing,
    /// The new version waits for a restart.
    NeedsRestart,
    /// Updates are turned off.
    Off,
    /// The update went wrong.
    Failed,
    /// It did not say.
    #[default]
    #[serde(other)]
    Unknown,
}

/// Where the dish looks to, in degrees.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DishAim {
    /// Clockwise from north: 0 up to 360.
    pub azimuth: Option<f32>,
    /// Above the horizon: 90 is straight up.
    pub elevation: Option<f32>,
    /// How far the dish leans out of level: 0 is flat.
    pub tilt: Option<f32>,
    /// The azimuth it would like to have.
    pub wanted_azimuth: Option<f32>,
    /// The elevation it would like to have.
    pub wanted_elevation: Option<f32>,
    /// How far these numbers may be wrong.
    pub uncertainty: Option<f32>,
    /// It has motors to turn itself. One without is turned by hand.
    pub motors: Option<bool>,
}

/// The state of the dish. A value that it did not tell is `None`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StarlinkStatus {
    /// Whether it was reached; the rest only counts when it was.
    pub contact: DishContact,
    /// What it is doing.
    pub state: DishState,
    /// Something is in its view right now.
    pub obstructed: Option<bool>,
    /// How much of its view is blocked, percent.
    pub obstructed_pct: Option<f32>,
    /// How much of the time something was in the way, percent.
    pub obstructed_time_pct: Option<f32>,
    /// For how many seconds it has watched its view for the two numbers above.
    pub watched_s: Option<u64>,
    /// Bits per second that arrive right now.
    pub down_bps: Option<f32>,
    /// Bits per second that leave right now.
    pub up_bps: Option<f32>,
    /// Milliseconds there and back.
    pub latency_ms: Option<f32>,
    /// How many of its pings get lost right now, percent.
    pub drop_pct: Option<f32>,
    /// Seconds since it started.
    pub uptime_s: Option<u64>,
    /// How well it hears the satellites.
    pub signal: DishSignal,
    /// How good its signal is, percent.
    pub signal_pct: Option<f32>,
    /// It knows from GPS where it is.
    pub gps_ok: Option<bool>,
    /// So many GPS satellites it hears.
    pub gps_satellites: Option<u32>,
    /// The speed of the cable between the dish and the router, Mbps.
    pub cable_mbps: Option<u32>,
    /// Where it looks to.
    pub aim: DishAim,
    /// What its software is doing.
    pub update: DishUpdate,
    /// How far an update is, percent. Only while one is loaded or installed.
    pub update_pct: Option<f32>,
    /// What it complains about.
    pub alerts: Vec<DishAlert>,
}

impl StarlinkStatus {
    /// A status without an answer of the dish.
    pub fn without_answer(contact: DishContact) -> Self {
        Self {
            contact,
            ..Self::default()
        }
    }
}

/// One step of a graph: the mean of its samples, and the highest of them. So a short
/// peak or a single lost second is still seen. In JSON `[mean, peak]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 2]", into = "[f32; 2]")]
pub struct DishPoint {
    /// The mean of the step.
    pub mean: f32,
    /// The highest value in it.
    pub peak: f32,
}

impl From<[f32; 2]> for DishPoint {
    fn from([mean, peak]: [f32; 2]) -> Self {
        Self { mean, peak }
    }
}

impl From<DishPoint> for [f32; 2] {
    fn from(point: DishPoint) -> Self {
        [point.mean, point.peak]
    }
}

/// A graph, oldest step first. `None` is a step without a value: a gap in the line.
pub type DishGraph = Vec<Option<DishPoint>>;

/// The last 15 minutes of the dish, already reduced for drawing.
///
/// The steps lie on a fixed raster of the dish: a step that is drawn keeps its samples and
/// only moves to the left. Just the newest one still changes until it is full. So a page
/// that draws step `i` at `i * step_s` seconds after [`StarlinkHistory::first`] sees no
/// line that trembles. All graphs have the same length.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StarlinkHistory {
    /// The seconds that one step stands for.
    pub step_s: u32,
    /// The first second in the graphs, counted since the start of the dish.
    pub first: u64,
    /// So many seconds are in the graphs and in the sums below. The newest step ends here.
    pub seconds: u32,
    /// Mbps that arrived.
    pub down_mbps: DishGraph,
    /// Mbps that left.
    pub up_mbps: DishGraph,
    /// Milliseconds there and back. No value while every ping was lost.
    pub latency_ms: DishGraph,
    /// Lost pings, percent.
    pub drop_pct: DishGraph,
    /// Power of the dish, watts.
    pub watts: DishGraph,
    /// The power in the newest second.
    pub watts_now: Option<f32>,
    /// Bytes that arrived in this time.
    pub down_bytes: Option<u64>,
    /// Bytes that left in this time.
    pub up_bytes: Option<u64>,
    /// Energy used in this time, watt hours.
    pub energy_wh: Option<f32>,
    /// Seconds without internet in this time. Half of the pings lost for a second is half
    /// a second.
    pub lost_s: Option<f32>,
    /// So often it was gone: seconds in a row with most of their pings lost count once.
    pub breaks: Option<u32>,
}

impl StarlinkHistory {
    /// Nothing is known.
    pub fn is_empty(&self) -> bool {
        self.seconds == 0
    }

    /// How many steps the graphs have.
    pub fn steps(&self) -> usize {
        let all = [
            &self.down_mbps,
            &self.up_mbps,
            &self.latency_ms,
            &self.drop_pct,
            &self.watts,
        ];
        all.iter().map(|graph| graph.len()).max().unwrap_or(0)
    }
}

/// What the upper edge of the map of the sky stands for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyFrame {
    /// The top is north and the right is east, like a road map.
    North,
    /// The map turns with the dish: its top is no direction of the compass. A dish on a
    /// mobile plan is said to send this one, with the bottom where the dish looks to.
    Dish,
    /// It did not say. No direction may be written on the map.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The sky as the dish sees it, seen from above. The middle is straight up, and the
/// distance from the middle grows evenly with the angle away from there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StarlinkMap {
    /// What its top stands for.
    pub frame: SkyFrame,
    /// Cells from the top to the bottom.
    pub rows: u16,
    /// Cells from left to right.
    pub cols: u16,
    /// The angle away from straight up at the middle of an edge, degrees.
    pub edge_deg: Option<f32>,
    /// All cells row by row: 0 was never seen, then from 1 (blocked) up to
    /// [`StarlinkMap::CLEAR`]. In JSON as runs in letters, `a` for 0, as in `120a3p`.
    #[serde(with = "runs")]
    pub cells: Vec<u8>,
}

impl StarlinkMap {
    /// The value of a cell with nothing in the way.
    pub const CLEAR: u8 = 15;

    /// The most cells that a map may have on one side.
    pub const MOST: u16 = 256;

    /// Whether there is a map, and as many cells in it as it says.
    pub fn is_known(&self) -> bool {
        !self.cells.is_empty()
            && self.cells.len() == usize::from(self.rows) * usize::from(self.cols)
    }

    /// How free the sky is there, from 0 (blocked) to 1 (clear). `None` where the dish
    /// never looked, and outside the map.
    pub fn clear(&self, row: u16, col: u16) -> Option<f32> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        let at = usize::from(row) * usize::from(self.cols) + usize::from(col);
        let level = (*self.cells.get(at)?).min(Self::CLEAR).checked_sub(1)?;
        Some(f32::from(level) / f32::from(Self::CLEAR - 1))
    }

    /// The value of a cell for how free it is, as [`StarlinkMap::clear`] tells it.
    pub fn level(clear: f32) -> u8 {
        1 + (clear.clamp(0.0, 1.0) * f32::from(Self::CLEAR - 1)).round() as u8
    }
}

/// Cells as text: how many, when it is more than one, and a letter for their value.
mod runs {
    use std::fmt::Write as _;

    use serde::{Deserialize as _, Deserializer, Serializer};

    use super::StarlinkMap;

    pub fn serialize<S: Serializer>(cells: &[u8], to: S) -> Result<S::Ok, S::Error> {
        let mut out = String::new();
        for run in cells.chunk_by(|a, b| a == b) {
            if run.len() > 1 {
                let _ = write!(out, "{}", run.len());
            }
            out.push(char::from(b'a' + run[0].min(StarlinkMap::CLEAR)));
        }
        to.serialize_str(&out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<u8>, D::Error> {
        // Text that makes no sense is no map, and no reason to refuse the message.
        Ok(read(&String::deserialize(from)?).unwrap_or_default())
    }

    fn read(text: &str) -> Option<Vec<u8>> {
        const MOST: usize = StarlinkMap::MOST as usize * StarlinkMap::MOST as usize;
        let mut cells = Vec::new();
        let mut count = None::<usize>;
        for c in text.bytes() {
            if c.is_ascii_digit() {
                let more = count.unwrap_or(0) * 10 + usize::from(c - b'0');
                count = Some(more).filter(|n| *n <= MOST);
                count?;
                continue;
            }
            let value = c.checked_sub(b'a').filter(|v| *v <= StarlinkMap::CLEAR)?;
            let end = cells.len() + count.take().unwrap_or(1);
            if end > MOST {
                return None;
            }
            cells.resize(end, value);
        }
        count.is_none().then_some(cells)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_daemon_is_understood() {
        let status: StarlinkStatus = serde_json::from_str(
            r#"{"contact":"reached","state":"dancing","alerts":["hot","singing"],"extra":1}"#,
        )
        .unwrap();
        assert_eq!(status.state, DishState::Unknown);
        assert_eq!(status.alerts, [DishAlert::Hot, DishAlert::Other]);
        assert_eq!(status.down_bps, None);
    }

    #[test]
    fn an_older_daemon_is_understood() {
        let status: StarlinkStatus = serde_json::from_str(
            r#"{"contact":"reached","state":"online","down_bps":1e6,"alerts":[]}"#,
        )
        .unwrap();
        assert_eq!(status.down_bps, Some(1e6));
        assert_eq!(status.aim, DishAim::default());
        assert_eq!(status.update, DishUpdate::Unknown);
        let history: StarlinkHistory =
            serde_json::from_str(r#"{"seconds":5,"down_mbps":[[1.5,3],null],"new":[]}"#).unwrap();
        let point = DishPoint {
            mean: 1.5,
            peak: 3.0,
        };
        assert_eq!(history.down_mbps, [Some(point), None]);
        assert_eq!(history.steps(), 2);
        let map: StarlinkMap = serde_json::from_str(r#"{"frame":"moon"}"#).unwrap();
        assert_eq!(map.frame, SkyFrame::Unknown);
        assert!(!map.is_known());
    }

    #[test]
    fn a_map_travels_as_a_short_text() {
        let mut map = StarlinkMap {
            frame: SkyFrame::North,
            rows: 3,
            cols: 100,
            edge_deg: Some(80.0),
            cells: vec![0; 300],
        };
        map.cells[150..170].fill(StarlinkMap::CLEAR);
        map.cells[170] = StarlinkMap::level(0.0);
        let text = serde_json::to_string(&map).unwrap();
        assert!(text.contains(r#""150a20pb129a""#), "{text}");
        assert_eq!(serde_json::from_str::<StarlinkMap>(&text).unwrap(), map);
        assert_eq!(map.clear(1, 50), Some(1.0));
        assert_eq!(map.clear(1, 70), Some(0.0));
        assert_eq!(map.clear(0, 0), None, "never seen");
        assert_eq!((map.clear(3, 0), map.clear(0, 100)), (None, None));
        assert_eq!(StarlinkMap::level(1.0), StarlinkMap::CLEAR);
    }

    #[test]
    fn a_broken_map_is_no_map_and_takes_no_memory() {
        let most = usize::from(StarlinkMap::MOST).pow(2);
        let cells = |text: &str| {
            let line = serde_json::json!({ "rows": 2, "cols": 2, "cells": text }).to_string();
            serde_json::from_str::<StarlinkMap>(&line).unwrap()
        };
        assert!(cells("4p").is_known());
        for bad in [
            "3p",
            "5p",
            "4",
            "4z",
            "-4p",
            "99999999999999999999999p",
            "é",
        ] {
            assert!(!cells(bad).is_known(), "{bad}");
        }
        assert_eq!(cells(&format!("{most}a")).cells.len(), most);
        assert!(cells(&format!("{most}aa")).cells.is_empty());
    }
}
