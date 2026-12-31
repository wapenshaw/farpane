//! What this viewer offers to receive, and the Mac's answers.

use std::io::Write as _;

use flate2::{Compression, write::ZlibEncoder};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::{Codec, strips};
use crate::wire::Fields;
use crate::{Error, Result};

/// 32 bytes of AES-256 key, then 14 of salt.
pub type MasterKey = [u8; 46];

/// One direction pair of keys, and who this viewer is on that stream.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Leg {
    pub ssrc: u32,
    pub to_mac: MasterKey,
    pub from_mac: MasterKey,
}

impl Leg {
    fn new() -> Self {
        let mut leg = Self {
            ssrc: rand::random(),
            to_mac: [0; 46],
            from_mac: [0; 46],
        };
        rand::fill(&mut leg.to_mac[..]);
        rand::fill(&mut leg.from_mac[..]);
        leg
    }
}

/// One session's offer. The Mac refuses video without sound and sound without
/// video, so it always holds both.
pub struct Offer {
    id: [u8; 16],
    pub sound: Leg,
    pub video: Leg,
}

/// 60 pictures a second, and no pointer drawn into them.
const FLAGS: u32 = 0x1 | 0x4;

/// The model and builds Apple's viewer reported where the offer was measured.
const VIEWER: &[u8] = b"\x08\x00\x10\x01\x1a\x0dVirtualMac2,1\x22\x082215.5.1\x2a\x0525G83";
const LIBRARY: &[u8] = b"Viceroy 1.7.0";
const SOUND_MODE: u8 = 8;
const VIDEO_MODE: u8 = 7;
/// Field 13 of each offer, as observed. Its meaning is unknown.
const SOUND_FIELD_13: u64 = 17_169_649_764_059_066_368;
const VIDEO_FIELD_13: u64 = 17_169_649_764_516_085_760;

/// The most a viewer can ask for, in bits a second.
pub const MOST_BITS: u32 = 60_000_000;
/// Marks the limit in [`LIMITS`] that the Mac applies to its screen's video.
const SCREEN: u64 = 262_144;

/// What this viewer wants to receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wish {
    pub codec: Codec,
    /// The most the video may take, in bits a second, up to [`MOST_BITS`].
    pub most_bits: u32,
    /// Color for every pixel (4:4:4) rather than for every four (4:2:0), which
    /// more graphics cards can decode. Only for HEVC.
    pub full_color: bool,
}

impl From<Codec> for Wish {
    fn from(codec: Codec) -> Self {
        Self {
            codec,
            most_bits: MOST_BITS,
            full_color: true,
        }
    }
}

/// Sound codecs, and bitrate limits where the first value is 0. Apple's viewer
/// sends these.
const LIMITS: [(u64, u64, Option<u64>); 10] = [
    (1, 299, None),
    (4074, 0, Some(16_384)),
    (0, 75_000_000, Some(524_288)),
    (0, 20_000_000, Some(98_304)),
    (0, 40_000_000, Some(12_288)),
    (0, MOST_BITS as u64, Some(SCREEN)),
    (16, 4100, None),
    (0, 100_000_000, Some(1_048_576)),
    (4, 6500, None),
    (0, 6_000_000, Some(131_072)),
];

/// Just enough of a protocol-buffers writer.
#[derive(Default)]
struct Proto(Vec<u8>);

impl Proto {
    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    fn uint(&mut self, field: u64, value: u64) {
        self.varint(field << 3);
        self.varint(value);
    }

    fn uints(&mut self, values: &[(u64, u64)]) {
        for &(field, value) in values {
            self.uint(field, value);
        }
    }

    fn bytes(&mut self, field: u64, value: &[u8]) {
        self.varint(field << 3 | 2);
        self.varint(value.len() as u64);
        self.0.extend_from_slice(value);
    }

