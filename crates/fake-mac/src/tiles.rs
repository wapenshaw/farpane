//! A picture in Apple's adaptive encoding, in the simplest way that still shows
//! what it is: two colours for each tile of 8×8 pixels.

/// Most significant bit first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    free: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for bit in (0..count).rev() {
            if self.free == 0 {
                self.bytes.push(0);
                self.free = 8;
            }
            self.free -= 1;
            *self.bytes.last_mut().unwrap() |= ((value >> bit & 1) as u8) << self.free;
        }
    }

    fn done(mut self) -> Vec<u8> {
        self.put(0x6d, 8);
        self.bytes
    }
}

/// The quantization tables, which come before the first picture.
pub fn tables() -> Vec<u8> {
    let mut body = vec![2];
    body.resize(129, 1);
    body
}

/// A full update of a picture given as BGRA rows without gaps.
pub fn encode(bgra: &[u8], width: usize) -> Vec<u8> {
    let height = bgra.len() / 4 / width;
    let (mut commands, mut data) = (Bits::default(), Bits::default());
    commands.put(0, 1);
    for top in (0..height).step_by(8) {
        for left in (0..width).step_by(8) {
            // Past the edge, the last pixel again.
            let tile: [[i32; 3]; 64] = std::array::from_fn(|i| {
                let (x, y) = ((left + i % 8).min(width - 1), (top + i / 8).min(height - 1));
                let pixel = &bgra[(y * width + x) * 4..];
                [2, 1, 0].map(|channel| pixel[channel].into())
            });
            let light = |&[r, g, b]: &[i32; 3]| 299 * r + 587 * g + 114 * b;
            let bright = *tile.iter().max_by_key(|pixel| light(pixel)).unwrap();
            let dark = *tile.iter().min_by_key(|pixel| light(pixel)).unwrap();
            commands.put(4, 3); // colours
            commands.put(0, 1); // for one tile
            data.put(0b10, 2); // two new ones
            for [r, g, b] in [bright, dark] {
                let y = (299 * r + 587 * g + 114 * b) / 1000;
                let blue = (b - y) * 564 / 1000 + 128;
                let red = (r - y) * 713 / 1000 + 128;
                data.put(y as u32, 8);
                data.put(blue.clamp(0, 255) as u32 >> 2, 6);
                data.put(red.clamp(0, 255) as u32 >> 2, 6);
            }
            data.put(0, 8); // every row follows
            let middle = (light(&bright) + light(&dark)) / 2;
            for pixel in &tile {
                data.put((light(pixel) >= middle).into(), 1);
            }
        }
    }
    let (commands, data) = (commands.done(), data.done());
    let offset = 6 + commands.len() as u32;
    let mut body = vec![0, 15, 25];
    body.extend_from_slice(&offset.to_be_bytes()[1..]);
    body.extend(commands);
    body.extend(data);
    body
}
