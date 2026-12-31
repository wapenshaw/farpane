//! What a session does about the clipboard. Text from this PC goes to the Mac,
//! and text from the Mac comes here, only while the window has the focus and
//! the user allowed each way. Pictures go the same ways, if they are allowed too.
//! What that means is decided here. Only reading and writing this PC's clipboard
//! differs: Windows' side is in `clipboard/native.rs`, and Linux's in
//! `clipboard/linux_native.rs`, numbered by `clipboard/counted.rs`.
//!
//! A shortcut that pastes waits while what it is to paste is still being read, so
//! that it reaches the Mac first. What the user does meanwhile waits behind it. If the
//! copy cannot go, nothing is pasted, as the Mac would take what it had before.

#[cfg_attr(windows, allow(unsafe_code))]
#[cfg_attr(not(windows), path = "clipboard/linux_native.rs")]
mod native;

#[cfg(any(not(windows), test))]
pub(super) mod counted;
pub(super) mod picture;

use std::time::Duration;

use async_channel::{Receiver, Sender};
use farpane_session::input::Input;
use farpane_session::{Picture, Text};
use gpui::{App, AppContext as _, Context, Task, Window};

use super::Desktop;
use super::notices::{About, Told};
use crate::parts::{Press, switch_row};
use crate::settings::clipboard::Clipboard;
use crate::theme::Palette;
use native::Listener;
#[cfg(windows)]
use native::Native;

/// Where no copy is told of, the clipboard is read this long after the window gets
/// the focus. GPUI tells of the focus before it has taken in what Wayland holds now,
/// and a read at once finds the copy from before.
pub(super) const SETTLES: Duration = Duration::from_millis(100);
/// How long a paste on the Mac waits for this PC's text.
pub(super) const PASTE_WAITS: Duration = Duration::from_secs(1);

/// Said when a paste was dropped, as its text did not come.
pub(super) const LATE: &str = "Nothing was pasted, as the copy was not read in time. Try again.";
/// Said when a paste was dropped, as there was another copy before its own was read.
pub(super) const CHANGED: &str = "The earlier paste was cancelled because the clipboard changed.";
/// Said when a paste was dropped, as its copy cannot go. Pressing again is what many do when
/// nothing happens, so these say what comes then.
pub(super) const TOO_LARGE_TO_PASTE: &str = "Nothing was pasted, as the copied text is larger than \
    1 MiB. Pressing again pastes the Mac's older copy instead.";
pub(super) const BAD_PICTURE_TO_PASTE: &str = "Nothing was pasted, as the copied picture is too \
    large or cannot be read. Pressing again pastes the Mac's older copy instead.";
pub(super) const SECRET_TO_PASTE: &str = "Nothing was pasted, as the copy is marked as secret. \
    Type on the Mac can type it. Pressing again pastes the Mac's older copy instead.";

/// Said in the panel when text was left out for being too big.
pub(super) const TOO_LARGE: &str = "The text is larger than 1 MiB, so it was not used.";
/// Said there when the Mac marks a copy as secret, as password managers do.
pub(super) const SECRET: &str = "The Mac marked the last copy as secret, so it was thrown away.";
/// Said there when a copy on this PC has such a mark.
const SECRET_HERE: &str = "The last copy here is marked as secret, so it was not sent.";
/// Said there when a picture cannot be used.
pub(super) const BAD_PICTURE: &str =
    "The picture is too large or cannot be read, so it was not used.";
/// Said there where GPUI cannot put a picture on the clipboard.
const NO_PICTURES_HERE: &str =
    "A picture from the Mac cannot be put on this clipboard yet, so it was thrown away.";

