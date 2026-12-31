//! What a session does about the keyboard.

use std::sync::Arc;
use std::time::Duration;

use farpane_session::input::{Chord, Input, Modifiers, check_password, typable};
use gpui::{AnyElement, Context, Task, Window, prelude::*};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;
use zeroize::Zeroizing;

use super::notices::{Says, asks, line, track};
use super::{Desktop, held};
use crate::parts::{Press, button, switch_row};
use crate::running;
use crate::settings::keys::{Preset, SystemKeys};
use crate::theme::Palette;
use crate::vault::{self, Kept};
use crate::windows_keys::{Event, Hook, Key, Shared};
use crate::words::SYSTEM;

/// How many characters go in one input. Small, so that Cancel acts soon.
const CHUNK: usize = 4;
/// How long to wait before looking at the typing again.
const TICK: Duration = Duration::from_millis(15);
/// How many inputs may wait for the Mac before more are sent. A slow
/// connection then holds back the text instead of queueing all of it.
const QUEUED: usize = 8;

/// What is kept for it while the window is open.
#[derive(Default)]
pub(super) struct State {
    /// Ctrl stays Control for this window, for a terminal. Not kept after it.
    terminal: bool,
    /// Clipboard text with line breaks, until the user says whether to type it.
    asking: Option<Asked>,
    /// Text that is being typed, or was typed.
    typing: Option<Typing>,
    /// Windows' own keys are taken while the window is in front.
    system: Option<Hook>,
    system_shared: Arc<Shared>,
    system_events: Option<Task<()>>,
    /// Linux's own shortcuts, while the desktop leaves them to this window.
    #[cfg(target_os = "linux")]
    pub(super) grab: super::grab::State,
    /// The Windows key is down on the Mac, as this window did not see it.
    pub(super) windows_key: bool,
    /// Someone else shares their screen, which is no place for this password.
    pub(super) shared: bool,
    /// A password is saved for this Mac and user. Only that is kept here; the
    /// password itself is read when it is typed.
    saved: bool,
    /// Asks the keeper whether there is one.
    finding: Option<Task<()>>,
    /// Reads it, to type it.
    reading: Option<Task<()>>,
    /// The user is asked whether to type the saved password.
    asking_password: bool,
}

struct Asked {
    text: Zeroizing<String>,
    skipped: usize,
    breaks: usize,
}

struct Typing {
    /// What is typed. It is wiped when typing ends or stops.
    chars: Zeroizing<Vec<char>>,
    at: usize,
    skipped: usize,
    /// Typing goes on while this lives. Dropping it stops it.
    _task: Task<()>,
}

impl Desktop {
    /// Whether Ctrl with a letter is sent as it is, rather than as Command.
    pub(super) fn ctrl_through(&self) -> bool {
        self.keys.terminal || !self.mac.keys.preset.ctrl_edits()
    }

    /// What this window's keys are on the Mac, including the Windows key that
    /// Windows' own keys may have taken.
    pub(super) fn held_keys(&self, keys: gpui::Modifiers) -> Modifiers {
        #[cfg(target_os = "linux")]
        let keys = self.keys.grab.held(keys);
        let mut held = held(keys);
        held.windows |= self.keys.windows_key;
        held
    }

