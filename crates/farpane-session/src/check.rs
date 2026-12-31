//! Checks how far the way to a Mac is open, without signing in: the name, the
//! connection, and whether Screen Sharing greets there. Nothing is ever sent. A
//! greeting shows neither which Mac it is nor that it offers SRP.

use std::io::{self, ErrorKind, Read};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use farpane_protocol::messages;

use crate::address::{self, Address};
use crate::{closing, ending, session};

/// For the whole check, and for its parts.
const IN_ALL: Duration = Duration::from_secs(15);
const LOOKUP: Duration = Duration::from_secs(5);
/// For each address the name stands for.
const PATIENCE: Duration = Duration::from_secs(5);
const GREETING: Duration = Duration::from_secs(2);
/// Lookups that may run at once. The system's cannot be stopped, so one that is too
/// late keeps its place until it ends.
const LOOKUPS: usize = 4;
/// How often to look whether the check was dropped or its time is up.
const LOOK: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Name {
    /// The address is in numbers already.
    Skipped,
    /// The name stands for this many addresses.
    Found {
        count: usize,
    },
    /// The system says that it knows no address for it.
    Unknown,
    TimedOut,
    /// The lookup did not work, which says nothing about the name.
    Failed,
}

/// How the connection went. If no address let this PC connect, it says the most
/// telling of their failures, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tcp {
    Connected,
    /// Something there said no.
    Refused,
    TimedOut,
    Unreachable,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Greeting {
    /// The greeting of macOS' Screen Sharing.
    ScreenSharing,
    /// A VNC greeting of another version.
    OtherVnc,
    /// Something else speaks there.
    NotVnc,
    /// No whole greeting came in time.
    Silent,
    /// The connection ended before the greeting did.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<T> {
    /// Not known yet.
    Pending,
    /// An earlier stage failed, or the time was up.
    NotTested,
    Done {
        outcome: T,
        took: Duration,
    },
}

impl<T: Copy> Step<T> {
    pub fn outcome(&self) -> Option<T> {
        match self {
            Self::Done { outcome, .. } => Some(*outcome),
            Self::Pending | Self::NotTested => None,
        }
    }
}

/// All that is known so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub name: Step<Name>,
    pub tcp: Step<Tcp>,
    pub greeting: Step<Greeting>,
}

impl Report {
    /// Before anything is known.
    pub const EMPTY: Self = Self {
        name: Step::Pending,
        tcp: Step::Pending,
        greeting: Step::Pending,
    };

    /// Nothing more is coming, and the check's connection is closed.
    pub fn done(&self) -> bool {
        self.greeting != Step::Pending
    }
}

/// A check that runs on a thread of its own. Dropping it cancels it, and nothing is
/// reported after that.
pub struct Check {
    cancelled: Arc<AtomicBool>,
    /// Held while a report is made.
    gate: Arc<Mutex<()>>,
    thread: ThreadId,
}

impl Check {
    /// `on_report` runs on the check's thread, each time a stage is known.
    pub fn start(address: Address, on_report: impl Fn(Report) + Send + 'static) -> Self {
        Self::start_on(Net::system(), address, on_report)
    }

    fn start_on(net: Net, address: Address, on_report: impl Fn(Report) + Send + 'static) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Mutex::new(()));
        let run = Run {
            net,
            cancelled: Arc::clone(&cancelled),
            gate: Arc::clone(&gate),
            on_report: Box::new(on_report),
        };
        let thread = thread::Builder::new()
            .name("check".into())
            .spawn(move || run.run(&address))
            .expect("the system has room for a thread");
        Self {
            cancelled,
            gate,
            thread: thread.thread().id(),
        }
    }
}

impl Drop for Check {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        // Waits for a report that is being made, unless that is what drops it.
        if thread::current().id() != self.thread {
            drop(lock(&self.gate));
        }
    }
}

type LookUp = dyn Fn(&Address) -> io::Result<Vec<SocketAddr>> + Send + Sync;
/// Opens a connection whose reads do not wait. It can only be read, so that nothing
/// is sent by mistake.
type Open = dyn Fn(&SocketAddr, Duration) -> io::Result<Box<dyn Read>> + Send;

