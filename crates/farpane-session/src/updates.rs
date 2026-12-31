//! Takes the encrypted stream apart and hands each part to a [`Sink`].

use std::collections::HashMap;
use std::io::{self, Read};
use std::time::Instant;

use farpane_protocol::Error;
use farpane_protocol::adaptive::Decoder;
use farpane_protocol::cursor::{self, Cursor};
use farpane_protocol::files::{self, Said};
use farpane_protocol::frame::{Rect, ZlibStream};
use farpane_protocol::messages::{self, Layout};
use farpane_protocol::pasteboard::{self, Archive, Received};
use farpane_protocol::{read_array, skip};

use crate::connect::describe;

/// Above any desktop a Mac offers, and small enough to allocate.
const MAX_PIXELS: usize = 64 << 20;
/// Shapes kept to name again. A Mac has a few in use at once.
const MOST_CURSORS: usize = 64;
/// The most compressed bytes of a shape. The largest one holds 320 KiB.
const MOST_CURSOR: usize = 1 << 20;

/// What to do with the Mac's messages. An error ends the reading.
pub trait Sink {
    /// The Mac described its displays. It pushes nothing until asked again.
    fn layout(&mut self, layout: Layout) -> anyhow::Result<()>;

    /// Blue, green, red, unused for each pixel of a rectangle that fits the
    /// current layout. Its rows start `pitch` bytes apart. Decoding it began at
    /// `started`.
    fn picture(
        &mut self,
        rect: Rect,
        bgrx: &[u8],
        pitch: usize,
        started: Instant,
    ) -> anyhow::Result<()>;

    /// An update with picture data ended. `bytes` is its compressed size.
    fn updated(&mut self, _pixels: usize, _bytes: usize) {}

    /// Where the Mac says its pointer is.
    fn pointer(&mut self, _x: u16, _y: u16) {}

    /// The Mac's pointer shape, or `None` for the arrow.
    fn cursor(&mut self, _shape: Option<Cursor>) {}

    /// What the Mac says about its media streams.
    fn media(&mut self, _body: Vec<u8>) {}

    /// Whether a picture on the Mac's clipboard is kept.
    fn takes_pictures(&self) -> bool {
        false
    }

    /// The Mac's clipboard, answering the request with this id.
    fn clipboard(&mut self, _id: u32, _archive: Archive) {}

    /// The Mac's folder into which the drag with this handle was let go.
    fn dropped(&mut self, _handle: u32, _folder: String) {}

    /// The Mac's paths of what is dragged there.
    fn dragged(&mut self, _paths: Vec<String>) {}

    /// About the copy of files with this id.
    fn copied(&mut self, _copy: u32, _said: Said) {}

    /// One of the Mac's status codes. docs/SPEC.md, section 5, lists them.
    fn status(&mut self, code: u16) -> anyhow::Result<()>;
}

pub struct Updates<R, S> {
    pub reader: R,
    pub sink: S,
    zlib: ZlibStream,
    adaptive: Decoder,
    compressed: Vec<u8>,
    size: (u16, u16),
    /// Shapes by the id the Mac gave them, to show again when it only names one.
    cursors: HashMap<u32, Cursor>,
}

impl<R: Read, S: Sink> Updates<R, S> {
    pub fn new(reader: R, size: (u16, u16), sink: S) -> Self {
        Self {
            reader,
            sink,
            zlib: ZlibStream::default(),
            adaptive: Decoder::default(),
            compressed: Vec::new(),
            size,
            cursors: HashMap::new(),
        }
    }

