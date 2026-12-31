//! Closing a session in the background, so that the window can go at once. The
//! threads that close are kept, so that the app waits for them at its end, and so
//! that a new connection to the same Mac waits for them too.

use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use crate::Session;

/// The closes that may still run, with the Mac each one is for.
static CLOSING: Mutex<Vec<(String, JoinHandle<()>)>> = Mutex::new(Vec::new());

/// Close `session` on a thread of its own. `done` gets what [`Session::close`]
/// said, from that thread.
pub fn close_in_background(session: Arc<Session>, done: impl FnOnce(bool) + Send + 'static) {
    let mac = session.mac().to_owned();
    let closer = thread::Builder::new()
        .name("closing".into())
        .spawn(move || done(session.close()))
        .expect("the system has room for a thread");
    register(&mut lock(), mac, closer);
}

/// Wait for the closes still running. The app calls this when it ends, so that
/// the Mac gets its keys released and, if it was to be, is locked first.
pub fn wait_for_closes() {
    // A session that closes can leave a thread that still tidies up.
    loop {
        let closers = std::mem::take(&mut *lock());
        if closers.is_empty() {
            return;
        }
        for (_, closer) in closers {
            let _ = closer.join();
        }
    }
}

/// Have the app wait for this thread at its end. Closing a session does not, as what
/// it says about the lock must not depend on this PC's disk.
pub(crate) fn wait_at_the_end(thread: JoinHandle<()>) {
    register(&mut lock(), String::new(), thread);
}

/// Whether a close for this Mac is still running.
pub(crate) fn closing(mac: &str) -> bool {
    lock()
        .iter()
        .any(|(name, closer)| name == mac && !closer.is_finished())
}

fn register(all: &mut Vec<(String, JoinHandle<()>)>, mac: String, closer: JoinHandle<()>) {
    all.retain(|(_, done)| !done.is_finished());
    all.push((mac, closer));
}

fn lock() -> MutexGuard<'static, Vec<(String, JoinHandle<()>)>> {
    CLOSING.lock().expect("no holder panics")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_close_still_running_counts_for_its_mac_until_it_ends() {
        let closer = thread::spawn(|| thread::sleep(std::time::Duration::from_millis(300)));
        let mut all = Vec::new();
        register(&mut all, "studio:5900".into(), closer);
        assert!(all.iter().any(|(mac, _)| mac == "studio:5900"));
        let started = std::time::Instant::now();
        while !all[0].1.is_finished() && started.elapsed().as_secs() < 10 {
            thread::yield_now();
        }
        all.retain(|(_, done)| !done.is_finished());
        assert!(all.is_empty());
    }
}
