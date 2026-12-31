//! Reads from HEVC's headers which earlier pictures a picture is made from.
//!
//! Ported from OpenScreens' `HEVCReferenceTracker.swift` in release 1.6.5, which
//! was under the MIT license. Only the parts up to a picture's short-term
//! references are here, as the Mac uses no others.

use std::collections::BTreeMap;

/// Far more than the headers of a slice take before its data.
const HEADER: usize = 512;

/// The bits of a part after its two header bytes. Reading past the end, or
/// anything that makes no sense, gives `None`.
struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    fn new(part: &[u8]) -> Self {
        let mut bytes = Vec::new();
        let mut zeros = 0;
        for &byte in part.iter().skip(2).take(HEADER) {
            // Only there so that nothing looks like a start code.
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            bytes.push(byte);
        }
        Self { bytes, at: 0 }
    }

    fn flag(&mut self) -> Option<bool> {
        let byte = self.bytes.get(self.at / 8)?;
        let bit = byte >> (7 - self.at % 8) & 1;
        self.at += 1;
        Some(bit == 1)
    }

    fn bits(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0, |value: u32, _| {
            Some(value << 1 | u32::from(self.flag()?))
        })
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.at += count;
        (self.at <= self.bytes.len() * 8).then_some(())
    }

    /// An unsigned Exp-Golomb number.
    fn number(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
        }
        // None in these headers is near 65535.
        (zeros <= 16).then(|| Some((1 << zeros) - 1 + self.bits(zeros)?))?
    }

    fn numbers(&mut self, count: u32) -> Option<()> {
        (0..count).try_for_each(|_| self.number().map(drop))
    }

    fn small(&mut self, most: u32) -> Option<u32> {
        self.number().filter(|&number| number <= most)
    }

    fn scaling_lists(&mut self) -> Option<()> {
        for size in 0..4 {
            for _ in 0..if size == 3 { 2 } else { 6 } {
                if self.flag()? {
                    let count = 64.min(1 << (4 + 2 * size));
                    self.numbers(count + u32::from(size > 1))?;
                } else {
                    self.number()?;
                }
            }
        }
        Some(())
    }
}

/// How far before and after a picture those lie that a decoder must keep, each
/// with whether this picture is made from it. The others are for later ones.
#[derive(Clone, Default)]
struct Kept {
    before: Vec<(i32, bool)>,
    after: Vec<(i32, bool)>,
}

impl Kept {
    /// The set after `known`, which it may be described by. `of` is how many the
    /// settings have, so a set with that index comes from a slice.
    fn read(bits: &mut Bits, known: &[Self], of: usize) -> Option<Self> {
        let index = known.len();
        if index == 0 || !bits.flag()? {
            let (before, after) = (bits.small(16)?, bits.small(16)?);
            let mut side = |count, sign: i32| {
                let mut distance = 0;
                (0..count)
                    .map(|_| {
                        distance += bits.number()? as i32 + 1;
                        Some((distance * sign, bits.flag()?))
                    })
                    .collect::<Option<Vec<_>>>()
            };
            return Some(Self {
                before: side(before, -1)?,
                after: side(after, 1)?,
            });
        }
        let back = if index == of {
            bits.number()? as usize
        } else {
            0
        };
        let model = &known[index.checked_sub(back + 1)?];
        let negative = bits.flag()?;
        let shift = bits.number()? as i32 + 1;
        let shift = if negative { -shift } else { shift };
        // One for each of the model's, and one for the picture the model is for.
        let model = model.before.iter().chain(&model.after).chain(&[(0, false)]);
        let mut kept = Self::default();
        for (distance, _) in model {
            let used = bits.flag()?;
            if used || bits.flag()? {
                match distance + shift {
                    before @ ..0 => kept.before.push((before, used)),
                    0 => {}
                    after => kept.after.push((after, used)),
                }
            }
        }
        // Sets that build on this one go by its order, nearest first.
        kept.before.sort_unstable_by(|a, b| b.cmp(a));
        kept.after.sort_unstable();
        Some(kept)
    }
}

/// What a slice's header needs from the settings (SPS).
struct Sequence {
    separate_colors: bool,
    order_bits: u32,
    sets: Vec<Kept>,
}

impl Sequence {
    fn read(part: &[u8]) -> Option<(u32, Self)> {
        let mut bits = Bits::new(part);
        bits.skip(4)?;
        let layers = bits.bits(3)?;
        // The profile and level.
        bits.skip(1 + 96)?;
        let present = (0..layers)
            .map(|_| Some((bits.flag()?, bits.flag()?)))
            .collect::<Option<Vec<_>>>()?;
        if layers > 0 {
            bits.skip(2 * (8 - layers as usize))?;
        }
        for (profile, level) in present {
            bits.skip(88 * usize::from(profile) + 8 * usize::from(level))?;
        }
        let id = bits.number()?;
        let separate_colors = bits.number()? == 3 && bits.flag()?;
        // Its size, and how much of that counts.
        bits.numbers(2)?;
        if bits.flag()? {
            bits.numbers(4)?;
        }
        bits.numbers(2)?;
        let order_bits = bits.small(12)? + 4;
        let each = bits.flag()?;
        bits.numbers(3 * if each { layers + 1 } else { 1 })?;
        // The sizes of blocks.
        bits.numbers(6)?;
        if bits.flag()? && bits.flag()? {
            bits.scaling_lists()?;
        }
        bits.skip(2)?;
        if bits.flag()? {
            bits.skip(8)?;
            bits.numbers(2)?;
            bits.skip(1)?;
        }
        let count = bits.small(64)? as usize;
        let mut sets = Vec::new();
        for _ in 0..count {
            sets.push(Kept::read(&mut bits, &sets, count)?);
        }
        let sequence = Self {
            separate_colors,
            order_bits,
            sets,
        };
        Some((id, sequence))
    }
}

