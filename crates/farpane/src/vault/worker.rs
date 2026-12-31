//! Where the keeper is called. A system can take a long time to answer, such as while it asks
//! the user to unlock a keyring, so it is never called on the thread of the windows.
//!
//! There is one thread for one vault. It makes the keeper itself, so a [`Keeper`] does not
//! have to move between threads, and it does one thing after the other in the order in which
//! it was asked. So two calls never run at once or out of order. Nothing waits for it to end:
//! a call that never comes back must not keep Farpane from ending.

use std::future::Future;
use std::pin::Pin;
#[cfg(test)]
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;

use super::{Error, Keeper, Result};

/// The answer of one call, to be awaited.
pub type Call<T> = Pin<Box<dyn Future<Output = Result<T>>>>;

type Job = Box<dyn FnOnce(&dyn Keeper) + Send>;

const GONE: &str = "Farpane could not ask for it.";

pub enum Worker {
    Thread(mpsc::Sender<Job>),
    /// The keeper of a test, which stays on the thread of the test. It is called at once,
    /// or once the test lets it, if it holds the calls.
    #[cfg(test)]
    Here(Rc<dyn Keeper>, held::Hold),
}

impl Worker {
    pub fn thread(make: impl FnOnce() -> Box<dyn Keeper> + Send + 'static) -> Self {
        let (jobs, todo) = mpsc::channel::<Job>();
        let started = thread::Builder::new()
            .name("farpane-passwords".into())
            .spawn(move || {
                let keeper = make();
                for job in todo {
                    job(&*keeper);
                }
            });
        if started.is_err() {
            // Every call says so from now on, as nothing takes its job.
            log::error!("the thread for passwords did not start");
        }
        Self::Thread(jobs)
    }

    /// Ask for one thing. It is queued now, whenever the answer is awaited.
    pub fn call<T: Send + 'static>(
        &self,
        job: impl FnOnce(&dyn Keeper) -> Result<T> + Send + 'static,
    ) -> Call<T> {
        match self {
            Self::Thread(jobs) => {
                let (done, answer) = async_channel::bounded(1);
                let _ = jobs.send(Box::new(move |keeper| {
                    let _ = done.try_send(job(keeper));
                }));
                Box::pin(async move {
                    let answer = answer.recv().await;
                    answer.unwrap_or_else(|_| Err(Error::Failed(GONE.into())))
                })
            }
            #[cfg(test)]
            Self::Here(keeper, hold) => hold.call(keeper.clone(), job),
        }
    }
}

/// For a test to say when each call is made, or that it never is.
#[cfg(test)]
pub mod held {
    use std::cell::Cell;
    use std::future;

    use super::*;

    #[derive(Clone)]
    pub struct Hold {
        holds: Rc<Cell<bool>>,
        waiting: Rc<Cell<usize>>,
        lets: (async_channel::Sender<()>, async_channel::Receiver<()>),
    }

    impl Default for Hold {
        fn default() -> Self {
            Self {
                holds: Rc::default(),
                waiting: Rc::default(),
                lets: async_channel::unbounded(),
            }
        }
    }

    impl Hold {
        /// From now on, no call is made until the test lets it.
        pub fn hold(&self) {
            self.holds.set(true);
        }

        /// Let the one that waits the longest be made.
        pub fn release(&self) {
            assert!(self.waiting.get() > 0, "no call waits");
            self.lets.0.try_send(()).unwrap();
        }

        /// How many calls wait for the test.
        pub fn waiting(&self) -> usize {
            self.waiting.get()
        }

        pub(super) fn call<T: 'static>(
            &self,
            keeper: Rc<dyn Keeper>,
            job: impl FnOnce(&dyn Keeper) -> Result<T> + 'static,
        ) -> Call<T> {
            if !self.holds.get() {
                return Box::pin(future::ready(job(&*keeper)));
            }
            let (lets, waiting) = (self.lets.1.clone(), self.waiting.clone());
            waiting.set(waiting.get() + 1);
            Box::pin(async move {
                let _ = lets.recv().await;
                waiting.set(waiting.get() - 1);
                job(&*keeper)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use zeroize::Zeroizing;

    use super::*;
    use crate::vault::Entry;

    /// Says in which order it was called, and waits for the test in a read.
    struct Slow {
        done: Arc<Mutex<Vec<String>>>,
        at_once: Arc<AtomicUsize>,
        go_on: mpsc::Receiver<()>,
    }

    impl Keeper for Slow {
        fn write(&self, entry: &Entry, _: &str, _: &[u8]) -> Result<()> {
            assert_eq!(self.at_once.fetch_add(1, Ordering::SeqCst), 0);
            self.done
                .lock()
                .unwrap()
                .push(format!("write {}", entry.id));
            self.at_once.fetch_sub(1, Ordering::SeqCst);
            Ok(())
        }

        fn read(&self, entry: &Entry) -> Result<Option<Zeroizing<Vec<u8>>>> {
            assert_eq!(self.at_once.fetch_add(1, Ordering::SeqCst), 0);
            let _ = self.go_on.recv();
            self.done.lock().unwrap().push(format!("read {}", entry.id));
            self.at_once.fetch_sub(1, Ordering::SeqCst);
            Ok(None)
        }

        fn delete(&self, entry: &Entry) -> Result<()> {
            self.done
                .lock()
                .unwrap()
                .push(format!("delete {}", entry.id));
            Ok(())
        }
    }

    fn slow() -> (Worker, Arc<Mutex<Vec<String>>>, mpsc::Sender<()>) {
        let done = Arc::new(Mutex::new(Vec::new()));
        let (go, go_on) = mpsc::channel();
        let keeper = Slow {
            done: done.clone(),
            at_once: Arc::default(),
            go_on,
        };
        (Worker::thread(move || Box::new(keeper)), done, go)
    }

    fn entry(id: &str) -> Entry {
        Entry {
            app: "test".into(),
            id: id.into(),
        }
    }

    #[test]
    fn calls_are_made_one_after_the_other_without_holding_the_caller() {
        let (worker, done, go) = slow();
        let (one, two, three) = (entry("a"), entry("b"), entry("c"));
        // All three are asked for while the first one is stuck, and none waits for it.
        let read = worker.call(move |keeper| keeper.read(&one).map(|found| found.is_none()));
        let write = worker.call(move |keeper| keeper.write(&two, "", b""));
        let delete = worker.call(move |keeper| keeper.delete(&three));
        thread::sleep(Duration::from_millis(50));
        assert!(done.lock().unwrap().is_empty());
        go.send(()).unwrap();
        assert_eq!(gpui::block_on(read), Ok(true));
        assert_eq!(gpui::block_on(write), Ok(()));
        assert_eq!(gpui::block_on(delete), Ok(()));
        assert_eq!(*done.lock().unwrap(), ["read a", "write b", "delete c"]);
    }

    /// Farpane ends while the system never answers.
    #[test]
    fn a_call_that_never_comes_back_does_not_hold_up_the_end() {
        let (worker, done, go) = slow();
        let one = entry("a");
        let read = worker.call(move |keeper| keeper.read(&one).map(drop));
        drop((read, worker));
        assert!(done.lock().unwrap().is_empty());
        drop(go);
    }
}
