//! Windows' own keys, such as the Windows key and Alt+Tab, for the Mac while
//! the window has them. A low-level keyboard hook does this on a thread of its
//! own. The hook is only there while the window is in front, and it is removed
//! when the window is not, and when it ends, even by a panic.
//!
//! Ctrl+Alt+Delete and Win+L belong to Windows. It handles them before any hook
//! can, so they never reach the Mac.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use anyhow::Context as _;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, MSG,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::settings::keys::SystemKeys;

const VK_TAB: u32 = 0x09;
/// Alt on either side, or without saying which.
const VK_ALT: [u32; 3] = [0x12, 0xa4, 0xa5];
const VK_LWIN: u32 = 0x5b;
const VK_RWIN: u32 = 0x5c;

/// The keys this window can take from Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// The Windows key, which opens Start.
    Windows,
    /// Alt+Tab, which the Mac has as Command+Tab.
    AltTab,
}

/// What decides whether a key is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    pub setting: SystemKeys,
    pub full_screen: bool,
    pub in_front: bool,
    /// Keys are going to the Mac, not to the bar or another control.
    pub mac_has_keys: bool,
    /// The Mac takes them now. Not in view only, without control, or while there is
    /// no session that could.
    pub takes_input: bool,
}

/// What the key is, if this window may take it. No shortcut of Farpane has one of these.
pub fn classify(vk: u32, alt: bool) -> Option<Key> {
    match vk {
        VK_LWIN | VK_RWIN => Some(Key::Windows),
        VK_TAB if alt => Some(Key::AltTab),
        _ => None,
    }
}

/// Whether the key is taken, as the setting says.
pub fn takes(facts: Facts) -> bool {
    if !facts.in_front || !facts.mac_has_keys || !facts.takes_input {
        return false;
    }
    facts.setting.takes(facts.full_screen)
}

/// A key the hook took, pressed or let go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub key: Key,
    pub down: bool,
    /// How often everything was let go on the Mac before the key was pressed.
    released: u32,
}

/// What the hook reads. Atomics, so that the hook never waits for the window.
#[derive(Default)]
pub struct Shared {
    setting: AtomicU8,
    full_screen: AtomicBool,
    mac_has_keys: AtomicBool,
    takes_input: AtomicBool,
    /// Counts how often everything was let go on the Mac.
    released: AtomicU32,
}

impl Shared {
    /// Everything was let go on the Mac, such as for another session. A key that is
    /// still held here must not go down there again.
    pub fn release(&self) {
        self.released.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether nothing was let go since the key was pressed. Its event can come later.
    pub fn is_current(&self, event: Event) -> bool {
        event.released == self.released.load(Ordering::Relaxed)
    }

    /// Set what the hook needs to know now. True if the keys went to the Mac until now
    /// and no longer do, so that what is held has to be let go there.
    #[must_use]
    pub fn update(
        &self,
        setting: SystemKeys,
        full_screen: bool,
        mac_has_keys: bool,
        takes_input: bool,
    ) -> bool {
        let took = takes(self.facts(true));
        self.setting.store(setting as u8, Ordering::Relaxed);
        self.full_screen.store(full_screen, Ordering::Relaxed);
        self.mac_has_keys.store(mac_has_keys, Ordering::Relaxed);
        self.takes_input.store(takes_input, Ordering::Relaxed);
        took && !takes(self.facts(true))
    }

    fn facts(&self, in_front: bool) -> Facts {
        Facts {
            setting: SystemKeys::from_code(self.setting.load(Ordering::Relaxed)),
            full_screen: self.full_screen.load(Ordering::Relaxed),
            in_front,
            mac_has_keys: self.mac_has_keys.load(Ordering::Relaxed),
            takes_input: self.takes_input.load(Ordering::Relaxed),
        }
    }
}

impl SystemKeys {
    fn from_code(code: u8) -> Self {
        match code {
            0 => Self::Local,
            2 => Self::Focused,
            _ => Self::FullScreen,
        }
    }
}

/// What the hook callback needs. It lives on the hook's thread only.
struct Context {
    window: HWND,
    shared: Arc<Shared>,
    events: async_channel::Sender<Event>,
    taken: Taken,
}

/// A key as it goes down, or repeats.
struct Press {
    vk: u32,
    alt: bool,
    /// Windows has this key down already.
    is_down: bool,
    /// This window may take keys now.
    takes: bool,
    /// How often everything was let go on the Mac.
    released: u32,
}

/// A key that was taken, until it goes up.
struct Held {
    vk: u32,
    key: Key,
    /// While it repeats, the Mac gets it again. Once it may not, it never does until
    /// the key is pressed anew: what holds the key now was not meant for the Mac, or
    /// for this session.
    repeats: bool,
    released: u32,
}

/// Keys taken on the way down, which their way up must take too. Windows sees both
/// or neither, whatever changes in between. A key that it only sees go down would
/// stay down for it.
#[derive(Default)]
struct Taken(Vec<Held>);

impl Taken {
    /// Whether this is taken, and what the Mac gets of it.
    fn press(&mut self, press: Press) -> (bool, Option<Event>) {
        let released = press.released;
        let of = |key| Event {
            key,
            down: true,
            released,
        };
        if let Some(held) = self.0.iter_mut().find(|held| held.vk == press.vk) {
            held.repeats &= press.takes
                && held.released == press.released
                && classify(press.vk, press.alt) == Some(held.key);
            return (true, held.repeats.then(|| of(held.key)));
        }
        let Some(key) = classify(press.vk, press.alt) else {
            return (false, None);
        };
        if !press.takes || press.is_down {
            return (false, None);
        }
        self.0.push(Held {
            vk: press.vk,
            key,
            repeats: true,
            released: press.released,
        });
        (true, Some(of(key)))
    }

