//! What is to be written to the unit, one after the other. Nothing that has waited too long
//! goes out: the screen has said by then that it failed.

use std::collections::VecDeque;

use carlink_core::MayWrite;
use tokio::time::Instant;

use crate::wire::Packet;

/// One packet on its way to the unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    /// Over this connection.
    pub no: u32,
    /// What.
    pub packet: Packet,
    /// It must have begun before this moment, else it is dropped.
    pub until: Instant,
    /// Whoever wished it is asked once more. For what locks the pedal or changes its curve.
    pub may: Option<MayWrite>,
}

impl Write {
    /// To be asked directly before it goes out, and only then: a yes counts as sent.
    pub fn may_begin(&self, now: Instant) -> bool {
        now < self.until && self.may.as_ref().is_none_or(|may| may.now().is_ok())
    }
}

/// Those that wait for their turn.
#[derive(Debug, Default)]
pub struct Writes(VecDeque<Write>);

impl Writes {
    /// Puts one at the end.
    pub fn push(&mut self, write: Write) {
        self.0.push_back(write);
    }

    /// The next one that is not too late. The numbers of the connections whose packets
    /// were dropped for their age are added to `late`.
    pub fn next(&mut self, now: Instant, late: &mut Vec<u32>) -> Option<Write> {
        while let Some(write) = self.0.pop_front() {
            if now < write.until {
                return Some(write);
            }
            late.push(write.no);
        }
        None
    }

    /// Everything for this connection is dropped.
    pub fn forget(&mut self, no: u32) {
        self.0.retain(|write| write.no != no);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn what_has_waited_too_long_is_dropped() {
        let start = Instant::now();
        let s = |s| start + Duration::from_secs(s);
        let write = |no, until| Write {
            no,
            packet: Packet {
                to: "x".into(),
                bytes: vec![1],
                answered: true,
            },
            until,
            may: None,
        };
        let (mut writes, mut late) = (Writes::default(), Vec::new());
        for (no, until) in [(1, s(2)), (2, s(3)), (3, s(9)), (4, s(9))] {
            writes.push(write(no, until));
        }
        assert_eq!(writes.next(s(0), &mut late).map(|w| w.no), Some(1));
        writes.forget(3);
        assert_eq!(writes.next(s(3), &mut late).map(|w| w.no), Some(4));
        assert_eq!(late, [2], "its last moment is already too late");
        assert_eq!(writes.next(s(3), &mut late), None);
        // The one behind a write is asked only at its own moment.
        let may = MayWrite::new(|| Ok(()));
        writes.push(Write {
            may: Some(may.clone()),
            ..write(5, s(9))
        });
        let last = writes.next(s(4), &mut late).unwrap();
        assert!(!may.was_given());
        assert!(!last.may_begin(s(9)) && !may.was_given());
        assert!(last.may_begin(s(4)) && may.was_given());
    }
}
