//! Puts packets that arrive out of order back in place, and decides when a
//! missing one is lost. The Mac never sends a packet twice.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::Packet;

/// How long later packets wait for a missing one.
pub(super) const WAIT: Duration = Duration::from_millis(20);

/// A packet that had to wait.
pub struct Held {
    packet: Packet<'static>,
    payload: Vec<u8>,
    arrived: Instant,
}

impl Held {
    pub fn packet(&self) -> Packet<'_> {
        Packet {
            payload: &self.payload,
            ..self.packet
        }
    }
}

#[derive(Default)]
pub struct Reorder {
    ssrc: Option<u32>,
    next: u64,
    held: BTreeMap<u64, Held>,
    /// When the packet that showed the current gap arrived.
    gap_since: Option<Instant>,
    /// Packets that arrived after a newer one, but in time.
    pub out_of_order: u64,
    /// The longest any of those kept others waiting.
    pub longest_wait: Duration,
    /// Packets that arrived after they had been given up.
    pub too_late: u64,
}

impl Reorder {
    /// Returns the packet if it is the next one, and keeps it otherwise. Call
    /// [`Self::release`] until it returns `None` after every packet, and also
    /// when none arrive.
    pub fn take<'a>(&mut self, packet: Packet<'a>, at: Instant) -> Option<Packet<'a>> {
        if self.ssrc != Some(packet.ssrc) {
            self.ssrc = Some(packet.ssrc);
            self.next = packet.index;
            self.held.clear();
            self.gap_since = None;
        }
        if packet.index < self.next {
            self.too_late += 1;
            return None;
        }
        let newest = self.held.last_key_value().map(|(&index, _)| index);
        if newest.is_some_and(|newest| packet.index < newest) {
            self.out_of_order += 1;
            let waited = self.gap_since.map(|since| at.duration_since(since));
            self.longest_wait = self.longest_wait.max(waited.unwrap_or_default());
        }
        if packet.index == self.next {
            self.next += 1;
            return Some(packet);
        }
        self.gap_since.get_or_insert(at);
        let held = Held {
            packet: Packet {
                payload: &[],
                ..packet
            },
            payload: packet.payload.to_vec(),
            arrived: at,
        };
        self.held.insert(packet.index, held);
        None
    }

    /// Whether packets wait for a missing one.
    pub fn is_waiting(&self) -> bool {
        !self.held.is_empty()
    }

    /// The next packet that waited, once nothing before it is missing or the
    /// wait is over.
    pub fn release(&mut self, now: Instant) -> Option<Held> {
        let (&index, _) = self.held.first_key_value()?;
        let waited = |since| now.duration_since(since) >= WAIT;
        if index != self.next && !self.gap_since.is_some_and(waited) {
            return None;
        }
        let (_, held) = self.held.pop_first()?;
        self.next = index + 1;
        match self.held.first_key_value() {
            None => self.gap_since = None,
            // Another gap, which the first packet after it showed.
            Some((&index, _)) if index != self.next => {
                self.gap_since = self.held.values().map(|held| held.arrived).min();
            }
            Some(_) => {}
        }
        Some(held)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_packet;
    use super::*;

    /// Feed `(index, milliseconds)` in, and return what came out by then.
    fn order(arrivals: &[(u64, u64)], reorder: &mut Reorder) -> Vec<u64> {
        let start = Instant::now();
        let mut out = Vec::new();
        for &(index, ms) in arrivals {
            let at = start + Duration::from_millis(ms);
            let payload = index.to_be_bytes();
            let packet = test_packet(index, &payload);
            let mut keep = |packet: Packet<'_>| {
                assert_eq!(packet.payload, packet.index.to_be_bytes());
                out.push(packet.index);
            };
            if let Some(packet) = reorder.take(packet, at) {
                keep(packet);
            }
            while let Some(held) = reorder.release(at) {
                keep(held.packet());
            }
        }
        out
    }

    #[test]
    fn late_packets_go_back_in_place() {
        let mut reorder = Reorder::default();
        let arrivals = [(65_534, 0), (65_537, 1), (65_536, 2), (65_538, 3)];
        assert_eq!(order(&arrivals, &mut reorder), [65_534]);
        let mut reorder = Reorder::default();
        let arrivals = [(5, 0), (8, 1), (7, 2), (6, 9), (9, 10)];
        assert_eq!(order(&arrivals, &mut reorder), [5, 6, 7, 8, 9]);
        assert_eq!(reorder.out_of_order, 2);
        assert_eq!(reorder.longest_wait, Duration::from_millis(8));
        assert_eq!(reorder.too_late, 0);
    }

    #[test]
    fn a_missing_packet_is_given_up_after_the_wait() {
        let mut reorder = Reorder::default();
        // 6 never comes in time. 9 is missing too, but only since 15 ms.
        let arrivals = [(5, 0), (7, 1), (8, 2), (10, 15), (11, 21)];
        assert_eq!(order(&arrivals, &mut reorder), [5, 7, 8]);
        let mut reorder = Reorder::default();
        let arrivals = [(5, 0), (7, 1), (10, 15), (11, 21), (6, 22), (12, 36)];
        assert_eq!(order(&arrivals, &mut reorder), [5, 7, 10, 11, 12]);
        assert_eq!(reorder.too_late, 1);
    }
}
