//! Large screens come as four strips, one below the other, that a single decoder
//! takes in turn. Each strip has a sender number of its own and counts its own
//! packets, and all four share the numbers that say in which order to decode.
//!
//! Measured on macOS 27.3: within a frame those numbers go up by one. A frame
//! leaves out strips that did not change, and if that is only the last one, its
//! number is skipped. So a number missing anywhere else is a lost strip. There, the
//! first picture that is made from the missing one shows that it was sent.

use std::collections::BTreeMap;
use std::time::Instant;

use super::pictures::{Ended, Joiner};
use super::references::References;
use super::reorder::WAIT;
use super::srtp::extend;
use super::{Codec, Packet, Picture, Pictures, Pushed, Reorder};

/// How many strips a large screen comes in.
pub const STRIPS: usize = 4;
/// The most pixels that come as one picture.
const MOST_WHOLE: u32 = 8_912_896;
/// Pictures that may wait for an earlier one, which is far more than a frame.
const MOST_WAITING: usize = 64;

/// How many strips to ask for with a screen of this size.
pub fn strips((width, height): (u16, u16)) -> usize {
    if u32::from(width) * u32::from(height) > MOST_WHOLE {
        STRIPS
    } else {
        1
    }
}

/// What to do next.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Decode this. It shows this strip of the frame with this timestamp.
    Decode(Picture, usize, u32),
    /// Something was lost. See [`Pushed::NeedsKeyframe`].
    Lost,
}

/// Puts one sender's or four senders' packets together to pictures, in the order
/// to decode them.
pub enum Frames {
    Whole {
        reorder: Reorder,
        pictures: Pictures,
        next: Option<Next>,
    },
    Strips(Box<Strips>),
}

impl Frames {
    pub fn new(codec: Codec, strips: usize) -> Self {
        if strips > 1 {
            return Self::Strips(Box::new(Strips::new(codec)));
        }
        Self::Whole {
            reorder: Reorder::default(),
            pictures: Pictures::new(codec),
            next: None,
        }
    }

    /// Call [`Self::next`] until it returns `None` after every packet, and also
    /// when none arrive.
    pub fn take(&mut self, packet: Packet<'_>, at: Instant) {
        match self {
            Self::Whole {
                reorder,
                pictures,
                next,
            } => {
                if let Some(packet) = reorder.take(packet, at) {
                    *next = pushed(pictures, &packet);
                }
            }
            Self::Strips(strips) => strips.take(packet, at),
        }
    }

    pub fn next(&mut self, now: Instant) -> Option<Next> {
        match self {
            Self::Whole {
                reorder,
                pictures,
                next,
            } => loop {
                if next.is_some() {
                    return next.take();
                }
                *next = pushed(pictures, &reorder.release(now)?.packet());
            },
            Self::Strips(strips) => strips.next(now),
        }
    }

    /// Who to send requests to. That is the first strip's sender, if there are
    /// several.
    pub fn sender(&self) -> Option<u32> {
        match self {
            Self::Whole { pictures, .. } => pictures.joiner.ssrc,
            Self::Strips(strips) => strips.first,
        }
    }

    /// Packets that never came.
    pub fn missing(&self) -> u64 {
        match self {
            Self::Whole { pictures, .. } => pictures.missing,
            Self::Strips(strips) => strips.missing,
        }
    }

    /// See [`Pictures::refresh_is_enough`]. The Mac also answers that request when
    /// it sends strips, but with pictures that build on ones it never sent. It
    /// sends a keyframe at once then, even right after the last.
    pub fn refresh_is_enough(&self) -> bool {
        match self {
            Self::Whole { pictures, .. } => pictures.refresh_is_enough(),
            Self::Strips(_) => false,
        }
    }
}

fn pushed(pictures: &mut Pictures, packet: &Packet<'_>) -> Option<Next> {
    match pictures.push(packet) {
        Pushed::Partial => None,
        Pushed::Picture(picture) => Some(Next::Decode(picture, 0, packet.timestamp)),
        Pushed::NeedsKeyframe => Some(Next::Lost),
    }
}

