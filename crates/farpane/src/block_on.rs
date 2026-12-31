//! Runs a future on the thread that asks, where nothing else runs it: a thread of Linux's
//! own adapters, or of a test. What wakes the future unparks the thread.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Polls `what` here until it is done. After each poll that did not finish it, `park`
/// waits and says whether to poll again. None if it says not to, and `what` is dropped.
pub fn block_on<T>(what: impl Future<Output = T>, mut park: impl FnMut() -> bool) -> Option<T> {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut what = pin!(what);
    loop {
        if let Poll::Ready(done) = what.as_mut().poll(&mut context) {
            return Some(done);
        }
        if !park() {
            return None;
        }
    }
}

/// Runs `what` here for at most `limit`. None after that, and `what` is dropped.
pub fn within<T>(limit: Duration, what: impl Future<Output = T>) -> Option<T> {
    let end = Instant::now() + limit;
    block_on(what, || {
        let left = end.checked_duration_since(Instant::now());
        left.map(thread::park_timeout).is_some()
    })
}
