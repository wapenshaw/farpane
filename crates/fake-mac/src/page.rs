//! A picture that scrolls like text on the Mac and is the same every time.

/// Rows between one frame and the next.
const STEP: usize = 7;
/// Rows after which the scrolling starts again.
const LOOP: usize = 840;
/// Rows from one line of text to the next. `LOOP` holds a whole number of them.
const LINE: usize = 20;
/// Digits of 3 by 5 pixels, drawn at twice that size.
const DIGITS: [u16; 10] = [
    0x7b6f, 0x2c97, 0x73e7, 0x73cf, 0x5bc9, 0x79cf, 0x79ef, 0x7249, 0x7bef, 0x7bcf,
];
/// Blue, green, red, opaque.
const INKS: [[u8; 4]; 4] = [
    [230, 230, 230, 255],
    [255, 200, 120, 255],
    [120, 220, 160, 255],
    [110, 140, 255, 255],
];

/// Every frame is a slice of one tall picture, so making one costs nothing.
pub struct Page {
    pub size: (u32, u32),
    bgra: Vec<u8>,
}

impl Page {
    pub fn new(size: (u32, u32)) -> Self {
        let (width, height) = (size.0 as usize, size.1 as usize);
        let mut bgra = vec![0; width * (height + LOOP) * 4];
        for (y, row) in bgra.chunks_exact_mut(width * 4).enumerate() {
            let line = y % LOOP / LINE;
            for (x, pixel) in row.as_chunks_mut().0.iter_mut().enumerate() {
                *pixel = color(x, y % LINE, line);
            }
        }
        Self { size, bgra }
    }

    /// The frame's pixels as BGRA, without gaps between rows.
    pub fn frame(&self, number: u64) -> &[u8] {
        let row = self.size.0 as usize * 4;
        let first = (number as usize).wrapping_mul(STEP) % LOOP;
        &self.bgra[first * row..(first + self.size.1 as usize) * row]
    }
}

fn color(x: usize, y: usize, line: usize) -> [u8; 4] {
    // Single red and blue pixels, which show any loss of color or sharpness.
    if x < 64 {
        return if (x + y).is_multiple_of(2) {
            [0, 0, 255, 255]
        } else {
            [255, 0, 0, 255]
        };
    }
    // A gray ramp.
    if x < 320 {
        let gray = (x - 64) as u8;
        return [gray, gray, gray, 255];
    }
    let paper = [38, 32, 30, 255];
    let (column, row) = ((x - 320) / 8, y / 2);
    let across = (x - 320) % 8 / 2;
    if across == 3 || row >= 5 {
        return paper;
    }
    // The line number, a gap, then digits in words of different lengths.
    let mix = (line * 31 + column / 7 * 17) % 97;
    let digit = match column {
        0 => line / 10,
        1 => line % 10,
        2 | 3 => return paper,
        _ if column % 7 > mix % 7 => return paper,
        _ => (mix + column) % 10,
    };
    if DIGITS[digit] >> (14 - (row * 3 + across)) & 1 == 1 {
        INKS[mix % INKS.len()]
    } else {
        paper
    }
}
