//! A clipboard that neither numbers its copies nor tells of them, numbered by what
//! it holds. The same text copied again cannot be told apart, and is not sent again.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};

use farpane_session::MOST_TEXT;
use gpui::{App, AppContext as _};

use super::picture::{self, ForClipboard, Format};
use super::{Found, Reading, System};

#[derive(Clone, Hash)]
pub(in crate::desktop) enum Content {
    Text(String),
    /// A picture, on a clipboard that has no text.
    Picture(Format, Vec<u8>),
}

/// What is on a clipboard.
pub(in crate::desktop) struct Held {
    pub content: Content,
    /// Farpane put it there, from a Mac.
    pub ours: bool,
}

/// Reading and writing one clipboard.
pub(in crate::desktop) trait Board {
    fn read(&self, cx: &mut App) -> Option<Held>;
    /// Puts text there, as Farpane's own.
    fn write(&self, text: &str, cx: &mut App);
}

/// What is kept of it is a hash, so that no copy stays in memory for this.
pub(in crate::desktop) struct Counted<B> {
    board: B,
    number: u32,
    last: Option<u64>,
    /// What Farpane wrote last. It may show only some time after the write, and
    /// is no copy when it does.
    wrote: Option<u64>,
}

impl<B: Board> Counted<B> {
    pub(in crate::desktop) fn new(board: B) -> Self {
        Self {
            board,
            number: 0,
            last: None,
            wrote: None,
        }
    }

    fn holds(&self, cx: &mut App) -> Option<u64> {
        self.board
            .read(cx)
            .map(|held| mark(&held.content, held.ours))
    }

    /// The number, now that the clipboard holds what has this mark.
    fn number_of(&mut self, now: Option<u64>) -> u32 {
        if now != self.last {
            if now.is_none() || now != self.wrote {
                self.number += 1;
            }
            self.last = now;
        }
        self.number
    }
}

/// Only a picture takes a while, to make a PNG of it, and so comes later.
fn found(held: Option<Held>, pictures: bool, cx: &mut App) -> Reading {
    Reading::Now(match held {
        Some(held) if held.ours => Found::Ours,
        Some(Held {
            content: Content::Text(text),
            ..
        }) => match text.len() {
            0 => Found::Nothing,
            length if length > MOST_TEXT as usize => Found::TooLarge,
            _ => Found::Text(text),
        },
        Some(Held {
            content: Content::Picture(format, data),
            ..
        }) if pictures => {
            let png =
                async move { picture::png(format, data).map_or(Found::BadPicture, Found::Picture) };
            return Reading::Later(cx.background_spawn(png));
        }
        _ => Found::Nothing,
    })
}

fn mark(content: &Content, ours: bool) -> u64 {
    let mut hash = DefaultHasher::new();
    (content, ours).hash(&mut hash);
    hash.finish()
}

impl<B: Board> System for Counted<B> {
    fn sequence(&mut self, cx: &mut App) -> u32 {
        let now = self.holds(cx);
        self.number_of(now)
    }

    fn read(&mut self, pictures: bool, cx: &mut App) -> Reading {
        found(self.board.read(cx), pictures, cx)
    }

    fn look(&mut self, pictures: bool, cx: &mut App) -> (u32, Option<Reading>) {
        let held = self.board.read(cx);
        let now = held.as_ref().map(|held| mark(&held.content, held.ours));
        let number = self.number_of(now);
        (number, Some(found(held, pictures, cx)))
    }

    /// GPUI puts no picture on a Linux clipboard.
    fn write_picture(&mut self, _: &ForClipboard, _: Option<u32>, _: &mut App) -> Option<u32> {
        None
    }

    fn takes_pictures(&self) -> bool {
        false
    }

    fn write(&mut self, text: &str, expected: Option<u32>, cx: &mut App) -> Option<u32> {
        if expected != Some(self.sequence(cx)) {
            return None;
        }
        self.board.write(text, cx);
        self.wrote = Some(mark(&Content::Text(text.into()), true));
        // Not what was written: the desktop may take it later, or not at all.
        self.last = self.holds(cx);
        self.number += 1;
        Some(self.number)
    }

    fn sees_unfocused(&self) -> bool {
        false
    }
}

/// A clipboard of the test's own, which the windows of a test can share.
#[cfg(test)]
#[derive(Clone, Default)]
pub(in crate::desktop) struct Fake {
    held: std::rc::Rc<std::cell::RefCell<Option<(Content, bool)>>>,
    /// Writes show only later, or never, as on a desktop that takes its time.
    slow: std::rc::Rc<std::cell::Cell<bool>>,
    /// How often it was read.
    reads: std::rc::Rc<std::cell::Cell<usize>>,
}