/// What a check needs of the system.
struct Net {
    look_up: Arc<LookUp>,
    open: Box<Open>,
    now: Box<dyn Fn() -> Instant + Send>,
    /// The lookups that are running.
    lookups: Arc<AtomicUsize>,
}

impl Net {
    fn system() -> Self {
        static RUNNING: std::sync::LazyLock<Arc<AtomicUsize>> =
            std::sync::LazyLock::new(Arc::default);
        Self {
            look_up: Arc::new(Address::resolve),
            open: Box::new(|address, patience| {
                let stream = address::open(address, patience)?;
                // A read that timed out can leave a socket of Windows unusable.
                stream.set_nonblocking(true)?;
                Ok(Box::new(stream))
            }),
            now: Box::new(Instant::now),
            lookups: Arc::clone(&RUNNING),
        }
    }
}

/// A place among the running lookups.
struct Place(Arc<AtomicUsize>);

impl Place {
    fn take(running: &Arc<AtomicUsize>) -> Option<Self> {
        let more = |count: usize| (count < LOOKUPS).then_some(count + 1);
        running
            .try_update(Ordering::AcqRel, Ordering::Acquire, more)
            .ok()
            .map(|_| Self(Arc::clone(running)))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The Macs that a check has a connection to, or may be opening one to.
static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether a check's connection to this Mac may be open. A new connection waits for
/// it, as one that opens just as the last one closes is cut off.
pub(crate) fn holds(mac: &str) -> bool {
    lock(&HELD).iter().any(|held| held == mac)
}

/// The only check's claim on this Mac.
struct Hold(String);

impl Drop for Hold {
    fn drop(&mut self) {
        lock(&HELD).retain(|held| *held != self.0);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Run {
    net: Net,
    cancelled: Arc<AtomicBool>,
    gate: Arc<Mutex<()>>,
    on_report: Box<dyn Fn(Report) + Send>,
}

impl Run {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn now(&self) -> Instant {
        (self.net.now)()
    }

    fn tell(&self, report: &Report) {
        let _gate = lock(&self.gate);
        if !self.cancelled() {
            (self.on_report)(*report);
        }
    }

    /// Stops early, without a word, only once it was dropped.
    fn run(&self, address: &Address) {
        let began = self.now();
        let end = began + IN_ALL;
        let mut report = Report::EMPTY;
        let Some((name, found)) = self.look_up(address, end) else {
            return;
        };
        report.name = self.done("name", name, began);
        let Some(found) = found else {
            (report.tcp, report.greeting) = (Step::NotTested, Step::NotTested);
            return self.tell(&report);
        };
        self.tell(&report);

        let mac = address.to_string();
        let Some(hold) = self.hold(&mac, end) else {
            if !self.cancelled() {
                (report.tcp, report.greeting) = (Step::NotTested, Step::NotTested);
                self.tell(&report);
            }
            return;
        };
        let began = self.now();
        let (tcp, stream) = self.connect(&found, end);
        if self.cancelled() {
            // It was open, if only now.
            if stream.is_some() {
                drop(stream);
                session::left(&mac);
            }
            return;
        }
        report.tcp = self.done("connection", tcp, began);
        let Some(mut stream) = stream else {
            report.greeting = Step::NotTested;
            drop(hold);
            return self.tell(&report);
        };
        self.tell(&report);

        let began = self.now();
        let greeting = self.greeting(&mut *stream, end.min(began + GREETING));
        // Closed, and noted, before anyone hears that the check is done.
        drop(stream);
        session::left(&mac);
        drop(hold);
        if let Some(greeting) = greeting {
            report.greeting = self.done("greeting", greeting, began);
            self.tell(&report);
        }
    }

    fn done<T: std::fmt::Debug>(&self, stage: &str, outcome: T, began: Instant) -> Step<T> {
        let took = self.now().saturating_duration_since(began);
        log::info!("check: {stage} {outcome:?} after {} ms", took.as_millis());
        Step::Done { outcome, took }
    }

    /// The addresses, if there are any to try.
    fn look_up(&self, address: &Address, end: Instant) -> Option<(Name, Option<Vec<SocketAddr>>)> {
        if address.is_number() {
            // Nothing is looked up, so this is done at once.
            let found = (self.net.look_up)(address).unwrap_or_default();
            return Some((Name::Skipped, Some(found)));
        }
        let end = end.min(self.now() + LOOKUP);
        let place = loop {
            if let Some(place) = Place::take(&self.net.lookups) {
                break place;
            }
            if self.cancelled() {
                return None;
            }
            if self.now() >= end {
                return Some((Name::TimedOut, None));
            }
            thread::sleep(LOOK);
        };
        let (found, answer) = mpsc::channel();
        let (look_up, address) = (Arc::clone(&self.net.look_up), address.clone());
        thread::spawn(move || {
            let result = look_up(&address);
            drop(place);
            // Nobody listens any more if it came too late.
            let _ = found.send(result);
        });
        loop {
            if self.cancelled() {
                return None;
            }
            match answer.recv_timeout(LOOK) {
                Ok(Ok(found)) if found.is_empty() => return Some((Name::Unknown, None)),
                Ok(Ok(found)) => {
                    let count = found.len();
                    return Some((Name::Found { count }, Some(found)));
                }
                Ok(Err(error)) => return Some((unknown(&error), None)),
                Err(RecvTimeoutError::Disconnected) => return Some((Name::Failed, None)),
                Err(RecvTimeoutError::Timeout) if self.now() >= end => {
                    return Some((Name::TimedOut, None));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Wait until the Mac may be connected to, and claim it. A session or another
    /// check that just closed is left time, as a session does.
    fn hold(&self, mac: &str, end: Instant) -> Option<Hold> {
        loop {
            if self.cancelled() || self.now() >= end {
                return None;
            }
            if !closing::closing(mac) && session::rest_left(mac).is_zero() {
                let mut held = lock(&HELD);
                if !held.iter().any(|held| held == mac) {
                    held.push(mac.to_owned());
                    return Some(Hold(mac.to_owned()));
                }
            }
            thread::sleep(LOOK);
        }
    }

    /// Try the addresses until one lets this PC connect.
    fn connect(&self, found: &[SocketAddr], end: Instant) -> (Tcp, Option<Box<dyn Read>>) {
        let mut worst = None;
        for address in found {
            // The greeting keeps its time.
            let left = end
                .saturating_duration_since(self.now())
                .saturating_sub(GREETING);
            if self.cancelled() || left.is_zero() {
                break;
            }
            match (self.net.open)(address, left.min(PATIENCE)) {
                Ok(stream) => return (Tcp::Connected, Some(stream)),
                Err(error) => {
                    let failed = failure(&error);
                    worst = Some(worst.map_or(failed, |worst: Tcp| worst.min(failed)));
                }
            }
        }
        // None was tried only if there was no time, or nothing to try.
        let none = if found.is_empty() {
            Tcp::Failed
        } else {
            Tcp::TimedOut
        };
        (worst.unwrap_or(none), None)
    }

    /// Read the greeting, and no more than that. `None` once dropped.
    fn greeting(&self, stream: &mut dyn Read, end: Instant) -> Option<Greeting> {
        const START: &[u8] = b"RFB ";
        let mut came = [0; 12];
        let mut length = 0;
        loop {
            if self.cancelled() {
                return None;
            }
            match stream.read(&mut came[length..]) {
                Ok(0) => return Some(Greeting::Closed),
                Ok(more) => {
                    length += more;
                    let start = length.min(START.len());
                    if came[..start] != START[..start] {
                        return Some(Greeting::NotVnc);
                    }
                    if length == came.len() {
                        return Some(match &came {
                            messages::VERSION => Greeting::ScreenSharing,
                            [.., b'\n'] => Greeting::OtherVnc,
                            _ => Greeting::NotVnc,
                        });
                    }
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => return Some(Greeting::Closed),
            }
            if self.now() >= end {
                return Some(Greeting::Silent);
            }
            thread::sleep(LOOK);
        }
    }
}

/// What a failed lookup says about the name.
fn unknown(error: &io::Error) -> Name {
    if ending::no_such_name(error) {
        Name::Unknown
    } else {
        Name::Failed
    }
}

fn failure(error: &io::Error) -> Tcp {
    match error.kind() {
        ErrorKind::ConnectionRefused => Tcp::Refused,
        ErrorKind::TimedOut | ErrorKind::WouldBlock => Tcp::TimedOut,
        ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => Tcp::Unreachable,
        _ => Tcp::Failed,
    }
}

#[cfg(test)]
mod tests;