/// This PC's clipboard, as far as the two systems differ.
pub(super) trait System {
    /// A number that is another once the clipboard holds another copy.
    fn sequence(&mut self, cx: &mut App) -> u32;
    /// Its text, or its picture if it has no text and `pictures` asks for one.
    fn read(&mut self, pictures: bool, cx: &mut App) -> Reading;
    /// The number, with what it holds where asking for the one reads the other, so that
    /// it is read once. That is not kept beyond what takes this answer.
    fn look(&mut self, _pictures: bool, cx: &mut App) -> (u32, Option<Reading>) {
        (self.sequence(cx), None)
    }
    /// Puts the Mac's `text` there, marked as Farpane's own. Unless `expected` is
    /// still the clipboard's number, nothing is written: it then holds a copy
    /// made since. Returns the number that the write made.
    fn write(&mut self, text: &str, expected: Option<u32>, cx: &mut App) -> Option<u32>;
    /// The same for a picture, where [`System::takes_pictures`].
    fn write_picture(
        &mut self,
        picture: &picture::ForClipboard,
        expected: Option<u32>,
        cx: &mut App,
    ) -> Option<u32>;
    /// Whether a picture can be put there at all.
    fn takes_pictures(&self) -> bool;
    /// Whether it can be looked at while another program has the focus. Where it
    /// cannot, it is also never read while nothing is shared.
    fn sees_unfocused(&self) -> bool;
}

/// What a read gives, at once or from the background.
pub(super) enum Reading {
    #[cfg_attr(all(windows, not(test)), allow(dead_code))]
    Now(Found),
    #[cfg_attr(not(windows), allow(dead_code))]
    Later(Task<Found>),
}

#[cfg(windows)]
impl System for Native {
    fn sequence(&mut self, _: &mut App) -> u32 {
        Native::sequence(self)
    }

    fn read(&mut self, pictures: bool, cx: &mut App) -> Reading {
        Reading::Later(cx.background_spawn(async move { Native.read(pictures) }))
    }

    fn write(&mut self, text: &str, expected: Option<u32>, _: &mut App) -> Option<u32> {
        Native::write(self, text, expected)
    }

    fn write_picture(
        &mut self,
        picture: &picture::ForClipboard,
        expected: Option<u32>,
        _: &mut App,
    ) -> Option<u32> {
        Native::write_picture(self, picture, expected)
    }

    fn takes_pictures(&self) -> bool {
        true
    }

    fn sees_unfocused(&self) -> bool {
        true
    }
}

/// The clipboard that a window uses. A test puts its own in its place.
pub(super) struct Here(pub(super) Box<dyn System>);

impl Default for Here {
    fn default() -> Self {
        #[cfg(windows)]
        return Self(Box::new(Native));
        #[cfg(not(windows))]
        return Self(Box::new(counted::Counted::new(native::Native)));
    }
}

/// What reading this PC's clipboard found. Only the tests can print it.
#[derive(PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(super) enum Found {
    Text(String),
    TooLarge,
    /// A picture, as a PNG, in a copy without text.
    Picture(Vec<u8>),
    /// One that is too large, or cannot be read.
    BadPicture,
    /// The program that has it asks others to leave it alone, as password managers do.
    #[cfg_attr(not(windows), allow(dead_code))]
    Secret,
    Nothing,
    /// Text that Farpane put there, from the Mac. It is not a copy by the user.
    Ours,
    /// Another program held the clipboard, or did not hand out its text.
    #[cfg_attr(not(windows), allow(dead_code))]
    Unread,
}

/// The last copy cannot go to the Mac.
struct Refused {
    /// What the user is told when they paste it.
    why: &'static str,
    /// They were told. When they press the keys once more, they want what the Mac has.
    told: bool,
}

/// A paste on the Mac that waits for this PC's text.
struct Paste {
    /// It, and what the user did since, in order.
    after: Vec<Input>,
    _deadline: Task<()>,
}

