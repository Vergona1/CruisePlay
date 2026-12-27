//! Sees that the car is on another network.
//!
//! At each start the Pi may join the Wi-Fi of the house and lose it a minute later on the
//! road. A connection of the old network stays open for many minutes: nothing comes back,
//! and what goes into it is lost.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

/// The address of ours that leads to the internet. Nothing is sent: a UDP socket only
/// asks for the route when it connects.
pub(crate) fn way_out() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(1, 1, 1, 1), 443)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Compares the way out with the one at the beginning.
#[derive(Debug, Default)]
pub(crate) struct WayOut {
    from: Option<IpAddr>,
    /// The new address, seen at the last look.
    other: Option<IpAddr>,
}

impl WayOut {
    /// `true` when another address leads out at two looks in a row. No way out at all is no
    /// other network: the old one may come back, and its connections with it.
    pub(crate) fn moved(&mut self, now: Option<IpAddr>) -> bool {
        let Some(now) = now else {
            self.other = None;
            return false;
        };
        if *self.from.get_or_insert(now) == now {
            self.other = None;
            return false;
        }
        self.other.replace(now) == Some(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_network_is_seen_and_a_short_gap_is_none() {
        let ip = |last| Some(IpAddr::from([192, 0, 2, last]));
        let mut way = WayOut::default();
        // The first way out is the one that counts, also when it comes late. Then a gap.
        for now in [None, ip(1), ip(1), None, None, ip(1)] {
            assert!(!way.moved(now), "{now:?}");
        }
        // One look may fall into the change.
        for now in [ip(2), ip(1), ip(2), None, ip(2), ip(3)] {
            assert!(!way.moved(now), "{now:?}");
        }
        assert!(way.moved(ip(3)));
    }

    #[test]
    fn asking_for_the_way_out_gives_an_address_that_can_be_compared() {
        assert_ne!(way_out(), Some(IpAddr::from(Ipv4Addr::UNSPECIFIED)));
    }
}