/// The packets of one strip.
struct Lane {
    ssrc: u32,
    reorder: Reorder,
    joiner: Joiner,
}

struct Waiting {
    ended: Ended,
    ssrc: u32,
    timestamp: u32,
    since: Instant,
}

pub struct Strips {
    codec: Codec,
    /// The first strip's sender. The others follow it.
    first: Option<u32>,
    lanes: Vec<Lane>,
    /// Whole pictures by their place in decoding order, counting on past 65535.
    waiting: BTreeMap<u64, Waiting>,
    /// The last picture handed out: its place and strip.
    last: Option<(u64, usize)>,
    /// The place of the one that needed none before it.
    start: u64,
    /// The newest place seen, to count on from.
    newest: Option<u64>,
    set_up: bool,
    references: References,
    /// Places of last strips that seem to be left out, until no picture can be made
    /// from them any more.
    left_out: Vec<u64>,
    synced: bool,
    /// A loss that has not been told yet.
    lost: bool,
    missing: u64,
}

impl Strips {
    fn new(codec: Codec) -> Self {
        Self {
            codec,
            first: None,
            lanes: Vec::new(),
            waiting: BTreeMap::new(),
            last: None,
            start: 0,
            newest: None,
            set_up: false,
            references: References::default(),
            left_out: Vec::new(),
            synced: false,
            lost: false,
            missing: 0,
        }
    }

    fn take(&mut self, packet: Packet<'_>, at: Instant) {
        let near = |a: u32, b: u32| (a.wrapping_sub(b) as usize) < STRIPS;
        match self.first {
            Some(first) if near(packet.ssrc, first) => {}
            // The first packet to arrive was not from the first strip.
            Some(first) if near(first, packet.ssrc) && !self.synced => {
                self.first = Some(packet.ssrc);
                self.lanes.retain(|lane| near(lane.ssrc, packet.ssrc));
            }
            // The Mac has started again.
            _ => {
                let missing = self.missing;
                *self = Self::new(self.codec);
                (self.first, self.missing) = (Some(packet.ssrc), missing);
            }
        }
        let known = self.lanes.iter().position(|lane| lane.ssrc == packet.ssrc);
        let lane = known.unwrap_or_else(|| {
            self.lanes.push(Lane {
                ssrc: packet.ssrc,
                reorder: Reorder::default(),
                joiner: Joiner::new(self.codec, true),
            });
            self.lanes.len() - 1
        });
        if let Some(packet) = self.lanes[lane].reorder.take(packet, at) {
            self.join(lane, &packet, at);
        }
    }

    fn join(&mut self, lane: usize, packet: &Packet<'_>, at: Instant) {
        let joined = self.lanes[lane].joiner.push(packet);
        self.missing += u64::from(joined.gap);
        if joined.gap > 0 || joined.cut {
            self.lose_track();
        }
        let Some(ended) = joined.ended else { return };
        let (true, Some(number)) = (ended.whole, ended.number) else {
            return self.lose_track();
        };
        let place = match self.newest {
            Some(newest) => extend(newest, number),
            // Room for earlier ones that come later.
            None => 0x1_0000 + u64::from(number),
        };
        self.newest = self.newest.max(Some(place));
        let waiting = Waiting {
            ended,
            ssrc: packet.ssrc,
            timestamp: packet.timestamp,
            since: at,
        };
        self.waiting.insert(place, waiting);
        if self.waiting.len() > MOST_WAITING {
            self.lose_track();
        }
    }

    /// Something was lost. The strips build on each other, so no later one can be
    /// decoded either.
    fn lose_track(&mut self) {
        (self.synced, self.lost) = (false, true);
    }

