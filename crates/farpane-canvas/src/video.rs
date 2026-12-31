//! Works out the colors of video on the processor, for where the picture is drawn as
//! [`crate::tiles`]. It gives the colors that the shader of the layer gives at actual
//! size: full-range BT.709 with Display P3's colors, shown as sRGB.
//!
//! Every sample of color that was decoded is used. Where there is one for four pixels,
//! it stands at the left two, halfway down, and the colors between samples are blended,
//! also across the edges of strips.
//!
//! [`Video::take`] only copies, as the decoder waits while it has the picture.
//! [`Video::draw`] does the slow part afterwards. A window that shows the picture at half
//! its size or less gets it at half its size: that is a quarter of the work, and more
//! pixels than the window has are not seen.

use std::ops::Range;
use std::sync::LazyLock;
use std::thread;

use farpane_protocol::frame::{Rect, plane_size};

/// How finely a color is looked up before it becomes light.
const SHADES: usize = 1 << 12;
/// And light before it becomes a color again, in steps of 4 of its 65536.
const LIGHTS: usize = 1 << 14;
/// Fewer pixels than this are not worth another thread.
const PIXELS_FOR_A_THREAD: usize = 1 << 18;
/// The most threads that work on a picture. The software decoder has four as well.
const THREADS: usize = 4;
/// No more than this PC has. That is asked for once, as the system takes a while to say.
static MOST_THREADS: LazyLock<usize> =
    LazyLock::new(|| thread::available_parallelism().map_or(1, |has| THREADS.min(has.get())));
/// Eight times what a sample of color is when there is none.
const GRAY: i32 = 128 * 8;

/// The picture of High Performance as planes, and as the BGRA pixels made of them.
#[derive(Default)]
pub struct Video {
    size: (u16, u16),
    half: bool,
    /// Y, Cb and Cr of the whole picture, without gaps between rows.
    planes: [Vec<u8>; 3],
    bgra: Vec<u8>,
    /// Whether those are of half the width and height.
    halved: bool,
    /// Rows of the planes that have changed since the pixels were last made.
    changed: Vec<Range<usize>>,
    tables: Option<Box<Tables>>,
}

impl Video {
    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Whether one sample of color stands for four pixels.
    pub fn half_color(&self) -> bool {
        self.half
    }

