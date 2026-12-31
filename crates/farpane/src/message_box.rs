//! The system's own message box, for what the user has to know while Farpane has no window
//! that could say it: before the first one opens, and when none can be opened. It needs
//! neither GPUI nor a graphics card. On Linux it is a notification of the desktop: see
//! `message_box/notification.rs`.

use std::thread;

use async_channel::Receiver;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    IDNO, IDOK, IDYES, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW,
};
#[cfg(windows)]
use windows::core::{HSTRING, w};

#[cfg(not(windows))]
mod notification;
#[cfg(not(windows))]
pub use notification::show;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// The user only has to read it.
    Nothing,
    /// It ends with a question, which only one of the two buttons answers. There is one
    /// such question, whether to try to save again, and Linux names its buttons after it.
    YesOrNo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Read,
    Yes,
    No,
}

/// Shows messages. The tests have one that nobody sees.
pub trait Messages {
    /// Show this, without waiting for the user. The answer follows, or the channel closes
    /// if it could not be shown.
    fn show(&self, text: String, asks: Asks) -> Receiver<Answer>;
}

pub struct Boxes;

impl Messages for Boxes {
    fn show(&self, text: String, asks: Asks) -> Receiver<Answer> {
        let (sender, answer) = async_channel::bounded(1);
        // On a thread of its own, as the windows of the Macs go on meanwhile.
        let shows = move || {
            if let Some(answer) = show(&text, asks) {
                let _ = sender.try_send(answer);
            }
        };
        // Without a thread the channel closes, as `shows` goes and has the sender.
        let _ = thread::Builder::new().spawn(shows);
        answer
    }
}

/// Show this until the user answers. None if Windows did not.
#[cfg(windows)]
pub fn show(text: &str, asks: Asks) -> Option<Answer> {
    // The text ends at the first zero, and names in it can be from anywhere.
    let text = HSTRING::from(text.replace('\0', " "));
    let buttons = match asks {
        Asks::Nothing => MB_OK,
        Asks::YesOrNo => MB_YESNO,
    };
    // Above a Mac's window that is kept on top.
    let style = buttons | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST;
    // SAFETY: Both texts outlive the call, and no window owns the message.
    let pressed = unsafe { MessageBoxW(None, &text, w!("Farpane"), style) };
    match pressed {
        IDOK => Some(Answer::Read),
        IDYES => Some(Answer::Yes),
        IDNO => Some(Answer::No),
        _ => None,
    }
}

/// One for the tests that can fail, and that keeps what it was to show.
#[cfg(test)]
pub mod fake {
    use std::cell::{Cell, RefCell};

    use async_channel::Sender;

    use super::*;

    #[derive(Default)]
    pub struct Said {
        /// All that was shown, in order.
        pub texts: RefCell<Vec<String>>,
        pub cannot_show: Cell<bool>,
        open: RefCell<Option<(Asks, Sender<Answer>)>>,
    }

    impl Said {
        /// What the one that is open asks, if there is one.
        pub fn is_open(&self) -> Option<Asks> {
            self.open.borrow().as_ref().map(|(asks, _)| *asks)
        }

        /// The user presses this button of the one that is open.
        pub fn answer(&self, answer: Answer) {
            let (asks, sender) = self.open.take().expect("a message is open");
            assert_eq!(asks == Asks::Nothing, answer == Answer::Read);
            sender.try_send(answer).unwrap();
        }
    }

    impl Messages for Said {
        fn show(&self, text: String, asks: Asks) -> Receiver<Answer> {
            let (sender, answer) = async_channel::bounded(1);
            if !self.cannot_show.get() {
                self.texts.borrow_mut().push(text);
                let earlier = self.open.replace(Some((asks, sender)));
                assert!(earlier.is_none(), "two messages at once");
            }
            answer
        }
    }
}
