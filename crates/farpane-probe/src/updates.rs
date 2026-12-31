//! Reads the encrypted stream on its own thread. The Mac does not read input
//! while it is sending, so nothing the operator does may hold this up.

use std::io::Read;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use farpane_protocol::frame::{Frame, Rect};
use farpane_protocol::messages::Layout;
use farpane_session::updates::{Sink, Updates, reason};

pub enum Event {
    /// The Mac described its displays. It pushes nothing until asked again.
    Layout(Layout),
    /// Every pixel of the current layout has arrived.
    Frame(Box<Frame>),
    /// Where the Mac says its pointer is.
    Pointer(u16, u16),
    /// An update with picture data, decoded by `at`.
    Update {
        pixels: usize,
        /// Compressed size.
        bytes: usize,
        at: Instant,
    },
    /// The middle of the desktop turned clearly light or dark.
    Centre { bright: bool, at: Instant },
    /// What the Mac says about its media streams.
    Media(Vec<u8>),
    /// Always the last event.
    Ended(String),
}

/// Gate B can delay each decoded rectangle to stand in for a slower PC.
pub fn read<R: Read>(
    reader: R,
    size: (u16, u16),
    slowdown: &dyn Fn(Duration),
    events: Sender<Event>,
) {
    let watch = Watch {
        size,
        frame: None,
        delivered: false,
        bright: None,
        slowdown,
        events,
    };
    let mut updates = Updates::new(reader, size, watch);
    let error = loop {
        if let Err(error) = updates.message() {
            break error;
        }
    };
    updates.sink.send(Event::Ended(reason(&error)));
}

/// Whether the pixel at `point` is light or dark. `None` if the rectangle does
/// not cover it or it is neither, such as text or an untouched test page.
fn brightness_at(rect: Rect, bgrx: &[u8], pitch: usize, (x, y): (u16, u16)) -> Option<bool> {
    let column = usize::from(x.checked_sub(rect.x).filter(|&at| at < rect.width)?);
    let row = usize::from(y.checked_sub(rect.y).filter(|&at| at < rect.height)?);
    match bgrx[row * pitch + column * 4 + 1] {
        200.. => Some(true),
        ..=55 => Some(false),
        _ => None,
    }
}

struct Watch<'a> {
    size: (u16, u16),
    frame: Option<Box<Frame>>,
    delivered: bool,
    bright: Option<bool>,
    slowdown: &'a dyn Fn(Duration),
    events: Sender<Event>,
}

impl Watch<'_> {
    fn send(&self, event: Event) {
        // The probe may already have finished with the session.
        let _ = self.events.send(event);
    }
}

impl Sink for Watch<'_> {
    fn layout(&mut self, layout: Layout) -> anyhow::Result<()> {
        if layout.size != self.size {
            self.size = layout.size;
            self.frame = None;
            self.delivered = false;
        }
        self.send(Event::Layout(layout));
        Ok(())
    }

    fn picture(
        &mut self,
        rect: Rect,
        bgrx: &[u8],
        pitch: usize,
        started: Instant,
    ) -> anyhow::Result<()> {
        let size = self.size;
        let frame = self.frame.get_or_insert_with(|| Box::new(Frame::new(size)));
        frame.paint(rect, bgrx, pitch)?;
        let centre = brightness_at(rect, bgrx, pitch, (size.0 / 2, size.1 / 2));
        (self.slowdown)(started.elapsed());

        if let Some(bright) = centre
            && self.bright != Some(bright)
        {
            self.bright = Some(bright);
            let at = Instant::now();
            self.send(Event::Centre { bright, at });
        }
        Ok(())
    }

    fn updated(&mut self, pixels: usize, bytes: usize) {
        let at = Instant::now();
        self.send(Event::Update { pixels, bytes, at });
        if !self.delivered && self.frame.as_ref().is_some_and(|frame| frame.is_complete()) {
            self.delivered = true;
            // Later updates start a fresh copy. Only their decoding matters.
            let frame = self.frame.take().expect("just checked");
            self.send(Event::Frame(frame));
        }
    }

    fn pointer(&mut self, x: u16, y: u16) {
        self.send(Event::Pointer(x, y));
    }

    fn media(&mut self, body: Vec<u8>) {
        self.send(Event::Media(body));
    }

    fn status(&mut self, code: u16) -> anyhow::Result<()> {
        anyhow::ensure!(code != 1, "someone at the Mac ended the session");
        Ok(())
    }
}