    /// Keeps the `rows` rows from `top` on of a picture of `size`, as `planes` gives
    /// them: the rows of Y, Cb and Cr. A picture of a new size or kind starts out
    /// empty. Gives false, and keeps nothing, for rows that do not fit.
    pub fn take<'a, I>(
        &mut self,
        size: (u16, u16),
        half: bool,
        top: u16,
        rows: u16,
        planes: [I; 3],
    ) -> bool
    where
        I: Iterator<Item = &'a [u8]>,
    {
        if (self.size, self.half) != (size, half) {
            (self.size, self.half) = (size, half);
            for (plane, kept) in self.planes.iter_mut().enumerate() {
                let (width, height) = plane_size(size, half, plane);
                kept.clear();
                kept.resize(width * height, if plane == 0 { 0 } else { 128 });
            }
            // The next `draw` makes room for all of it.
            self.bgra.clear();
            self.changed.clear();
        }
        let bottom = usize::from(top) + usize::from(rows);
        if rows == 0 || bottom > usize::from(size.1) || half && !top.is_multiple_of(2) {
            return false;
        }
        for (plane, lines) in planes.into_iter().enumerate() {
            let (width, count) = plane_size((size.0, rows), half, plane);
            // With half color `top` is even, so nothing is rounded.
            let first = plane_size((size.0, top), half, plane).1;
            let kept = &mut self.planes[plane][first * width..(first + count) * width];
            let mut copied = 0;
            for (to, from) in kept.chunks_exact_mut(width).zip(lines) {
                let Some(from) = from.get(..width) else {
                    return false;
                };
                to.copy_from_slice(from);
                copied += 1;
            }
            if copied != count {
                return false;
            }
        }
        // A sample of color also tints the row above and the row below its own two.
        let beside = usize::from(half);
        let changed =
            usize::from(top).saturating_sub(beside)..(bottom + beside).min(usize::from(size.1));
        self.changed.push(changed);
        true
    }

    /// Makes the pixels of what changed since the last time, or of everything if they are
    /// to be `halved` now and were not, or the other way round. Gives where that is, and all
    /// the pixels of the picture, as BGRA without gaps between rows. If they are halved, one
    /// stands for two by two of the picture, also in where they are.
    pub fn draw(&mut self, halved: bool) -> Option<(Vec<Rect>, &[u8])> {
        let (width, height) = drawn_size(self.size, halved);
        let whole = 0..usize::from(self.size.1);
        if halved != self.halved && !self.bgra.is_empty() {
            self.changed = vec![whole];
        }
        if self.changed.is_empty() {
            return None;
        }
        self.halved = halved;
        self.bgra
            .resize(usize::from(width) * usize::from(height) * 4, 0);
        let mut changed = std::mem::take(&mut self.changed);
        if halved {
            for rows in &mut changed {
                *rows = rows.start / 2..rows.end.div_ceil(2);
            }
        }
        changed.sort_by_key(|rows| rows.start);
        changed.dedup_by(|next, rows| {
            let joins = next.start <= rows.end;
            if joins {
                rows.end = rows.end.max(next.end);
            }
            joins
        });
        let tables = self.tables.get_or_insert_with(Tables::new);
        let source = Source {
            planes: &self.planes,
            size: (self.size.0.into(), self.size.1.into()),
            half: self.half,
            tables,
        };
        let row_width = width;
        let width = usize::from(width);
        let pixels: usize = changed.iter().map(|rows| rows.len() * width).sum();
        let threads = (pixels / PIXELS_FOR_A_THREAD).clamp(1, *MOST_THREADS);
        let per_thread = (pixels / width).div_ceil(threads).max(1);
        // Each thread gets about as many rows as the others, in whole pieces.
        let mut shares = vec![Vec::new()];
        let (mut rest, mut at, mut room) = (&mut self.bgra[..], 0, per_thread);
        let mut rects = Vec::with_capacity(changed.len());
        for rows in &changed {
            // Both are inside the picture, whose sides fit.
            rects.push(Rect {
                x: 0,
                y: rows.start as u16,
                width: row_width,
                height: rows.len() as u16,
            });
            let mut from = rows.start;
            while from < rows.end {
                let count = room.min(rows.end - from);
                let skipped = std::mem::take(&mut rest)
                    .split_at_mut((from - at) * width * 4)
                    .1;
                let (piece, after) = skipped.split_at_mut(count * width * 4);
                (rest, at) = (after, from + count);
                shares.last_mut().expect("there is one").push((from, piece));
                (from, room) = (from + count, room - count);
                if room == 0 {
                    shares.push(Vec::new());
                    room = per_thread;
                }
            }
        }
        shares.retain(|share| !share.is_empty());
        let work = |share: Vec<(usize, &mut [u8])>| {
            for (from, piece) in share {
                for (row, line) in piece.chunks_exact_mut(width * 4).enumerate() {
                    match halved {
                        true => source.halved_row(from + row, line),
                        false => source.row(from + row, line),
                    }
                }
            }
        };
        thread::scope(|scope| {
            let mut shares = shares.into_iter();
            let own = shares.next();
            for share in shares {
                scope.spawn(move || work(share));
            }
            if let Some(share) = own {
                work(share);
            }
        });
        Some((rects, &self.bgra))
    }
}

/// The size of the pixels that [`Video::draw`] makes for a picture.
pub fn drawn_size(picture: (u16, u16), halved: bool) -> (u16, u16) {
    match halved {
        true => (picture.0.div_ceil(2), picture.1.div_ceil(2)),
        false => picture,
    }
}

