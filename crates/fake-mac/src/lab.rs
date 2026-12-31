//! A Mac that shows Gate G's page full screen. It lights a box for each key and
//! click that it takes, can ignore input for a while after its first picture, and
//! sends the pointer's shape only for some ways of being watched. The page's
//! layout is written again here, as is the protocol.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use aes::Aes128;
use aes::cipher::BlockCipherDecrypt as _;
use flate2::FlushCompress;

use crate::{board, place, shape_rectangle};

/// The keys that have boxes, in the boxes' order.
const KEYS: &str = "abcdefghijklmnopqrstuvwxyz0123456789,.-;";

/// When a pointer's shape is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shapes {
    /// Only while the whole screen is watched.
    WholeScreen,
    /// Only if some area was asked for after the video had begun.
    OnceAskedAgain,
    Always,
}

pub struct Lab {
    /// The size of its desktop.
    pub size: (u16, u16),
    /// For how long after the first picture of a connection keys and clicks do
    /// nothing.
    pub ignores: Duration,
    /// How long after the last of them the page empties itself.
    pub empties: Duration,
    pub shapes: Shapes,
    /// The page is on the screen, and keys go to it.
    pub there: AtomicBool,
    pub focused: bool,
    /// Every second connection sees the screen three times as large around the pointer,
    /// beginning with the first, as with a real Mac.
    pub magnifies: bool,
    pub state: Mutex<State>,
}

#[derive(Default)]
pub struct State {
    /// When this connection's first picture went.
    showing: Option<Instant>,
    last: Option<Instant>,
    /// The boxes that are lit.
    keys: HashSet<usize>,
    clicks: HashSet<usize>,
    magnified: bool,
    /// Where the pointer is, in parts of the screen.
    pointer: (f32, f32),
    /// Whether the whole screen is watched.
    whole: bool,
    /// The video has begun, and an area was asked for after that.
    streams: bool,
    again: bool,
    /// Over which of the four shapes the pointer was last.
    zone: usize,
    buttons: u8,
    changed: bool,
    /// Messages for the client.
    outbox: Vec<Vec<u8>>,
    /// Every key, click and move that came, taken or not.
    pub typed: usize,
    pub clicked: usize,
    pub moved: usize,
    /// Keys that went down and not yet up.
    pub down: usize,
    /// Each area and interval that was asked for, as whether it was the whole
    /// screen.
    pub watched: Vec<(bool, u32)>,
}

