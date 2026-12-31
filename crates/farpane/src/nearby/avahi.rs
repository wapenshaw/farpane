//! Asks Avahi, over the system's bus, so that no socket of this program listens. Where
//! there is no bus or no Avahi, nothing is found and nothing more happens: an address
//! that is typed works all the same.
//!
//! The search has a thread of its own, and so has each question. Every wait there ends
//! when `end` says so, so none outlives the search for long. What Avahi says can name
//! computers, so none of it is logged.

use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use zbus::export::futures_core::Stream as _;
use zbus::{Connection, MessageStream, OwnedObjectPath};

use super::{Answer, Event, Provider, SERVICE, Trouble};
use crate::block_on::block_on;

const AVAHI: &str = "org.freedesktop.Avahi";
const SERVER: &str = "org.freedesktop.Avahi.Server";
const BROWSER: &str = "org.freedesktop.Avahi.ServiceBrowser";
/// Any interface, and IPv4 as well as IPv6.
const ANY: i32 = -1;
const DOMAIN: &str = "local";
/// Avahi says when a service goes, so it is believed for as long as the model does.
const LIFE: u32 = 4500;
/// How long the bus and Avahi have to begin a search.
const BEGIN: Duration = Duration::from_secs(10);
/// How long the threads have to end once the search is over.
const ENDS_WITHIN: Duration = Duration::from_secs(1);
/// Messages that may wait to be read. Beyond zbus' own 64, as a busy network
/// tells of many at once, also before the answer that begins the search.
const QUEUED: usize = 1024;

/// What the threads share.
#[derive(Default)]
struct Shared {
    /// The bus, while the search runs.
    bus: Mutex<Option<Connection>>,
    known: Mutex<Known>,
    /// The search has begun.
    browsing: AtomicBool,
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where each service was seen. Avahi tells of each interface and protocol by
/// itself, and a service has gone only when it has gone from all of them.
#[derive(Default)]
struct Known(BTreeMap<String, Seen>);

struct Seen {
    /// As Avahi spells it, to ask with.
    label: String,
    on: BTreeSet<(i32, i32)>,
}

impl Known {
    /// What the model is told, if this changes what it knows.
    fn seen(&mut self, label: &str, on: (i32, i32)) -> Option<(String, u32)> {
        let name = full(label);
        let seen = self.0.entry(name.clone()).or_insert_with(|| Seen {
            label: label.to_owned(),
            on: BTreeSet::new(),
        });
        let first = seen.on.is_empty();
        seen.on.insert(on);
        first.then_some((name, LIFE))
    }

    fn gone(&mut self, label: &str, on: (i32, i32)) -> Option<(String, u32)> {
        let name = full(label);
        let seen = self.0.get_mut(&name)?;
        seen.on.remove(&on);
        if !seen.on.is_empty() {
            return None;
        }
        self.0.remove(&name);
        Some((name, 0))
    }

    /// What to ask about this name with.
    fn ask(&self, name: &str) -> Option<(String, (i32, i32))> {
        let seen = self
            .0
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name));
        let (_, seen) = seen?;
        Some((seen.label.clone(), *seen.on.first()?))
    }
}

/// The name as the model knows them, with DNS' escape for what it would take for one.
fn full(label: &str) -> String {
    format!("{}.{SERVICE}", label.replace('\\', "\\\\"))
}

/// The service's kind without the domain, as Avahi takes the two.
fn kind() -> &'static str {
    SERVICE.strip_suffix(".local").unwrap_or(SERVICE)
}

/// Interface, protocol, name, kind, domain, host, address protocol, address, port,
/// text and flags.
type Resolved = (
    i32,
    i32,
    String,
    String,
    String,
    String,
    i32,
    String,
    u16,
    Vec<Vec<u8>>,
    u32,
);

/// The host and port are all that is taken: the name of the computer lasts longer
/// than its addresses.
fn answer(reply: Resolved) -> Answer {
    Answer {
        interface: u32::try_from(reply.0).unwrap_or(0),
        host: reply.5,
        port: reply.8,
    }
}

/// Run `what` here until it is done, `stop` is set or `until` has come. Whoever sets
/// `stop` has to unpark this thread after. The connection to the bus is read by threads of
/// its own.
fn run<T>(stop: &AtomicBool, until: Option<Instant>, what: impl Future<Output = T>) -> Option<T> {
    let over =
        || stop.load(Ordering::Acquire) || until.is_some_and(|until| Instant::now() >= until);
    if over() {
        return None;
    }
    block_on(what, || {
        match until {
            Some(until) => thread::park_timeout(until.saturating_duration_since(Instant::now())),
            None => thread::park(),
        }
        !over()
    })
}

