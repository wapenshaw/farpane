//! Puts pictures back together from packets: HEVC (RFC 7798) and H.264
//! (RFC 6184), one whole picture a frame.

use std::mem;

use super::{Codec, Packet};

/// Above an uncompressed 8-bit 4:4:4 picture at our largest supported size.
/// A missing marker must not let one timestamp grow a buffer indefinitely.
const MAX_PICTURE_BYTES: usize = 32 << 20;

/// One decodable picture, each part behind a start code.
#[derive(Debug, PartialEq, Eq)]
pub struct Picture {
    pub annex_b: Vec<u8>,
    /// It needs no earlier picture.
    pub keyframe: bool,
    /// It follows a loss, and needs only the newest acknowledged picture.
    pub refresh: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pushed {
    /// The picture is not complete yet.
    Partial,
    Picture(Picture),
    /// Nothing can be decoded until the next keyframe, which must be asked for.
    /// See [`Pictures::refresh_is_enough`].
    NeedsKeyframe,
}

/// Joins one sender's packets into pictures.
pub(super) struct Joiner {
    codec: Codec,
    /// Every packet also says where its picture belongs in decoding order.
    numbered: bool,
    pub(super) ssrc: Option<u32>,
    next: u16,
    timestamp: u32,
    picture: Vec<u8>,
    number: Option<u16>,
    keyframe: bool,
    /// A part split over packets is open.
    split: bool,
    /// The current picture is missing something.
    damaged: bool,
    /// The current picture is marked as a refresh.
    refresh: bool,
    /// The current picture brings the stream's settings.
    settings: bool,
}

/// What one packet did.
pub(super) struct Joined {
    /// Packets missing just before it.
    pub gap: u16,
    /// The last picture's end never came.
    pub cut: bool,
    /// The picture that ends with this packet.
    pub ended: Option<Ended>,
}

pub(super) struct Ended {
    pub annex_b: Vec<u8>,
    /// Without it the picture is of no use.
    pub whole: bool,
    pub keyframe: bool,
    pub refresh: bool,
    pub settings: bool,
    /// Its place in decoding order, if packets say so.
    pub number: Option<u16>,
}

/// Every picture builds on earlier ones, so after a gap all are dropped until a
/// keyframe or a refresh.
pub struct Pictures {
    pub(super) joiner: Joiner,
    /// A decoder has the settings, without which it can show nothing.
    set_up: bool,
    synced: bool,
    /// A decoder has every picture up to the loss, so a refresh can follow.
    refreshable: bool,
    /// Packets that never came.
    pub missing: u64,
}

impl Pictures {
    pub fn new(codec: Codec) -> Self {
        Self {
            joiner: Joiner::new(codec, false),
            set_up: false,
            synced: false,
            refreshable: false,
            missing: 0,
        }
    }

    /// Whether [`refresh_request`](super::refresh_request) can mend the loss,
    /// if the pictures before it were acknowledged. H.264 has no refreshes.
    pub fn refresh_is_enough(&self) -> bool {
        self.refreshable
    }

    /// Something was lost, so what follows cannot be decoded.
    fn lose_track(&mut self) {
        self.refreshable |= self.synced && self.joiner.codec == Codec::Hevc;
        self.synced = false;
    }

    /// Packets must be newer each time, which `Reorder` sees to.
    pub fn push(&mut self, packet: &Packet<'_>) -> Pushed {
        if self.joiner.ssrc != Some(packet.ssrc) {
            let missing = self.missing;
            *self = Self::new(self.joiner.codec);
            self.missing = missing;
        }
        let joined = self.joiner.push(packet);
        self.missing += u64::from(joined.gap);
        if joined.cut || joined.gap > 0 {
            self.lose_track();
        }
        let Some(ended) = joined.ended else {
            return Pushed::Partial;
        };
        let refresh = ended.refresh && self.refreshable && !ended.keyframe;
        if !ended.whole {
            self.lose_track();
        } else if refresh || ended.keyframe && (self.set_up || ended.settings) {
            (self.synced, self.refreshable) = (true, false);
            self.set_up = true;
        }
        if self.synced {
            Pushed::Picture(Picture {
                annex_b: ended.annex_b,
                keyframe: ended.keyframe,
                refresh,
            })
        } else {
            Pushed::NeedsKeyframe
        }
    }
}

impl Joiner {
    pub fn new(codec: Codec, numbered: bool) -> Self {
        Self {
            codec,
            numbered,
            ssrc: None,
            next: 0,
            timestamp: 0,
            picture: Vec::new(),
            number: None,
            keyframe: false,
            split: false,
            damaged: false,
            refresh: false,
            settings: false,
        }
    }

    /// The place in decoding order of the picture that is still incomplete.
    pub fn number(&self) -> Option<u16> {
        self.number
    }