/// What is kept for it while the window is open.
#[derive(Default)]
pub(super) struct State {
    pub(super) system: Here,
    /// What the user allows in this session, and whether the window has the focus.
    to_mac: bool,
    from_mac: bool,
    pictures: bool,
    focused: bool,
    /// Gets the Mac's picture ready, and then writes it. Dropping it stops that.
    writing: Option<Task<()>>,
    /// The clipboard's sequence number when it was last looked at. A copy is
    /// read once, however often Windows says it changed.
    seen: Option<u32>,
    /// Counts the sessions, and what the user allowed. Text that was read before
    /// that changed does not go to the Mac.
    generation: u64,
    /// The clipboard's sequence number when the Mac's clipboard changed while
    /// this window had the focus, or after Farpane's last write. The Mac's text
    /// is written only if the clipboard has not changed since, so that a copy
    /// by the user is kept. Focus may be lost meanwhile, as the request was made.
    answer_to: Option<u32>,
    /// What was copied by now could not be seen, so the next that is seen counts
    /// as copied before. It stays here.
    unseen: bool,
    /// The only read that may release a waiting paste. Replacing it cancels that paste.
    reading: Option<Read>,
    /// Where no copy is told of, this waits to look after the window got the focus.
    settling: Option<Task<()>>,
    paste: Option<Paste>,
    /// A held shortcut must not paste a newer copy after its paste was cancelled.
    cancelled: bool,
    /// Until there is another copy, here or on the Mac.
    refused: Option<Refused>,
    /// The last copy was left out, until the next one.
    left_out: bool,
    /// Why one was left out last. It stays while the panel folds that line away.
    why: &'static str,
    listener: Option<Listener>,
    _hears: Option<gpui::Task<()>>,
}

impl State {
    pub(super) fn new(clipboard: &Clipboard) -> Self {
        Self {
            to_mac: clipboard.to_mac,
            from_mac: clipboard.from_mac,
            pictures: clipboard.pictures,
            ..Self::default()
        }
    }
}

/// A read of this PC's clipboard that has begun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Read {
    generation: u64,
    sequence: u32,
}

impl State {
    /// This PC's clipboard may have changed, and `sequence` is its number now. Gives
    /// what to read, if text may go to the Mac. It is read once for each copy, and
    /// one made without the focus is read when the window gets it. A copy made
    /// while the user only watches, or while no session listens, is never read,
    /// also not later.
    fn look(&mut self, sequence: u32, listens: bool) -> Option<Read> {
        // With the focus it can be seen again, and what it holds now is the old
        // copy, also while no session listens.
        let was_unseen = self.focused && std::mem::take(&mut self.unseen);
        if !listens {
            self.seen = Some(sequence);
            return None;
        }
        if !self.to_mac || !self.focused {
            return None;
        }
        if was_unseen {
            self.seen = Some(sequence);
        }
        if self.seen == Some(sequence) {
            return None;
        }
        self.seen = Some(sequence);
        self.refused = None;
        Some(Read {
            generation: self.generation,
            sequence,
        })
    }

    /// Whether the text of this read goes to the Mac. Not if the session, what the
    /// user allows or the clipboard has changed since.
    fn may_send(&self, read: Read, sequence: u32, listens: bool) -> bool {
        listens && self.to_mac && (read.generation, read.sequence) == (self.generation, sequence)
    }

    /// The session, or what the user may do on the Mac, is another now. Text that is
    /// on its way in either direction was for the last one, and what was copied
    /// until now, up to `sequence`, stays here.
    fn start_over(&mut self, sequence: u32) {
        self.generation += 1;
        self.expect_nothing();
        self.seen = Some(sequence);
        self.reading = None;
        self.refused = None;
    }

    /// Nothing that the Mac was asked for is written any more, also not a picture that is
    /// being made ready.
    fn expect_nothing(&mut self) {
        self.answer_to = None;
        self.writing = None;
    }
}

