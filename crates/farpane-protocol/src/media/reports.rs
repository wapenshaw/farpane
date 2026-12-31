//! What this side tells the Mac while it receives. The Mac takes a report only
//! from the sender number in the offer.

use std::time::{Duration, Instant};

use super::VIDEO_CLOCK;

/// Sent every second on both streams, or the Mac stops them.
pub fn receiver_report(ssrc: u32) -> [u8; 8] {
    let [a, b, c, d] = ssrc.to_be_bytes();
    [0x80, 201, 0, 1, a, b, c, d]
}

/// Ask for a picture that needs no earlier one. The Mac ignores a request within
/// a second of its last such picture, so repeat it until one comes.
pub fn keyframe_request(ssrc: u32, media_ssrc: u32) -> [u8; 12] {
    let ([a, b, c, d], [e, f, g, h]) = (ssrc.to_be_bytes(), media_ssrc.to_be_bytes());
    [0x81, 206, 0, 2, a, b, c, d, e, f, g, h]
}

/// Tell the Mac that this side has the HEVC picture with this timestamp. Its
/// encoder keeps the newest such picture, so that it can answer
/// [`refresh_request`]. Must be alone in its datagram.
pub fn acknowledgement(ssrc: u32, timestamp: u32) -> [u8; 16] {
    let ([a, b, c, d], [e, f, g, h]) = (ssrc.to_be_bytes(), timestamp.to_be_bytes());
    [0x80, 204, 0, 3, a, b, c, d, 0, 0, 0, 5, e, f, g, h]
}

/// Ask for a picture made only from the newest acknowledged one, which is
/// smaller than a keyframe. With none acknowledged the Mac sends a keyframe. It
/// ignores this as often as [`keyframe_request`].
pub fn refresh_request(ssrc: u32, media_ssrc: u32, (width, height): (u16, u16)) -> [u8; 16] {
    let ([a, b, c, d], [e, f, g, h]) = (ssrc.to_be_bytes(), media_ssrc.to_be_bytes());
    let ([i, j], [k, l]) = (width.to_be_bytes(), height.to_be_bytes());
    [0x82, 206, 0, 3, a, b, c, d, e, f, g, h, i, j, k, l]
}

/// The Mac's own ceiling, in kbit/s. It ignores this estimate.
const BANDWIDTH: u16 = 60_000;
/// A delay jump this large is a clock change, not a queue.
const JUMP: f64 = 30.0;

/// The `RCTL` report, sent every 50 ms. The Mac raises its bitrate from 20 to
/// 60 Mbit/s only while these say that no queue is building.
pub struct RateReports {
    started: Instant,
    ssrc: Option<u32>,
    packets: u32,
    newest: Option<(u32, Instant)>,
    first: Option<Instant>,
    ticks: u64,
    /// Fast and slow averages of how late pictures arrive, in seconds.
    fast: f64,
    slow: f64,
    /// The most packets that went missing in a row since the last report.
    burst: u64,
}

impl RateReports {
    pub fn new(started: Instant) -> Self {
        Self {
            started,
            ssrc: None,
            packets: 0,
            newest: None,
            first: None,
            ticks: 0,
            fast: 0.0,
            slow: 0.0,
            burst: 0,
        }
    }

    /// This many packets in a row never came. From about 5 on, the Mac goes down
    /// to its lowest rate at once.
    pub fn lost(&mut self, packets: u64) {
        self.burst = self.burst.max(packets);
    }

    /// How much later pictures come than they did at best, which is how long they
    /// wait in some queue on the way.
    pub fn queued(&self) -> Duration {
        Duration::try_from_secs_f64(self.fast - self.slow).unwrap_or_default()
    }