    /// What both offers end with.
    fn finish(mut self, limits: &[(u64, u64, Option<u64>)], field_13: u64) -> Vec<u8> {
        self.bytes(6, LIBRARY);
        self.uint(8, 0);
        for &(kind, value, applies_to) in limits {
            let mut limit = Self::default();
            limit.uints(&[(1, kind), (2, value)]);
            if let Some(applies_to) = applies_to {
                limit.uint(3, applies_to);
            }
            self.bytes(9, &limit.0);
        }
        self.uints(&[(13, field_13), (14, 2), (16, 0)]);
        self.0
    }
}

fn sound_blob(ssrc: u32) -> Vec<u8> {
    let mut stream = Proto::default();
    // Field 4 is the set of payload types this side takes, one bit each.
    stream.uints(&[
        (1, ssrc.into()),
        (2, 0),
        (3, 0),
        (4, 0x5e7f),
        (5, 0),
        (6, 0),
    ]);
    let mut blob = Proto::default();
    blob.uints(&[(1, 1), (2, 1)]);
    blob.bytes(3, &stream.0);
    blob.finish(&LIMITS, SOUND_FIELD_13)
}

fn video_blob(ssrc: u32, (width, height): (u16, u16), wish: Wish) -> Vec<u8> {
    let codec = wish.codec;
    let entry = |codec: Codec, levels: &[u64], features: &str, last: u64| {
        let mut entry = Proto::default();
        entry.uint(1, codec.payload_type().into());
        for &level in levels {
            let mut line = Proto::default();
            line.uints(&[(1, 1), (2, level), (3, 50_115), (4, 0)]);
            entry.bytes(2, &line.0);
        }
        entry.bytes(3, features.as_bytes());
        entry.uint(4, last);
        entry.0
    };
    let mut stream = Proto::default();
    stream.uints(&[(1, ssrc.into()), (2, 0)]);
    stream.bytes(
        3,
        &entry(
            Codec::H264,
            &[1, 2, 1, 2],
            "FLS;MS:-1;LF:-1;LTR;CABAC;POS:0;EOD:1;HTS:2;RR:3;AR:4/3,5/8;XR:4/3,5/8;",
            1,
        ),
    );
    if codec == Codec::Hevc {
        stream.bytes(
            3,
            &entry(
                Codec::Hevc,
                &[1, 2],
                "FLS;LF:-1;POS:5;EOD:1;HTS:2;RR:3;POSE:4;AR:4/3,5/8;XR:4/3,5/8;",
                14,
            ),
        );
    }
    stream.uints(&[
        (4, width.into()),
        (5, height.into()),
        (6, strips((width, height)) as u64),
        (7, 1),
        // The pixel formats this side takes, one bit each. 8 is 4:4:4 in 8 bits.
        (8, if wish.full_color { 63 } else { 1 }),
        (9, 1),
        (12, 1),
    ]);
    let mut blob = Proto::default();
    blob.uints(&[(1, 1), (2, 1)]);
    blob.bytes(5, &stream.0);
    // Apple's viewer puts the 40 Mbit/s limit first here.
    let mut limits = LIMITS;
    limits[..=4].rotate_right(1);
    for (_, bits, applies_to) in &mut limits {
        // Without this entry the Mac's encoder gets no bits at all.
        if *applies_to == Some(SCREEN) {
            *bits = wish.most_bits.clamp(1, MOST_BITS).into();
        }
    }
    blob.finish(&limits, VIDEO_FIELD_13)
}