impl Desktop {
    /// Listen for copies, and tell the session what the user allows. Copies
    /// made before this window opened are never sent.
    pub(super) fn clipboard_open(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.clipboard.focused = window.is_window_active();
        self.clipboard_pass_over(cx);
        self.clipboard_tell();
        let Some(hwnd) = super::keys::window_hwnd(window) else {
            return;
        };
        let (changes, heard): (Sender<()>, Receiver<()>) = async_channel::bounded(1);
        self.clipboard.listener = Listener::new(hwnd, changes);
        if self.clipboard.listener.is_some() {
            self.clipboard._hears = Some(cx.spawn(async move |this, cx| {
                while heard.recv().await.is_ok() {
                    if this.update(cx, |this, cx| this.clipboard_look(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    /// A new session takes the place of the last. What was copied before it, such as
    /// while the connection was lost, was not meant for it and stays here.
    pub(super) fn clipboard_adopt(&mut self, cx: &mut Context<Self>) {
        self.clipboard_start_over(cx);
        self.clipboard_tell();
    }

    /// What the Mac takes has changed: with view only, a change of session that begins or
    /// fails, or a Mac that falls silent or talks again. What was copied until now
    /// stays here, and so does what is being read.
    pub(super) fn clipboard_start_over(&mut self, cx: &mut Context<Self>) {
        let sequence = self.clipboard_number(cx);
        self.clipboard.start_over(sequence);
        self.clipboard_unseen();
        // Its text does not go any more, and nor does it.
        if self.clipboard.paste.take().is_some() {
            self.session.input(Input::ReleaseAll);
        }
    }

    /// The number of what the clipboard holds now. Where it can only be read with
    /// the focus, it is not read at all while nothing is shared.
    fn clipboard_number(&mut self, cx: &mut Context<Self>) -> u32 {
        let state = &mut self.clipboard;
        if !state.system.0.sees_unfocused() && !(state.to_mac || state.from_mac) {
            return 0;
        }
        state.system.0.sequence(cx)
    }

    /// What was copied until now stays here.
    fn clipboard_pass_over(&mut self, cx: &mut Context<Self>) {
        self.clipboard.seen = Some(self.clipboard_number(cx));
        self.clipboard_unseen();
    }

    /// Without the focus, that may be something that cannot be seen yet.
    fn clipboard_unseen(&mut self) {
        let state = &mut self.clipboard;
        state.unseen = !state.focused && !state.system.0.sees_unfocused();
    }

    /// Tell the session what is allowed. Each new one starts with nothing, and what
    /// was asked for before is no longer expected.
    fn clipboard_tell(&mut self) {
        self.clipboard.expect_nothing();
        let state = &self.clipboard;
        self.session.share_clipboard(state.to_mac, state.from_mac);
        self.session.share_pictures(state.pictures);
        self.session.set_focused(state.focused);
    }

    /// The Mac's clipboard changed, and the session asks for its text. Only
    /// with the focus, as the session sends nothing otherwise.
    pub(super) fn clipboard_changed(&mut self, cx: &mut Context<Self>) {
        self.clipboard.answer_to = if self.clipboard.focused {
            Some(self.clipboard_number(cx))
        } else {
            None
        };
    }

    /// The window gained or lost the focus.
    pub(super) fn clipboard_focus(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.clipboard.focused = focused;
        self.session.set_focused(focused);
        if !focused {
            self.clipboard.settling = None;
            return;
        }
        if self.clipboard.system.0.sees_unfocused() {
            return self.clipboard_look(cx);
        }
        let settled = cx.background_executor().timer(SETTLES);
        self.clipboard.settling = Some(cx.spawn(async move |this, cx| {
            settled.await;
            let _ = this.update(cx, |this, cx| {
                this.clipboard.settling = None;
                this.clipboard_look(cx);
                this.clipboard_paste_goes(cx);
            });
        }));
    }

    /// A shortcut with V is about to be sent, and `pastes` says that it pastes on
    /// the Mac. A copy that was not looked at yet is looked at now, as the shortcut
    /// can come before the word of it. While its text is on the way, a paste waits. False
    /// if the shortcut must not be sent, as the copy cannot go. `repeats` is set while the
    /// user holds the keys.
    pub(super) fn clipboard_before_paste(
        &mut self,
        pastes: bool,
        repeats: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.clipboard.to_mac {
            return true;
        }
        // Before the look, which may drop the paste that still waits, and say so.
        let is_old = |told: &mut Told| told.about == About::Paste;
        if pastes && !repeats && self.silent.take_if(is_old).is_some() {
            cx.notify();
        }
        // Not before it has settled, as a look would find the copy from before.
        if self.clipboard.settling.is_none() {
            self.clipboard_look(cx);
        }
        if !pastes || self.clipboard.paste.is_some() || !self.takes_input() {
            return true;
        }
        if repeats && self.clipboard.cancelled {
            return false;
        }
        self.clipboard.cancelled = false;
        if self.clipboard.settling.is_none() && self.clipboard.reading.is_none() {
            // Pressed once more after the user was told, and not only still held.
            self.clipboard
                .refused
                .take_if(|refused| refused.told && !repeats);
            return !self.clipboard_refuses(cx);
        }
        let late = cx.background_executor().timer(PASTE_WAITS);
        self.clipboard.paste = Some(Paste {
            after: Vec::new(),
            _deadline: cx.spawn(async move |this, cx| {
                late.await;
                let _ = this.update(cx, |this, cx| this.clipboard_paste_fails(LATE, cx));
            }),
        });
        true
    }

    /// The user copies on the Mac, so the next paste is of that.
    pub(super) fn clipboard_copies_there(&mut self) {
        self.clipboard.refused = None;
    }

    /// Keeps `input` back if a paste waits, and gives it back otherwise.
    pub(super) fn clipboard_keeps_back(&mut self, input: Input) -> Option<Input> {
        match &mut self.clipboard.paste {
            Some(paste) => {
                paste.after.push(input);
                None
            }
            None => Some(input),
        }
    }

    pub(super) fn clipboard_paste_waits(&self) -> bool {
        self.clipboard.paste.is_some()
    }

    /// The Mac has let go of everything, so what waits is dropped, never sent later.
    pub(super) fn clipboard_forget_paste(&mut self) {
        self.clipboard.paste = None;
    }

    /// Send what waited, unless the text is still to come or cannot go.
    fn clipboard_paste_goes(&mut self, cx: &mut Context<Self>) {
        let coming = self.clipboard.settling.is_some() || self.clipboard.reading.is_some();
        if coming || self.clipboard.paste.is_none() || self.clipboard_refuses(cx) {
            return;
        }
        for input in self
            .clipboard
            .paste
            .take()
            .into_iter()
            .flat_map(|it| it.after)
        {
            self.session.input(input);
        }
    }

    /// Whether the copy that is to be pasted now cannot go. The user is told.
    fn clipboard_refuses(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(refused) = &mut self.clipboard.refused else {
            return false;
        };
        refused.told = true;
        let why = refused.why;
        self.clipboard_paste_fails(why, cx);
        true
    }

    /// Nothing is pasted. What came after it is dropped too, as it was meant to follow
    /// the text: a Return would send what is there without it.
    fn clipboard_paste_fails(&mut self, why: &'static str, cx: &mut Context<Self>) {
        self.let_go();
        self.silent = Some(Told::new(About::Paste, why));
        cx.notify();
    }

    /// A newer copy can be noticed by the listener, a shortcut, or the read itself.
    /// Drop the old shortcut and everything behind it before accepting the new copy.
    fn clipboard_changed_during_read(&mut self, sequence: u32, cx: &mut Context<Self>) {
        let old = self
            .clipboard
            .reading
            .take_if(|read| read.sequence != sequence);
        if old.is_some() && self.clipboard.paste.is_some() {
            self.clipboard.cancelled = true;
            self.clipboard_paste_fails(CHANGED, cx);
        }
    }

    /// This PC's clipboard may have changed. Read it, and send what it holds.
    pub(super) fn clipboard_look(&mut self, cx: &mut Context<Self>) {
        let listens = self.listens();
        if !self.clipboard.to_mac && !self.clipboard.system.0.sees_unfocused() {
            return;
        }
        // Text may go, or the number is free to ask for: `clipboard_number` has no more
        // to say here.
        let pictures = self.clipboard.pictures;
        let (sequence, read) = self.clipboard.system.0.look(pictures, cx);
        self.clipboard_changed_during_read(sequence, cx);
        let Some(asked) = self.clipboard.look(sequence, listens) else {
            return;
        };
        match read.unwrap_or_else(|| self.clipboard.system.0.read(pictures, cx)) {
            // At once, so that it goes before the shortcut that pastes it.
            Reading::Now(found) => self.clipboard_found(asked, sequence, found, cx),
            Reading::Later(read) => {
                self.clipboard.reading = Some(asked);
                let task = cx.spawn(async move |this, cx| {
                    let found = read.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.clipboard.reading != Some(asked) {
                            return;
                        }
                        let now = this.clipboard_number(cx);
                        if now != asked.sequence {
                            // The notification may not have arrived yet.
                            this.clipboard_changed_during_read(now, cx);
                            return this.clipboard_look(cx);
                        }
                        this.clipboard.reading = None;
                        this.clipboard_found(asked, now, found, cx);
                    });
                });
                task.detach();
            }
        }
    }

    fn clipboard_found(
        &mut self,
        asked: Read,
        sequence: u32,
        found: Found,
        cx: &mut Context<Self>,
    ) {
        if !self.clipboard.may_send(asked, sequence, self.listens()) {
            log::debug!("what was read from the clipboard is no longer wanted");
            return;
        }
        // The session sends nothing without the focus, so it is read again with it.
        if !self.clipboard.focused {
            self.clipboard.seen = None;
            return;
        }
        let refused = |why| Some(Refused { why, told: false });
        match found {
            Found::Text(text) => {
                self.clipboard.left_out = false;
                self.session.send_clipboard(text);
                cx.notify();
            }
            Found::TooLarge => {
                self.clipboard_leave_out(TOO_LARGE, cx);
                self.clipboard.refused = refused(TOO_LARGE_TO_PASTE);
            }
            Found::Picture(png) => {
                self.clipboard.left_out = false;
                self.session.send_picture(png);
                cx.notify();
            }
            Found::BadPicture => {
                self.clipboard_leave_out(BAD_PICTURE, cx);
                self.clipboard.refused = refused(BAD_PICTURE_TO_PASTE);
            }
            Found::Secret => {
                self.clipboard_leave_out(SECRET_HERE, cx);
                self.clipboard.refused = refused(SECRET_TO_PASTE);
            }
            Found::Unread => {
                // The next look tries again.
                self.clipboard.seen = None;
                self.clipboard.refused = refused(LATE);
            }
            Found::Nothing | Found::Ours => {}
        }
        self.clipboard_paste_goes(cx);
    }

    /// The Mac's text, which goes to this PC's clipboard, unless the clipboard
    /// changed since the Mac's change was seen. It is written here, not in the
    /// background: the check and the write then cannot be overtaken by another
    /// answer, and the clipboard is held for a few milliseconds at most.
    pub(super) fn clipboard_from_mac(&mut self, text: Text, cx: &mut Context<Self>) {
        self.clipboard.left_out = false;
        // A picture that is not ready yet is older than this.
        self.clipboard.writing = None;
        let expected = self.clipboard.answer_to;
        match self.clipboard.system.0.write(&text.0, expected, cx) {
            Some(now) => self.clipboard_wrote(now),
            None => log::debug!("the Mac's text did not go to the clipboard"),
        }
        cx.notify();
    }

    /// What Farpane wrote is what the next answer must find, so that a later
    /// answer to the same change still goes through. It is also no new copy,
    /// which a paste would wait for.
    fn clipboard_wrote(&mut self, now: u32) {
        self.clipboard.answer_to = Some(now);
        self.clipboard.seen = Some(now);
        self.clipboard.refused = None;
    }

    /// The Mac's picture, which goes where its text would. It is made ready in the
    /// background, and written here like text, unless the clipboard has changed
    /// by then.
    pub(super) fn clipboard_picture_from_mac(&mut self, picture: Picture, cx: &mut Context<Self>) {
        if !self.clipboard.pictures {
            return;
        }
        if !self.clipboard.system.0.takes_pictures() {
            return self.clipboard_leave_out(NO_PICTURES_HERE, cx);
        }
        let expected = self.clipboard.answer_to;
        let ready = cx.background_spawn(async move { picture::for_clipboard(picture) });
        self.clipboard.writing = Some(cx.spawn(async move |this, cx| {
            let ready = ready.await;
            let _ = this.update(cx, |this, cx| {
                let Some(ready) = ready else {
                    return this.clipboard_leave_out(BAD_PICTURE, cx);
                };
                this.clipboard.left_out = false;
                match this.clipboard.system.0.write_picture(&ready, expected, cx) {
                    Some(now) => this.clipboard_wrote(now),
                    None => log::debug!("the Mac's picture did not go to the clipboard"),
                }
                cx.notify();
            });
        }));
    }

    /// A copy was not used, and this PC's clipboard stays as it is.
    pub(super) fn clipboard_leave_out(&mut self, why: &'static str, cx: &mut Context<Self>) {
        self.clipboard.left_out = true;
        self.clipboard.why = why;
        cx.notify();
    }

    /// The ways that the user allows in this session.
    pub(super) fn clipboard_shared(&self) -> Clipboard {
        Clipboard::shares(self.clipboard.to_mac, self.clipboard.from_mac)
    }

    /// Whether pictures go those ways too, from now on in this session.
    pub(super) fn clipboard_share_pictures(&mut self, pictures: bool, cx: &mut Context<Self>) {
        self.clipboard.pictures = pictures;
        // What was copied before the user allowed it stays here.
        self.clipboard_start_over(cx);
        self.clipboard_tell();
        cx.notify();
    }

    /// The line of the panel that says so.
    pub(super) fn pictures_row(&self, palette: &Palette, cx: &mut Context<Self>) -> Press {
        let (possible, does) = self.clipboard_shared().pictures_row();
        let is_on = possible && self.clipboard.pictures;
        switch_row("pictures", Clipboard::PICTURES, does, is_on, palette)
            .possible(possible)
            .on_click(Self::pressed(cx, |this, _, cx| {
                this.clipboard_share_pictures(!this.clipboard.pictures, cx);
            }))
    }

    pub(super) fn clipboard_share(&mut self, now: &Clipboard, cx: &mut Context<Self>) {
        let changed = now.to_mac != self.clipboard.to_mac;
        self.clipboard.to_mac = now.to_mac;
        self.clipboard.from_mac = now.from_mac;
        if changed {
            // What was copied before the user allowed it stays here.
            self.clipboard_start_over(cx);
        }
        self.clipboard_tell();
        cx.notify();
    }

    /// Whether the last copy was left out, and why one was, for the panel to say.
    pub(super) fn clipboard_left_out(&self) -> (bool, &'static str) {
        (self.clipboard.left_out, self.clipboard.why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window with the focus, where text may go to the Mac.
    fn allowed(seen: u32) -> State {
        State {
            to_mac: true,
            focused: true,
            seen: Some(seen),
            ..State::default()
        }
    }

    #[test]
    fn a_copy_is_read_once_and_only_while_text_may_go() {
        let mut state = allowed(4);
        state.to_mac = false;
        assert_eq!(state.look(5, true), None, "not allowed");
        state.to_mac = true;
        assert!(state.look(5, true).is_some());
        assert_eq!(state.look(5, true), None, "once only");
        assert!(state.look(6, true).is_some());
    }

    #[test]
    fn a_copy_made_without_focus_is_read_when_the_focus_comes() {
        let mut state = allowed(3);
        state.focused = false;
        // Windows tells about it at once, while the other program has the focus.
        assert_eq!(state.look(4, true), None);
        state.focused = true;
        assert!(state.look(4, true).is_some());
        assert_eq!(state.look(4, true), None, "once only");
    }

    #[test]
    fn what_could_not_be_seen_stays_here_and_the_next_copy_goes() {
        let mut state = allowed(4);
        state.focused = false;
        state.start_over(4);
        state.unseen = true;
        state.focused = true;
        assert_eq!(state.look(5, true), None, "it may be from before");
        assert!(state.look(6, true).is_some());
    }

    /// A window gets the focus before its session listens.
    #[test]
    fn what_was_seen_while_nothing_listened_does_not_cost_the_next_copy() {
        let mut state = allowed(0);
        state.unseen = true;
        assert_eq!(state.look(4, false), None);
        assert!(state.look(5, true).is_some());
    }

    #[test]
    fn a_new_window_starts_with_what_is_on_the_clipboard_already_seen() {
        assert_eq!(allowed(9).look(9, true), None);
    }

    #[test]
    fn a_copy_made_in_view_only_stays_here_and_the_next_one_goes_once() {
        let mut state = allowed(4);
        assert_eq!(state.look(5, false), None, "it is not even read");
        // Control comes back.
        state.start_over(5);
        assert_eq!(state.look(5, true), None, "it was copied in view only");
        let read = state.look(6, true).expect("a new copy");
        assert!(state.may_send(read, 6, true));
        assert_eq!(state.look(6, true), None, "once only");
    }

    /// Windows may tell about the copy while there is no session, or not at all.
    #[test]
    fn a_copy_made_while_the_connection_was_lost_stays_here_and_the_next_one_goes_once() {
        for told in [true, false] {
            let mut state = allowed(4);
            state.focused = false;
            // It is lost, and the user copies something in another program.
            if told {
                assert_eq!(state.look(5, false), None);
            }
            // Another session takes over before the user comes back.
            state.start_over(5);
            state.focused = true;
            assert_eq!(state.look(5, true), None, "it was copied in between");
            let read = state.look(6, true).expect("a new copy");
            assert!(state.may_send(read, 6, true));
            assert_eq!(state.look(6, true), None, "once only");
        }
    }

    /// The Mac was silent for a while, or a change of session failed. Windows may tell
    /// about the copy only afterwards.
    #[test]
    fn a_copy_made_in_a_gap_of_the_same_session_stays_here() {
        let mut state = allowed(4);
        let read = state.look(5, true).expect("a new copy");
        // The gap begins while that is read, and ends after another copy.
        state.start_over(5);
        assert!(!state.may_send(read, 5, false));
        state.start_over(6);
        assert!(!state.may_send(read, 5, true), "it began before the gap");
        assert_eq!(state.look(6, true), None, "it was copied in the gap");
        let read = state.look(7, true).expect("a new copy");
        assert!(state.may_send(read, 7, true));
    }

    #[test]
    fn a_read_does_not_outlive_a_change_of_what_is_allowed() {
        // View only goes on, and off again, before the read is done.
        let mut state = allowed(4);
        let read = state.look(5, true).expect("a new copy");
        assert!(state.may_send(read, 5, true));
        state.start_over(5);
        assert!(!state.may_send(read, 5, false), "view only is on");
        state.start_over(5);
        assert!(!state.may_send(read, 5, true), "it was on in between");
    }

    #[test]
    fn a_read_that_is_overtaken_or_forbidden_is_not_sent() {
        let mut state = allowed(4);
        let read = state.look(5, true).expect("a new copy");
        assert!(!state.may_send(read, 6, true), "there is a later copy");
        assert!(!state.may_send(read, 5, false), "control is gone");
        state.answer_to = Some(5);
        // Another session takes over.
        state.start_over(5);
        assert_eq!(state.answer_to, None, "no answer to the last one counts");
        assert!(!state.may_send(read, 5, true));
        state.to_mac = false;
        let read = Read {
            generation: state.generation,
            sequence: 5,
        };
        assert!(!state.may_send(read, 5, true), "the user does not allow it");
    }
}