#[cfg(test)]
impl Fake {
    /// The user copies this in another program.
    pub(in crate::desktop) fn copy(&self, text: &str) {
        *self.held.borrow_mut() = Some((Content::Text(text.into()), false));
    }

    pub(in crate::desktop) fn copy_picture(&self, png: Vec<u8>) {
        *self.held.borrow_mut() = Some((Content::Picture(Format::Png, png), false));
    }

    /// Whether it holds this as a copy by the user.
    pub(in crate::desktop) fn has_own(&self, text: &str) -> bool {
        matches!(&*self.held.borrow(), Some((Content::Text(held), false)) if held == text)
    }

    /// Whether it holds this as Farpane's own.
    pub(in crate::desktop) fn has_from_mac(&self, text: &str) -> bool {
        matches!(&*self.held.borrow(), Some((Content::Text(held), true)) if held == text)
    }
}

#[cfg(test)]
impl Board for Fake {
    fn read(&self, _: &mut App) -> Option<Held> {
        self.reads.set(self.reads.get() + 1);
        let held = self.held.borrow().clone();
        held.map(|(content, ours)| Held { content, ours })
    }

    fn write(&self, text: &str, _: &mut App) {
        if !self.slow.get() {
            *self.held.borrow_mut() = Some((Content::Text(text.into()), true));
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn read(window: &mut Counted<Fake>, cx: &mut App) -> Found {
        match window.read(false, cx) {
            Reading::Now(found) => found,
            Reading::Later(_) => unreachable!("it is read at once"),
        }
    }

    #[gpui::test]
    fn each_copy_has_a_number_of_its_own(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let board = Fake::default();
            let mut window = Counted::new(board.clone());
            let empty = window.sequence(cx);
            assert_eq!(read(&mut window, cx), Found::Nothing);
            board.copy("one");
            let one = window.sequence(cx);
            assert_ne!(one, empty);
            assert_eq!(window.sequence(cx), one, "nothing was copied since");
            assert!(read(&mut window, cx) == Found::Text("one".into()));
            board.copy("two");
            assert_ne!(window.sequence(cx), one);
            board.copy(&"a".repeat(MOST_TEXT as usize + 1));
            assert!(read(&mut window, cx) == Found::TooLarge);
        });
    }

    #[gpui::test]
    fn a_look_reads_the_clipboard_once_for_its_number_and_its_text(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let board = Fake::default();
            let mut window = Counted::new(board.clone());
            board.copy("one");
            let (number, read) = window.look(false, cx);
            assert_eq!(board.reads.get(), 1);
            assert!(matches!(read, Some(Reading::Now(Found::Text(text))) if text == "one"));
            assert_eq!(window.sequence(cx), number);
        });
    }

    #[gpui::test]
    fn the_macs_text_does_not_replace_a_copy_made_since(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let board = Fake::default();
            let mut window = Counted::new(board.clone());
            board.copy("before");
            let seen = window.sequence(cx);
            board.copy("after");
            assert_eq!(window.write("from the Mac", Some(seen), cx), None);
            assert_eq!(window.write("from the Mac", None, cx), None);
            assert!(!board.has_from_mac("from the Mac"));
            let now = window.sequence(cx);
            let written = window.write("from the Mac", Some(now), cx).unwrap();
            assert!(board.has_from_mac("from the Mac"));
            assert_eq!(window.sequence(cx), written);
            // A later answer to the same change goes through.
            assert!(window.write("again", Some(written), cx).is_some());
        });
    }

    #[gpui::test]
    fn what_one_window_wrote_is_no_copy_for_another(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let board = Fake::default();
            let mut first = Counted::new(board.clone());
            let mut second = Counted::new(board.clone());
            let seen = first.sequence(cx);
            first.write("from one Mac", Some(seen), cx).unwrap();
            assert!(read(&mut second, cx) == Found::Ours);
            // The same text, copied by the user, is theirs.
            board.copy("from one Mac");
            assert!(read(&mut second, cx) == Found::Text("from one Mac".into()));
        });
    }

    #[gpui::test]
    fn a_write_that_does_not_show_at_once_is_not_taken_for_a_copy(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let board = Fake::default();
            let mut window = Counted::new(board.clone());
            board.copy("seen already");
            let seen = window.sequence(cx);
            board.slow.set(true);
            let written = window.write("from the Mac", Some(seen), cx).unwrap();
            assert_eq!(window.sequence(cx), written, "what is still there is old");
            // It shows after all.
            board.slow.set(false);
            board.write("from the Mac", cx);
            assert_eq!(window.sequence(cx), written);
            board.copy("a new one");
            assert_ne!(window.sequence(cx), written);
        });
    }
}
