//! The Mac's pointer shape, sent as Apple's CursorImageAlpha record (encoding
//! `0x450`): a cache id, the length of a zlib stream, and the stream. Inflated,
//! it is one 32-bit word per pixel followed by one alpha byte per pixel.

use flate2::{Decompress, FlushDecompress};

/// Bigger shapes are not shown. Pointers on a Mac are far smaller.
pub const MOST_SIDE: u16 = 256;

/// The pointer's shape. Its pixels are blue, green, red and alpha, rows from
/// the top. The colors are whole, not multiplied with the alpha.
#[derive(Clone, PartialEq, Eq)]
pub struct Cursor {
    /// Where the tip of the pointer is, in the Mac's pixels.
    pub hotspot: (u16, u16),
    pub size: (u16, u16),
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for Cursor {
    /// Only the shape, never the pixels.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cursor {:?} with hotspot {:?}", self.size, self.hotspot)
    }
}

/// Decode the stream of a record. `None` when it does not describe a shape of
/// its size, or is too big to show. Such a shape is left out, and nothing else
/// about the session changes.
pub fn decode(size: (u16, u16), hotspot: (u16, u16), zlib: &[u8]) -> Option<Cursor> {
    let (width, height) = (usize::from(size.0), usize::from(size.1));
    if size.0 == 0 || size.1 == 0 || size.0 > MOST_SIDE || size.1 > MOST_SIDE {
        return None;
    }
    let pixels = width * height;
    let total = pixels * 5;
    // One byte more than expected, so that a stream with more is noticed.
    let mut out = vec![0; total + 1];
    let mut inflate = Decompress::new(true);
    inflate
        .decompress(zlib, &mut out, FlushDecompress::Finish)
        .ok()?;
    if inflate.total_out() != total as u64 {
        return None;
    }
    let (words, alpha) = out[..total].split_at(pixels * 4);
    let mut bgra = words.to_vec();
    let (pixels, _) = bgra.as_chunks_mut::<4>();
    for (pixel, alpha) in pixels.iter_mut().zip(alpha) {
        pixel[3] = *alpha;
    }
    // The colors of macOS 27 come multiplied with the alpha, which leaves none
    // of them above it.
    if pixels.iter().all(|[b, g, r, a]| b.max(g).max(r) <= a) {
        for [b, g, r, a] in pixels.iter_mut().filter(|pixel| pixel[3] > 0) {
            for color in [b, g, r] {
                *color = (u16::from(*color) * 255 / u16::from(*a)) as u8;
            }
        }
    }
    Some(Cursor {
        hotspot,
        size,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use flate2::{Compress, Compression, FlushCompress};

    use super::*;

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut compress = Compress::new(Compression::default(), true);
        let mut out = vec![0; data.len() + 64];
        compress
            .compress(data, &mut out, FlushCompress::Finish)
            .unwrap();
        out.truncate(compress.total_out() as usize);
        out
    }

    #[test]
    fn words_and_alpha_become_one_bgra_pixel_each() {
        // Two pixels: blue-ish and white. Then their alpha bytes.
        let data = [1, 2, 3, 0, 255, 255, 255, 0, 200, 255];
        let cursor = decode((2, 1), (1, 0), &zlib(&data)).unwrap();
        assert_eq!(cursor.hotspot, (1, 0));
        assert_eq!(cursor.size, (2, 1));
        assert_eq!(cursor.bgra, [1, 2, 3, 200, 255, 255, 255, 255]);
    }

    #[test]
    fn colors_that_were_multiplied_with_the_alpha_are_made_whole() {
        // White at half and at full alpha, and nothing at all.
        let data = [128, 128, 128, 0, 255, 255, 255, 0, 0, 0, 0, 0, 128, 255, 0];
        let cursor = decode((3, 1), (0, 0), &zlib(&data)).unwrap();
        let expected = [[255, 255, 255, 128], [255; 4], [0; 4]];
        assert_eq!(cursor.bgra, expected.concat());
    }

    #[test]
    fn a_stream_that_is_too_short_or_too_long_is_left_out() {
        let short = zlib(&[0; 8]);
        assert!(decode((2, 1), (0, 0), &short).is_none());
        let long = zlib(&[0; 11]);
        assert!(decode((2, 1), (0, 0), &long).is_none());
    }

    #[test]
    fn a_shape_too_big_or_empty_is_left_out() {
        let data = zlib(&[0; 5]);
        assert!(decode((0, 1), (0, 0), &data).is_none());
        assert!(decode((MOST_SIDE + 1, 1), (0, 0), &data).is_none());
    }

    #[test]
    fn garbage_is_left_out() {
        assert!(decode((2, 1), (0, 0), b"not zlib at all").is_none());
    }
}