    /// Handle one message.
    pub fn message(&mut self) -> anyhow::Result<()> {
        let [kind] = self.array()?;
        match kind {
            0 => self.update(),
            2 => Ok(()), // bell
            3 => {
                let head: [u8; 7] = self.array()?;
                self.skip(u32::from_be_bytes([head[3], head[4], head[5], head[6]]).into())
            }
            0x14 => {
                let [_, high, low] = self.array()?;
                let mut body = vec![0; u16::from_be_bytes([high, low]).into()];
                self.reader.read_exact(&mut body)?;
                match body[..] {
                    [_, _, high, low, ..] => self.sink.status(u16::from_be_bytes([high, low])),
                    _ => Ok(()),
                }
            }
            0x1f => {
                // The id the request had, the size unpacked and the size packed.
                let head: [u8; 15] = self.array()?;
                let id = u32::from_be_bytes([head[3], head[4], head[5], head[6]]);
                let unpacked = u32::from_be_bytes([head[7], head[8], head[9], head[10]]);
                let packed = u32::from_be_bytes([head[11], head[12], head[13], head[14]]);
                // A clipboard that cannot be read ends nothing. Its contents are not logged.
                let pictures = self.sink.takes_pictures();
                let (packed, unpacked) = (packed.into(), unpacked.into());
                let archive = pasteboard::read(&mut self.reader, packed, unpacked, pictures)
                    .unwrap_or_else(|_| {
                        log::warn!("the Mac's clipboard could not be read");
                        Archive {
                            received: Received::Nothing,
                            formats: Vec::new(),
                        }
                    });
                self.sink.clipboard(id, archive);
                Ok(())
            }
            files::DROPPED => {
                let (handle, folder) = files::read_dropped(&mut self.reader)?;
                self.sink.dropped(handle, folder);
                Ok(())
            }
            files::DRAG => {
                let paths = files::read_drag(&mut self.reader)?;
                self.sink.dragged(paths);
                Ok(())
            }
            files::COPY => {
                if let (copy, Some(said)) = files::read_copy(&mut self.reader)? {
                    self.sink.copied(copy, said);
                }
                Ok(())
            }
            0x23 => {
                let head: [u8; 17] = self.array()?;
                self.skip(
                    u16::from_be_bytes([head[1], head[2]])
                        .saturating_sub(14)
                        .into(),
                )
            }
            kind => anyhow::bail!("the Mac sent unknown message {kind:#04x}"),
        }
    }

    fn update(&mut self) -> anyhow::Result<()> {
        let [_, high, low] = self.array()?;
        let (mut pixels, mut bytes) = (0, 0);
        for _ in 0..u16::from_be_bytes([high, low]) {
            let head: [u8; 12] = self.array()?;
            let short = |at: usize| u16::from_be_bytes([head[at], head[at + 1]]);
            let rect = Rect {
                x: short(0),
                y: short(2),
                width: short(4),
                height: short(6),
            };
            let encoding = i32::from_be_bytes([head[8], head[9], head[10], head[11]]);
            match encoding {
                messages::ENCODING_RAW | messages::ENCODING_ZLIB | messages::ENCODING_ADAPTIVE => {
                    bytes += self.picture(rect, encoding)?;
                    pixels += rect.byte_len() / 4;
                }
                messages::ENCODING_LAST_RECT => break,
                messages::ENCODING_DESKTOP_SIZE => {} // the layout says the same
                messages::ENCODING_CURSOR_POSITION => self.sink.pointer(rect.x, rect.y),
                messages::ENCODING_DISPLAY_INFO => {
                    let head: [u8; 10] = self.array()?;
                    let count = u16::from_be_bytes([head[8], head[9]]);
                    self.skip(u64::from(count) * 0x1c)?;
                }
                messages::ENCODING_CURSOR_IMAGE => self.cursor(rect)?,
                messages::ENCODING_DISPLAY_LAYOUT => {
                    let layout = Layout::parse(&self.short_body()?)?;
                    self.size = layout.size;
                    self.sink.layout(layout)?;
                }
                messages::ENCODING_VENDOR_KEYSYMS | messages::ENCODING_KEYBOARD_SOURCE => {
                    let len = u16::from_be_bytes(self.array()?);
                    self.skip(len.into())?;
                }
                messages::ENCODING_MEDIA => {
                    let body = self.short_body()?;
                    self.sink.media(body);
                }
                messages::ENCODING_REKEY => {
                    anyhow::bail!("the Mac changed the key again, which was not asked for")
                }
                encoding => anyhow::bail!("the Mac sent encoding {encoding:#x}, not asked for"),
            }
        }
        if pixels > 0 {
            self.sink.updated(pixels, bytes);
        }
        Ok(())
    }

