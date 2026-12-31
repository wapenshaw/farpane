//! What the user types, clicks and copies while the Mac still ignores input, just after
//! signing in. It goes out in order once the Mac listens. The Mac would take a copy at
//! once, but each paste must get the copy that was made before it.

use std::time::Instant;

use super::clipboard::Copied;
use crate::input::Input;

#[derive(Debug, PartialEq)]
pub enum Kept {
    Input(Input),
    Copied(Copied),
}

impl Kept {
    fn is_setting(&self) -> bool {
        matches!(self, Self::Input(input) if input.is_setting())
    }
}

#[derive(Default)]
pub struct Early {
    /// From when the Mac listens. `None` once it does.
    until: Option<Instant>,
    kept: Vec<Kept>,
}

impl Early {
    pub fn new(until: Instant) -> Self {
        Self {
            until: (until > Instant::now()).then_some(until),
            kept: Vec::new(),
        }
    }

    pub fn until(&self) -> Option<Instant> {
        self.until
    }

    /// Whether the Mac does not listen yet, so that this has to be kept for later.
    pub fn waits(&self) -> bool {
        self.until.is_some()
    }

    pub fn keep(&mut self, kept: Kept) {
        // Only where the pointer ends up matters, and the last of several copies.
        match (&kept, self.kept.last_mut()) {
            (Kept::Input(Input::Move(..)), Some(last @ Kept::Input(Input::Move(..))))
            | (Kept::Copied(_), Some(last @ Kept::Copied(_))) => *last = kept,
            _ => self.kept.push(kept),
        }
    }

    /// The Mac listens now, to this first.
    pub fn listens(&mut self) -> Vec<Kept> {
        self.until = None;
        std::mem::take(&mut self.kept)
    }

    /// The desktop gets another size, so a click would go elsewhere, and so would what
    /// was typed after it. The window counts a copy as sent, so that one stays: without it
    /// the next paste would take what the Mac had before.
    pub fn resizes(&mut self) {
        let is = |kept: &Kept, which: fn(&Input) -> bool| matches!(kept, Kept::Input(input) if which(input));
        let clicks = |kept: &Kept| is(kept, |input| matches!(input, Input::Press { .. }));
        let placed = |kept: &Kept| {
            is(kept, |input| {
                matches!(
                    input,
                    Input::Move(..)
                        | Input::Wheel { .. }
                        | Input::Glide { .. }
                        | Input::Pinch { .. }
                )
            })
        };
        let clicked = self.kept.iter().any(clicks);
        self.kept.retain(|kept| match kept {
            Kept::Copied(_) => true,
            input => input.is_setting() || !clicked && !placed(input),
        });
    }

    /// Copies may not go any more. Nor does what came after the first of them, as a paste
    /// would take what the Mac had before.
    pub fn withdraw_copies(&mut self) {
        let copied = |kept: &Kept| matches!(kept, Kept::Copied(_));
        if let Some(first) = self.kept.iter().position(copied) {
            let after = self.kept.split_off(first);
            // A key that went down before it may come up in what is dropped.
            self.kept.push(Kept::Input(Input::ReleaseAll));
            self.kept.extend(after.into_iter().filter(Kept::is_setting));
        }
    }

    /// None of it is wanted any more. The settings among it still hold.
    pub fn forget(&mut self) {
        self.kept.retain(Kept::is_setting);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::Text;
    use crate::input::Button;

    fn text(text: &str) -> Kept {
        Kept::Input(Input::Text(text.into()))
    }

    fn copied(text: &str) -> Kept {
        Kept::Copied(Copied::Text(Text(text.into())))
    }

    fn moved(x: u16, y: u16) -> Kept {
        Kept::Input(Input::Move(x, y))
    }

    fn press() -> Kept {
        Kept::Input(Input::Press {
            button: Button::Left,
            click: 1,
            at: (5, 6),
        })
    }

    fn setting() -> Kept {
        Kept::Input(Input::CtrlThrough(true))
    }

    fn waiting<const N: usize>(all: [Kept; N]) -> Early {
        let mut early = Early::new(Instant::now() + Duration::from_secs(60));
        assert!(early.waits());
        all.into_iter().for_each(|kept| early.keep(kept));
        early
    }

    #[test]
    fn it_goes_out_in_order_and_later_input_does_not_wait() {
        let mut early = waiting([
            moved(1, 2),
            moved(5, 6),
            press(),
            copied("overtaken"),
            copied("one"),
            text("a"),
            copied("two"),
        ]);
        let all = [
            moved(5, 6),
            press(),
            copied("one"),
            text("a"),
            copied("two"),
        ];
        assert_eq!(early.listens(), all);
        assert!(!early.waits() && early.listens().is_empty());
        // Nothing waits for a Mac that listens at once.
        assert!(!Early::new(Instant::now()).waits());
    }

    #[test]
    fn another_size_leaves_copies_and_what_was_typed_without_a_click() {
        let mut early = waiting([moved(1, 2), copied("one"), text("a")]);
        early.resizes();
        assert_eq!(early.listens(), [copied("one"), text("a")]);
        let mut early = waiting([setting(), press(), copied("one"), text("a")]);
        early.resizes();
        assert_eq!(early.listens(), [setting(), copied("one")]);
    }

    #[test]
    fn a_copy_that_may_not_go_takes_what_follows_with_it() {
        let mut early = waiting([text("a"), copied("one"), text("b"), setting()]);
        early.withdraw_copies();
        let released = Kept::Input(Input::ReleaseAll);
        assert_eq!(early.listens(), [text("a"), released, setting()]);
        let mut early = waiting([text("a"), press()]);
        early.withdraw_copies();
        assert_eq!(early.listens(), [text("a"), press()]);
    }
}