/// What the rows are made of.
#[derive(Clone, Copy)]
struct Source<'a> {
    planes: &'a [Vec<u8>; 3],
    size: (usize, usize),
    half: bool,
    tables: &'a Tables,
}

impl Source<'_> {
    /// Makes the pixels of this row.
    fn row(self, y: usize, line: &mut [u8]) {
        let width = self.size.0;
        let luma = &self.planes[0][y * width..][..width];
        let (pixels, _) = line.as_chunks_mut::<4>();
        // Much of a desktop is one color next to the same one.
        let mut last = (u32::MAX, [0; 4]);
        let mut put = |to: &mut [u8; 4], y: u8, cb: i32, cr: i32| {
            // Each of the three fits: eight times a sample takes 11 bits.
            let key = u32::from(y) | (cb as u32) << 8 | (cr as u32) << 20;
            if key != last.0 {
                last = (key, self.tables.color(y, cb, cr));
            }
            *to = last.1;
        };
        if !self.half {
            let [cb, cr] = [1, 2].map(|plane| &self.planes[plane][y * width..][..width]);
            for (((to, &y), &cb), &cr) in pixels.iter_mut().zip(luma).zip(cb).zip(cr) {
                put(to, y, i32::from(cb) * 8, i32::from(cr) * 8);
            }
            return;
        }
        let (columns, rows) = (width.div_ceil(2), self.size.1.div_ceil(2));
        let near = y / 2;
        let far = match y % 2 {
            0 => near.saturating_sub(1),
            _ => (near + 1).min(rows - 1),
        };
        // Three parts of the nearer row and one of the other, so four times a sample.
        let blend = |plane: usize, column: usize| {
            let sample = |row: usize| i32::from(self.planes[plane][row * columns + column]);
            3 * sample(near) + sample(far)
        };
        if columns == 0 {
            return;
        }
        let mut left = [blend(1, 0), blend(2, 0)];
        for (column, pair) in pixels.chunks_mut(2).enumerate() {
            let next = (column + 1).min(columns - 1);
            let right = [blend(1, next), blend(2, next)];
            for (odd, to) in pair.iter_mut().enumerate() {
                // At the left pixel the sample itself, at the right one half of each.
                let [cb, cr] = match odd {
                    0 => left.map(|left| 2 * left),
                    _ => [left[0] + right[0], left[1] + right[1]],
                };
                put(to, luma[2 * column + odd], cb, cr);
            }
            left = right;
        }
    }

    /// Makes a row of pixels of which each is the mean of two by two of the picture.
    fn halved_row(self, y: usize, line: &mut [u8]) {
        let (width, height) = self.size;
        let rows = |plane: usize, width: usize, height: usize| {
            [2 * y, (2 * y + 1).min(height - 1)]
                .map(|row| &self.planes[plane][row * width..][..width])
        };
        // The sum of the four that a pixel stands for. The last one can lack its neighbors.
        let four = |[upper, lower]: [&[u8]; 2], x: usize| {
            let (left, right) = (2 * x, (2 * x + 1).min(width - 1));
            [upper[left], upper[right], lower[left], lower[right]]
                .map(i32::from)
                .iter()
                .sum::<i32>()
        };
        let luma = rows(0, width, height);
        let mut last = (u32::MAX, [0; 4]);
        let mut put = |to: &mut [u8; 4], y: i32, cb: i32, cr: i32| {
            let key = y as u32 | (cb as u32) << 8 | (cr as u32) << 20;
            if key != last.0 {
                last = (key, self.tables.color(y as u8, cb, cr));
            }
            *to = last.1;
        };
        let (pixels, _) = line.as_chunks_mut::<4>();
        if !self.half {
            let [cb, cr] = [1, 2].map(|plane| rows(plane, width, height));
            for (x, to) in pixels.iter_mut().enumerate() {
                put(
                    to,
                    (four(luma, x) + 2) / 4,
                    2 * four(cb, x),
                    2 * four(cr, x),
                );
            }
            return;
        }
        // The samples of color stand in the middle of the two rows, and at the left of the
        // two columns. So the middle of both is a quarter of the way to the next sample.
        let columns = width.div_ceil(2);
        let [cb, cr] = [1, 2].map(|plane| &self.planes[plane][y * columns..][..columns]);
        for (x, to) in pixels.iter_mut().enumerate() {
            let next = (x + 1).min(columns - 1);
            let blend = |row: &[u8]| 6 * i32::from(row[x]) + 2 * i32::from(row[next]);
            put(to, (four(luma, x) + 2) / 4, blend(cb), blend(cr));
        }
    }
}

