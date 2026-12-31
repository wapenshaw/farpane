//! Keeps this PC awake while a session is visible. The system is asked once for all
//! sessions: `awake/windows.rs` asks Windows, and `awake/screen_saver.rs` the Linux
//! desktop.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::Desktop;
use super::lifecycle::Phase;

#[cfg_attr(windows, path = "awake/windows.rs", allow(unsafe_code))]
#[cfg_attr(not(windows), path = "awake/screen_saver.rs")]
mod system;
use system::request;

/// How many sessions want the PC awake.
static WANTING: AtomicUsize = AtomicUsize::new(0);

/// What one session asks for. It lets go when it is dropped.
#[derive(Default)]
pub(super) struct Hold {
    wanted: bool,
}

impl Hold {
    /// Asks for the PC to stay awake, or lets go.
    pub fn set(&mut self, wanted: bool) {
        if wanted == self.wanted {
            return;
        }
        self.wanted = wanted;
        if let Some(awake) = change(&WANTING, wanted) {
            request(awake);
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// Counts a session in or out. Some(awake) when the system has to hear about it:
/// for the first one that wants the PC awake, and for the last one that lets go.
fn change(count: &AtomicUsize, wanted: bool) -> Option<bool> {
    if wanted {
        (count.fetch_add(1, Ordering::Relaxed) == 0).then_some(true)
    } else {
        (count.fetch_sub(1, Ordering::Relaxed) == 1).then_some(false)
    }
}

impl Desktop {
    /// Keeps the PC awake while this session is visible, has not ended and the
    /// user wants that.
    pub(super) fn hold_awake(&mut self, visible: bool) {
        let ended = matches!(self.life.phase(), Phase::Ended { .. });
        self.awake.set(visible && self.mac.awake.keep && !ended);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::change;

    #[test]
    fn the_system_hears_only_the_first_request_and_the_last_release() {
        let count = AtomicUsize::new(0);
        assert_eq!(change(&count, true), Some(true));
        assert_eq!(change(&count, true), None);
        assert_eq!(change(&count, false), None);
        assert_eq!(change(&count, false), Some(false));
    }
}
