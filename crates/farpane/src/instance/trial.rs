//! What the tests of both systems start a Farpane with, and wait for it with.

use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Receiver;

use super::{LOOK, Request, first_or, listen};

/// No step of a test takes nearly as long, also on a slow PC.
pub const LONG: Duration = Duration::from_secs(30);

/// As [`super::first`], without a message that waits for someone to close it. It ends
/// then, which fails the test.
pub fn start(folder: &Path, args: &[String]) -> Option<Receiver<Request>> {
    first_or(folder, args, LONG, listen, |_| {})
}

/// Does it on another thread. The receiver gets what comes out.
pub fn aside<T: Send + 'static>(does: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T> {
    let (sender, result) = mpsc::channel();
    thread::spawn(move || sender.send(does()));
    result
}

pub fn within<T>(result: &mpsc::Receiver<T>, stage: &str) -> T {
    let result = result.recv_timeout(LONG + LONG);
    result.unwrap_or_else(|error| panic!("{stage}: {error}"))
}

pub fn next(requests: &Receiver<Request>, stage: &str) -> Request {
    let began = Instant::now();
    loop {
        match requests.try_recv() {
            Ok(request) => return request,
            Err(error) => assert!(began.elapsed() < LONG, "{stage}: {error}"),
        }
        thread::sleep(LOOK);
    }
}