/// What each sample adds to red, green and blue, and the curves of light.
struct Tables {
    luma: [i32; 256],
    /// For eight times a sample of color, from 0 to 2040.
    red_of_cr: [i32; 2041],
    green_of_cb: [i32; 2041],
    green_of_cr: [i32; 2041],
    blue_of_cb: [i32; 2041],
    light: [i32; SHADES],
    shade: [u8; LIGHTS],
}

impl Tables {
    fn new() -> Box<Self> {
        // A color from 0 to 1 is kept as 0 to 65535 times 16.
        const ONE: f64 = 65535.0 * 16.0;
        let of = |factor: f64| -> [i32; 2041] {
            std::array::from_fn(|at| {
                let sample = (at as i32 - GRAY) as f64 / 8.0 / 255.0;
                (factor * sample * ONE).round() as i32
            })
        };
        let to_light = |shade: f64| match shade <= 0.04045 {
            true => shade / 12.92,
            false => ((shade + 0.055) / 1.055).powf(2.4),
        };
        let to_shade = |light: f64| match light <= 0.0031308 {
            true => light * 12.92,
            false => 1.055 * light.powf(1.0 / 2.4) - 0.055,
        };
        Box::new(Self {
            luma: std::array::from_fn(|at| (at as f64 / 255.0 * ONE).round() as i32),
            red_of_cr: of(1.5748),
            green_of_cb: of(-0.187324),
            green_of_cr: of(-0.468124),
            blue_of_cb: of(1.8556),
            light: std::array::from_fn(|at| {
                let shade = at as f64 / (SHADES - 1) as f64;
                (to_light(shade) * 65535.0).round() as i32
            }),
            shade: std::array::from_fn(|at| {
                let light = (at as f64 + 0.5) / LIGHTS as f64;
                (to_shade(light) * 255.0).round() as u8
            }),
        })
    }

    /// Blue, green, red and opaque for these samples.
    fn color(&self, y: u8, cb: i32, cr: i32) -> [u8; 4] {
        let (cb, cr) = (cb as usize, cr as usize);
        let luma = self.luma[usize::from(y)];
        let p3 = [
            luma + self.red_of_cr[cr],
            luma + self.green_of_cb[cb] + self.green_of_cr[cr],
            luma + self.blue_of_cb[cb],
        ];
        // From 0 to 65535 times 16 to a place in the table, to the nearest one.
        let [r, g, b] = p3.map(|p3| {
            let p3 = p3.clamp(0, 65535 * 16) as u32;
            self.light[((p3 + 128) >> 8).min(SHADES as u32 - 1) as usize]
        });
        // Display P3 to sRGB, in 16384ths.
        let srgb = [
            20069 * r - 3685 * g,
            -689 * r + 17073 * g,
            -322 * r - 1288 * g + 17994 * b,
        ];
        let [r, g, b] = srgb.map(|light| {
            let light = ((light + 8192) >> 14).clamp(0, 65535);
            self.shade[(light >> 2) as usize]
        });
        [b, g, r, 255]
    }
}

