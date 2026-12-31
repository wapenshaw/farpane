//! High Performance: video and sound that the Mac sends over UDP, protected with
//! keys that travel inside the encrypted connection.
//!
//! Ported from zDesk's `vnc_apple_media.rs`, except for the four strips that larger
//! screens are sent in.

mod offer;
mod pictures;
mod references;
mod reorder;
mod reports;
mod srtp;
mod strips;

pub use offer::{Leg, MOST_BITS, MasterKey, Offer, Reply, Wish};
pub use pictures::{Picture, Pictures, Pushed};
pub use reorder::{Held, Reorder};
pub use reports::{
    RateReports, acknowledgement, keyframe_request, receiver_report, refresh_request,
};
pub use srtp::{Packet, Rejected, ReportSealer, SrtpReceiver};
pub use strips::{Frames, Next, STRIPS, strips};

/// The Mac picks HEVC when offered both, so asking for H.264 means offering it
/// alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Hevc,
    H264,
}

impl Codec {
    /// The number the Mac's video packets carry.
    pub const fn payload_type(self) -> u8 {
        match self {
            Self::Hevc => 100,
            Self::H264 => 123,
        }
    }
}

/// The Mac always sends AAC-ELD, whatever is offered.
pub const SOUND_PAYLOAD_TYPE: u8 = 101;
/// What a decoder must be told about the sound, which the Mac never says itself:
/// AAC-ELD, 48 kHz, stereo, 480-sample units, no SBR. Measured by zDesk.
pub const SOUND_CONFIG: [u8; 4] = [0xf8, 0xe6, 0x50, 0x00];
pub const SOUND_RATE: u32 = 48_000;
/// Ticks a second in the video packets' timestamps.
pub const VIDEO_CLOCK: u32 = 24_000;

/// A packet with the number `index`, for the tests.
#[cfg(test)]
fn test_packet(index: u64, payload: &[u8]) -> Packet<'_> {
    Packet {
        payload_type: 100,
        marker: false,
        refresh: false,
        sequence: index as u16,
        index,
        timestamp: 0,
        ssrc: 1,
        payload,
    }
}
