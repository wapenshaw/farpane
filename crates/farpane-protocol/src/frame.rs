//! Rebuilds a frame from rectangles, and takes zlib ones apart.

use flate2::{Decompress, FlushDecompress, Status};

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    /// Size of the rectangle's pixels at four bytes each.
    pub fn byte_len(self) -> usize {
        usize::from(self.width) * usize::from(self.height) * 4
    }

    /// The most compressed data that could describe it. Deflate barely grows
    /// data that does not compress.
    pub fn max_compressed_len(self) -> usize {
        self.byte_len() + self.byte_len() / 64 + 1024
    }

    /// Whether it lies within a desktop of `size`.
    pub fn check(self, size: (u16, u16)) -> Result<()> {
        let fits = |start: u16, len: u16, limit: u16| {
            u32::from(start) + u32::from(len) <= u32::from(limit)
        };
        if fits(self.x, self.width, size.0) && fits(self.y, self.height, size.1) {
            Ok(())
        } else {
            Err(Error::malformed(format!(
                "a {}x{} rectangle at {},{} is outside the {}x{} desktop",
                self.width, self.height, self.x, self.y, size.0, size.1
            )))
        }
    }
}

/// Bytes from the first pixel through the last, without trailing row padding.
/// Use the same bounds for CPU copies and native texture uploads.
pub fn plane_len(row_bytes: usize, height: u16, pitch: usize) -> Option<usize> {
    if row_bytes == 0 || pitch < row_bytes {
        return None;
    }
    pitch
        .checked_mul(usize::from(height.checked_sub(1)?))?
        .checked_add(row_bytes)
}

/// The columns and rows of one plane of a picture of `size`. With `half` color the
/// two color planes, after the first, have half as many of each, rounded up.
pub fn plane_size((width, height): (u16, u16), half: bool, plane: usize) -> (usize, usize) {
    let by = if half && plane > 0 { 2 } else { 1 };
    (
        usize::from(width.div_ceil(by)),
        usize::from(height.div_ceil(by)),
    )
}

/// The desktop as BGRA. Alpha doubles as "this pixel has arrived".
pub struct Frame {
    size: (u16, u16),
    bgra: Vec<u8>,
    missing: usize,
}

impl Frame {
    /// Take an area as it is in another frame of the same size.
    pub fn copy(&mut self, rect: Rect, from: &Self) {
        assert_eq!(self.size, from.size);
        let stride = usize::from(self.size.0) * 4;
        let (left, len) = (usize::from(rect.x) * 4, usize::from(rect.width) * 4);
        let rows = self
            .bgra
            .chunks_exact_mut(stride)
            .zip(from.bgra.chunks_exact(stride));
        for (row, source) in rows.skip(rect.y.into()).take(rect.height.into()) {
            let (row, source) = (&mut row[left..][..len], &source[left..][..len]);
            // A partial source can put holes back into a complete frame.
            if self.missing != 0 || from.missing != 0 {
                let arrived =
                    |row: &[u8]| row.as_chunks::<4>().0.iter().filter(|p| p[3] != 0).count();
                self.missing = self.missing + arrived(row) - arrived(source);
            }
            row.copy_from_slice(source);
        }
    }