#[cfg(test)]
mod tests {
    use farpane_media::{FFmpeg, Video as Decoder};
    use farpane_session::screen::Screen;

    use super::*;

    /// Y, Cb and Cr of a picture whose every pixel and sample differs from the next.
    fn pattern(size: (u16, u16), half: bool) -> [Vec<u8>; 3] {
        std::array::from_fn(|plane| {
            let (width, height) = plane_size(size, half, plane);
            (0..width * height)
                .map(|at| (at * (37 + 24 * plane) + at / width * 11) as u8)
                .collect()
        })
    }

    fn take(video: &mut Video, size: (u16, u16), half: bool, planes: &[Vec<u8>; 3], rows: Rows) {
        let part = [0, 1, 2].map(|plane| {
            let (width, count) = plane_size((size.0, rows.1), half, plane);
            planes[plane]
                .chunks(width)
                .skip(plane_size((size.0, rows.0), half, plane).1)
                .take(count)
        });
        assert!(video.take(size, half, rows.0, rows.1, part));
    }

    /// The first row and how many.
    type Rows = (u16, u16);

    /// The color of each pixel as the shader of the layer works it out, in floating
    /// point: blue, green and red.
    fn expected(size: (u16, u16), half: bool, planes: &[Vec<u8>; 3]) -> Vec<[u8; 3]> {
        let (width, height) = (usize::from(size.0), usize::from(size.1));
        let chroma = |plane: usize, x: usize, y: usize| -> f64 {
            let (columns, rows) = plane_size(size, half, plane);
            let at = |x: usize, y: usize| f64::from(planes[plane][y * columns + x]);
            if !half {
                return at(x, y);
            }
            let (left, right) = (x / 2, x.div_ceil(2).min(columns - 1));
            let near = y / 2;
            let far = match y % 2 {
                0 => near.saturating_sub(1),
                _ => (near + 1).min(rows - 1),
            };
            let across = |y: usize| (at(left, y) + at(right, y)) / 2.0;
            0.75 * across(near) + 0.25 * across(far)
        };
        let pixel = |x, y: usize| {
            let luma = f64::from(planes[0][y * width + x]);
            color(luma, [1, 2].map(|plane| chroma(plane, x, y)))
        };
        (0..height)
            .flat_map(|y| (0..width).map(move |x| pixel(x, y)))
            .collect()
    }

    /// The same for the picture at half its size: the mean of the brightness, and the color
    /// in the middle of the four pixels.
    fn expected_halved(size: (u16, u16), half: bool, planes: &[Vec<u8>; 3]) -> Vec<[u8; 3]> {
        let (width, height) = (usize::from(size.0), usize::from(size.1));
        let mean = |plane: usize, x: usize, y: usize| {
            let at = |x: usize, y: usize| {
                f64::from(planes[plane][y.min(height - 1) * width + x.min(width - 1)])
            };
            (at(2 * x, 2 * y)
                + at(2 * x + 1, 2 * y)
                + at(2 * x, 2 * y + 1)
                + at(2 * x + 1, 2 * y + 1))
                / 4.0
        };
        let sample = |plane: usize, x: usize, y: usize| {
            let columns = width.div_ceil(2);
            let at = |x: usize| f64::from(planes[plane][y * columns + x.min(columns - 1)]);
            0.75 * at(x) + 0.25 * at(x + 1)
        };
        let pixel = |x, y| {
            let chroma = |plane| match half {
                true => sample(plane, x, y),
                false => mean(plane, x, y),
            };
            // A whole number again, as the brightness of a pixel that was decoded is.
            color(mean(0, x, y).round(), [chroma(1), chroma(2)])
        };
        (0..height.div_ceil(2))
            .flat_map(|y| (0..width.div_ceil(2)).map(move |x| pixel(x, y)))
            .collect()
    }