enum Value<'a> {
    Data(&'a [u8]),
    Int(u8),
    Text(&'a str),
}

/// A binary property list holding one small dictionary.
fn property_list(entries: &[(&str, Value<'_>)]) -> Vec<u8> {
    fn marker(out: &mut Vec<u8>, kind: u8, count: usize) {
        match count {
            0..15 => out.push(kind | count as u8),
            15..256 => out.extend_from_slice(&[kind | 0x0f, 0x10, count as u8]),
            _ => {
                out.extend_from_slice(&[kind | 0x0f, 0x11]);
                out.extend_from_slice(&(count as u16).to_be_bytes());
            }
        }
    }
    let mut out = b"bplist00".to_vec();
    let mut offsets = vec![out.len()];
    marker(&mut out, 0xd0, entries.len());
    out.extend(1..=2 * entries.len() as u8); // the keys, then the values
    for (key, _) in entries {
        offsets.push(out.len());
        marker(&mut out, 0x50, key.len());
        out.extend_from_slice(key.as_bytes());
    }
    for (_, value) in entries {
        offsets.push(out.len());
        let (kind, bytes) = match value {
            Value::Int(value) => {
                out.extend_from_slice(&[0x10, *value]);
                continue;
            }
            Value::Data(bytes) => (0x40, *bytes),
            Value::Text(text) => (0x50, text.as_bytes()),
        };
        marker(&mut out, kind, bytes.len());
        out.extend_from_slice(bytes);
    }
    let table = out.len() as u64;
    for &offset in &offsets {
        out.extend_from_slice(&(offset as u16).to_be_bytes());
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 2, 1]);
    for value in [offsets.len() as u64, 0, table] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    out
}

impl Offer {
    #[expect(clippy::new_without_default, reason = "every offer has new keys")]
    pub fn new() -> Self {
        let mut id: [u8; 16] = rand::random();
        id[6] = id[6] & 0x0f | 0x40; // a random UUID's version and variant
        id[8] = id[8] & 0x3f | 0x80;
        Self {
            id,
            sound: Leg::new(),
            video: Leg::new(),
        }
    }

    /// The message that starts the streams for a display of `size` pixels. Send
    /// one at a time: a second before the answer can break the Mac's capture.
    pub fn message(&self, size: (u16, u16), wish: impl Into<Wish>) -> Vec<u8> {
        let hex: String = self.id.iter().map(|byte| format!("{byte:02X}")).collect();
        let id = [
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..],
        ]
        .join("-");
        let list = |mode: u8, blob: &[u8]| {
            let mut deflated = ZlibEncoder::new(Vec::new(), Compression::default());
            deflated.write_all(blob).expect("writing to memory");
            let deflated = deflated.finish().expect("writing to memory");
            property_list(&[
                (
                    "avcMediaStreamOptionRemoteEndpointInfo",
                    Value::Data(VIEWER),
                ),
                ("avcMediaStreamNegotiatorMode", Value::Int(mode)),
                ("avcMediaStreamNegotiatorMediaBlob", Value::Data(&deflated)),
                ("avcMediaStreamOptionCallID", Value::Text(&id)),
            ])
        };
        let sound = list(SOUND_MODE, &sound_blob(self.sound.ssrc));
        let video = list(VIDEO_MODE, &video_blob(self.video.ssrc, size, wish.into()));

        let mut out = vec![0x1c, 0, 0, 0, 0, 3]; // length filled in below, version 3
        out.extend_from_slice(&FLAGS.to_be_bytes());
        for len in [sound.len(), video.len(), 0] {
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        out.extend_from_slice(&[0; 4]);
        for part in [
            &self.id[..],
            &self.sound.to_mac,
            &self.sound.from_mac,
            &sound,
            &self.video.to_mac,
            &self.video.from_mac,
            &video,
        ] {
            out.extend_from_slice(part);
        }
        let len = (out.len() - 4) as u16;
        out[2..4].copy_from_slice(&len.to_be_bytes());
        out
    }
}

/// What the Mac says about the streams, in a rectangle of the media encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// Where the streams will come from. This side uses the same port numbers.
    /// The Mac repeats it when it stops the streams for a display change.
    Ports {
        sound: u16,
        video: u16,
    },
    Accepted,
    Refused {
        kind: u32,
        code: u32,
    },
    Unknown(u16),
}

impl Reply {
    pub fn parse(body: &[u8]) -> Result<Self> {
        let mut fields = Fields::new(body);
        let kind = fields.u16()?;
        fields.take(6)?; // version and flags
        Ok(match kind {
            1 => {
                let mut port = || Ok::<_, Error>((fields.u16()?, fields.u32()? & 1 != 0));
                let (sound, sound_on) = port()?;
                let (video, video_on) = port()?;
                if !sound_on || !video_on || sound == 0 || video == 0 {
                    return Err(Error::malformed("media ports without both streams"));
                }
                Self::Ports { sound, video }
            }
            2 => Self::Accepted,
            3 => Self::Refused {
                kind: fields.u32()?,
                code: fields.u32()?,
            },
            other => Self::Unknown(other),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every length in the message must lead to the next part.
    #[test]
    fn an_offers_parts_are_where_its_lengths_say() {
        let offer = Offer::new();
        let message = offer.message((3840, 2160), Codec::H264);
        let short = |at: usize| usize::from(u16::from_be_bytes([message[at], message[at + 1]]));
        assert_eq!((message[0], short(4)), (0x1c, 3));
        assert_eq!(short(2), message.len() - 4);
        assert_eq!(message[0x24..0x52], offer.sound.to_mac);
        assert_eq!(message[0x52..0x80], offer.sound.from_mac);
        let video = 0x80 + short(0x0a);
        assert_eq!(&message[0x80..0x88], b"bplist00");
        assert_eq!(message[video..video + 46], offer.video.to_mac);
        assert_eq!(message[video + 46..video + 92], offer.video.from_mac);
        assert_eq!(&message[video + 92..video + 100], b"bplist00");
        assert_eq!(message.len(), video + 92 + short(0x0c));
    }

    #[test]
    fn a_lower_limit_changes_only_the_entry_for_the_screen() {
        let blob = |most_bits| {
            let codec = Codec::Hevc;
            video_blob(
                7,
                (3840, 2160),
                Wish {
                    codec,
                    most_bits,
                    full_color: true,
                },
            )
        };
        let entry = |bits: u64| {
            let mut limit = Proto::default();
            limit.uints(&[(1, 0), (2, bits), (3, SCREEN)]);
            limit.0
        };
        let count = |blob: &[u8], part: &[u8]| {
            let parts = blob.windows(part.len());
            parts.filter(|&bytes| bytes == part).count()
        };
        let usual = blob(MOST_BITS);
        assert_eq!(usual, video_blob(7, (3840, 2160), Codec::Hevc.into()));
        assert_eq!(usual, blob(u32::MAX));
        assert_eq!(count(&usual, &entry(60_000_000)), 1);
        let less = blob(30_000_000);
        assert_eq!(count(&less, &entry(30_000_000)), 1);
        assert_eq!(count(&less, &entry(60_000_000)), 0);
        assert_eq!(less.len(), usual.len());
        let differing = less.iter().zip(&usual).filter(|(a, b)| a != b);
        assert!(differing.count() <= 4);
    }

    #[test]
    fn replies_are_read_and_half_a_stream_is_refused() {
        let mut ports = vec![0, 1, 0, 1, 0, 0, 0, 0];
        ports.extend_from_slice(&[0x17, 0x0c, 0, 0, 0, 1, 0x17, 0x0d, 0, 0, 0, 1]);
        ports.resize(36, 0);
        let (sound, video) = (5900, 5901);
        assert_eq!(Reply::parse(&ports).unwrap(), Reply::Ports { sound, video });
        assert!(Reply::parse(&ports[..19]).is_err());
        ports[19] = 0;
        assert!(Reply::parse(&ports).is_err(), "sound without video");
        let refused = [0, 3, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1];
        let (kind, code) = (1, 1);
        assert_eq!(
            Reply::parse(&refused).unwrap(),
            Reply::Refused { kind, code }
        );
    }
}
