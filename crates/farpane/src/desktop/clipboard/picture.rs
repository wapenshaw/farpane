//! Pictures on their way between this PC's clipboard and the Mac's. The Mac gets
//! a PNG, and can give a TIFF instead of one. Windows' own programs take a DIB.
//! The size is checked before anything is unpacked, and none of this is for the
//! window's thread.

use std::io::Cursor;

use farpane_session::{MOST_PICTURE, Picture};
use image::codecs::bmp::BmpDecoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

/// The most pixels of a picture. Two 5K displays side by side have 29 million.
pub const MOST_PIXELS: u64 = 40 << 20;
/// The header of a DIB, as it is written here.
const HEADER: u32 = 40;

/// Each system's clipboard gives some of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum Format {
    Png,
    Tiff,
    Bmp,
    Jpeg,
    /// Windows' bitmap, without the header that a file of one has.
    Dib,
}

/// A picture as it goes on Windows' clipboard.
pub struct ForClipboard {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub png: Vec<u8>,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub dib: Vec<u8>,
}

fn fits((width, height): (u32, u32)) -> bool {
    u64::from(width) * u64::from(height) <= MOST_PIXELS
}

/// What `use_it` gives for the decoder of this picture, which has read no more
/// than its header. None if it has too many pixels or cannot be read.
fn open<T>(
    format: Format,
    data: &[u8],
    use_it: impl FnOnce(Box<dyn ImageDecoder + '_>) -> Option<T>,
) -> Option<T> {
    let format = match format {
        Format::Png => ImageFormat::Png,
        Format::Tiff => ImageFormat::Tiff,
        Format::Bmp => ImageFormat::Bmp,
        Format::Jpeg => ImageFormat::Jpeg,
        Format::Dib => {
            let dib = BmpDecoder::new_without_file_header(Cursor::new(data)).ok()?;
            return fits(dib.dimensions()).then(|| use_it(Box::new(dib)))?;
        }
    };
    let reader = ImageReader::with_format(Cursor::new(data), format);
    let decoder = reader.into_decoder().ok()?;
    fits(decoder.dimensions()).then(|| use_it(Box::new(decoder)))?
}

fn decode(format: Format, data: &[u8]) -> Option<DynamicImage> {
    open(format, data, |decoder| {
        DynamicImage::from_decoder(decoder).ok()
    })
}

/// The picture as a PNG, which one that is a PNG already stays. None if it is too
/// large or cannot be read.
pub fn png(format: Format, data: Vec<u8>) -> Option<Vec<u8>> {
    png_up_to(format, data, MOST_PICTURE)
}

fn png_up_to(format: Format, data: Vec<u8>, most: u64) -> Option<Vec<u8>> {
    if format == Format::Png {
        let small = data.len() as u64 <= most;
        return (small && open(format, &data, |_| Some(())).is_some()).then_some(data);
    }
    let picture = decode(format, &data)?;
    drop(data);
    encode(&picture, most)
}

fn encode(picture: &DynamicImage, most: u64) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive);
    picture.write_with_encoder(encoder).ok()?;
    (png.len() as u64 <= most).then_some(png)
}

/// The Mac's picture, ready for Windows' clipboard.
pub fn for_clipboard(picture: Picture) -> Option<ForClipboard> {
    let (png, picture) = if picture.is_png {
        let png = png(Format::Png, picture.data)?;
        let picture = decode(Format::Png, &png)?;
        (png, picture)
    } else {
        let data = picture.data;
        let picture = decode(Format::Tiff, &data)?;
        drop(data);
        (encode(&picture, MOST_PICTURE)?, picture)
    };
    let dib = dib(picture)?;
    Some(ForClipboard { png, dib })
}