    /// Count a video packet that arrived at `at`.
    pub fn received(&mut self, ssrc: u32, timestamp: u32, at: Instant) {
        if self.ssrc != Some(ssrc) {
            *self = Self {
                ssrc: Some(ssrc),
                ..Self::new(self.started)
            };
        }
        self.packets = self.packets.wrapping_add(1);
        let (Some(first), Some((previous, _))) = (self.first, self.newest) else {
            (self.first, self.newest) = (Some(at), Some((timestamp, at)));
            return;
        };
        let step = timestamp.wrapping_sub(previous) as i32;
        // Overtaken on the way. The time since then has been counted already.
        if step < 0 {
            return;
        }
        self.newest = Some((timestamp, at));
        // Only a picture's first packet says how late the picture is.
        if step == 0 {
            return;
        }
        self.ticks += step as u64;
        let late =
            at.duration_since(first).as_secs_f64() - self.ticks as f64 / f64::from(VIDEO_CLOCK);
        if (late - self.fast).abs() > JUMP {
            (self.first, self.ticks) = (Some(at), 0);
            (self.fast, self.slow) = (0.0, 0.0);
            return;
        }
        self.slow += 0.0001 * (late - self.slow);
        self.fast += 0.1 * (late - self.fast);
        self.slow = self.slow.min(self.fast);
    }

    /// `None` until a picture has arrived. Must be alone in its datagram.
    pub fn report(&mut self, ssrc: u32, now: Instant) -> Option<[u8; 32]> {
        let (timestamp, at) = self.newest?;
        let held = now.duration_since(at).as_millis().min(0xffff) as u16;
        let clock = (now.duration_since(self.started).as_micros() * 1024 / 1_000_000) as u16;
        let delay = ((self.fast - self.slow) * 8192.0).min(65_535.0) as u16;
        let burst = std::mem::take(&mut self.burst).min(15) as u16;
        let mut out = [0; 32];
        out[..4].copy_from_slice(&[0x80, 204, 0, 7]);
        out[4..8].copy_from_slice(&ssrc.to_be_bytes());
        out[8..12].copy_from_slice(b"RCTL");
        out[12..16].copy_from_slice(&[0x85, 0, 0, 4]);
        for (at, value) in [
            (16, (timestamp >> 8) as u16),
            (22, held),
            (24, clock),
            (26, delay),
            (28, burst << 12 | (self.packets & 0xfff) as u16),
            (30, BANDWIDTH),
        ] {
            out[at..at + 2].copy_from_slice(&value.to_be_bytes());
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sixty pictures a second for two seconds, each `extra` later than the last.
    fn delay_after(extra: Duration) -> u16 {
        let start = Instant::now();
        let mut reports = RateReports::new(start);
        assert!(reports.report(1, start).is_none());
        let mut at = start;
        for picture in 0..120u32 {
            at = start + Duration::from_secs(1) * picture / 60 + extra * picture;
            // The timestamp wraps on the way.
            let timestamp = (u32::MAX - 10_000).wrapping_add(picture * VIDEO_CLOCK / 60);
            reports.received(9, timestamp, at);
            reports.received(9, timestamp, at);
        }
        reports.lost(3);
        reports.lost(40);
        reports.lost(1);
        let report = reports.report(1, at).unwrap();
        assert_eq!(report[28] >> 4, 15, "the longest run, as far as it fits");
        let report = reports.report(1, at).unwrap();
        assert_eq!(report[28] >> 4, 0, "told once");
        assert_eq!(report[28..30], 240u16.to_be_bytes(), "packets");
        u16::from_be_bytes([report[26], report[27]])
    }

    #[test]
    fn only_a_growing_queue_is_reported_as_delay() {
        assert!(delay_after(Duration::ZERO) < 10);
        let second = 8192;
        assert!(delay_after(Duration::from_millis(5)) > second / 3);
    }

    /// Late packets once made the time between pictures count twice, which hid a
    /// queue.
    #[test]
    fn a_queue_shows_also_if_packets_overtake_each_other() {
        let start = Instant::now();
        let queued = |overtaken: bool| {
            let mut reports = RateReports::new(start);
            for picture in 0..120u32 {
                let at = start + Duration::from_millis(20) * picture;
                let timestamp = |picture: u32| picture * VIDEO_CLOCK / 60;
                reports.received(9, timestamp(picture), at);
                if overtaken && picture > 0 {
                    let late = at + Duration::from_millis(1);
                    reports.received(9, timestamp(picture - 1), late);
                }
            }
            reports.queued()
        };
        assert!(queued(false) > Duration::from_millis(300));
        assert_eq!(queued(true), queued(false));
    }
}