/// Look until told to stop, or until the bus is gone. False if it never began.
fn search(shared: &Shared, stop: &AtomicBool, events: &SyncSender<Event>) -> bool {
    let until = Some(Instant::now() + BEGIN);
    let connect = async {
        let bus = zbus::connection::Builder::system()
            .max_queued(QUEUED.try_into().expect("not zero"))
            .method_timeout(BEGIN)
            .build()
            .await
            .ok()?;
        // Before the search begins, so that nothing it says is missed.
        let messages = MessageStream::from(&bus);
        let what = (ANY, ANY, kind(), DOMAIN, 0_u32);
        let began = bus
            .call_method(Some(AVAHI), "/", Some(SERVER), "ServiceBrowserNew", &what)
            .await
            .ok()?;
        let browser: OwnedObjectPath = began.body().deserialize().ok()?;
        Some((bus, messages, browser))
    };
    let Some(began) = run(stop, until, connect) else {
        // Told to stop before it was known, or too slow.
        return stop.load(Ordering::Acquire);
    };
    let Some((bus, mut messages, browser)) = began else {
        return false;
    };
    *lock(&shared.bus) = Some(bus);
    shared.browsing.store(true, Ordering::Release);
    let mut next = || {
        run(
            stop,
            None,
            poll_fn(|cx| Pin::new(&mut messages).poll_next(cx)),
        )
    };
    while let Some(Some(Ok(message))) = next() {
        let header = message.header();
        if header.interface().is_none_or(|it| it.as_str() != BROWSER)
            || header
                .path()
                .is_none_or(|it| it.as_str() != browser.as_str())
        {
            continue;
        }
        let Some(member) = header.member().map(|member| member.as_str()) else {
            continue;
        };
        let new = match member {
            "ItemNew" => true,
            "ItemRemove" => false,
            _ => continue,
        };
        let body = message.body();
        let Ok((interface, protocol, label, ..)) =
            body.deserialize::<(i32, i32, String, String, String, u32)>()
        else {
            continue;
        };
        let mut known = lock(&shared.known);
        let told = match new {
            true => known.seen(&label, (interface, protocol)),
            false => known.gone(&label, (interface, protocol)),
        };
        drop(known);
        if let Some(told) = told {
            // A full queue loses what was heard, rather than holding up the bus.
            let _ = events.try_send(Event::Seen(vec![told]));
        }
    }
    *lock(&shared.bus) = None;
    true
}

/// A search or a question, which `end` stops.
pub(super) struct Query {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

pub(super) struct Bonjour {
    events: SyncSender<Event>,
    shared: Arc<Shared>,
    /// Told to stop, and not seen to have ended yet.
    ending: Vec<JoinHandle<()>>,
}

impl Bonjour {
    pub(super) fn new(events: SyncSender<Event>) -> Self {
        Self {
            events,
            shared: Arc::default(),
            ending: Vec::new(),
        }
    }

    fn start(
        &self,
        work: impl FnOnce(&Shared, &AtomicBool, &SyncSender<Event>) + Send + 'static,
    ) -> Option<Query> {
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, shared, events) = (
            Arc::clone(&stop),
            Arc::clone(&self.shared),
            self.events.clone(),
        );
        let thread = thread::Builder::new()
            .name("nearby-avahi".into())
            .spawn(move || work(&shared, &stopped, &events))
            .ok()?;
        Some(Query { stop, thread })
    }
}

impl Provider for Bonjour {
    type Query = Query;

    fn browse(&mut self) -> Result<Query, Trouble> {
        let query = self.start(|shared, stop, events| {
            if !search(shared, stop, events) {
                static SAID: Once = Once::new();
                SAID.call_once(|| log::info!("Nearby: Avahi did not answer, so nothing is found"));
            }
        });
        query.ok_or(Trouble::Failed)
    }

    fn resolve(&mut self, name: &str, number: u64) -> Option<Query> {
        let bus = lock(&self.shared.bus).clone()?;
        let (label, (interface, protocol)) = lock(&self.shared.known).ask(name)?;
        self.start(move |_, stop, events| {
            let what = (
                interface,
                protocol,
                label.as_str(),
                kind(),
                DOMAIN,
                ANY,
                0_u32,
            );
            let ask = bus.call_method(Some(AVAHI), "/", Some(SERVER), "ResolveService", &what);
            let Some(reply) = run(stop, None, ask) else {
                return;
            };
            let reply = reply.ok().and_then(|reply| reply.body().deserialize().ok());
            let _ = events.try_send(Event::Answered(number, reply.map(answer)));
        })
    }