impl Lab {
    pub fn new(ignores: Duration, shapes: Shapes) -> Self {
        Self {
            size: (1280, 800),
            ignores,
            empties: Duration::from_secs(5),
            shapes,
            there: true.into(),
            focused: true,
            magnifies: false,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// The page comes to the front.
    pub fn put(&self) {
        self.there.store(true, Ordering::Relaxed);
        self.lock().changed = true;
    }

    /// Whether no key and no button is down.
    pub fn let_go(&self) -> bool {
        let state = self.lock();
        state.down == 0 && state.buttons == 0
    }

    /// A connection began.
    pub(crate) fn connected(&self) {
        let mut state = self.lock();
        (state.showing, state.whole, state.zone) = (None, false, 0);
        state.magnified = self.magnifies && !state.magnified;
        (state.streams, state.again) = (false, false);
        state.outbox.clear();
    }

    /// The Mac took the client's offer, and sends video from now on.
    pub(crate) fn streams(&self) {
        self.lock().streams = true;
    }

    /// A picture went to the client. With video the Mac cannot know when the
    /// client shows one, as that waits for its decoder, so a test says so then.
    pub fn showing(&self) {
        self.lock().showing.get_or_insert_with(Instant::now);
    }

    /// Take in a message of the client. `desktop` is the size input refers to.
    pub(crate) fn hears(&self, message: &[u8], cipher: &Aes128, desktop: (u16, u16)) {
        let mut state = self.lock();
        let takes = state
            .showing
            .is_some_and(|since| since.elapsed() >= self.ignores);
        match message[0] {
            4 => {
                let down = message[1] == 1;
                state.typed += usize::from(down);
                state.down = if down { state.down + 1 } else { state.down - 1 };
                let keysym = u32::from_be_bytes(message[4..8].try_into().unwrap());
                let at = char::from_u32(keysym).and_then(|key| KEYS.find(key));
                if let Some(at) = at.filter(|_| down && takes) {
                    state.keys.insert(at);
                    (state.last, state.changed) = (Some(Instant::now()), true);
                }
            }
            5 => self.points(&mut state, place(2, message), desktop),
            0x10 => {
                let mut block: [u8; 16] = message[2..].try_into().unwrap();
                cipher.decrypt_block((&mut block).into());
                let (buttons, at) = (block[11], place(12, &block));
                let pressed = buttons & 1 != 0 && state.buttons & 1 == 0;
                state.buttons = buttons;
                if pressed {
                    state.clicked += 1;
                    let (u, v) = board_place(at, desktop);
                    let hit = (0..40).find(|&i| {
                        let (across, down) = click_box(i);
                        (u - across).abs() < 0.035 && (v - down).abs() < 0.035
                    });
                    if let Some(hit) = hit.filter(|_| takes) {
                        state.clicks.insert(hit);
                        (state.last, state.changed) = (Some(Instant::now()), true);
                    }
                }
            }
            9 => {
                let interval = u32::from_be_bytes(message[4..8].try_into().unwrap());
                state.whole = place(12, message) == desktop;
                state.again |= state.streams;
                let watched = (state.whole, interval);
                state.watched.push(watched);
            }
            _ => {}
        }
    }

    fn points(&self, state: &mut State, at: (u16, u16), desktop: (u16, u16)) {
        state.moved += 1;
        let part = |at: u16, all: u16| f32::from(at) / f32::from(all);
        state.pointer = (part(at.0, desktop.0), part(at.1, desktop.1));
        let (u, v) = board_place(at, desktop);
        let zone = (0..4)
            .find(|&i| {
                let across = 0.05 + 0.9 * (i as f32 + 0.5) / 4.0;
                (u - across).abs() < 0.09 && (v - 0.84).abs() < 0.08
            })
            .unwrap_or(0);
        let shown = match self.shapes {
            Shapes::WholeScreen => state.whole,
            Shapes::OnceAskedAgain => state.again,
            Shapes::Always => true,
        };
        if std::mem::replace(&mut state.zone, zone) != zone
            && shown
            && self.there.load(Ordering::Relaxed)
        {
            state.outbox.push(shape(zone));
        }
    }

    /// What is to go to the client now.
    pub(crate) fn outbox(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.lock().outbox)
    }

    /// Whether the picture changed since the last time this was asked.
    pub(crate) fn changed(&self) -> bool {
        let mut state = self.lock();
        self.empty_if_due(&mut state);
        std::mem::take(&mut state.changed)
    }

    fn empty_if_due(&self, state: &mut State) {
        if state
            .last
            .is_some_and(|last| last.elapsed() >= self.empties)
        {
            state.keys.clear();
            state.clicks.clear();
            state.last = None;
            state.changed = true;
        }
    }

    /// Its screen as blue, green, red and one more for each pixel, of any size.
    pub fn picture(&self, size: (u16, u16)) -> Vec<u8> {
        let (width, height) = (usize::from(size.0), usize::from(size.1));
        let mut pixels = [16, 16, 16, 255].repeat(width * height);
        if !self.there.load(Ordering::Relaxed) {
            return pixels;
        }
        let mut state = self.lock();
        self.empty_if_due(&mut state);
        let mut paint = |u: f32, v: f32, wide: f32, high: f32, color: [u8; 3]| {
            let side = |middle: f32, length: f32, from: f32, part: f32, all: usize| {
                let at = |edge: f32| ((from + edge * part) * all as f32) as usize;
                at(middle - length / 2.0)..at(middle + length / 2.0).min(all)
            };
            for y in side(v, high, 0.2, 0.6, height) {
                for x in side(u, wide, 0.1, 0.8, width) {
                    pixels[(y * width + x) * 4..][..3].copy_from_slice(&color);
                }
            }
        };
        let lit = |on: bool| if on { [255; 3] } else { [0; 3] };
        paint(0.0, 0.0, 0.03, 0.05, [255, 0, 255]);
        paint(1.0, 0.0, 0.03, 0.05, [255, 255, 0]);
        paint(0.0, 1.0, 0.03, 0.05, [0, 255, 255]);
        for (i, white) in [1, 0, 1, 1, 0, 0, 1, 0].into_iter().enumerate() {
            paint(0.1 + i as f32 * 0.05, 0.08, 0.04, 0.05, lit(white == 1));
        }
        let focus = if self.focused {
            [0, 255, 0]
        } else {
            [0, 0, 255]
        };
        paint(0.6, 0.08, 0.06, 0.05, focus);
        for i in 0..40 {
            let across = 0.05 + 0.9 * ((i % 20) as f32 + 0.5) / 20.0;
            let down = 0.18 + (i / 20) as f32 * 0.07;
            paint(across, down, 0.035, 0.05, lit(state.keys.contains(&i)));
            let (across, down) = click_box(i);
            paint(across, down, 0.07, 0.07, lit(state.clicks.contains(&i)));
        }
        if !state.magnified {
            return pixels;
        }
        let from = |at: usize, all: usize, middle: f32| {
            let from = middle * all as f32 + (at as f32 - all as f32 / 2.0) / 3.0;
            from.clamp(0.0, all as f32 - 1.0) as usize
        };
        let mut larger = Vec::with_capacity(pixels.len());
        for y in 0..height {
            for x in 0..width {
                let (x, y) = (
                    from(x, width, state.pointer.0),
                    from(y, height, state.pointer.1),
                );
                larger.extend_from_slice(&pixels[(y * width + x) * 4..][..4]);
            }
        }
        larger
    }
}

/// The middle of a box to click, in parts of the board.
fn click_box(i: usize) -> (f32, f32) {
    let across = 0.05 + 0.9 * ((i % 10) as f32 + 0.5) / 10.0;
    (across, 0.38 + (i / 10) as f32 * 0.09)
}

/// Where on the board a pixel of the desktop is, in parts of it. The board is the
/// middle 80% across and 60% down.
fn board_place(at: (u16, u16), desktop: (u16, u16)) -> (f32, f32) {
    let part = |at: u16, all: u16| f32::from(at) / f32::from(all);
    (
        (part(at.0, desktop.0) - 0.1) / 0.8,
        (part(at.1, desktop.1) - 0.2) / 0.6,
    )
}

/// A pointer shape of 2 × 2 pixels for each of the four places.
fn shape(zone: usize) -> Vec<u8> {
    // Four bytes a pixel, then the alpha bytes.
    let raw = [[zone as u8 + 1; 16].as_slice(), &[255; 4]].concat();
    let zlib = board::zlib(&raw, FlushCompress::Finish);
    shape_rectangle((0, 0, 2, 2), 10 + zone as u32, &zlib)
}
