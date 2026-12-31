//! Reads `pages/input.html` in a picture of the Mac's screen. The browser's toolbar
//! and other windows may be around it.

use std::fmt;

/// The keys that are typed, in the order of the page's boxes for them.
pub const KEYS: &str = "abcdefghijklmnopqrstuvwxyz0123456789,.-;";
/// The page has a box for this many keys, and as many for clicks.
pub const MOST: usize = 40;
/// The striped row, which says that it is this page.
const STRIPES: [bool; 8] = [true, false, true, true, false, false, true, false];
/// How many squares of one color are tried, the largest first.
const TRIED: usize = 100;

/// A picture of the Mac's screen: blue, green, red and one more for each pixel.
pub struct Picture {
    pub size: (u16, u16),
    pub bgra: Vec<u8>,
}

/// Where the page is in a picture, and what it shows.
pub struct Page {
    /// The middles of the first colored square, and how far the others are.
    origin: (f32, f32),
    across: f32,
    down: f32,
    /// The picture's size.
    size: (u16, u16),
    /// Keys go to the page.
    pub focused: bool,
    pub keys: [bool; MOST],
    pub clicks: [bool; MOST],
}

/// A place on the board, in parts of it, as in the page.
fn click_box(number: usize) -> (f32, f32) {
    let across = 0.05 + 0.9 * ((number % 10) as f32 + 0.5) / 10.0;
    (across, 0.38 + (number / 10) as f32 * 0.09)
}

impl Page {
    /// An error unless all of the page's marks are where they belong.
    pub fn find(picture: &Picture) -> Result<Self, Unseen> {
        let squares = squares(picture);
        let [magentas, cyans, yellows] = &squares;
        for magenta in magentas {
            for cyan in cyans {
                for yellow in yellows {
                    let marks = [magenta, cyan, yellow].map(Square::middle);
                    if let Some(page) = Self::between(picture, marks) {
                        return Ok(page);
                    }
                }
            }
        }
        Err(Unseen::new(picture, squares))
    }

    /// The page whose colored squares have their middles there.
    fn between(picture: &Picture, [magenta, cyan, yellow]: [(f32, f32); 3]) -> Option<Self> {
        let (width, height) = (f32::from(picture.size.0), f32::from(picture.size.1));
        let across = cyan.0 - magenta.0;
        let down = yellow.1 - magenta.1;
        let level = (cyan.1 - magenta.1).abs() < height / 100.0
            && (yellow.0 - magenta.0).abs() < width / 100.0;
        // In a smaller one the boxes are too small to be read.
        if !level || across < width * 0.25 || down < height * 0.2 {
            return None;
        }
        let mut page = Self {
            origin: magenta,
            across,
            down,
            size: picture.size,
            focused: false,
            keys: [false; MOST],
            clicks: [false; MOST],
        };
        let white = |u, v| page.color(picture, u, v) == [true; 3];
        let striped = STRIPES
            .iter()
            .enumerate()
            .all(|(i, &stripe)| page.color(picture, 0.1 + i as f32 * 0.05, 0.08) == [stripe; 3]);
        if !striped {
            return None;
        }
        let keys = std::array::from_fn(|i| {
            let across = 0.05 + 0.9 * ((i % 20) as f32 + 0.5) / 20.0;
            white(across, 0.18 + (i / 20) as f32 * 0.07)
        });
        // Beside the middle, where the pointer may be in the picture.
        let clicks = std::array::from_fn(|i| {
            let (u, v) = click_box(i);
            white(u - 0.022, v - 0.022)
        });
        page.focused = page.color(picture, 0.6, 0.08) == [false, true, false];
        (page.keys, page.clicks) = (keys, clicks);
        Some(page)
    }

    /// Which of red, green and blue are strong there.
    fn color(&self, picture: &Picture, u: f32, v: f32) -> [bool; 3] {
        let (x, y) = self.pixel(u, v);
        let x = (x as usize).min(usize::from(picture.size.0) - 1);
        let y = (y as usize).min(usize::from(picture.size.1) - 1);
        let at = (y * usize::from(picture.size.0) + x) * 4;
        strong(&picture.bgra[at..at + 3])
    }

    fn pixel(&self, u: f32, v: f32) -> (f32, f32) {
        (
            self.origin.0 + u * self.across,
            self.origin.1 + v * self.down,
        )
    }

    /// The pixel of a desktop of this size that shows this place of the board.
    fn on_desktop(&self, (u, v): (f32, f32), desktop: (u16, u16)) -> (u16, u16) {
        let (x, y) = self.pixel(u, v);
        let scaled = |at: f32, picture: u16, desktop: u16| {
            (at * f32::from(desktop) / f32::from(picture)).round() as u16
        };
        (
            scaled(x, self.size.0, desktop.0),
            scaled(y, self.size.1, desktop.1),
        )
    }

