//! The Mac's picture as it is at one moment, for a file.

use farpane_protocol::frame::{Frame, plane_size};

use crate::screen::Video;

/// How finely light is looked up. The next finer step changes no color.
const STEPS: usize = 1 << 16;
/// How many pixels across and down make one pixel of a smaller copy.
const SPOTS: usize = 3;

/// A copy of the picture. Taking it is quick, so the picture in the window goes on
/// meanwhile. [`Self::rgb`] does the slow part.
pub struct Still {
    size: (u16, u16),
    pixels: Pixels,
}

enum Pixels {
    Bgra(Vec<u8>),
    /// Y, Cb and Cr without gaps between rows.
    Video {
        half: bool,
        planes: [Vec<u8>; 3],
    },
}

impl Still {
    pub(crate) fn of_frame(frame: &Frame) -> Self {
        Self {
            size: frame.size(),
            pixels: Pixels::Bgra(frame.bgra().to_vec()),
        }
    }

    /// `None` if a strip is missing.
    pub(crate) fn of_video(video: &Video) -> Option<Self> {
        let (size, half) = (video.size(), video.half_color());
        let mut planes = [0, 1, 2].map(|plane| Vec::with_capacity(plane_len(size, half, plane)));
        for (_, count, frame) in video.strips(true) {
            for (plane, all) in planes.iter_mut().enumerate() {
                let (_, rows) = plane_size((size.0, count), half, plane);
                for row in frame.rows(plane).take(rows) {
                    all.extend_from_slice(row);
                }
            }
        }
        let whole = (0..3).all(|plane| planes[plane].len() == plane_len(size, half, plane));
        whole.then_some(Self {
            size,
            pixels: Pixels::Video { half, planes },
        })
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Red, green and blue in sRGB, as the window shows them. This takes a moment for
    /// a large picture.
    pub fn rgb(&self) -> Vec<u8> {
        match &self.pixels {
            Pixels::Bgra(bgra) => {
                let (pixels, _) = bgra.as_chunks::<4>();
                pixels.iter().flat_map(|&[b, g, r, _]| [r, g, b]).collect()
            }
            Pixels::Video { half, planes } => video_rgb(self.size, *half, planes),
        }
    }

    /// A copy of at most this size, for a window: its own size, and blue, green, red and
    /// opaque for each pixel. This is quicker than [`Self::rgb`].
    pub fn small(&self, most: (u16, u16)) -> ((u16, u16), Vec<u8>) {
        match &self.pixels {
            Pixels::Bgra(bgra) => {
                let (pixels, _) = bgra.as_chunks::<4>();
                let width = usize::from(self.size.0);
                smaller(self.size, most, |x, y| {
                    let [b, g, r, _] = pixels[y * width + x];
                    [r, g, b]
                })
            }
            Pixels::Video { half, planes } => {
                smaller(self.size, most, video_color(self.size, *half, planes))
            }
        }
    }
}

fn plane_len(size: (u16, u16), half: bool, plane: usize) -> usize {
    let (width, height) = plane_size(size, half, plane);
    width * height
}

/// The color of each pixel, worked out as the shader in `farpane-canvas` does: full-range
/// BT.709 with Display P3's colors, shown as sRGB.
fn video_color(
    size: (u16, u16),
    half: bool,
    planes: &[Vec<u8>; 3],
) -> impl Fn(usize, usize) -> [u8; 3] {
    let width = usize::from(size.0);
    let last = (STEPS - 1) as f32;
    let table = |shade: fn(f32) -> f32| -> Vec<f32> {
        (0..STEPS).map(|at| shade(at as f32 / last)).collect()
    };
    let (light, shade) = (table(to_light), table(to_shade));
    let look = move |table: &[f32], at: f32| table[(at.clamp(0.0, 1.0) * last + 0.5) as usize];
    move |x, y| {
        let luma = f32::from(planes[0][y * width + x]) / 255.0;
        let [cb, cr] = [1, 2].map(|plane| {
            let sample = match half {
                true => half_sample(&planes[plane], size, x, y),
                false => planes[plane][y * width + x].into(),
            };
            (sample - 128.0) / 255.0
        });
        let [r, g, b] = [
            luma + 1.5748 * cr,
            luma - 0.187324 * cb - 0.468124 * cr,
            luma + 1.8556 * cb,
        ]
        .map(|p3| look(&light, p3));
        let srgb = [
            1.22494 * r - 0.22494 * g,
            -0.042057 * r + 1.042057 * g,
            -0.019638 * r - 0.078636 * g + 1.098274 * b,
        ];
        srgb.map(|light| (look(&shade, light) * 255.0).round() as u8)
    }
}

fn video_rgb(size: (u16, u16), half: bool, planes: &[Vec<u8>; 3]) -> Vec<u8> {
    let color = video_color(size, half, planes);
    let (width, height) = (usize::from(size.0), usize::from(size.1));
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            rgb.extend(color(x, y));
        }
    }
    rgb
}

