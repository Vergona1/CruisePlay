//! The map of the sky: where the dish saw something in the way of the satellites.

use carlink_core::{SkyFrame, StarlinkMap};

use super::dish::{Message, Value, number};
use super::history::Floats;

/// What the answer says. `None` when there is no map in it that makes sense.
pub(super) fn sky_of(response: &[u8]) -> Option<StarlinkMap> {
    let map = Message(response).message(number::DISH_MAP)?;
    let whole = |field| map.field(field).and_then(Value::whole);
    let side = |field| {
        let cells = u16::try_from(whole(field)?).ok()?;
        (1..=StarlinkMap::MOST).contains(&cells).then_some(cells)
    };
    let (rows, cols) = (side(number::MAP_ROWS)?, side(number::MAP_COLS)?);
    let clear = Floats::of(map, number::MAP_CELLS)?;
    if clear.len() != usize::from(rows) * usize::from(cols) {
        return None;
    }
    // -1 was never seen.
    let level = |clear: f32| match clear >= 0.0 {
        true => StarlinkMap::level(clear),
        false => 0,
    };
    let edge = map.field(number::MAP_EDGE_DEG).and_then(Value::number);
    Some(StarlinkMap {
        frame: match whole(number::MAP_FRAME) {
            Some(1) => SkyFrame::North,
            Some(2) => SkyFrame::Dish,
            _ => SkyFrame::Unknown,
        },
        rows,
        cols,
        edge_deg: edge.filter(|deg| (1.0..=90.0).contains(deg)),
        cells: clear.iter().map(level).collect(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::dish::put_bytes;
    use super::super::dish::testing::{message, put_float, put_floats, put_whole};
    use super::*;

    fn answer(rows: u64, cols: u64, cells: &[f32], frame: u64) -> Vec<u8> {
        let map = message(|out| {
            put_whole(out, number::MAP_ROWS, rows);
            put_whole(out, number::MAP_COLS, cols);
            put_floats(out, number::MAP_CELLS, cells);
            put_float(out, 4, 10.0);
            put_float(out, number::MAP_EDGE_DEG, 80.0);
            put_whole(out, number::MAP_FRAME, frame);
        });
        message(|out| put_bytes(out, number::DISH_MAP, &map))
    }

    #[test]
    fn a_map_is_read_row_by_row() {
        let map = sky_of(&answer(2, 3, &[-1.0, 0.0, 0.5, 1.0, f32::NAN, 7.0], 1)).unwrap();
        assert_eq!((map.rows, map.cols, map.edge_deg), (2, 3, Some(80.0)));
        assert_eq!(map.frame, SkyFrame::North);
        assert_eq!(map.cells, [0, 1, 8, 15, 0, 15]);
        assert_eq!((map.clear(0, 1), map.clear(0, 2)), (Some(0.0), Some(0.5)));
    }

    #[test]
    fn only_a_map_of_the_earth_has_a_north() {
        let frame = |frame| sky_of(&answer(1, 1, &[1.0], frame)).unwrap().frame;
        assert_eq!(frame(2), SkyFrame::Dish);
        assert_eq!(frame(0), SkyFrame::Unknown);
        assert_eq!(frame(9), SkyFrame::Unknown);
    }

    #[test]
    fn a_strange_map_is_none_and_takes_no_memory() {
        let cells = [1.0; 6];
        for (rows, cols) in [
            (0, 0),
            (3, 3),
            (6, 0),
            (u64::MAX, 6),
            (60_000, 60_000),
            (1, 5),
        ] {
            assert_eq!(sky_of(&answer(rows, cols, &cells, 1)), None);
        }
        assert_eq!(sky_of(&answer(1, 300, &[1.0; 300], 1)), None);
        assert_eq!(sky_of(&[]), None);
        let whole = answer(2, 3, &cells, 1);
        for end in 0..whole.len() {
            let _ = sky_of(&whole[..end]);
            let mut changed = whole.clone();
            changed[end] ^= 0xFF;
            let _ = sky_of(&changed);
        }
    }

    #[test]
    fn even_the_busiest_map_is_a_message_that_the_screen_takes() {
        let side = u64::from(StarlinkMap::MOST);
        let cells = Vec::from_iter((0..side * side).map(|n| (n % 2) as f32));
        let map = sky_of(&answer(side, side, &cells, 1)).unwrap();
        let event = carlink_core::ShellEvent::StarlinkMap(map);
        assert!(carlink_core::ipc::encode_line(&event).unwrap().len() < 100_000);
    }
}
