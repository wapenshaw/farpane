//! When the Mac last sent anything, over TCP or over UDP. A Mac that sends
//! nothing for a while is taken as silent. It is not taken as gone: the
//! connection may come back.

use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::flow::Flow;

/// How long the Mac may send nothing before input stops. It sends a heartbeat
/// about every 2 seconds when idle.
pub const QUIET_AFTER: Duration = Duration::from_secs(8);
/// How often the Mac's silence is looked at.
const LOOK: Duration = Duration::from_millis(250);

/// The last time anything came from the Mac.
#[derive(Debug)]
pub struct Hearing(Mutex<Instant>);

impl Default for Hearing {
    fn default() -> Self {
        Self(Mutex::new(Instant::now()))
    }
}

impl Hearing {
    pub fn touch(&self) {
        *self.0.lock().expect("no holder panics") = Instant::now();
    }

    pub fn since(&self) -> Duration {
        self.0.lock().expect("no holder panics").elapsed()
    }
}

/// Whether the Mac counts as silent. Data still waiting to be decoded means it
/// is talking, however long ago the last piece came.
pub fn silent(since: Duration, waiting: bool) -> bool {
    !waiting && since >= QUIET_AFTER
}

/// Report each change of the Mac's silence to `tell`, until `tell` returns
/// false or the connection has ended.
pub fn watch(flow: &Flow, mut tell: impl FnMut(bool) -> bool) {
    let mut quiet = false;
    loop {
        thread::sleep(LOOK);
        if flow.ended() {
            return;
        }
        let now = silent(flow.hearing().since(), flow.waiting());
        if now != quiet {
            quiet = now;
            if !tell(quiet) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_long_silence_with_nothing_waiting_counts() {
        let quiet = QUIET_AFTER;
        assert!(!silent(quiet - Duration::from_millis(1), false));
        assert!(silent(quiet, false));
        // A heartbeat every 2 seconds is never silence.
        assert!(!silent(Duration::from_secs(2), false));
        // Data waiting to be decoded means the Mac is still sending.
        assert!(!silent(Duration::from_secs(60), true));
    }
}
