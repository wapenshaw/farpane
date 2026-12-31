//! Windows keeps such a request per thread, and every session runs on the same thread, so
//! one request covers all of them.

use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

/// Asks for this PC to stay awake, or lets go.
pub fn request(awake: bool) {
    let flags = if awake {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: The call only sets a flag for this thread. It reads and writes no memory.
    let before = unsafe { SetThreadExecutionState(flags) };
    if before.0 == 0 {
        log::warn!("Windows did not take the request to keep this PC awake");
    }
}