    /// Blue, green and red of these samples.
    fn color(luma: f64, chroma: [f64; 2]) -> [u8; 3] {
        let to_light = |shade: f64| match shade <= 0.04045 {
            true => shade / 12.92,
            false => ((shade + 0.055) / 1.055).powf(2.4),
        };
        let to_shade = |light: f64| match light <= 0.0031308 {
            true => light * 12.92,
            false => 1.055 * light.powf(1.0 / 2.4) - 0.055,
        };
        let luma = luma / 255.0;
        let [cb, cr] = chroma.map(|sample| (sample - 128.0) / 255.0);
        let [r, g, b] = [
            luma + 1.5748 * cr,
            luma - 0.187324 * cb - 0.468124 * cr,
            luma + 1.8556 * cb,
        ]
        .map(|shade: f64| to_light(shade.clamp(0.0, 1.0)));
        [
            -0.019638 * r - 0.078636 * g + 1.098274 * b,
            -0.042057 * r + 1.042057 * g,
            1.22494 * r - 0.22494 * g,
        ]
        .map(|light| (to_shade(light.clamp(0.0, 1.0)) * 255.0).round() as u8)
    }

    /// Fails unless every pixel is opaque and within one step of what is expected.
    fn check(bgra: &[u8], expected: &[[u8; 3]]) {
        let (pixels, rest) = bgra.as_chunks::<4>();
        assert!(rest.is_empty());
        assert_eq!(pixels.len(), expected.len());
        for (at, (drawn, expected)) in pixels.iter().zip(expected).enumerate() {
            let near = (0..3).all(|color| drawn[color].abs_diff(expected[color]) <= 1);
            assert!(
                near && drawn[3] == 255,
                "pixel {at}: {drawn:?}, {expected:?}"
            );
        }
    }

    #[test]
    fn colors_are_those_of_the_shader() {
        // Large enough for several threads, with odd sides.
        for (size, half) in [
            ((1023, 517), false),
            ((1023, 517), true),
            ((3, 3), true),
            ((1, 1), true),
        ] {
            let planes = pattern(size, half);
            let mut video = Video::default();
            take(&mut video, size, half, &planes, (0, size.1));
            let (rects, bgra) = video.draw(false).expect("all of it is new");
            assert_eq!(rects.len(), 1);
            assert_eq!((rects[0].width, rects[0].height), size);
            check(bgra, &expected(size, half, &planes));
            assert!(video.draw(false).is_none(), "nothing has changed since");
        }
    }

    #[test]
    fn half_the_size_shows_the_mean_of_each_four_pixels() {
        for (size, half) in [
            ((2046, 1034), false),
            ((2046, 1034), true),
            ((1023, 517), false),
            ((1023, 517), true),
            ((3, 3), true),
            ((1, 1), false),
            ((1, 1), true),
        ] {
            let planes = pattern(size, half);
            let mut video = Video::default();
            take(&mut video, size, half, &planes, (0, size.1));
            let (rects, bgra) = video.draw(true).expect("all of it is new");
            assert_eq!(
                (rects[0].width, rects[0].height),
                (size.0.div_ceil(2), size.1.div_ceil(2))
            );
            check(bgra, &expected_halved(size, half, &planes));
            assert!(video.draw(true).is_none(), "nothing has changed since");
        }
    }

    /// The screen of the Mac may stand still as the window grows, so no picture comes.
    #[test]
    fn another_size_draws_all_of_the_picture_that_is_there() {
        let (size, half) = ((64, 48), true);
        let mut planes = pattern(size, half);
        let mut video = Video::default();
        take(&mut video, size, half, &planes, (0, size.1));
        video.draw(true).expect("all of it is new");
        let (rects, bgra) = video.draw(false).expect("it has more pixels now");
        assert_eq!((rects.len(), rects[0].height), (1, size.1));
        check(bgra, &expected(size, half, &planes));

        // A strip that comes together with the change of the size counts too.
        planes[0][16 * 64..32 * 64].fill(200);
        take(&mut video, size, half, &planes, (16, 16));
        let (rects, bgra) = video.draw(true).expect("it has fewer pixels again");
        assert_eq!((rects.len(), rects[0].height), (1, size.1 / 2));
        check(bgra, &expected_halved(size, half, &planes));

        planes[0][32 * 64..48 * 64].fill(20);
        take(&mut video, size, half, &planes, (32, 16));
        let (rects, bgra) = video.draw(true).expect("a strip is new");
        assert!(rects[0].y >= 15 && rects[0].height <= 9, "{rects:?}");
        check(bgra, &expected_halved(size, half, &planes));
    }

