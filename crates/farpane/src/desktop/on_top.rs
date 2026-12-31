//! Keeps a Mac's window above the others, where the user wants that. Only Windows has it:
//! a Wayland program cannot ask for this at all, and GPUI offers no way on X11.
//!
//! What Farpane itself shows in another window must not end up behind such a Mac. So
//! while one of those is in use, the Macs' windows step down.

use gpui::{App, Window};

use super::Desktop;

/// Whether there is such a thing here, and so a button for it.
pub const THERE: bool = cfg!(windows);

/// Where a window goes among the others.
#[derive(Clone, Copy)]
enum Goes {
    /// Above all of them, also once others are used.
    OnTop,
    /// Back among the others, above all that are not kept on top.
    Among,
    /// Above the others that are not kept on top.
    Forward,
}

/// Keeps this window on top, or no longer.
pub fn keep(window: &Window, on: bool, cx: &App) {
    goes(window, if on { Goes::OnTop } else { Goes::Among }, cx);
}

/// A window of Farpane that is no Mac's was come to, or left.
pub fn make_way(window: &Window, cx: &mut App) {
    if !THERE {
        return;
    }
    let used = window.is_window_active();
    let macs: Vec<_> = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Desktop>())
        .collect();
    // A dialog of this program, such as for a file, leaves the window, and is not to be
    // covered either.
    let to_a_mac = cx
        .active_window()
        .is_some_and(|window| window.downcast::<Desktop>().is_some());
    if !used && !to_a_mac && is_ours_in_front() {
        return;
    }
    let mut stepped_down = false;
    for desktop in macs {
        let _ = desktop.update(cx, |this, window, cx| {
            if this.mac.on_top {
                keep(window, !used, cx);
                stepped_down |= used;
            }
        });
    }
    if stepped_down {
        goes(window, Goes::Forward, cx);
    }
}

#[cfg(windows)]
fn goes(window: &Window, to: Goes, cx: &App) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetWindowPos,
    };

    let Some(hwnd) = super::keys::window_hwnd(window) else {
        return;
    };
    let hwnd = hwnd.0 as isize;
    let after = match to {
        Goes::OnTop => HWND_TOPMOST,
        Goes::Among => HWND_NOTOPMOST,
        Goes::Forward => HWND_TOP,
    };
    let after = after.0 as isize;
    // Not now: Windows tells the window at once, and GPUI is still busy with it. These
    // run in the order they were asked for.
    cx.foreground_executor()
        .spawn(async move {
            let (hwnd, after) = (HWND(hwnd as _), HWND(after as _));
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            // SAFETY: Only numbers go in. A window that is gone by now is refused.
            if let Err(error) = unsafe { SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, flags) } {
                log::warn!("the window did not move: {error}");
            }
        })
        .detach();
}

/// Whether the window that is in use belongs to this program.
#[cfg(windows)]
fn is_ours_in_front() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    let mut process = 0;
    // SAFETY: The handle is only passed on, and `process` outlives the call. Without a
    // window in front, or with one that is gone by then, nothing is written.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    process == std::process::id()
}

#[cfg(not(windows))]
fn goes(_: &Window, _: Goes, _: &App) {}

#[cfg(not(windows))]
fn is_ours_in_front() -> bool {
    false
}
