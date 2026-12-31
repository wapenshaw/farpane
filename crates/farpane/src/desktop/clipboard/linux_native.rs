//! This PC's clipboard on Linux, through GPUI. Nothing tells of a copy, so it is read when
//! the window gets the focus and before a shortcut that pastes, and `counted.rs` tells one
//! copy from the next. Text is read and written, and a picture is only read. GPUI does
//! not say how else a copy is marked, so one that a password manager marks as secret is
//! sent like any other. Windows leaves those out.

use async_channel::Sender as Changes;
use gpui::{App, ClipboardEntry, ClipboardItem, ImageFormat};

use super::counted::{Board, Content, Held};
use super::picture::Format;

/// Stands for Farpane's own writes, which no window sends on. It reaches the other
/// windows of this program, which is where it matters.
const MARK: &str = "farpane:from-mac";

pub struct Native;

impl Board for Native {
    fn read(&self, cx: &mut App) -> Option<Held> {
        let item = cx.read_from_clipboard()?;
        let ours = item.metadata().is_some_and(|mark| mark == MARK);
        // Text goes first. X11's side of GPUI gives a picture alone when there is
        // one, so there a copy with both counts as a picture.
        let content = match item.text() {
            Some(text) => Content::Text(text),
            None => item.into_entries().find_map(|entry| match entry {
                ClipboardEntry::Image(image) => {
                    let format = match image.format {
                        ImageFormat::Png => Format::Png,
                        ImageFormat::Jpeg => Format::Jpeg,
                        ImageFormat::Bmp => Format::Bmp,
                        ImageFormat::Tiff => Format::Tiff,
                        _ => return None,
                    };
                    Some(Content::Picture(format, image.bytes))
                }
                _ => None,
            })?,
        };
        Some(Held { content, ours })
    }

    fn write(&self, text: &str, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
            text.to_owned(),
            MARK.to_owned(),
        ));
    }
}

/// There is nothing to listen to.
pub enum Listener {}

impl Listener {
    pub fn new(_: (), _: Changes<()>) -> Option<Self> {
        None
    }
}