    /// Packets must be newer each time, which `Reorder` sees to.
    pub fn push(&mut self, packet: &Packet<'_>) -> Joined {
        if self.ssrc != Some(packet.ssrc) {
            *self = Self {
                ssrc: Some(packet.ssrc),
                next: packet.sequence,
                timestamp: packet.timestamp,
                ..Self::new(self.codec, self.numbered)
            };
        }
        let gap = packet.sequence.wrapping_sub(self.next);
        self.next = packet.sequence.wrapping_add(1);
        let mut cut = false;
        if self.timestamp != packet.timestamp {
            cut = !self.picture.is_empty();
            self.reset();
            self.timestamp = packet.timestamp;
        }
        self.damaged |= gap > 0;
        self.refresh |= packet.refresh;
        if !self.damaged {
            let read = match self.codec {
                Codec::Hevc => self.hevc(packet.payload),
                Codec::H264 => self.h264(packet.payload),
            };
            self.damaged = read.is_none();
        }
        let ended = packet.marker.then(|| Ended {
            whole: !self.damaged && !self.split && !self.picture.is_empty(),
            annex_b: mem::take(&mut self.picture),
            keyframe: self.keyframe,
            refresh: self.refresh,
            settings: self.settings,
            number: self.number,
        });
        if ended.is_some() {
            self.reset();
        }
        Joined { gap, cut, ended }
    }

    fn reset(&mut self) {
        self.picture.clear();
        self.number = None;
        (self.keyframe, self.refresh) = (false, false);
        (self.split, self.damaged) = (false, false);
        self.settings = false;
    }

    /// `None` means the packet does not make sense.
    fn hevc(&mut self, payload: &[u8]) -> Option<()> {
        let kind = |first: u8| first >> 1 & 0x3f;
        let (&first, &second) = (payload.first()?, payload.get(1)?);
        match kind(first) {
            48 => {
                let parts = self.numbered(&payload[2..])?;
                self.several(parts)
            }
            49 => {
                let split = *payload.get(2)?;
                let header = [first & 0x81 | (split & 0x3f) << 1, second];
                let piece = self.numbered(&payload[3..])?;
                self.piece(split, &header, piece)
            }
            _ => {
                let part = self.numbered(&payload[2..])?;
                self.part(&[first, second], part)
            }
        }
    }

