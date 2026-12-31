//! The clipboard, as the session allows it. Text goes either way, and pictures if
//! they are allowed too, only while the session controls the Mac, has the focus and
//! is not watching.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::time::{Duration, Instant};

use farpane_protocol::messages::Desktop;
use farpane_protocol::pasteboard::{self, Archive, Received};

use super::early::Kept;
use super::{Event, Owner, Text};

/// Until when the Mac must answer a request, before another may be sent.
const ANSWER_BY: Duration = Duration::from_secs(10);

/// What the owner of a session has to say about the clipboard.
pub enum Clip {
    /// The Mac's clipboard changed.
    Changed,
    /// Ask for it although it did not.
    Ask,
    /// The Mac answered the request with this id.
    Archive(u32, Archive),
    /// The PC may send text to the Mac, and receive it from the Mac.
    Share {
        to_mac: bool,
        from_mac: bool,
    },
    Focus(bool),
    /// Pictures may go the ways that text does.
    Pictures(bool),
    Send(Copied),
}

/// A copy from this PC's clipboard, for the Mac.
#[derive(Debug, PartialEq, Eq)]
pub enum Copied {
    Text(Text),
    Picture(Png),
}

/// A picture that is a PNG. Its Debug output has the length only.
#[derive(PartialEq, Eq)]
pub struct Png(pub Vec<u8>);

impl std::fmt::Debug for Png {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PNG of {} bytes", self.0.len())
    }
}

#[derive(Default)]
pub struct State {
    /// What the user allowed, and whether the window has the focus.
    to_mac: bool,
    from_mac: bool,
    focused: bool,
    pictures: bool,
    /// What the Mac accepts: asking, sending an archive, and its own updates.
    asks: bool,
    sends: bool,
    updates: bool,
    /// Whether the Mac was last told to send its updates.
    updates_on: bool,
    /// The request on its way, its id and when it was sent.
    pending: Option<(u32, Instant)>,
    /// The Mac's clipboard changed again while a request was on its way.
    stale: bool,
    last_id: u32,
    /// The text that last went to the Mac. Its echo is not sent back. Text that
    /// came from the Mac is kept off the way back by the desktop, which marks
    /// it on this PC's clipboard, so a copy of the same text by the user goes out.
    sent: Option<String>,
    /// The same for a picture, of which only a hash is kept.
    sent_picture: Option<u64>,
}

fn mark(picture: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    picture.hash(&mut hash);
    hash.finish()
}

impl State {
    pub fn new(desktop: &Desktop) -> Self {
        Self {
            asks: desktop.accepts(pasteboard::ASK),
            sends: desktop.accepts(pasteboard::ARCHIVE),
            updates: desktop.accepts(pasteboard::AUTO_UPDATE),
            ..Self::default()
        }
    }
}

impl Owner {
    /// Whether the Mac's clipboard may come to this PC now.
    fn may_receive(&self) -> bool {
        let clip = &self.clip;
        clip.focused && clip.from_mac && self.commands()
    }

    /// Whether this copy may go to the Mac now. Not while the Mac is silent, as it would
    /// wait for it like a key.
    fn may_send(&self, copied: &Copied) -> bool {
        let clip = &self.clip;
        let allowed = clip.to_mac && (clip.pictures || matches!(copied, Copied::Text(_)));
        clip.sends && allowed && clip.focused && !self.is_quiet() && self.commands()
    }

    pub(super) fn clip(&mut self, clip: Clip, on_event: &dyn Fn(Event)) -> anyhow::Result<()> {
        match clip {
            Clip::Changed => {
                on_event(Event::ClipboardChanged);
                self.ask_for_clipboard()?;
            }
            Clip::Ask => self.ask_for_clipboard()?,
            Clip::Archive(id, archive) => {
                self.received(id, archive, on_event);
                if self.clip.pending.is_none() && std::mem::take(&mut self.clip.stale) {
                    self.ask_for_clipboard()?;
                }
            }
            Clip::Share { to_mac, from_mac } => {
                self.clip.to_mac = to_mac;
                self.clip.from_mac = from_mac;
                if !to_mac {
                    self.early.withdraw_copies();
                }
                self.tell_updates()?;
            }
            Clip::Focus(focused) => {
                self.clip.focused = focused;
                self.tell_updates()?;
            }
            Clip::Pictures(pictures) => {
                // A text among them was copied before the change, so it stays here too.
                if std::mem::replace(&mut self.clip.pictures, pictures) && !pictures {
                    self.early.withdraw_copies();
                }
            }
            Clip::Send(copied) => {
                if !self.may_send(&copied) {
                    return Ok(());
                }
                if !self.early.waits() {
                    return self.send_copied(copied, on_event);
                }
                // Behind what the user did before it, and before the paste of it. It was
                // handed over with the focus, so it goes also if that is lost by then.
                self.early.keep(Kept::Copied(copied));
            }
        }
        Ok(())
    }