/// A copy of at most this size with the same proportions, as blue, green, red and opaque.
/// Each of its pixels is the mean of a few that it stands for.
fn smaller(
    size: (u16, u16),
    most: (u16, u16),
    color: impl Fn(usize, usize) -> [u8; 3],
) -> ((u16, u16), Vec<u8>) {
    let part = |most: u16, length: u16| f32::from(most) / f32::from(length.max(1));
    let part = part(most.0, size.0).min(part(most.1, size.1)).min(1.0);
    let short = |length: u16| (f32::from(length) * part).round().max(1.0) as u16;
    let small = (short(size.0), short(size.1));
    let from = |at: u16, spot: usize, small: u16, length: u16| {
        let spots = usize::from(small) * SPOTS;
        (usize::from(at) * SPOTS + spot) * usize::from(length) / spots
    };
    let mut bgra = Vec::with_capacity(usize::from(small.0) * usize::from(small.1) * 4);
    for y in 0..small.1 {
        for x in 0..small.0 {
            let mut sum = [0; 3];
            for spot in 0..SPOTS * SPOTS {
                let across = from(x, spot % SPOTS, small.0, size.0);
                let down = from(y, spot / SPOTS, small.1, size.1);
                let color = color(across, down);
                sum = [0, 1, 2].map(|at| sum[at] + usize::from(color[at]));
            }
            let [r, g, b] = sum.map(|sum| (sum / (SPOTS * SPOTS)) as u8);
            bgra.extend([b, g, r, 255]);
        }
    }
    (small, bgra)
}

/// The color of a pixel where one sample stands for four. It stands at the left two,
/// halfway down, and the colors between samples are blended.
fn half_sample(plane: &[u8], (width, height): (u16, u16), x: usize, y: usize) -> f32 {
    let (columns, rows) = (
        usize::from(width.div_ceil(2)),
        usize::from(height.div_ceil(2)),
    );
    let left = x / 2;
    let right = if x.is_multiple_of(2) { left } else { left + 1 }.min(columns - 1);
    let near = y / 2;
    let far = match y % 2 {
        0 => near.saturating_sub(1),
        _ => (near + 1).min(rows - 1),
    };
    let across = |row: usize| {
        let at = |column: usize| f32::from(plane[row * columns + column]);
        (at(left) + at(right)) / 2.0
    };
    across(near) * 0.75 + across(far) * 0.25
}

fn to_light(shade: f32) -> f32 {
    match shade <= 0.04045 {
        true => shade / 12.92,
        false => ((shade + 0.055) / 1.055).powf(2.4),
    }
}

fn to_shade(light: f32) -> f32 {
    match light <= 0.0031308 {
        true => light * 12.92,
        false => 1.055 * light.powf(1.0 / 2.4) - 0.055,
    }
}

