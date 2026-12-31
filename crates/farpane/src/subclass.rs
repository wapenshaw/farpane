//! Sees the messages of one of this program's windows before or after GPUI does.
//!
//! Windows only gets a number to hand back with each message, so what that number
//! points to has to stay alive for as long as Windows may use it. The subclass
//! counts as an owner of it for that long, and each message holds it too, as a
//! message can end the window it came for.

use std::cell::Cell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::WM_NCDESTROY;

/// What takes a window's messages.
pub trait Watch: 'static {
    /// Any number, as long as no other subclass of the window has it.
    const ID: usize;

    /// A message has come. `pass_on` has the window handle it, and must be called.
    fn message(&self, msg: u32, lparam: LPARAM, pass_on: impl FnOnce() -> LRESULT) -> LRESULT;
}

/// Watches a window until this is dropped, or the window ends. All of it happens on
/// the window's thread, as neither `HWND` nor `Rc` can be sent to another.
pub struct Subclass<W: Watch> {
    hwnd: HWND,
    held: Rc<Held<W>>,
}

struct Held<W> {
    watch: W,
    /// Windows has it, and counts as an owner. Another window can get the handle of
    /// one that ended, so Windows is not asked about that.
    installed: Cell<bool>,
}

impl<W: Watch> Subclass<W> {
    pub fn new(hwnd: HWND, watch: W) -> Option<Self> {
        let held = Rc::new(Held {
            watch,
            installed: Cell::new(true),
        });
        let data = Rc::into_raw(Rc::clone(&held));
        // SAFETY: `data` is a count of its own. It is given back here if Windows did
        // not take it, and otherwise by `remove`.
        unsafe {
            if !SetWindowSubclass(hwnd, Some(proc::<W>), W::ID, data as usize).as_bool() {
                Rc::decrement_strong_count(data);
                return None;
            }
        }
        Some(Self { hwnd, held })
    }

    pub fn watch(&self) -> &W {
        &self.held.watch
    }
}

/// Has Windows let go of it, once. If it does not, that stays in memory for good
/// rather than being freed while Windows can still use it.
fn remove<W: Watch>(hwnd: HWND, held: &Rc<Held<W>>) {
    if !held.installed.replace(false) {
        return;
    }
    // SAFETY: The window has not ended, and this is its thread. Once the subclass is
    // gone, the count that `new` made for Windows is given back. `held` is another.
    unsafe {
        if RemoveWindowSubclass(hwnd, Some(proc::<W>), W::ID).as_bool() {
            Rc::decrement_strong_count(Rc::as_ptr(held));
        }
    }
}

impl<W: Watch> Drop for Subclass<W> {
    fn drop(&mut self) {
        remove(self.hwnd, &self.held);
    }
}

/// Runs for every message of the window.
unsafe extern "system" fn proc<W: Watch>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let data = data as *const Held<W>;
    // SAFETY: Windows calls this only while it has the subclass, and so its count.
    // This one is for the message, which may remove the subclass.
    let held = unsafe {
        Rc::increment_strong_count(data);
        Rc::from_raw(data)
    };
    // SAFETY: The window's own message goes on to its next procedure.
    let pass_on = || unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    let result = held.watch.message(msg, lparam, pass_on);
    // The last message of a window.
    if msg == WM_NCDESTROY {
        remove(hwnd, &held);
    }
    result
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_USER,
    };
    use windows::core::w;

    use super::*;

    const DROPS: u32 = WM_USER + 5;
    const ENDS: u32 = WM_USER + 6;

    #[derive(Default)]
    struct Seen {
        messages: Cell<u32>,
        /// Dropped, or the window ended, while a message is handled.
        itself: RefCell<Option<Subclass<Counts>>>,
        window: Cell<HWND>,
    }

    struct Counts(Rc<Seen>);

    impl Watch for Counts {
        const ID: usize = 7;

        fn message(&self, msg: u32, _: LPARAM, pass_on: impl FnOnce() -> LRESULT) -> LRESULT {
            let result = pass_on();
            match msg {
                DROPS => drop(self.0.itself.take()),
                // SAFETY: The window is this test's own.
                ENDS => unsafe { DestroyWindow(self.0.window.get()).unwrap() },
                _ => {}
            }
            // Still there, whatever was dropped above.
            self.0.messages.set(self.0.messages.get() + 1);
            result
        }
    }

    fn window() -> HWND {
        let style = (WINDOW_EX_STYLE::default(), WINDOW_STYLE::default());
        // SAFETY: A hidden window of a class that Windows has, on this thread.
        unsafe {
            let made = CreateWindowExW(
                style.0,
                w!("STATIC"),
                None,
                style.1,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            );
            made.unwrap()
        }
    }

    fn send(window: HWND, msg: u32) {
        // SAFETY: The window is this test's own, and the message holds nothing.
        unsafe { SendMessageW(window, msg, None, None) };
    }

    #[test]
    fn a_watch_lives_as_long_as_a_message_or_windows_may_use_it() {
        for (msg, ends) in [(WM_USER, false), (DROPS, false), (ENDS, true)] {
            let seen = Rc::new(Seen::default());
            let window = window();
            seen.window.set(window);
            let watch = Subclass::new(window, Counts(seen.clone())).unwrap();
            *seen.itself.borrow_mut() = Some(watch);
            send(window, msg);
            assert!(seen.messages.get() > 0, "{msg}");
            let counted = seen.messages.get();
            drop(seen.itself.take());
            if !ends {
                send(window, WM_USER);
                assert_eq!(seen.messages.get(), counted, "it is no longer watched");
                // SAFETY: The window is this test's own.
                unsafe { DestroyWindow(window).unwrap() };
            }
            assert_eq!(Rc::strong_count(&seen), 1, "nothing is left of it");
        }
    }
}