    /// Take Windows' own keys while the window is in front, as the setting
    /// says, and let them go again when it is not.
    pub(super) fn follow_system_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.mac.keys.system != SystemKeys::Local && window.is_window_active();
        if !wanted {
            self.keys.system_events = None;
            self.keys.system = None;
            self.keys.windows_key = false;
            return;
        }
        if self.keys.system.is_some() {
            return;
        }
        let Some(hwnd) = window_hwnd(window) else {
            return;
        };
        let (events, received) = async_channel::unbounded();
        match Hook::install(hwnd, Arc::clone(&self.keys.system_shared), events) {
            Ok(hook) => {
                self.keys.system = Some(hook);
                self.keys.system_events = Some(cx.spawn_in(window, async move |this, cx| {
                    while let Ok(event) = received.recv().await {
                        let shown = this.update_in(cx, |this, window, cx| {
                            this.system_key(event, window, cx);
                        });
                        if shown.is_err() {
                            return;
                        }
                    }
                }));
            }
            Err(error) => log::warn!("{SYSTEM}'s own keys stay with this PC: {error:#}"),
        }
    }

    /// Tell the hook what it needs to know, before a key comes.
    pub(super) fn share_system_facts(&mut self, window: &Window) {
        let ends = self.keys.system_shared.update(
            self.mac.keys.system,
            window.is_fullscreen(),
            self.focus.is_focused(window),
            self.takes_input(),
        );
        if ends {
            self.release_system_keys();
            self.clipboard_forget_paste();
            self.session.input(Input::ReleaseAll);
        }
    }

    /// The Mac has none of Windows' own keys down from now on. One that the user
    /// still holds counts again once it is pressed anew.
    pub(super) fn release_system_keys(&mut self) {
        self.keys.windows_key = false;
        self.keys.system_shared.release();
    }

    /// A key that the hook took is sent as the Mac's own.
    fn system_key(&mut self, event: Event, window: &Window, cx: &mut Context<Self>) {
        // It was on its way here when everything was let go.
        if !self.keys.system_shared.is_current(event) {
            return;
        }
        match (event.key, event.down) {
            (Key::Windows, down) => {
                self.keys.windows_key = down;
                let held = self.held_keys(window.modifiers());
                self.send(Input::Modifiers(held), cx);
            }
            (Key::AltTab, true) => self.send(Input::Chord(Chord::CommandTab), cx),
            (Key::AltTab, false) => {}
        }
        cx.notify();
    }

    /// Tell the session how Ctrl is sent. This is kept even while the session
    /// only watches, so it is right when control comes back.
    pub(super) fn send_ctrl_through(&self) {
        self.session.input(Input::CtrlThrough(self.ctrl_through()));
    }

    /// Type what the Mac can take from text that the keyboard made, and say
    /// what it could not.
    pub(super) fn type_typed_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let (typed, skipped) = typable(text);
        if !typed.is_empty() {
            self.send(Input::Text(typed), cx);
        }
        if skipped > 0 {
            self.silent = Some(unsent(skipped).into());
        }
    }

    /// Remember only whether a password is saved for this Mac, when a menu opens. Until the
    /// keeper has said so, it is as it was.
    pub(super) fn remember_saved_password(&mut self, cx: &mut Context<Self>) {
        let read = running::here(cx).update(cx, |running, cx| running.password(&self.mac, cx));
        self.keys.finding = Some(cx.spawn(async move |this, cx| {
            let Ok(kept) = read.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.keys.saved = matches!(kept, Ok(Kept::Password(_)));
                cx.notify();
            });
        }));
    }

    /// Type the saved password, once the user has said so. It is read now, and
    /// no Return is added. A password with a line break is not typed, as the
    /// break would press Return.
    pub(super) fn type_saved_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A button that is on its way out can still have the keyboard.
        if !std::mem::take(&mut self.keys.asking_password) {
            return;
        }
        let read = running::here(cx).update(cx, |running, cx| running.password(&self.mac, cx));
        // Dropped as typing is stopped, so a late answer types nothing.
        self.keys.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(kept) = read.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| this.type_password(kept, window, cx));
        }));
    }

    fn type_password(
        &mut self,
        kept: vault::Result<Kept>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keys.reading = None;
        let password = match kept {
            Ok(Kept::Password(password)) => password,
            _ => {
                self.silent = Some("The saved password is not there any more.".into());
                return cx.notify();
            }
        };
        // Typed whole or not at all: a part of a password is of no use.
        if let Err(why) = check_password(&password) {
            self.silent = Some(why.into());
            return cx.notify();
        }
        let (typed, skipped) = typable(&password);
        self.start_typing(Zeroizing::new(typed), skipped, window, cx);
    }

    /// Stop typing, and forget a question about it. Called when keys are let
    /// go, so it also stops on focus loss, on a click and on a change.
    pub(super) fn stop_typing(&mut self) {
        self.halt_typing();
        self.keys.reading = None;
        self.keys.asking = None;
        self.keys.asking_password = false;
    }

    /// Stop typing. If only a part was typed, say so.
    pub(super) fn halt_typing(&mut self) {
        if let Some(typing) = self.keys.typing.take()
            && typing.at > 0
        {
            self.silent =
                Some("Typing stopped before the end, so only part of the text was typed.".into());
        }
    }

    /// The clipboard's text is read only now, when the user picks it.
    pub(super) fn pick_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = Zeroizing::new(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default(),
        );
        let (typed, skipped) = typable(&text);
        let typed = Zeroizing::new(typed);
        if typed.is_empty() {
            self.silent = Some(format!("The {SYSTEM} clipboard has no text to type.").into());
            return cx.notify();
        }
        let breaks = typed.matches('\n').count();
        if breaks > 0 {
            self.keys.asking = Some(Asked {
                text: typed,
                skipped,
                breaks,
            });
            return cx.notify();
        }
        self.start_typing(typed, skipped, window, cx);
    }

    fn start_typing(
        &mut self,
        typed: Zeroizing<String>,
        skipped: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let more = this.update_in(cx, |this, window, cx| this.type_next(window, cx));
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
        });
        // The question that was answered had the keyboard.
        self.focus.focus(window, cx);
        // Room for all of it at once, as a vector that grows leaves copies behind.
        let mut chars = Zeroizing::new(Vec::with_capacity(typed.len()));
        chars.extend(typed.chars());
        self.keys.asking = None;
        self.keys.typing = Some(Typing {
            chars,
            at: 0,
            skipped,
            _task: task,
        });
        cx.notify();
    }

    /// Send the next few characters if the Mac has room for them. True while
    /// there is more to do.
    fn type_next(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        // A Mac that is silent may be showing something else, so typing stops
        // rather than waiting for it.
        let stops = !self.takes_input() || !window.is_window_active();
        if stops {
            self.stop_typing();
            cx.notify();
            return false;
        }
        let waits = self.keeps_input() || self.clipboard_paste_waits();
        if waits || self.session.queued_inputs() >= QUEUED {
            return true;
        }
        let Some(typing) = self.keys.typing.as_mut() else {
            return false;
        };
        let end = (typing.at + CHUNK).min(typing.chars.len());
        let chunk: String = typing.chars[typing.at..end].iter().collect();
        typing.at = end;
        let finished = end == typing.chars.len();
        let skipped = typing.skipped;
        if finished {
            self.keys.typing = None;
        }
        // Not as the user's own input, which would stop this.
        self.session.input(Input::Text(chunk));
        if finished && skipped > 0 {
            self.silent = Some(unsent(skipped).into());
        }
        cx.notify();
        !finished
    }

    /// The question about what to type, or how far that has got.
    pub(super) fn typing_says(&self) -> Option<Says> {
        if self.keys.asking_password {
            return Some(Says::AskPassword(self.mac.user.trim().to_owned().into()));
        }
        if let Some(asked) = &self.keys.asking {
            return Some(Says::AskPaste(asked.breaks));
        }
        let typing = self.keys.typing.as_ref()?;
        Some(Says::Typing(
            typing.at as f32 / typing.chars.len().max(1) as f32,
        ))
    }

    pub(super) fn typing_notice(
        &self,
        said: &Says,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // The keyboard goes back to the Mac, whichever way these are answered.
        let cancel = |id: &'static str, cx: &mut Context<Self>| {
            button(id, "Cancel", palette).on_click(cx.listener(|this, _, window, cx| {
                this.stop_typing();
                this.focus.focus(window, cx);
                cx.notify();
            }))
        };
        let kind = |id| button(id, "Type", palette).raised(palette);
        match said {
            Says::AskPassword(user) => asks(
                "Type the saved password?",
                format!(
                    "Only do this if you see the password field for {user}. Anywhere else, others \
                     could read it. You press Return yourself."
                ),
                vec![
                    kind("password-type").on_click(cx.listener(|this, _, window, cx| {
                        this.type_saved_password(window, cx);
                    })),
                    cancel("password-cancel", cx),
                ],
                palette,
            ),
            Says::AskPaste(breaks) => asks(
                "Type the clipboard?",
                match breaks {
                    1 => "The text has a line break. It presses Return on the Mac.".to_owned(),
                    n => format!("The text has {n} line breaks. Each presses Return on the Mac."),
                },
                vec![
                    kind("paste-type").on_click(cx.listener(|this, _, window, cx| {
                        if let Some(asked) = this.keys.asking.take() {
                            this.start_typing(asked.text, asked.skipped, window, cx);
                        }
                    })),
                    cancel("paste-cancel", cx),
                ],
                palette,
            ),
            Says::Typing(part) => vec![
                line("Typing on the Mac".into(), Some(*part), palette)
                    .child(cancel("typing-cancel", cx))
                    .into_any_element(),
                track("typed", Some(*part), palette).into_any_element(),
            ],
            _ => Vec::new(),
        }
    }

    /// The lines of the panel about the keys themselves.
    pub(super) fn keys_rows(&self, palette: &Palette, cx: &mut Context<Self>) -> [Press; 2] {
        let mac_like = self.mac.keys.preset == Preset::Mac;
        let preset = switch_row("keys-mac", Preset::NAME, "", mac_like, palette).on_click(
            Self::pressed(cx, |this, _, _| {
                this.mac.keys.preset = this.mac.keys.preset.other();
                this.send_ctrl_through();
            }),
        );
        let name = "Send Ctrl as Ctrl, for terminals";
        let terminal = switch_row("keys-terminal", name, "", self.keys.terminal, palette).on_click(
            Self::pressed(cx, |this, _, _| {
                this.keys.terminal = !this.keys.terminal;
                this.send_ctrl_through();
            }),
        );
        [preset, terminal]
    }

    /// Whether text can be typed for the user now, and whether the password can.
    pub(super) fn may_type(&self) -> [bool; 2] {
        let can = self.takes_input() && self.keys.typing.is_none();
        // A Mac does not say whether it is locked (seen on macOS 27.3), so the user
        // is always asked.
        [can, can && !self.keys.shared && self.keys.saved]
    }

    pub(super) fn ask_password(&mut self) {
        self.keys.asking_password = true;
    }
}

/// This window's handle, for what only Windows itself offers.
#[cfg(windows)]
pub(super) fn window_hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as _)),
        _ => None,
    }
}

/// Nothing else offers anything through one.
#[cfg(not(windows))]
pub(super) fn window_hwnd(_: &Window) -> Option<()> {
    None
}

/// What is said when some characters could not be typed.
fn unsent(skipped: usize) -> String {
    match skipped {
        1 => {
            "1 character could not be typed on the Mac, such as an emoji, and was left out.".into()
        }
        n => format!(
            "{n} characters could not be typed on the Mac, such as emoji, and were left out."
        ),
    }
}