impl std::fmt::Debug for Still {
    /// Never the pixels, which must not reach a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Still({} x {})", self.size.0, self.size.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(found: &[u8], wanted: [u8; 3]) {
        let near = found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 1);
        assert!(near, "{found:?} is not {wanted:?}");
    }

    #[test]
    fn grays_stay_as_they_are() {
        let shades: Vec<u8> = (0..=255).collect();
        let color = vec![128; 256];
        let rgb = video_rgb((256, 1), false, &[shades.clone(), color.clone(), color]);
        for (shade, found) in shades.iter().zip(rgb.as_chunks::<3>().0) {
            close(found, [*shade; 3]);
        }
    }

    #[test]
    fn colors_are_changed_from_display_p3() {
        // Pure sRGB red, green and blue as the Mac sends them: in Display P3 they are
        // (234, 51, 35), (117, 251, 76) and (0, 0, 245).
        let p3 = [[234.0, 51.0, 35.0], [117.0, 251.0, 76.0], [0.0, 0.0, 245.0]];
        let wanted = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];
        for ([r, g, b], wanted) in p3.into_iter().zip(wanted) {
            let luma: f32 = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let planes = [
                luma,
                (b - luma) / 1.8556 + 128.0,
                (r - luma) / 1.5748 + 128.0,
            ];
            let rgb = video_rgb((1, 1), false, &planes.map(|one| vec![one.round() as u8]));
            // Whole steps of the samples cost a few steps of dark colors.
            let near = rgb.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 24);
            assert!(near, "{rgb:?} is not {wanted:?}");
        }
    }

    #[test]
    fn half_the_color_is_blended_from_where_it_stands() {
        // Two samples across and two down, in a picture of 3 by 3.
        let plane = [0, 100, 200, 40];
        let at = |x, y| half_sample(&plane, (3, 3), x, y);
        assert_eq!(at(0, 0), 0.0);
        assert_eq!(at(1, 0), 50.0);
        assert_eq!(at(2, 0), 100.0);
        assert_eq!(at(0, 1), 50.0);
        assert_eq!(at(0, 2), 150.0);
        assert_eq!(at(2, 2), 55.0);
    }

    #[test]
    fn a_smaller_copy_keeps_the_proportions_and_the_colors() {
        // Blue at the left and red at the right.
        let row = [[250, 0, 0, 0]; 6].into_iter().chain([[0, 0, 250, 0]; 6]);
        let row: Vec<u8> = row.flatten().collect();
        let still = Still {
            size: (12, 6),
            pixels: Pixels::Bgra(row.repeat(6)),
        };
        let (size, bgra) = still.small((4, 4));
        assert_eq!(size, (4, 2));
        let (pixels, _) = bgra.as_chunks::<4>();
        let row = [
            [250, 0, 0, 255],
            [250, 0, 0, 255],
            [0, 0, 250, 255],
            [0, 0, 250, 255],
        ];
        assert_eq!(pixels, [row, row].concat());
        // One that is small enough stays as it is.
        assert_eq!(still.small((100, 100)).0, (12, 6));
    }

    #[test]
    fn a_smaller_copy_of_a_video_has_its_colors() {
        let still = Still {
            size: (4, 4),
            pixels: Pixels::Video {
                half: true,
                planes: [vec![200; 16], vec![128; 4], vec![128; 4]],
            },
        };
        let (size, bgra) = still.small((2, 2));
        assert_eq!((size, bgra), ((2, 2), [200, 200, 200, 255].repeat(4)));
    }

    #[test]
    fn pixels_lose_only_their_mark() {
        let still = Still {
            size: (2, 1),
            pixels: Pixels::Bgra(vec![1, 2, 3, 255, 4, 5, 6, 0]),
        };
        assert_eq!(still.rgb(), [3, 2, 1, 6, 5, 4]);
        assert_eq!(format!("{still:?}"), "Still(2 x 1)");
    }
}