/// The picture as a DIB of 32 bits a pixel, bottom row first. Where it
/// can be seen through, it is put on white, as programs that read a DIB do not.
fn dib(picture: DynamicImage) -> Option<Vec<u8>> {
    let picture = picture.into_rgba8();
    let (width, height) = picture.dimensions();
    let pixels = width.checked_mul(height)?.checked_mul(4)?;
    let mut dib = Vec::with_capacity((HEADER + pixels) as usize);
    for field in [HEADER, width, height] {
        dib.extend_from_slice(&field.to_le_bytes());
    }
    // One plane of 32 bits, not packed.
    dib.extend_from_slice(&[1, 0, 32, 0]);
    for field in [0, pixels, 0, 0, 0, 0] {
        dib.extend_from_slice(&u32::to_le_bytes(field));
    }
    for row in picture.rows().rev() {
        for &image::Rgba([red, green, blue, alpha]) in row {
            let on_white = |color: u8| {
                let (color, alpha) = (u32::from(color), u32::from(alpha));
                ((color * alpha + 255 * (255 - alpha)) / 255) as u8
            };
            dib.extend_from_slice(&[on_white(blue), on_white(green), on_white(red), 0]);
        }
    }
    Some(dib)
}

/// A PNG of two rows: red and half a green above, blue and white below.
#[cfg(test)]
pub(in crate::desktop) fn sample() -> Vec<u8> {
    let pixels = [[255, 0, 0, 255], [0, 255, 0, 0], [0, 0, 255, 255], [255; 4]];
    let picture = image::RgbaImage::from_raw(2, 2, pixels.concat()).expect("four pixels");
    let mut png = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .expect("to encode");
    png
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(format: Format, data: &[u8]) -> Vec<u8> {
        decode(format, data)
            .expect("a picture")
            .into_rgb8()
            .into_raw()
    }

    fn sample_dib() -> Vec<u8> {
        dib(decode(Format::Png, &sample()).expect("a picture")).expect("a DIB")
    }

    #[test]
    fn a_picture_goes_to_windows_bitmap_and_back() {
        let dib = sample_dib();
        let back = png(Format::Dib, dib).expect("a PNG");
        // What can be seen through is white, and the rows are the right way up.
        let expected = [255, 0, 0, 255, 255, 255, 0, 0, 255, 255, 255, 255];
        assert_eq!(pixels(Format::Png, &back), expected);
    }

    #[test]
    fn a_tiff_becomes_a_png_and_a_png_stays_as_it_is() {
        let mut tiff = Vec::new();
        decode(Format::Png, &sample())
            .expect("a picture")
            .write_to(&mut Cursor::new(&mut tiff), ImageFormat::Tiff)
            .expect("to encode");
        let both = for_clipboard(Picture {
            is_png: false,
            data: tiff.clone(),
        });
        assert_eq!(both.expect("both").dib, sample_dib());
        let converted = png(Format::Tiff, tiff).expect("a PNG");
        assert_eq!(
            pixels(Format::Png, &converted),
            pixels(Format::Png, &sample())
        );
        assert_eq!(png(Format::Png, sample()), Some(sample()));
        assert_eq!(png(Format::Png, b"no picture".to_vec()), None);
    }

    /// What counts is the size of the PNG that goes, not of the bitmap.
    #[test]
    fn a_picture_that_is_too_large_as_a_png_is_refused() {
        let dib = sample_dib();
        let length = png(Format::Dib, dib.clone()).expect("a PNG").len() as u64;
        assert!(png_up_to(Format::Dib, dib.clone(), length).is_some());
        assert_eq!(png_up_to(Format::Dib, dib, length - 1), None);
    }

    /// Only the header says how large it is, and nothing follows it.
    #[test]
    fn a_picture_with_too_many_pixels_is_refused_before_it_is_unpacked() {
        let too_high = (MOST_PIXELS / 10_000) as u32 + 1;
        let mut dib = sample_dib();
        dib.truncate(HEADER as usize);
        dib[4..8].copy_from_slice(&10_000u32.to_le_bytes());
        dib[8..12].copy_from_slice(&too_high.to_le_bytes());
        assert_eq!(png(Format::Dib, dib), None);

        let mut header = Vec::new();
        let mut encoder = ::png::Encoder::new(&mut header, 10_000, too_high);
        encoder.set_color(::png::ColorType::Rgba);
        let mut writer = encoder.write_header().expect("a header");
        // A start of the pixels, so that the header is complete.
        writer
            .write_chunk(::png::chunk::IDAT, &[0x78, 0x9c])
            .expect("a chunk");
        drop(writer);
        assert_eq!(png(Format::Png, header), None);
    }
}