    /// The same for a key that goes up.
    fn release(&mut self, vk: u32) -> Option<Event> {
        // Tab alone is not Alt+Tab, and does not become it again with another Alt.
        if VK_ALT.contains(&vk) {
            let tabs = self.0.iter_mut().filter(|held| held.key == Key::AltTab);
            tabs.for_each(|held| held.repeats = false);
        }
        let at = self.0.iter().position(|held| held.vk == vk)?;
        let held = self.0.swap_remove(at);
        Some(Event {
            key: held.key,
            down: false,
            released: held.released,
        })
    }
}

thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
}

/// The hook while it is installed. Dropping it removes the hook and waits for
/// its thread to finish, so it is gone before the window is.
pub struct Hook {
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

impl Hook {
    /// Install the hook for `window`. Keys it takes come on `events`.
    pub fn install(
        window: HWND,
        shared: Arc<Shared>,
        events: async_channel::Sender<Event>,
    ) -> anyhow::Result<Self> {
        let (ready, started) = mpsc::channel::<anyhow::Result<u32>>();
        // A handle is not sent between threads, but its number is.
        let window = window.0 as isize;
        let thread = thread::Builder::new()
            .name("system keys".into())
            .spawn(move || run(HWND(window as _), shared, events, ready))
            .context("the system keys thread")?;
        let thread_id = started
            .recv()
            .context("the system keys thread ended")?
            .context("the keyboard hook")?;
        Ok(Self {
            thread: Some(thread),
            thread_id,
        })
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: Posting a message to a thread takes no pointers.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The hook's thread: installs the hook, pumps messages until it is told to
/// stop, and removes the hook.
fn run(
    window: HWND,
    shared: Arc<Shared>,
    events: async_channel::Sender<Event>,
    ready: mpsc::Sender<anyhow::Result<u32>>,
) {
    CONTEXT.with(|context| {
        *context.borrow_mut() = Some(Context {
            window,
            shared,
            events,
            taken: Taken::default(),
        })
    });
    // SAFETY: The callback is an `extern "system"` function that never unwinds,
    // and the module is this one's own.
    let installed = unsafe {
        GetModuleHandleW(None)
            .map_err(anyhow::Error::from)
            .and_then(|module| {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(callback), Some(HINSTANCE(module.0)), 0)
                    .map_err(anyhow::Error::from)
            })
    };
    let hook = match installed {
        Ok(hook) => hook,
        Err(error) => {
            let _ = ready.send(Err(error));
            CONTEXT.with(|context| context.borrow_mut().take());
            return;
        }
    };
    let mut message = MSG::default();
    // SAFETY: `message` is a valid place for one. This gives the thread its queue,
    // without which the message that ends it would be lost.
    let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
    // SAFETY: Only the thread's own id is asked for.
    let _ = ready.send(Ok(unsafe {
        windows::Win32::System::Threading::GetCurrentThreadId()
    }));
    // SAFETY: `message` is a valid place for the message. Zero or less means
    // WM_QUIT, or an error that also ends the loop.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {}
    // SAFETY: `hook` is the handle that was installed above.
    let _ = unsafe { UnhookWindowsHookEx(hook) };
    CONTEXT.with(|context| context.borrow_mut().take());
}

/// The hook procedure. It never waits, and never unwinds into Windows.
unsafe extern "system" fn callback(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taken = std::panic::catch_unwind(|| decide(code, wparam, lparam)).unwrap_or(false);
    if taken {
        return LRESULT(1);
    }
    // SAFETY: Passing on the call the system made, with its own arguments.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Whether the key of this call is taken, and sent on if so.
fn decide(code: i32, wparam: WPARAM, lparam: LPARAM) -> bool {
    if code < 0 {
        return false;
    }
    let message = wparam.0 as u32;
    let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
    let up = matches!(message, WM_KEYUP | WM_SYSKEYUP);
    if !down && !up {
        return false;
    }
    // SAFETY: For a keyboard hook with a code of at least zero, the system
    // points `lparam` at a `KBDLLHOOKSTRUCT` for the length of this call.
    let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let vk = info.vkCode;
    CONTEXT.with(|context| {
        let Ok(mut context) = context.try_borrow_mut() else {
            return false;
        };
        let Some(context) = context.as_mut() else {
            return false;
        };
        if up {
            let event = context.taken.release(vk);
            if let Some(event) = event {
                let _ = context.events.try_send(event);
            }
            return event.is_some();
        }
        // SAFETY: Reads the foreground window, and waits for nothing.
        let in_front = unsafe { GetForegroundWindow() } == context.window;
        // SAFETY: Reads the state of one key, and waits for nothing.
        let is_down = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
        let (taken, event) = context.taken.press(Press {
            vk,
            alt: info.flags.contains(LLKHF_ALTDOWN),
            // Windows updates this only after the hook, so it is how the key was.
            is_down: is_down(vk as i32),
            takes: takes(context.shared.facts(in_front)),
            released: context.shared.released.load(Ordering::Relaxed),
        });
        if let Some(event) = event {
            let _ = context.events.try_send(event);
        }
        taken
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(setting: SystemKeys) -> Facts {
        Facts {
            setting,
            full_screen: false,
            in_front: true,
            mac_has_keys: true,
            takes_input: true,
        }
    }

    #[test]
    fn only_the_windows_key_and_alt_tab_are_taken() {
        assert_eq!(classify(VK_LWIN, false), Some(Key::Windows));
        assert_eq!(classify(VK_RWIN, true), Some(Key::Windows));
        assert_eq!(classify(VK_TAB, true), Some(Key::AltTab));
        assert_eq!(classify(VK_TAB, false), None);
        assert_eq!(classify(0x41, true), None);
    }

    #[test]
    fn local_never_takes_and_focused_always_does() {
        assert!(!takes(facts(SystemKeys::Local)));
        assert!(takes(facts(SystemKeys::Focused)));
        let windowed = facts(SystemKeys::FullScreen);
        assert!(!takes(windowed));
        assert!(takes(Facts {
            full_screen: true,
            ..windowed
        }));
    }

    #[test]
    fn nothing_is_taken_out_of_front_or_outside_mac_keys_or_without_control() {
        let full = Facts {
            full_screen: true,
            ..facts(SystemKeys::FullScreen)
        };
        assert!(takes(full));
        assert!(!takes(Facts {
            in_front: false,
            ..full
        }));
        assert!(!takes(Facts {
            mac_has_keys: false,
            ..full
        }));
        assert!(!takes(Facts {
            takes_input: false,
            ..full
        }));
    }

    fn event(key: Key, down: bool) -> Event {
        Event {
            key,
            down,
            released: 0,
        }
    }

    fn press(vk: u32, is_down: bool, takes: bool) -> Press {
        Press {
            vk,
            alt: vk == VK_TAB,
            is_down,
            takes,
            released: 0,
        }
    }

    #[test]
    fn a_key_held_across_a_change_is_not_pressed_again() {
        for (vk, key) in [(VK_LWIN, Key::Windows), (VK_TAB, Key::AltTab)] {
            let (down, up) = (event(key, true), event(key, false));
            // Another session is there, before or after the key repeated meanwhile.
            for repeats_between in [true, false] {
                let mut taken = Taken::default();
                assert_eq!(taken.press(press(vk, false, true)), (true, Some(down)));
                assert_eq!(taken.press(press(vk, false, true)), (true, Some(down)));
                if repeats_between {
                    assert_eq!(taken.press(press(vk, false, false)), (true, None));
                }
                for _ in 0..3 {
                    let again = Press {
                        released: 1,
                        ..press(vk, false, true)
                    };
                    assert_eq!(taken.press(again), (true, None));
                }
                assert_eq!(taken.release(vk), Some(up));
                assert_eq!(taken.press(press(vk, false, true)), (true, Some(down)));
            }
        }
    }

    #[test]
    fn a_tab_that_is_still_held_after_alt_is_no_alt_tab() {
        let mut taken = Taken::default();
        assert!(taken.press(press(VK_TAB, false, true)).1.is_some());
        let without_alt = Press {
            alt: false,
            ..press(VK_TAB, false, true)
        };
        assert_eq!(taken.press(without_alt), (true, None));
        // Alt goes down again, and Tab was held all the time.
        assert_eq!(taken.press(press(VK_TAB, false, true)), (true, None));
        assert!(taken.release(VK_TAB).is_some());
    }

    #[test]
    fn a_key_that_was_taken_stays_taken_until_it_goes_up() {
        for (vk, key) in [(VK_LWIN, Key::Windows), (VK_TAB, Key::AltTab)] {
            let (down, up) = (event(key, true), event(key, false));
            let mut taken = Taken::default();
            assert_eq!(taken.press(press(vk, false, true)), (true, Some(down)));
            // The session changes while the key is held, and the key repeats.
            assert_eq!(taken.press(press(vk, false, false)), (true, None));
            assert_eq!(taken.release(vk), Some(up));
            // The next time it is one for Windows, down and up.
            assert_eq!(taken.press(press(vk, false, false)), (false, None));
            assert_eq!(taken.release(vk), None);
        }
    }

    #[test]
    fn a_key_that_windows_has_down_stays_with_windows_until_it_goes_up() {
        let mut taken = Taken::default();
        assert_eq!(taken.press(press(VK_LWIN, false, false)), (false, None));
        // The session has opened, and the key repeats.
        assert_eq!(taken.press(press(VK_LWIN, true, true)), (false, None));
        assert_eq!(taken.release(VK_LWIN), None);
        assert!(taken.press(press(VK_LWIN, false, true)).0);
    }

    #[test]
    fn an_alt_that_goes_up_and_down_between_two_repeats_ends_alt_tab() {
        for alt in VK_ALT {
            let mut taken = Taken::default();
            assert!(taken.press(press(VK_TAB, false, true)).1.is_some());
            assert!(taken.press(press(VK_LWIN, false, true)).1.is_some());
            assert_eq!(taken.release(alt), None, "Alt itself is not taken");
            assert_eq!(taken.press(press(VK_TAB, false, true)), (true, None));
            let windows = taken.press(press(VK_LWIN, false, true));
            assert!(windows.1.is_some(), "that one has nothing to do with Alt");
            assert!(taken.release(VK_TAB).is_some());
            assert!(taken.press(press(VK_TAB, false, true)).1.is_some());
        }
    }

    #[test]
    fn a_key_that_was_on_its_way_when_all_was_let_go_does_not_count() {
        let shared = Shared::default();
        let mut taken = Taken::default();
        let (_, down) = taken.press(press(VK_LWIN, false, true));
        let down = down.expect("it is taken");
        assert!(shared.is_current(down));
        shared.release();
        assert!(!shared.is_current(down));
        assert!(!shared.is_current(taken.release(VK_LWIN).expect("it was taken")));
    }

    #[test]
    fn it_is_told_once_that_the_mac_gets_these_keys_no_longer() {
        let shared = Shared::default();
        let full = SystemKeys::FullScreen;
        assert!(!shared.update(full, true, true, true));
        // The keyboard goes to the bar, the window leaves full screen, or control ends.
        for (full_screen, mac_has_keys, takes_input) in [
            (true, false, true),
            (false, true, true),
            (true, true, false),
        ] {
            assert!(shared.update(full, full_screen, mac_has_keys, takes_input));
            assert!(!shared.update(full, full_screen, mac_has_keys, takes_input));
            assert!(!shared.update(full, true, true, true));
        }
    }

    /// It belongs to no window, so it takes no key.
    #[test]
    #[ignore = "puts a keyboard hook in place for a moment"]
    fn a_hook_can_go_as_soon_as_it_is_there() {
        for _ in 0..200 {
            let (events, _received) = async_channel::unbounded();
            drop(Hook::install(HWND::default(), Arc::default(), events).unwrap());
        }
    }

    #[test]
    fn the_setting_codes_come_back_as_they_went() {
        for setting in [
            SystemKeys::Local,
            SystemKeys::FullScreen,
            SystemKeys::Focused,
        ] {
            assert_eq!(SystemKeys::from_code(setting as u8), setting);
        }
    }
}