    /// The Mac's pointer shape. A record with length 0 only names a shape sent
    /// before, and an empty rectangle means no shape, so the arrow is shown.
    fn cursor(&mut self, rect: Rect) -> anyhow::Result<()> {
        let head: [u8; 8] = self.array()?;
        let id = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if rect.width == 0 || rect.height == 0 {
            self.skip(len as u64)?;
            self.sink.cursor(None);
            return Ok(());
        }
        if len == 0 {
            let shape = self.cursors.get(&id).cloned();
            self.sink.cursor(shape);
            return Ok(());
        }
        anyhow::ensure!(len <= MOST_CURSOR, "a pointer claims {len} bytes of data");
        let mut zlib = vec![0; len];
        self.reader.read_exact(&mut zlib)?;
        // A shape that does not decode is left out, and the session goes on.
        let Some(shape) = cursor::decode((rect.width, rect.height), (rect.x, rect.y), &zlib) else {
            return Ok(());
        };
        if self.cursors.len() >= MOST_CURSORS {
            self.cursors.clear();
        }
        self.cursors.insert(id, shape.clone());
        self.sink.cursor(Some(shape));
        Ok(())
    }

    /// Decode one rectangle and return its compressed size.
    fn picture(&mut self, rect: Rect, encoding: i32) -> anyhow::Result<usize> {
        // Before reading, so a bad rectangle cannot choose the buffer size.
        let (width, height) = self.size;
        anyhow::ensure!(
            usize::from(width) * usize::from(height) <= MAX_PIXELS,
            "a {width}x{height} desktop is larger than Farpane can show"
        );
        rect.check(self.size)?;
        let len = if encoding == messages::ENCODING_RAW {
            rect.byte_len()
        } else {
            u32::from_be_bytes(self.array()?) as usize
        };
        anyhow::ensure!(
            len <= rect.max_compressed_len(),
            "a rectangle claims {len} bytes of data"
        );
        self.compressed.resize(len, 0);
        self.reader.read_exact(&mut self.compressed)?;
        let started = Instant::now();
        let mut pitch = usize::from(rect.width) * 4;
        let pixels = match encoding {
            messages::ENCODING_ZLIB => self.zlib.inflate(&self.compressed, rect.byte_len())?,
            messages::ENCODING_ADAPTIVE => {
                let size = (width.into(), height.into());
                if self.adaptive.size() != size {
                    self.adaptive.resize(size.0, size.1);
                }
                if !self.adaptive.decode(rect, &self.compressed)? {
                    return Ok(len);
                }
                pitch = size.0 * 4;
                self.adaptive.pixels(rect)
            }
            _ => &self.compressed,
        };
        self.sink.picture(rect, pixels, pitch, started)?;
        Ok(len)
    }

    fn short_body(&mut self) -> anyhow::Result<Vec<u8>> {
        let mut body = vec![0; u16::from_be_bytes(self.array()?).into()];
        self.reader.read_exact(&mut body)?;
        Ok(body)
    }

    fn skip(&mut self, len: u64) -> anyhow::Result<()> {
        Ok(skip(&mut self.reader, len)?)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        read_array(&mut self.reader)
    }
}

/// Why reading ended.
pub fn reason(error: &anyhow::Error) -> String {
    match error.downcast_ref::<io::Error>() {
        // A record failure travels inside an io::Error and has its own words.
        Some(error) if error.get_ref().is_none_or(|inner| !inner.is::<Error>()) => describe(error),
        _ => error.to_string(),
    }
}