    /// Ask the Mac to turn its own updates on while text may come, and off
    /// otherwise. A change then comes as a status message, never as text.
    pub(super) fn tell_updates(&mut self) -> anyhow::Result<()> {
        let want = self.may_receive();
        if want != self.clip.updates_on && self.clip.updates {
            self.send(&pasteboard::auto_update(want))?;
            self.clip.updates_on = want;
        }
        Ok(())
    }

    /// The Mac's clipboard changed. Ask for it, unless it may not come now or
    /// an earlier request is still unanswered.
    fn ask_for_clipboard(&mut self) -> anyhow::Result<()> {
        if !self.may_receive() || !self.clip.asks {
            return Ok(());
        }
        if let Some((_, since)) = self.clip.pending
            && since.elapsed() < ANSWER_BY
        {
            self.clip.stale = true;
            return Ok(());
        }
        self.clip.last_id = self.clip.last_id.wrapping_add(1);
        let id = self.clip.last_id;
        self.clip.pending = Some((id, Instant::now()));
        self.send(&pasteboard::ask(id))
    }

    fn received(&mut self, id: u32, archive: Archive, on_event: &dyn Fn(Event)) {
        on_event(Event::Formats(archive.formats));
        // Only the answer to the request that is waiting, and only while it may come.
        if self.clip.pending.map(|(waiting, _)| waiting) != Some(id) {
            log::debug!("the Mac sent a clipboard nobody asked for");
            return;
        }
        self.clip.pending = None;
        // It was asked for with the focus. Whoever copies there and goes on in
        // another window here wants it all the same.
        if !self.clip.from_mac || !self.commands() {
            return;
        }
        match archive.received {
            Received::Text(text) => {
                let echo = self.clip.sent.as_deref() == Some(text.as_str());
                if !echo {
                    self.clip.sent = None;
                }
                self.clip.sent_picture = None;
                on_event(Event::Clipboard {
                    text: Text(text),
                    echo,
                });
            }
            // Not asked for, so thrown away.
            Received::Picture(_) | Received::PictureTooLarge if !self.clip.pictures => {}
            Received::Picture(picture) => {
                // What this PC sent needs no copying back.
                if self.clip.sent_picture != Some(mark(&picture.data)) {
                    self.clip.sent_picture = None;
                    self.clip.sent = None;
                    on_event(Event::ClipboardPicture(picture));
                }
            }
            Received::PictureTooLarge => on_event(Event::ClipboardPictureTooLarge),
            Received::TooLarge => on_event(Event::ClipboardTooLarge),
            Received::Secret => on_event(Event::ClipboardSecret),
            Received::Nothing => {}
        }
    }

    /// Whoever calls this knows that it may go.
    pub(super) fn send_copied(
        &mut self,
        copied: Copied,
        on_event: &dyn Fn(Event),
    ) -> anyhow::Result<()> {
        match copied {
            Copied::Text(Text(text)) => self.send_text(&text, on_event),
            Copied::Picture(Png(png)) => self.send_picture(&png, on_event),
        }
    }

    fn send_text(&mut self, text: &str, on_event: &dyn Fn(Event)) -> anyhow::Result<()> {
        // Windows ends its lines with two characters, and a Mac with one.
        let text = text.replace("\r\n", "\n");
        let Some(message) = pasteboard::send_text(&text) else {
            on_event(Event::ClipboardTooLarge);
            return Ok(());
        };
        self.clip.sent = Some(text);
        self.clip.sent_picture = None;
        self.send(&message)
    }

    fn send_picture(&mut self, png: &[u8], on_event: &dyn Fn(Event)) -> anyhow::Result<()> {
        let Some(message) = pasteboard::send_picture(png) else {
            on_event(Event::ClipboardPictureTooLarge);
            return Ok(());
        };
        self.clip.sent_picture = Some(mark(png));
        self.clip.sent = None;
        self.send(&message)
    }
}