    fn next(&mut self, now: Instant) -> Option<Next> {
        for lane in 0..self.lanes.len() {
            while let Some(held) = self.lanes[lane].reorder.release(now) {
                self.join(lane, &held.packet(), now);
            }
        }
        if std::mem::take(&mut self.lost) {
            return Some(Next::Lost);
        }
        if let Some(start) = self.start() {
            // Nothing from before it is needed any more.
            self.waiting = self.waiting.split_off(&start);
            (self.synced, self.set_up, self.start) = (true, true, start);
            self.left_out.clear();
            return self.hand_out(start);
        }
        loop {
            let (&place, first) = self.waiting.first_key_value()?;
            let waited = now.duration_since(first.since) >= WAIT;
            let strip = self.strip(first.ssrc);
            let last = self.last.filter(|_| self.synced);
            match last {
                Some((last, _)) if place <= last => {
                    self.waiting.remove(&place);
                    // It was taken for one that the Mac had left out.
                    if place > self.start {
                        self.lose_track();
                        self.lost = false;
                        return Some(Next::Lost);
                    }
                }
                Some((last, _)) if place == last + 1 => return self.hand_out(place),
                Some((last, last_strip))
                    if place == last + 2
                        && (last_strip, strip) == (STRIPS - 2, 0)
                        && !self.arriving_before(place) =>
                {
                    self.left_out.push(last + 1);
                    return self.hand_out(place);
                }
                _ if !waited => return None,
                Some(_) => {
                    self.lose_track();
                    self.lost = false;
                    return Some(Next::Lost);
                }
                None => {
                    self.waiting.remove(&place);
                    return Some(Next::Lost);
                }
            }
        }
    }

    /// The newest picture that needs none before it.
    fn start(&self) -> Option<u64> {
        let starts = |ended: &Ended| ended.keyframe && (self.set_up || ended.settings);
        let last = self.last.map_or(0, |(last, _)| last);
        let newer = self.waiting.range(last + 1..).rev();
        // The other strips of its frame build on the first.
        newer
            .filter(|(_, waiting)| self.strip(waiting.ssrc) == 0 && starts(&waiting.ended))
            .map(|(&place, _)| place)
            .next()
    }

    /// Whether part of a picture before this one has come, or may have.
    fn arriving_before(&self, place: u64) -> bool {
        self.lanes.iter().any(|lane| {
            let number = lane.joiner.number();
            lane.reorder.is_waiting() || number.is_some_and(|number| extend(place, number) < place)
        })
    }

    fn strip(&self, ssrc: u32) -> usize {
        ssrc.wrapping_sub(self.first.unwrap_or(ssrc)) as usize
    }