    pub fn new(size: (u16, u16)) -> Self {
        let pixels = usize::from(size.0) * usize::from(size.1);
        Self {
            size,
            bgra: vec![0; pixels * 4],
            missing: pixels,
        }
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    pub fn is_complete(&self) -> bool {
        self.missing == 0
    }

    /// The pixels, row by row without gaps.
    pub fn bgra(&self) -> &[u8] {
        &self.bgra
    }

    /// Whether every pixel has the same colour, which means a sleeping or
    /// blocked display more often than a real desktop.
    pub fn is_blank(&self) -> bool {
        let pixels = self.bgra.as_chunks::<4>().0;
        pixels.iter().all(|pixel| pixel == &pixels[0])
    }

    /// Copy in blue, green, red, unused pixels, whose rows start `pitch` bytes
    /// apart.
    pub fn paint(&mut self, rect: Rect, bgrx: &[u8], pitch: usize) -> Result<()> {
        rect.check(self.size)?;
        if rect.byte_len() == 0 {
            return Ok(());
        }
        let row_len = usize::from(rect.width) * 4;
        let source = plane_len(row_len, rect.height, pitch)
            .and_then(|len| bgrx.get(..len))
            .ok_or_else(|| Error::malformed("a rectangle has too little data"))?;
        let stride = usize::from(self.size.0) * 4;
        let rows = self
            .bgra
            .chunks_exact_mut(stride)
            .skip(rect.y.into())
            .zip(source.chunks(pitch).map(|row| &row[..row_len]));
        for (row, source) in rows {
            let row = &mut row[usize::from(rect.x) * 4..][..row_len];
            // After the first full frame, avoid reading back every destination
            // pixel and updating a dependent counter in the animation hot path.
            if self.missing != 0 {
                self.missing -= row.as_chunks::<4>().0.iter().filter(|p| p[3] == 0).count();
            }
            for (out, &pixel) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(source.as_chunks::<4>().0)
            {
                // A single mask per pixel lets the compiler vectorize the row
                // without alignment assumptions or target-specific intrinsics.
                *out = (u32::from_le_bytes(pixel) | 0xff00_0000).to_le_bytes();
            }
        }
        Ok(())
    }
}

/// The one deflate stream all zlib rectangles share. Every rectangle has to go
/// through it in order, including ones whose pixels are no longer wanted.
pub struct ZlibStream {
    stream: Decompress,
    pixels: Vec<u8>,
}

impl Default for ZlibStream {
    fn default() -> Self {
        Self {
            stream: Decompress::new(true),
            pixels: Vec::new(),
        }
    }
}

impl ZlibStream {
    /// Inflate one rectangle, which must come to exactly `len` bytes and use
    /// all of `data`.
    pub fn inflate(&mut self, mut data: &[u8], len: usize) -> Result<&[u8]> {
        // One spare byte: output past `len` lands in it instead of stopping the
        // stream early, so an oversized rectangle is seen here.
        self.pixels.resize(len + 1, 0);
        let mut filled = 0;
        loop {
            let (read, written) = (self.stream.total_in(), self.stream.total_out());
            let status = self
                .stream
                .decompress(data, &mut self.pixels[filled..], FlushDecompress::Sync)
                .map_err(|error| Error::malformed(format!("bad zlib data: {error}")))?;
            let read = (self.stream.total_in() - read) as usize;
            let written = (self.stream.total_out() - written) as usize;
            data = &data[read..];
            filled += written;
            if filled > len || status == Status::StreamEnd || (read == 0 && written == 0) {
                break;
            }
        }
        if filled == len && data.is_empty() {
            Ok(&self.pixels[..len])
        } else {
            Err(Error::malformed(format!(
                "a zlib rectangle gave {filled} of {len} bytes with {} left over",
                data.len()
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use flate2::{Compress, Compression, FlushCompress};

    use super::*;

    #[test]
    fn copying_missing_pixels_reopens_coverage_until_they_arrive() {
        let mut front = Frame::new((2, 2));
        let mut back = Frame::new((2, 2));
        let all = Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        };
        let top = Rect { height: 1, ..all };
        let bottom = Rect { y: 1, ..top };
        front.paint(all, &[1; 16], 8).unwrap();
        back.paint(top, &[2; 8], 8).unwrap();
        front.copy(all, &back);
        assert!(!front.is_complete());
        front.copy(bottom, &back);
        assert_eq!(front.missing, 2);
        back.paint(bottom, &[3; 8], 8).unwrap();
        front.copy(bottom, &back);
        assert!(front.is_complete());
        assert_eq!(front.bgra(), back.bgra());
    }

    #[test]
    fn plane_extent_includes_padding_only_between_rows() {
        assert_eq!(plane_len(8, 2, 12), Some(20));
        assert_eq!(plane_len(8, 0, 12), None);
        assert_eq!(plane_len(8, 1, 7), None);
        assert_eq!(plane_len(8, 2, usize::MAX), None);
        assert_eq!(plane_len(8, 3, usize::MAX / 2 + 1), None);
    }

    fn deflate(stream: &mut Compress, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 1024);
        stream
            .compress_vec(data, &mut out, FlushCompress::Sync)
            .unwrap();
        out
    }

    #[test]
    fn rectangles_share_one_stream_and_complete_the_frame() {
        let mut deflater = Compress::new(Compression::default(), true);
        let mut zlib = ZlibStream::default();
        let mut frame = Frame::new((5, 3));
        let left = Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 3,
        };
        let right = Rect {
            x: 2,
            y: 0,
            width: 3,
            height: 3,
        };
        // Red carries x, green carries y, so a misplaced pixel is visible.
        for rect in [left, left, right] {
            assert!(!frame.is_complete());
            let bgrx: Vec<u8> = (0..rect.height)
                .flat_map(|y| (0..rect.width).map(move |x| (x, y)))
                .flat_map(|(x, y)| [9, (rect.y + y) as u8, (rect.x + x) as u8, 0])
                .collect();
            let data = deflate(&mut deflater, &bgrx);
            let pixels = zlib.inflate(&data, rect.byte_len()).unwrap();
            let pitch = usize::from(rect.width) * 4;
            frame.paint(rect, pixels, pitch).unwrap();
        }
        assert!(frame.is_complete() && !frame.is_blank());
        let expected: Vec<u8> = (0..3u8)
            .flat_map(|y| (0..5u8).flat_map(move |x| [9, y, x, 0xff]))
            .collect();
        assert_eq!(frame.bgra(), expected);
    }

    #[test]
    fn zlib_rectangles_of_the_wrong_size_are_refused() {
        for (actual, claimed) in [(64, 60), (64, 68), (0, 4)] {
            let data = deflate(
                &mut Compress::new(Compression::default(), true),
                &vec![1; actual],
            );
            assert!(
                ZlibStream::default().inflate(&data, claimed).is_err(),
                "{actual} bytes claimed as {claimed}"
            );
        }
    }

    #[test]
    fn rectangles_outside_the_desktop_are_refused() {
        let mut frame = Frame::new((4, 4));
        for (x, y) in [(3, 0), (0, 3), (u16::MAX, 0)] {
            let rect = Rect {
                x,
                y,
                width: 2,
                height: 2,
            };
            assert!(frame.paint(rect, &[0; 16], 8).is_err());
        }
    }
}