    /// Where to click for the box of this number.
    pub fn click(&self, number: usize, desktop: (u16, u16)) -> (u16, u16) {
        self.on_desktop(click_box(number), desktop)
    }

    /// Where the pointer is an arrow, a text cursor, a hand or a resize pointer,
    /// for 0 to 3.
    pub fn shape(&self, number: usize, desktop: (u16, u16)) -> (u16, u16) {
        let across = 0.05 + 0.9 * (number as f32 + 0.5) / 4.0;
        self.on_desktop((across, 0.84), desktop)
    }

    pub fn is_empty(&self) -> bool {
        !self.keys.iter().chain(&self.clicks).any(|&lit| lit)
    }
}

/// Which of red, green and blue are strong. A monitor that shows more colors than
/// sRGB makes the page's cyan and green partly red, so they are compared with the
/// strongest.
fn strong(bgr: &[u8]) -> [bool; 3] {
    let most = bgr[0].max(bgr[1]).max(bgr[2]);
    [bgr[2], bgr[1], bgr[0]]
        .map(|value| value >= 145 && u16::from(value) * 4 >= u16::from(most) * 3)
}

/// An area of one color in a picture.
struct Square {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
    pixels: usize,
}

impl Square {
    fn middle(&self) -> (f32, f32) {
        (
            (self.left + self.right) as f32 / 2.0,
            (self.top + self.bottom) as f32 / 2.0,
        )
    }

    fn size(&self) -> (usize, usize) {
        (self.right - self.left + 1, self.bottom - self.top + 1)
    }
}

/// The areas that could be the magenta, the cyan and the yellow square.
fn squares(picture: &Picture) -> [Vec<Square>; 3] {
    const COLORS: [[bool; 3]; 3] = [
        [true, false, true],
        [false, true, true],
        [true, true, false],
    ];
    let (width, height) = (usize::from(picture.size.0), usize::from(picture.size.1));
    let (pixels, _) = picture.bgra.as_chunks::<4>();
    let which = |pixel| COLORS.iter().position(|&one| one == strong(pixel));
    let mut colors: Vec<_> = pixels.iter().map(|pixel| which(pixel)).collect();
    let mut found = [const { Vec::new() }; 3];
    let mut joined = Vec::new();
    for first in 0..colors.len() {
        let Some(color) = colors[first].take() else {
            continue;
        };
        let mut square = Square {
            left: usize::MAX,
            top: usize::MAX,
            right: 0,
            bottom: 0,
            pixels: 0,
        };
        joined.push(first);
        while let Some(at) = joined.pop() {
            let (x, y) = (at % width, at / width);
            (square.left, square.top) = (square.left.min(x), square.top.min(y));
            (square.right, square.bottom) = (square.right.max(x), square.bottom.max(y));
            square.pixels += 1;
            let beside = [
                (x > 0).then(|| at - 1),
                (x + 1 < width).then_some(at + 1),
                (y > 0).then(|| at - width),
                (y + 1 < height).then_some(at + width),
            ];
            for next in beside.into_iter().flatten() {
                if colors[next] == Some(color) {
                    colors[next] = None;
                    joined.push(next);
                }
            }
        }
        let (wide, high) = square.size();
        let full = square.pixels * 5 >= wide * high * 4;
        if square.pixels >= 9 && full && wide <= width / 10 && high <= height / 8 {
            found[color].push(square);
        }
    }
    for squares in &mut found {
        squares.sort_by_key(|square| std::cmp::Reverse(square.pixels));
        squares.truncate(TRIED);
    }
    found
}

/// What there is in a picture without the page, in numbers that say nothing about
/// what is on the screen otherwise.
#[derive(Debug)]
pub struct Unseen(String);

impl Unseen {
    fn new(picture: &Picture, squares: [Vec<Square>; 3]) -> Self {
        let (pixels, _) = picture.bgra.as_chunks::<4>();
        let share = |of: fn(u8) -> bool| {
            let those = pixels
                .iter()
                .filter(|pixel| pixel[..3].iter().all(|&value| of(value)));
            those.count() * 100 / pixels.len().max(1)
        };
        // The page is nearly all of this gray.
        let (black, gray) = (
            share(|value| value < 8),
            share(|value| (8..32).contains(&value)),
        );
        let mut saw = format!(
            "{} x {}, {black}% black, {gray}% dark gray",
            picture.size.0, picture.size.1
        );
        for (name, squares) in ["magenta", "cyan", "yellow"].iter().zip(&squares) {
            saw.push_str(&format!("; {} {name}", squares.len()));
            for square in squares.iter().take(3) {
                let ((x, y), (wide, high)) = (square.middle(), square.size());
                saw.push_str(&format!(" ({wide} x {high} at {x:.0}, {y:.0})"));
            }
        }
        Self(saw)
    }
}

impl fmt::Display for Unseen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the page is not in the Mac's picture ({})", self.0)
    }
}