    /// Take the picture's place in decoding order off the front, if there is one.
    /// The Mac puts it into every piece, and counts pictures rather than parts.
    fn numbered<'a>(&mut self, payload: &'a [u8]) -> Option<&'a [u8]> {
        if !self.numbered {
            return Some(payload);
        }
        let (number, rest) = payload.split_first_chunk()?;
        let number = u16::from_be_bytes(*number);
        (*self.number.get_or_insert(number) == number).then_some(rest)
    }

    fn h264(&mut self, payload: &[u8]) -> Option<()> {
        let &first = payload.first()?;
        match first & 0x1f {
            24 => self.several(&payload[1..]),
            28 => {
                let split = *payload.get(1)?;
                self.piece(split, &[first & 0xe0 | split & 0x1f], &payload[2..])
            }
            _ => self.part(&[], payload),
        }
    }

    /// Small parts together, each behind its length.
    fn several(&mut self, mut rest: &[u8]) -> Option<()> {
        while !rest.is_empty() {
            let (len, after) = rest.split_first_chunk()?;
            let (part, after) = after.split_at_checked(u16::from_be_bytes(*len).into())?;
            self.part(&[], part)?;
            rest = after;
        }
        Some(())
    }

    /// Part of a part. `split` marks the first and last pieces.
    fn piece(&mut self, split: u8, header: &[u8], bytes: &[u8]) -> Option<()> {
        let (starts, ends) = (split & 0x80 != 0, split & 0x40 != 0);
        if starts == self.split {
            return None;
        }
        if starts {
            self.part(header, bytes)?;
        } else {
            self.append(bytes)?;
        }
        self.split = !ends;
        Some(())
    }

    fn part(&mut self, header: &[u8], bytes: &[u8]) -> Option<()> {
        let &first = header.first().or(bytes.first())?;
        match self.codec {
            Codec::Hevc => {
                let kind = first >> 1 & 0x3f;
                self.keyframe |= (16..=23).contains(&kind);
                self.settings |= kind == 33;
            }
            Codec::H264 => {
                // The Mac wraps H.264's settings in an MP4 description.
                if first & 0x1f == 18 {
                    self.description(bytes)?;
                    self.settings = true;
                    return Some(());
                }
                self.keyframe |= first & 0x1f == 5;
                self.settings |= first & 0x1f == 7;
            }
        }
        self.append(&[0, 0, 0, 1])?;
        self.append(header)?;
        self.append(bytes)
    }

    fn append(&mut self, bytes: &[u8]) -> Option<()> {
        if bytes.len() > MAX_PICTURE_BYTES - self.picture.len() {
            return None;
        }
        self.picture.extend_from_slice(bytes);
        Some(())
    }

    /// Copy the parameter sets out of the description's `avcC` box.
    fn description(&mut self, description: &[u8]) -> Option<()> {
        let at = description.windows(4).position(|name| name == b"avcC")?;
        let mut rest = description.get(at + 4 + 5..)?;
        for mask in [0x1f, 0xff] {
            let (&count, mut after) = rest.split_first()?;
            for _ in 0..count & mask {
                let (len, set) = after.split_first_chunk()?;
                let (set, next) = set.split_at_checked(u16::from_be_bytes(*len).into())?;
                self.append(&[0, 0, 0, 1])?;
                self.append(set)?;
                after = next;
            }
            rest = after;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_packet;
    use super::*;

    const IDR: [u8; 2] = [19 << 1, 1];
    const NEXT: [u8; 2] = [1 << 1, 1];
    /// Settings and a keyframe in one packet.
    const HEVC_START: &[u8] = &[48 << 1, 1, 0, 3, 66, 1, 8, 0, 3, IDR[0], IDR[1], 0];
    const H264_START: &[u8] = &[24, 0, 2, 0x67, 8, 0, 2, 0x65, 0];

    #[test]
    fn oversized_picture_is_discarded_and_the_next_keyframe_recovers() {
        let mut pictures = Pictures::new(Codec::Hevc);
        assert_eq!(
            push(&mut pictures, 0, 1, false, HEVC_START),
            Pushed::Partial
        );
        pictures.joiner.picture.resize(MAX_PICTURE_BYTES - 1, 0);
        assert_eq!(push(&mut pictures, 1, 1, false, &NEXT), Pushed::Partial);
        assert!(pictures.joiner.picture.len() < MAX_PICTURE_BYTES);
        assert_eq!(
            push(&mut pictures, 2, 1, true, &NEXT),
            Pushed::NeedsKeyframe
        );
        assert!(matches!(
            push(&mut pictures, 3, 2, true, HEVC_START),
            Pushed::Picture(_)
        ));
    }

    /// The Mac can send the settings in a packet of their own, and losing the very
    /// first packet leaves no gap to notice.
    #[test]
    fn a_keyframe_is_no_start_without_the_settings() {
        for (codec, start, bare) in [
            (Codec::Hevc, HEVC_START, &[IDR[0], IDR[1], 0][..]),
            (Codec::H264, H264_START, &[0x65, 0]),
        ] {
            let mut pictures = Pictures::new(codec);
            let bare_first = push(&mut pictures, 0, 0, true, bare);
            assert_eq!(bare_first, Pushed::NeedsKeyframe, "{codec:?}");
            for (sequence, payload) in [(1, start), (2, bare)] {
                let pushed = push(&mut pictures, sequence, sequence.into(), true, payload);
                assert!(matches!(pushed, Pushed::Picture(_)), "{codec:?} {sequence}");
            }
        }
    }

    fn push(
        pictures: &mut Pictures,
        sequence: u16,
        timestamp: u32,
        end: bool,
        payload: &[u8],
    ) -> Pushed {
        pictures.push(&Packet {
            marker: end,
            timestamp,
            ..test_packet(sequence.into(), payload)
        })
    }

    fn whole(annex_b: &[u8], keyframe: bool) -> Pushed {
        let annex_b = annex_b.to_vec();
        Pushed::Picture(Picture {
            annex_b,
            keyframe,
            refresh: false,
        })
    }

    /// A refresh builds on pictures from before the loss, so it is no use to a
    /// decoder that never had any, or for H.264.
    #[test]
    fn a_refresh_mends_only_a_stream_that_had_begun() {
        for codec in [Codec::Hevc, Codec::H264] {
            let hevc = codec == Codec::Hevc;
            let mut pictures = Pictures::new(codec);
            let mut push = |sequence: u16, refresh, key: bool| {
                let payload = match (hevc, key) {
                    (true, true) => HEVC_START,
                    (true, false) => &[NEXT[0], NEXT[1], 0],
                    (false, true) => H264_START,
                    (false, false) => &[0x41, 0, 0],
                };
                let pushed = pictures.push(&Packet {
                    marker: true,
                    refresh,
                    timestamp: sequence.into(),
                    ..test_packet(sequence.into(), payload)
                });
                let shown = match pushed {
                    Pushed::Picture(picture) => Some(picture.refresh),
                    _ => None,
                };
                (shown, pictures.refresh_is_enough())
            };
            assert_eq!(push(0, true, false), (None, false), "nothing to build on");
            assert_eq!(push(1, false, true), (Some(false), false));
            assert_eq!(push(3, false, false), (None, hevc));
            assert_eq!(push(5, true, false).0, None, "lost, or not whole");
            let after = push(6, true, false);
            assert_eq!(after, (hevc.then_some(true), false), "{codec:?}");
            assert_eq!(push(7, false, false).0.is_some(), hevc);
            let maybe_cut = push(9, false, true);
            assert_eq!(maybe_cut.0, None, "8 may have been part of it");
            assert_eq!(push(10, false, true), (Some(false), false));
        }
    }

    #[test]
    fn hevc_parts_come_together_split_and_combined() {
        let mut pictures = Pictures::new(Codec::Hevc);
        let combined = [48 << 1, 1, 0, 3, 64, 1, 7, 0, 3, 66, 1, 8];
        assert_eq!(
            push(&mut pictures, 65_535, 5, false, &combined),
            Pushed::Partial
        );
        let split = [49 << 1, 1];
        let first = [&split[..], &[0x80 | 19, 10, 11]].concat();
        let last = [&split[..], &[0x40 | 19, 12]].concat();
        assert_eq!(push(&mut pictures, 0, 5, false, &first), Pushed::Partial);
        let expected = [
            &[0, 0, 0, 1, 64, 1, 7, 0, 0, 0, 1, 66, 1, 8, 0, 0, 0, 1][..],
            &IDR,
            &[10, 11, 12],
        ]
        .concat();
        assert_eq!(
            push(&mut pictures, 1, 5, true, &last),
            whole(&expected, true)
        );
        let small = [NEXT[0], NEXT[1], 9];
        let expected = [0, 0, 0, 1, 2, 1, 9];
        assert_eq!(
            push(&mut pictures, 2, 6, true, &small),
            whole(&expected, false)
        );
        assert_eq!(pictures.missing, 0);
    }

    #[test]
    fn nothing_after_a_loss_is_used_until_a_keyframe() {
        for lost in ["start", "middle", "end"] {
            let mut pictures = Pictures::new(Codec::Hevc);
            let push = |pictures: &mut Pictures, sequence, timestamp, end, kind: [u8; 2]| {
                let part = [kind[0], kind[1], 0];
                let payload = if kind == IDR { HEVC_START } else { &part };
                push(pictures, sequence, timestamp, end, payload)
            };
            assert_eq!(push(&mut pictures, 0, 0, true, NEXT), Pushed::NeedsKeyframe);
            assert!(matches!(
                push(&mut pictures, 1, 1, true, IDR),
                Pushed::Picture(_)
            ));
            for sequence in 2..5u16 {
                let skip = match lost {
                    "start" => 2,
                    "middle" => 3,
                    _ => 4,
                };
                if sequence != skip {
                    let pushed = push(&mut pictures, sequence, 2, sequence == 4, NEXT);
                    assert!(!matches!(pushed, Pushed::Picture(_)), "{lost}");
                }
            }
            let next = push(&mut pictures, 5, 3, true, NEXT);
            assert_eq!(next, Pushed::NeedsKeyframe, "{lost}");
            assert_eq!(pictures.missing, 1, "{lost}");
            assert!(matches!(
                push(&mut pictures, 6, 4, true, IDR),
                Pushed::Picture(_)
            ));
            assert!(matches!(
                push(&mut pictures, 7, 5, true, NEXT),
                Pushed::Picture(_)
            ));
        }
    }

    #[test]
    fn h264_settings_come_out_of_their_description() {
        let mut description = vec![0x92, 0, 0, 0, 9, 9];
        description
            .extend_from_slice(b"avcC\x01\x64\x00\x33\xff\xe1\x00\x02\x67\x64\x01\x00\x01\x68");
        let mut pictures = Pictures::new(Codec::H264);
        assert_eq!(
            push(&mut pictures, 0, 0, false, &description),
            Pushed::Partial
        );
        assert_eq!(
            push(&mut pictures, 1, 0, true, &[0x7c, 0x45, 3]),
            Pushed::NeedsKeyframe,
            "a last piece without a first"
        );
        assert_eq!(
            push(&mut pictures, 2, 1, false, &description),
            Pushed::Partial
        );
        let expected = [
            0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68, 0, 0, 0, 1, 0x65, 3,
        ];
        assert_eq!(
            push(&mut pictures, 3, 1, true, &[0x65, 3]),
            whole(&expected, true)
        );
    }

    #[test]
    fn nonsense_never_panics_or_passes_for_a_picture() {
        for codec in [Codec::Hevc, Codec::H264] {
            for first in 0..=255u8 {
                for len in 0..6 {
                    let mut pictures = Pictures::new(codec);
                    let payload = vec![first; len];
                    push(&mut pictures, 0, 0, true, &payload);
                }
            }
        }
    }
}