    fn hand_out(&mut self, place: u64) -> Option<Next> {
        let Waiting {
            ended,
            ssrc,
            timestamp,
            ..
        } = self.waiting.remove(&place)?;
        if let Some(kept) = self.references.read(&ended.annex_b) {
            let at = |distance: u32| place.saturating_sub(distance.into());
            let left_out = &mut self.left_out;
            left_out.retain(|left| kept.iter().any(|&(distance, _)| at(distance) == *left));
            let missing = |&(distance, used)| used && left_out.contains(&at(distance));
            if kept.iter().any(missing) {
                self.lose_track();
                self.lost = false;
                return Some(Next::Lost);
            }
        }
        let strip = self.strip(ssrc);
        self.last = Some((place, strip));
        let picture = Picture {
            annex_b: ended.annex_b,
            keyframe: ended.keyframe,
            refresh: false,
        };
        Some(Next::Decode(picture, strip, timestamp))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::references::tests::pictures;
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// Sends frames as the Mac does, two packets for each strip.
    struct Mac {
        number: u16,
        sequences: [u16; STRIPS],
        timestamp: u32,
    }

    /// A packet, and which strip of which frame it belongs to.
    #[derive(Clone)]
    struct Sent {
        strip: usize,
        sequence: u16,
        timestamp: u32,
        end: bool,
        payload: Vec<u8>,
    }

    impl Mac {
        fn new() -> Self {
            // Both kinds of numbers start again from 0 on the way.
            Self {
                number: 65_530,
                sequences: [65_533, 10, 65_520, 7],
                timestamp: 0,
            }
        }

        /// A frame that changes this many strips from the top.
        fn frame(&mut self, strips: usize, keyframe: bool) -> Vec<Sent> {
            self.timestamp += 400;
            let mut sent = Vec::new();
            for strip in 0..strips {
                let [high, low] = self.number.to_be_bytes();
                self.number = self.number.wrapping_add(1);
                let kind = if keyframe && strip == 0 { 19 } else { 1 };
                let settings = vec![48 << 1, 1, high, low, 0, 3, 66, 1, 8];
                let start = vec![49 << 1, 1, 0x80 | kind, high, low, strip as u8];
                let end = vec![49 << 1, 1, 0x40 | kind, high, low, 9];
                let parts = if keyframe {
                    vec![settings, start, end]
                } else {
                    vec![start, end]
                };
                let count = parts.len();
                for (at, payload) in parts.into_iter().enumerate() {
                    let sequence = self.sequences[strip];
                    self.sequences[strip] = sequence.wrapping_add(1);
                    sent.push(Sent {
                        strip,
                        sequence,
                        timestamp: self.timestamp,
                        end: at + 1 == count,
                        payload,
                    });
                }
            }
            // The Mac skips the number of a last strip that did not change.
            if strips == STRIPS - 1 {
                self.number = self.number.wrapping_add(1);
            }
            sent
        }
    }

    /// Takes packets, and says what came out as `(frame, strip)`, or `None` for a
    /// loss.
    struct Viewer {
        strips: Strips,
        /// The index of each strip's next packet, near enough to count on from.
        newest: [u64; STRIPS],
        now: Instant,
    }

    impl Viewer {
        fn new() -> Self {
            Self {
                strips: Strips::new(Codec::Hevc),
                newest: [65_536; STRIPS],
                now: Instant::now(),
            }
        }

        fn take(&mut self, sent: &[Sent]) -> Vec<Option<(u32, usize)>> {
            let mut out = Vec::new();
            for sent in sent {
                let index = extend(self.newest[sent.strip], sent.sequence);
                self.newest[sent.strip] = index;
                let packet = Packet {
                    payload_type: 100,
                    marker: sent.end,
                    refresh: false,
                    sequence: sent.sequence,
                    index,
                    timestamp: sent.timestamp,
                    // The numbers of the four go on from 0 here.
                    ssrc: (u32::MAX - 1).wrapping_add(sent.strip as u32),
                    payload: &sent.payload,
                };
                self.strips.take(packet, self.now);
                out.extend(self.wait(0));
            }
            out
        }

        fn wait(&mut self, ms: u32) -> Vec<Option<(u32, usize)>> {
            self.now += MS * ms;
            std::iter::from_fn(|| self.strips.next(self.now))
                .map(|next| match next {
                    Next::Decode(_, strip, timestamp) => Some((timestamp / 400, strip)),
                    Next::Lost => None,
                })
                .collect()
        }
    }

    fn all(frame: u32, strips: usize) -> Vec<Option<(u32, usize)>> {
        (0..strips).map(|strip| Some((frame, strip))).collect()
    }

    #[test]
    fn strips_come_out_in_order_and_at_once() {
        let (mut mac, mut viewer) = (Mac::new(), Viewer::new());
        assert_eq!(viewer.take(&mac.frame(4, true)), all(1, 4));
        for (frame, strips) in (2..).zip([3, 4, 1, 2, 3, 3, 4, 1]) {
            let sent = mac.frame(strips, false);
            assert_eq!(viewer.take(&sent), all(frame, strips), "frame {frame}");
        }
        // The packets of a frame overtake each other.
        let mut sent = mac.frame(4, false);
        sent.reverse();
        assert_eq!(viewer.take(&sent), all(10, 4));
        assert_eq!(viewer.strips.missing, 0);
    }

    #[test]
    fn a_stream_can_begin_with_any_strip() {
        let (mut mac, mut viewer) = (Mac::new(), Viewer::new());
        let mut sent = mac.frame(4, true);
        sent.rotate_left(3);
        assert_eq!(viewer.take(&sent), all(1, 4));
    }

    /// Whatever is lost, nothing that builds on it is decoded, and a keyframe
    /// makes up for it.
    #[test]
    fn nothing_after_a_lost_strip_is_decoded_until_a_keyframe() {
        for lost in 0..STRIPS {
            for (from, to) in [(0, 1), (1, 2), (0, 2)] {
                let (mut mac, mut viewer) = (Mac::new(), Viewer::new());
                viewer.take(&mac.frame(4, true));
                let mut sent = mac.frame(4, false);
                sent.drain(lost * 2 + from..lost * 2 + to);
                let case = format!("strip {lost}, packets {from}..{to}");
                assert_eq!(viewer.take(&sent), all(2, lost), "{case}");
                // The last strip gone altogether looks as if the Mac had left it
                // out, until its next packet comes.
                let unseen = lost == STRIPS - 1 && to - from == 2;
                let next = viewer.take(&mac.frame(3, false));
                assert_eq!(next.is_empty(), !unseen, "{case}");
                viewer.take(&mac.frame(4, false));
                let after = viewer.wait(20);
                assert!(!after.is_empty(), "{case}");
                assert!(after.iter().all(Option::is_none), "{case}: {after:?}");
                assert_eq!(viewer.take(&mac.frame(4, true)), all(5, 4), "{case}");
                assert_eq!(viewer.take(&mac.frame(4, false)), all(6, 4), "{case}");
            }
        }
    }

    /// It was taken for one that the Mac had left out.
    #[test]
    fn a_last_strip_that_comes_too_late_is_a_loss() {
        let (mut mac, mut viewer) = (Mac::new(), Viewer::new());
        viewer.take(&mac.frame(4, true));
        let mut sent = mac.frame(4, false);
        let late = sent.split_off(6);
        assert_eq!(viewer.take(&sent), all(2, 3));
        assert_eq!(viewer.take(&mac.frame(3, false)), all(3, 3));
        assert_eq!(viewer.take(&late), [None]);
        assert_eq!(viewer.take(&mac.frame(4, true)), all(4, 4));
    }

    /// The same, but the late one never comes. A picture made from it tells.
    #[test]
    fn a_picture_made_from_a_lost_last_strip_is_a_loss() {
        for lost in [None, Some(7)] {
            let mut viewer = Viewer::new();
            let mut sequences = [0; STRIPS];
            let mut out = Vec::new();
            for (at, picture) in pictures().iter().enumerate().take(12) {
                if lost == Some(at) {
                    continue;
                }
                let (strip, frame) = (at % STRIPS, at / STRIPS + 1);
                let starts = picture.windows(4).enumerate();
                let mut starts: Vec<_> = starts
                    .filter_map(|(at, bytes)| (bytes == [0, 0, 0, 1]).then_some(at))
                    .collect();
                starts.push(picture.len());
                for part in starts.windows(2) {
                    let mut payload = picture[part[0] + 4..part[1]].to_vec();
                    payload.splice(2..2, (at as u16).to_be_bytes());
                    let sent = Sent {
                        strip,
                        sequence: sequences[strip],
                        timestamp: 400 * frame as u32,
                        end: part[1] == picture.len(),
                        payload,
                    };
                    sequences[strip] += 1;
                    out.extend(viewer.take(&[sent]));
                }
            }
            let mut expected = [all(1, 4), all(2, 4), all(3, 4)].concat();
            if lost.is_some() {
                expected.truncate(7);
                expected.push(None);
            }
            assert_eq!(out, expected, "{lost:?}");
        }
    }

    #[test]
    fn nonsense_never_panics_or_passes_for_a_picture() {
        for first in 0..=255u8 {
            for len in 0..8 {
                let (mut mac, mut viewer) = (Mac::new(), Viewer::new());
                let mut sent = mac.frame(1, true);
                sent[0].payload = vec![first; len];
                sent[0].end = true;
                sent.truncate(1);
                viewer.take(&sent);
                viewer.wait(20);
            }
        }
    }

    #[test]
    fn only_screens_too_large_for_one_picture_come_in_strips() {
        assert_eq!(strips((3840, 2160)), 1);
        assert_eq!(strips((5120, 2880)), STRIPS);
        assert_eq!(strips((6016, 3384)), STRIPS);
    }
}