    #[test]
    fn a_strip_that_changes_is_drawn_again_with_the_rows_that_share_its_color() {
        for half in [false, true] {
            let size = (64, 64);
            let mut planes = pattern(size, half);
            let mut video = Video::default();
            for top in [0, 16, 32, 48] {
                take(&mut video, size, half, &planes, (top, 16));
            }
            video.draw(false).expect("all of it is new");

            for (plane, kept) in planes.iter_mut().enumerate() {
                let (width, first) = plane_size((size.0, 32), half, plane);
                let end = plane_size((size.0, 48), half, plane).1;
                let strip = &mut kept[first * width..end * width];
                strip.iter_mut().for_each(|sample| *sample ^= 0xff);
            }
            take(&mut video, size, half, &planes, (32, 16));
            let (rects, bgra) = video.draw(false).expect("a strip is new");
            let margin = u16::from(half);
            assert_eq!(rects.len(), 1);
            assert_eq!(
                (rects[0].y, rects[0].height),
                (32 - margin, 16 + 2 * margin)
            );
            check(bgra, &expected(size, half, &planes));
        }
    }

    #[test]
    fn rows_that_do_not_fit_the_picture_are_not_kept() {
        let mut video = Video::default();
        let row: &[u8] = &[0; 8];
        let rows = |count| [0, 1, 2].map(|_| std::iter::repeat_n(row, count));
        assert!(!video.take((8, 8), false, 4, 8, rows(8)), "past the bottom");
        assert!(!video.take((8, 8), false, 0, 0, rows(0)), "none");
        assert!(!video.take((8, 8), true, 1, 2, rows(2)), "an odd row");
        assert!(!video.take((16, 8), false, 0, 8, rows(8)), "rows too short");
        assert!(!video.take((8, 8), false, 0, 8, rows(7)), "too few rows");
    }

    /// The window and a screenshot show the same colors, for what the decoder gives.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn decoded_samples_are_drawn_as_a_screenshot_shows_them() {
        let ffmpeg = FFmpeg::load().expect("FFmpeg");
        let samples: [(&[u8], bool); 2] = [
            (
                include_bytes!("../../farpane-media/src/sample_444.hevc"),
                false,
            ),
            (
                include_bytes!("../../farpane-media/src/sample_420.hevc"),
                true,
            ),
        ];
        for (sample, half) in samples {
            let mut decoder = Decoder::in_software(&ffmpeg).expect("a software decoder");
            // Its threads hold pictures back until more come.
            let frame = (0..8)
                .find_map(|_| decoder.decode(sample).expect("the sample decodes"))
                .expect("a picture");
            let size = frame.size();
            let mut video = Video::default();
            let planes = [0, 1, 2].map(|plane| frame.rows(plane));
            assert!(video.take(size, half, 0, size.1, planes));
            let screen = Screen::default();
            screen.show(size, 1, vec![(0, frame)]);
            let still = screen.still().expect("a picture");
            let rgb = still.rgb();
            let (colors, _) = rgb.as_chunks::<3>();
            let shot: Vec<[u8; 3]> = colors.iter().map(|&[r, g, b]| [b, g, r]).collect();
            check(video.draw(false).expect("new").1, &shot);
        }
    }
}