    fn end(&mut self, query: Query) {
        query.stop.store(true, Ordering::Release);
        query.thread.thread().unpark();
        self.ending.push(query.thread);
    }

    fn sweep(&mut self) {
        self.ending.retain(|thread| !thread.is_finished());
    }

    fn finish(mut self) -> usize {
        let until = Instant::now() + ENDS_WITHIN;
        self.sweep();
        while !self.ending.is_empty() && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
            self.sweep();
        }
        self.ending.len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::task::Poll;

    use super::*;
    use crate::nearby::{Nearby, instance, work};

    #[test]
    fn a_service_is_known_until_it_has_gone_from_every_interface() {
        let mut known = Known::default();
        let told = known.seen("try-a", (2, 0)).expect("new");
        assert_eq!(told, (full("try-a"), LIFE));
        assert_eq!(known.seen("try-a", (2, 1)), None, "IPv6 as well");
        assert_eq!(known.seen("try-a", (3, 0)), None, "a second interface");
        assert_eq!(known.gone("try-a", (2, 0)), None);
        assert_eq!(known.gone("try-a", (3, 0)), None);
        let asked = known.ask(&full("TRY-A")).expect("still there");
        assert_eq!(asked, ("try-a".to_owned(), (2, 1)));
        assert_eq!(known.gone("try-a", (2, 1)), Some((full("try-a"), 0)));
        assert_eq!(known.gone("try-a", (2, 1)), None, "only once");
        assert_eq!(known.ask(&full("try-a")), None);
    }

    #[test]
    fn a_name_from_avahi_is_one_the_model_takes() {
        assert_eq!(kind(), "_rfb._tcp");
        for label in ["try-a", "Try's Mac 2.0", "back\\slash", "Caf\u{e9}"] {
            let name = full(label);
            let own = instance(&name).expect("a service's name");
            assert_eq!(crate::nearby::clean(own), label);
        }
    }

    #[test]
    fn a_reply_gives_the_computers_name_and_port() {
        let text = String::new;
        let reply: Resolved = (
            3,
            0,
            "try-a".into(),
            text(),
            text(),
            "try-a.local".into(),
            0,
            "192.0.2.1".into(),
            5900,
            Vec::new(),
            0,
        );
        let answer = answer(reply);
        assert_eq!(
            (answer.host.as_str(), answer.port, answer.interface),
            ("try-a.local", 5900, 3)
        );
    }

    #[test]
    fn a_wait_ends_when_the_search_does_or_its_time_is_up() {
        let stop = AtomicBool::new(false);
        let until = Some(Instant::now() + Duration::from_millis(20));
        assert_eq!(run(&stop, until, std::future::pending::<()>()), None);
        assert_eq!(run(&stop, None, async { 1 }), Some(1));
        stop.store(true, Ordering::Release);
        assert_eq!(run(&stop, None, async { 1 }), None);
    }

    /// As `end` does it, to a thread that already waits for what never comes.
    #[test]
    fn a_wait_that_has_begun_ends_when_it_is_told_to_stop() {
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, (begun, begins)) = (Arc::clone(&stop), mpsc::channel());
        let (ended, ends) = mpsc::channel();
        let waiting = thread::spawn(move || {
            let never = poll_fn(move |_| {
                let _ = begun.send(());
                Poll::<()>::Pending
            });
            let _ = ended.send(run(&stopped, None, never));
        });
        let patience = Duration::from_secs(20);
        begins.recv_timeout(patience).expect("it was polled");
        stop.store(true, Ordering::Release);
        waiting.thread().unpark();
        assert_eq!(ends.recv_timeout(patience), Ok(None));
    }

    /// Looks at the real network, and says only how much it found.
    #[test]
    #[ignore = "needs Avahi"]
    fn needs_avahi_a_search_of_two_seconds_ends_cleanly() {
        let (wake, events) = mpsc::sync_channel(1024);
        let provider = Bonjour::new(wake.clone());
        let shared = Arc::clone(&provider.shared);
        let stop = Arc::new(AtomicBool::new(false));
        let (out, found) = async_channel::bounded(1);
        let stopped = Arc::clone(&stop);
        let search = thread::spawn(move || work(provider, &events, &stopped, &out));
        thread::sleep(Duration::from_secs(2));
        let last: Nearby = found.try_recv().unwrap_or_default();
        stop.store(true, Ordering::Release);
        let _ = wake.try_send(Event::Wake);
        assert_eq!(search.join().unwrap(), 0, "threads that did not end");
        assert!(shared.browsing.load(Ordering::Acquire), "Avahi answered");
        println!("Found {}, left out {}", last.found.len(), last.left_out);
    }
}