/// What a slice's header needs from the settings (PPS).
struct Settings {
    sequence: u32,
    output_flag: bool,
    extra_bits: usize,
}

impl Settings {
    fn read(part: &[u8]) -> Option<(u32, Self)> {
        let mut bits = Bits::new(part);
        let (id, sequence) = (bits.number()?, bits.number()?);
        bits.skip(1)?;
        let settings = Self {
            sequence,
            output_flag: bits.flag()?,
            extra_bits: bits.bits(3)? as usize,
        };
        Some((id, settings))
    }
}

/// The settings of a stream, by their numbers.
#[derive(Default)]
pub(super) struct References {
    sequences: BTreeMap<u32, Sequence>,
    settings: BTreeMap<u32, Settings>,
}

impl References {
    /// Take in the settings a picture brings. Then say how far before it those lie
    /// that a decoder must keep, in decoding order, each with whether this picture
    /// is made from it. No later one is made from any other. `None` if that cannot
    /// be told.
    pub fn read(&mut self, annex_b: &[u8]) -> Option<Vec<(u32, bool)>> {
        let start = [0, 0, 0, 1];
        let mut rest = annex_b.strip_prefix(&start)?;
        loop {
            let kind = rest.first()? >> 1 & 0x3f;
            // Only settings come before the slice, and they are short.
            if kind < 32 {
                return self.slice(kind, rest);
            }
            let end = rest.windows(4).position(|bytes| bytes == start)?;
            let part = &rest[..end];
            match kind {
                33 => self.sequences.extend(Sequence::read(part)),
                34 => self.settings.extend(Settings::read(part)),
                _ => {}
            }
            rest = &rest[end + 4..];
        }
    }

    fn slice(&self, kind: u8, part: &[u8]) -> Option<Vec<(u32, bool)>> {
        let mut bits = Bits::new(part);
        // The first slice of its picture.
        bits.flag()?.then_some(())?;
        if (16..=23).contains(&kind) {
            bits.skip(1)?;
        }
        let settings = self.settings.get(&bits.number()?)?;
        let sequence = self.sequences.get(&settings.sequence)?;
        bits.skip(settings.extra_bits)?;
        bits.number()?;
        bits.skip(usize::from(settings.output_flag) + 2 * usize::from(sequence.separate_colors))?;
        if kind == 19 || kind == 20 {
            return Some(Vec::new());
        }
        bits.skip(sequence.order_bits as usize)?;
        let sets = &sequence.sets;
        let kept = if bits.flag()? {
            let choice = usize::BITS - sets.len().checked_sub(1)?.leading_zeros();
            sets.get(bits.bits(choice)? as usize)?.clone()
        } else {
            Kept::read(&mut bits, sets, sets.len())?
        };
        // The Mac decodes in the order it shows, so both count alike.
        let before = kept.before.iter();
        Some(
            before
                .map(|&(distance, used)| (distance.unsigned_abs(), used))
                .collect(),
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The pictures of the session tests' recording, made by x265. Each builds on
    /// the two before it, and the first is a keyframe.
    pub(in crate::media) fn pictures() -> Vec<Vec<u8>> {
        let stream = include_bytes!("../../../farpane-session/tests/strips.hevc");
        let starts = stream.windows(4).enumerate();
        let starts = starts.filter_map(|(at, bytes)| (bytes == [0, 0, 0, 1]).then_some(at));
        let mut ends: Vec<_> = starts.skip(1).collect();
        ends.push(stream.len());
        let (mut from, mut pictures) = (0, Vec::new());
        for end in ends {
            // Settings belong to the slice after them.
            let last = stream[..end].windows(4).rposition(|b| b == [0, 0, 0, 1]);
            if stream[last.unwrap() + 4] >> 1 < 32 {
                pictures.push(stream[from..end].to_vec());
                from = end;
            }
        }
        pictures
    }

    #[test]
    fn a_picture_says_what_it_is_made_from() {
        let pictures = pictures();
        assert_eq!(pictures.len(), 20);
        let mut references = References::default();
        assert_eq!(references.read(&pictures[1]), None, "no settings");
        assert_eq!(references.read(&pictures[0]), Some(vec![]));
        assert_eq!(references.read(&pictures[1]), Some(vec![(1, true)]));
        for picture in &pictures[2..] {
            assert_eq!(references.read(picture), Some(vec![(1, true), (2, true)]));
        }
    }

    /// Sets are often described by how they differ from an earlier one.
    #[test]
    fn a_set_can_build_on_another() {
        let mut bits = Bits {
            // From another, not further back, by -1, and then each: used, kept but
            // not used, not kept, used.
            bytes: vec![0b1_1_1_1_0_1_0_0, 0b1_0000000],
            at: 0,
        };
        let model = Kept {
            before: vec![(-1, true), (-3, true)],
            after: vec![(2, true)],
        };
        let known = [model];
        let kept = Kept::read(&mut bits, &known, 2).unwrap();
        assert_eq!(kept.before, [(-1, true), (-2, true), (-4, false)]);
        assert!(kept.after.is_empty());
    }

    #[test]
    fn nonsense_never_panics() {
        let good = pictures();
        for at in 0..good[0].len() * 8 {
            let mut bad = good[0].clone();
            bad[at / 8] ^= 1 << (at % 8);
            let mut references = References::default();
            references.read(&bad);
            references.read(&good[1]);
            references.read(&bad[..at / 8]);
        }
    }
}
