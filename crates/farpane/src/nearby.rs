//! The computers nearby that say they share their screen.
//!
//! Anyone on the network can advertise anything, so what is found is only offered.
//! Nothing here connects, signs in or reads what is saved. `Model` keeps what is
//! known, with a clock that is passed in, and `work` drives it on a thread of its
//! own, asking Windows through `bonjour`, and on Linux Avahi through `avahi`.

use std::collections::{BTreeMap, HashSet};
use std::hash::{BuildHasher as _, RandomState};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use farpane_session::Address;

#[cfg_attr(windows, allow(unsafe_code))]
#[cfg_attr(not(windows), path = "nearby/avahi.rs")]
mod bonjour;
pub mod tailscale;

/// What screen sharing is advertised as.
const SERVICE: &str = "_rfb._tcp.local";

const MAX_SHOWN: usize = 256;
/// More than are shown, as some of them never answer.
const MAX_TRACKED: usize = 512;
/// Those beyond that are only counted, up to this.
const MAX_OVERFLOW: usize = 4096;
/// The log remembers each parsed name, to keep it out, so their number is bounded.
const MAX_HOSTS: usize = 1024;
const MAX_ASKING: usize = 8;
const MAX_LABEL: usize = 64;
const MAX_NAME: usize = 512;
/// How long Windows has to answer about one service.
const PATIENCE: Duration = Duration::from_secs(5);
const AGAIN_AFTER: Duration = Duration::from_secs(10);
/// A service that is heard of again after this long is asked about again, as it may have
/// moved to another computer name or port without a word.
const REFRESH: Duration = Duration::from_secs(30);
const TRIES: u8 = 3;
/// Changes that come this close together are sent as one.
const BURST: Duration = Duration::from_millis(200);
/// In seconds. A shorter life than the first is not believed.
const LIFE: std::ops::RangeInclusive<u32> = 10..=4500;
const QUEUE: usize = 1024;

/// A computer that says it shares its screen. Nothing in it is trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// For showing only: no control or direction characters, and not long.
    pub label: String,
    /// The name it gave for itself, which lasts longer than its IP addresses.
    pub address: Address,
    /// The system's number for the network interface that it was seen on.
    pub interface: Option<u32>,
}

impl Candidate {
    /// Without a label, it goes by its address.
    fn new(label: String, address: Address, interface: Option<u32>) -> Self {
        let label = match label.is_empty() {
            true => clean(&address.host),
            false => label,
        };
        Self {
            label,
            address,
            interface,
        }
    }
}

/// Why a provider has nothing more to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// This PC does not allow it.
    Denied,
    Failed,
}

/// What the search knows now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Nearby {
    pub found: Vec<Candidate>,
    /// Heard of, but not in `found`, as there are too many.
    pub left_out: usize,
    pub trouble: Option<Trouble>,
}

/// A search that goes on until this is dropped.
pub struct Browse {
    stop: Arc<AtomicBool>,
    wake: SyncSender<Event>,
}

impl Browse {
    /// Starts to look. The receiver gets all that is known each time that changes,
    /// and only the latest of it waits there. Nothing is sent while nothing is found.
    pub fn start() -> (Self, async_channel::Receiver<Nearby>) {
        Self::with(
            farpane_session::address::stays_here(),
            bonjour::Bonjour::new,
        )
    }

    /// Nothing is made or asked where Farpane stays on this PC.
    fn with<P: Provider>(
        stays_here: bool,
        provider: impl FnOnce(SyncSender<Event>) -> P + Send + 'static,
    ) -> (Self, async_channel::Receiver<Nearby>) {
        let (out, found) = async_channel::bounded(1);
        let (wake, events) = mpsc::sync_channel(QUEUE);
        let stop = Arc::new(AtomicBool::new(false));
        if stays_here {
            let _ = out.force_send(Nearby {
                trouble: Some(Trouble::Denied),
                ..Nearby::default()
            });
            return (Self { stop, wake }, found);
        }
        let (stopped, sender, results) = (Arc::clone(&stop), wake.clone(), out.clone());
        let spawned = thread::Builder::new()
            .name("nearby".into())
            .spawn(move || work(provider(sender), &events, &stopped, &results));
        if spawned.is_err() {
            log::warn!("Nearby: no thread to search on");
            let _ = out.force_send(Nearby {
                trouble: Some(Trouble::Failed),
                ..Nearby::default()
            });
        }
        (Self { stop, wake }, found)
    }
}

impl Drop for Browse {
    /// Only tells the thread, which cancels and frees everything in its own time.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // A full queue wakes the thread just as well.
        let _ = self.wake.try_send(Event::Wake);
    }
}

/// What a provider reports to the thread that asked it.
enum Event {
    /// Names of services, each with the seconds it can be believed. None is left
    /// of one that has gone.
    Seen(Vec<(String, u32)>),
    /// The search ended by itself.
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "without Avahi nothing is found, and nothing said")
    )]
    Broke(Trouble),
    /// The answer to the question with this number.
    Answered(u64, Option<Answer>),
    Wake,
}

struct Answer {
    host: String,
    port: u16,
    /// Zero if unknown.
    interface: u32,
}

/// Who finds and resolves services. Its answers come as events.
trait Provider {
    /// Something under way, which `end` must get back.
    type Query;

    fn browse(&mut self) -> Result<Self::Query, Trouble>;
    /// On all interfaces, or on the one that the provider heard it on.
    fn resolve(&mut self, name: &str, number: u64) -> Option<Self::Query>;
    /// Cancels it if it still runs.
    fn end(&mut self, query: Self::Query);
    /// Frees what has ended long enough ago.
    fn sweep(&mut self);
    /// Frees the rest, which may take a while, and says how much could not be.
    fn finish(self) -> usize;
}

fn work<P: Provider>(
    mut provider: P,
    events: &Receiver<Event>,
    stop: &AtomicBool,
    out: &async_channel::Sender<Nearby>,
) -> usize {
    let mut model = Model::default();
    let mut asked: BTreeMap<u64, (Key, P::Query, Instant)> = BTreeMap::new();
    let mut number = 0;
    let browsing = match provider.browse() {
        Ok(query) => Some(query),
        Err(trouble) => {
            model.broke(trouble, Instant::now());
            None
        }
    };
    while !stop.load(Ordering::Acquire) && !out.is_closed() {
        let now = Instant::now();
        let late: Vec<u64> = asked
            .iter()
            .filter(|(_, (.., until))| *until <= now)
            .map(|(number, _)| *number)
            .collect();
        for number in late {
            if let Some((key, query, _)) = asked.remove(&number) {
                provider.end(query);
                model.unanswered(&key, now);
            }
        }
        model.tick(now);
        while asked.len() < MAX_ASKING {
            let Some((key, name)) = model.next_to_ask(now) else {
                break;
            };
            number += 1;
            match provider.resolve(&name, number) {
                Some(query) => {
                    asked.insert(number, (key, query, now + PATIENCE));
                }
                None => model.unanswered(&key, now),
            }
        }
        if let Some(nearby) = model.news(now) {
            // Replaces one that the window has not taken yet.
            let _ = out.force_send(nearby);
        }
        provider.sweep();
        let wake = asked
            .values()
            .map(|(.., until)| *until)
            .chain(model.next_wake())
            .min();
        let wait = wake.map_or(Duration::from_secs(1), |at| {
            at.saturating_duration_since(now)
                .clamp(Duration::from_millis(10), Duration::from_secs(1))
        });
        match events.recv_timeout(wait) {
            Ok(Event::Seen(services)) => {
                let now = Instant::now();
                for (name, life) in services {
                    model.seen(&name, life, now);
                }
            }
            Ok(Event::Broke(trouble)) => model.broke(trouble, Instant::now()),
            Ok(Event::Answered(number, answer)) => {
                // One that took too long is no longer in the list.
                if let Some((key, query, _)) = asked.remove(&number) {
                    provider.end(query);
                    match answer {
                        Some(answer) => model.answered(&key, &answer, Instant::now()),
                        None => model.unanswered(&key, Instant::now()),
                    }
                }
            }
            Ok(Event::Wake) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    for (_, query, _) in asked.into_values() {
        provider.end(query);
    }
    if let Some(query) = browsing {
        provider.end(query);
    }
    log::info!(
        "Nearby: stopped with {} tracked, {} shown, {} left out",
        model.services.len(),
        model.sent.found.len(),
        model.sent.left_out
    );
    provider.finish()
}

/// One service: its name in small letters.
type Key = String;

struct Service {
    /// As it was advertised, to ask with.
    name: String,
    life: Duration,
    until: Instant,
    /// Where it is, and the interface that said so.
    answer: Option<(Address, Option<u32>)>,
    /// When that was found out, or given up on.
    asked: Instant,
    state: State,
}

#[derive(PartialEq)]
enum State {
    /// To be asked about, after `at`.
    Waiting {
        at: Instant,
        tries: u8,
    },
    Asking {
        tries: u8,
    },
    /// Answered, or given up on.
    Settled,
}

#[derive(Default)]
struct Model {
    services: BTreeMap<Key, Service>,
    /// Hashes of the names that there was no room for.
    overflow: HashSet<u64>,
    hasher: RandomState,
    hosts: HashSet<String>,
    trouble: Option<Trouble>,
    /// When the first change that was not sent came.
    changed: Option<Instant>,
    sent: Nearby,
}

impl Model {
    fn seen(&mut self, name: &str, life: u32, now: Instant) {
        if instance(name).is_none() {
            return;
        }
        if life == 0 {
            return self.gone(name, now);
        }
        let life = Duration::from_secs(life.clamp(*LIFE.start(), *LIFE.end()).into());
        let key = known_as(name);
        if let Some(service) = self.services.get_mut(&key) {
            service.life = life;
            service.until = now + life;
            if service.state == State::Settled && service.asked + REFRESH <= now {
                // What is known is shown until there is something else.
                service.state = State::Waiting { at: now, tries: 0 };
            }
        } else if self.services.len() < MAX_TRACKED {
            let service = Service {
                name: name.to_owned(),
                life,
                until: now + life,
                answer: None,
                asked: now,
                state: State::Waiting { at: now, tries: 0 },
            };
            self.services.insert(key, service);
        } else if self.overflow.len() < MAX_OVERFLOW
            && self.overflow.insert(self.hasher.hash_one(&key))
        {
            self.touch(now);
        }
    }

    fn gone(&mut self, name: &str, now: Instant) {
        let name = known_as(name);
        let before = (self.services.len(), self.overflow.len());
        self.services.remove(&name);
        self.overflow.remove(&self.hasher.hash_one(&name));
        if before != (self.services.len(), self.overflow.len()) {
            self.touch(now);
        }
    }

    /// Whether there is room for one more question.
    fn may_ask(&self) -> bool {
        let asking = self.services.values();
        let asking = asking.filter(|s| matches!(s.state, State::Asking { .. }));
        asking.count() < MAX_ASKING
    }

    /// The next service to ask about, with the name to ask with.
    fn next_to_ask(&mut self, now: Instant) -> Option<(Key, String)> {
        if !self.may_ask() {
            return None;
        }
        let (key, service) = self
            .services
            .iter_mut()
            .find(|(_, s)| matches!(s.state, State::Waiting { at, .. } if at <= now))?;
        let State::Waiting { tries, .. } = service.state else {
            return None;
        };
        service.state = State::Asking { tries: tries + 1 };
        Some((key.clone(), service.name.clone()))
    }

    fn answered(&mut self, key: &Key, answer: &Answer, now: Instant) {
        let address = self.address(answer);
        let Some(service) = self.services.get_mut(key) else {
            return;
        };
        let Some(address) = address else {
            return self.unanswered(key, now);
        };
        (service.state, service.asked) = (State::Settled, now);
        service.until = now + service.life;
        let interface = Some(answer.interface).filter(|&at| at != 0);
        let answer = Some((address, interface));
        if service.answer != answer {
            service.answer = answer;
            self.touch(now);
        }
    }

    /// A name that the address parser takes, or nothing.
    fn address(&mut self, answer: &Answer) -> Option<Address> {
        let host = answer.host.strip_suffix('.').unwrap_or(&answer.host);
        // A colon would make part of the name a port.
        if host.len() > 253 || host.contains([':', '[', ']']) || host.trim() != host {
            return None;
        }
        let known = self.hosts.contains(host);
        if !known && self.hosts.len() >= MAX_HOSTS {
            return None;
        }
        let address = format!("{host}:{}", answer.port).parse().ok()?;
        if !known {
            self.hosts.insert(host.to_owned());
        }
        Some(address)
    }

    fn unanswered(&mut self, key: &Key, now: Instant) {
        let Some(service) = self.services.get_mut(key) else {
            return;
        };
        let State::Asking { tries } = service.state else {
            return;
        };
        if service.answer.is_some() {
            // It was asked again as its time was up, and may have been heard of since.
            if service.until <= now {
                self.services.remove(key);
                self.touch(now);
            } else {
                (service.state, service.asked) = (State::Settled, now);
            }
        } else if tries < TRIES {
            let at = now + AGAIN_AFTER;
            service.state = State::Waiting { at, tries };
        } else {
            (service.state, service.asked) = (State::Settled, now);
        }
    }

    /// Windows may not tell again of what is still there, so one whose time is up
    /// is asked about once more before it is taken away.
    fn tick(&mut self, now: Instant) {
        let before = self.services.len();
        self.services.retain(|_, service| {
            if service.until > now {
                return true;
            }
            if service.answer.is_none() {
                return false;
            }
            if service.state == State::Settled {
                service.state = State::Waiting { at: now, tries: 0 };
            }
            true
        });
        if self.services.len() != before {
            self.touch(now);
        }
    }

    fn broke(&mut self, trouble: Trouble, now: Instant) {
        self.trouble = Some(trouble);
        self.touch(now);
    }

    fn touch(&mut self, now: Instant) {
        self.changed.get_or_insert(now);
    }

    /// What is known, if it has changed and the burst of changes is over.
    fn news(&mut self, now: Instant) -> Option<Nearby> {
        if now < self.changed? + BURST {
            return None;
        }
        self.changed = None;
        let nearby = self.nearby();
        if nearby == self.sent {
            return None;
        }
        self.sent = nearby.clone();
        Some(nearby)
    }

    fn nearby(&self) -> Nearby {
        let mut found: Vec<Candidate> = self
            .services
            .values()
            .filter_map(|service| {
                let (address, interface) = service.answer.clone()?;
                let label = clean(instance(&service.name)?);
                Some(Candidate::new(label, address, interface))
            })
            .collect();
        // In an order that stays when others come and go, with equals side by side.
        found.sort_by_cached_key(|c| {
            let host = c.address.host.to_ascii_lowercase();
            (c.label.to_lowercase(), host, c.address.port, c.interface)
        });
        found.dedup_by(|a, b| {
            a.label == b.label && a.interface == b.interface && a.address.is_same(&b.address)
        });
        let left_out = found.len().saturating_sub(MAX_SHOWN) + self.overflow.len();
        found.truncate(MAX_SHOWN);
        Nearby {
            found,
            left_out,
            trouble: self.trouble,
        }
    }

    /// When there is next something to do without being told.
    fn next_wake(&self) -> Option<Instant> {
        let room = self.may_ask();
        self.services
            .values()
            .filter_map(|service| match service.state {
                State::Waiting { at, .. } if room => Some(at),
                State::Settled => Some(service.until),
                _ => None,
            })
            .chain(self.changed.map(|at| at + BURST))
            .min()
    }
}

/// A service's name as it is told apart from others.
fn known_as(name: &str) -> String {
    name.strip_suffix('.').unwrap_or(name).to_lowercase()
}

/// The part of a service's name that is its own, as in `Studio._rfb._tcp.local`.
fn instance(name: &str) -> Option<&str> {
    if name.len() > MAX_NAME {
        return None;
    }
    let name = name.strip_suffix('.').unwrap_or(name);
    let at = name.len().checked_sub(SERVICE.len() + 1)?;
    let (own, rest) = name.split_at_checked(at)?;
    let service = rest.strip_prefix('.')?;
    (!own.is_empty() && service.eq_ignore_ascii_case(SERVICE)).then_some(own)
}

/// A label that can be shown: without DNS' escapes, without characters that are
/// not seen or that turn the text around, and not long.
fn clean(label: &str) -> String {
    let mut bytes = Vec::with_capacity(label.len());
    let mut rest = label.as_bytes();
    while let [first, after @ ..] = rest {
        rest = after;
        if *first != b'\\' {
            bytes.push(*first);
        } else if let [
            a @ b'0'..=b'2',
            b @ b'0'..=b'9',
            c @ b'0'..=b'9',
            after @ ..,
        ] = rest
        {
            let value = u16::from(a - b'0') * 100 + u16::from((b - b'0') * 10 + (c - b'0'));
            bytes.extend(u8::try_from(value));
            rest = after;
        } else if let [next, after @ ..] = rest {
            bytes.push(*next);
            rest = after;
        }
    }
    let shown: String = String::from_utf8_lossy(&bytes)
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|&c| !is_hidden(c))
        .collect();
    let words: Vec<&str> = shown.split_whitespace().collect();
    words.join(" ").chars().take(MAX_LABEL).collect()
}

/// What shows nothing itself, but can make a name look like another.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}')
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn a_farpane_that_stays_on_this_pc_searches_nothing() {
        let (search, found) = Browse::with(true, |_| -> bonjour::Bonjour {
            panic!("nothing may be made to search with")
        });
        let told = found.try_recv().expect("it says at once");
        assert_eq!(told.trouble, Some(Trouble::Denied));
        assert!(told.found.is_empty());
        drop(search);
    }

    fn named(label: &str) -> String {
        format!("{label}.{SERVICE}")
    }

    fn answer(host: &str, port: u16, interface: u32) -> Answer {
        Answer {
            host: host.into(),
            port,
            interface,
        }
    }

    /// Answers every question that is due, with what `at` gives for the name.
    fn ask(model: &mut Model, now: Instant, at: impl Fn(&str) -> Option<Answer>) -> usize {
        let mut asked = 0;
        while let Some((key, name)) = model.next_to_ask(now) {
            asked += 1;
            match at(&name) {
                Some(answer) => model.answered(&key, &answer, now),
                None => model.unanswered(&key, now),
            }
        }
        asked
    }

    fn found(model: &Model) -> Vec<(String, String, u16, Option<u32>)> {
        let found = model.nearby().found.into_iter();
        found
            .map(|c| (c.label, c.address.host, c.address.port, c.interface))
            .collect()
    }

    fn row(label: &str, host: &str, port: u16, on: u32) -> (String, String, u16, Option<u32>) {
        (
            label.into(),
            host.into(),
            port,
            Some(on).filter(|&on| on != 0),
        )
    }

    #[test]
    fn a_service_is_added_updated_and_removed() {
        let (mut model, now) = (Model::default(), Instant::now());
        model.seen(&named("Studio"), 120, now);
        assert!(model.nearby().found.is_empty(), "nothing is known yet");
        ask(&mut model, now, |_| Some(answer("studio.local.", 5900, 7)));
        assert_eq!(found(&model), [row("Studio", "studio.local", 5900, 7)]);

        // Its time runs out, and the new answer has another target.
        let later = now + Duration::from_secs(121);
        model.tick(later);
        assert_eq!(
            model.nearby().found.len(),
            1,
            "shown while it is asked about"
        );
        ask(&mut model, later, |_| {
            Some(answer("studio-2.local", 5901, 7))
        });
        assert_eq!(found(&model), [row("Studio", "studio-2.local", 5901, 7)]);

        model.seen(&named("STUDIO"), 0, later);
        assert!(model.nearby().found.is_empty());
    }

    #[test]
    fn a_service_that_moved_without_a_word_is_asked_about_again() {
        let (mut model, now) = (Model::default(), Instant::now());
        model.seen(&named("Studio"), 120, now);
        ask(&mut model, now, |_| Some(answer("studio.local", 5900, 7)));

        // It is heard of all the time, so its own time never runs out.
        let moved = |_: &str| Some(answer("studio-2.local", 5901, 7));
        let soon = now + Duration::from_secs(5);
        model.seen(&named("Studio"), 120, soon);
        assert_eq!(ask(&mut model, soon, moved), 0, "not at every word of it");
        let later = now + REFRESH;
        model.seen(&named("Studio"), 120, later);
        assert_eq!(found(&model), [row("Studio", "studio.local", 5900, 7)]);
        assert_eq!(ask(&mut model, later, moved), 1);
        assert_eq!(found(&model), [row("Studio", "studio-2.local", 5901, 7)]);

        // No answer does not take away what was heard of just now.
        let last = later + REFRESH;
        model.seen(&named("Studio"), 120, last);
        assert_eq!(ask(&mut model, last, |_| None), 1);
        assert_eq!(found(&model).len(), 1);
    }

    #[test]
    fn what_is_not_heard_of_again_expires() {
        let (mut model, now) = (Model::default(), Instant::now());
        model.seen(&named("Studio"), 120, now);
        model.seen(&named("Silent"), 120, now);
        ask(&mut model, now, |name| {
            name.starts_with("Studio")
                .then(|| answer("studio.local", 5900, 0))
        });
        // Heard again, so it lasts longer.
        model.seen(&named("Studio"), 120, now + Duration::from_secs(100));
        model.tick(now + Duration::from_secs(150));
        assert_eq!(
            model.services.len(),
            1,
            "the one without an answer has gone"
        );
        // It was heard of again, so it is asked about once, and no answer takes nothing.
        assert_eq!(ask(&mut model, now + Duration::from_secs(150), |_| None), 1);
        assert_eq!(model.nearby().found.len(), 1);

        // One heard of while it is asked about again stays, though no answer comes.
        let due = now + Duration::from_secs(221);
        model.tick(due);
        let (key, ..) = model.next_to_ask(due).unwrap();
        model.seen(&named("Studio"), 120, due);
        model.unanswered(&key, due);
        assert_eq!(model.nearby().found.len(), 1);

        let late = due + Duration::from_secs(121);
        model.tick(late);
        assert_eq!(ask(&mut model, late, |_| None), 1);
        assert!(model.nearby().found.is_empty());
    }

    #[test]
    fn duplicates_are_one() {
        let (mut model, now) = (Model::default(), Instant::now());
        for name in [named("Studio"), named("studio"), named("Studio") + "."] {
            model.seen(&name, 120, now);
        }
        let asked = ask(&mut model, now, |_| Some(answer("studio.local", 5900, 3)));
        assert_eq!(asked, 1);
        assert_eq!(found(&model).len(), 1);
        assert_eq!(ask(&mut model, now, |_| None), 0);
    }

    #[test]
    fn other_ports_and_names_with_only_ipv6_are_kept() {
        let (mut model, now) = (Model::default(), Instant::now());
        // Which addresses the target has is not asked here, so one with only IPv6
        // is like any other.
        model.seen(&named("v6"), 120, now);
        ask(&mut model, now, |_| Some(answer("only-v6.local", 61000, 4)));
        let address = model.nearby().found[0].address.clone();
        assert_eq!(address, "only-v6.local:61000".parse().unwrap());
    }

    #[test]
    fn hostile_labels_are_cleaned() {
        for (label, shown) in [
            ("Al\u{2019}s Mac", "Al\u{2019}s Mac"),
            ("a\u{202e}b\u{2066}c\u{200f}d", "abcd"),
            (" two \r\n\t lines\u{0}\u{1b}[31m ", "two lines[31m"),
            (r"Studio\.2\032x\\", r"Studio.2 x\"),
            (r"end\", "end"),
            ("\u{200b}\u{feff}", ""),
        ] {
            assert_eq!(clean(label), shown, "{label:?}");
        }
        assert_eq!(clean(&"é".repeat(400)).chars().count(), MAX_LABEL);

        let (mut model, now) = (Model::default(), Instant::now());
        model.seen(&named("\u{202e}"), 120, now);
        ask(&mut model, now, |_| Some(answer("studio.local", 5900, 0)));
        assert_eq!(model.nearby().found[0].label, "studio.local");
    }

    #[test]
    fn malformed_records_are_ignored() {
        let (mut model, now) = (Model::default(), Instant::now());
        for name in [
            "",
            "Studio",
            SERVICE,
            "._rfb._tcp.local",
            "Studio._http._tcp.local",
            "Studio._rfb._tcp.local.example.test",
            "Studio_rfb._tcp.local",
            "é_tcp.local",
            &named(&"a".repeat(MAX_NAME)),
        ] {
            model.seen(name, 120, now);
        }
        assert!(model.services.is_empty());

        for (host, port) in [
            ("", 5900),
            ("studio.local", 0),
            ("studio.local:22", 5900),
            ("[::1]", 5900),
            ("fe80::1", 5900),
            ("vnc://studio.local", 5900),
            ("al@studio.local", 5900),
            (" studio.local", 5900),
            ("studio local", 5900),
            ("studio\u{202e}.local", 5900),
            (&"a.".repeat(200), 5900),
        ] {
            model.seen(&named("Studio"), 120, now);
            ask(&mut model, now, |_| Some(answer(host, port, 0)));
            assert!(model.nearby().found.is_empty(), "{host:?}");
            model.seen(&named("Studio"), 0, now);
        }
    }

    #[test]
    fn questions_are_few_at_a_time_and_given_up_on() {
        let (mut model, now) = (Model::default(), Instant::now());
        for i in 0..20 {
            model.seen(&named(&i.to_string()), 4500, now);
        }
        let asked: Vec<_> = std::iter::from_fn(|| model.next_to_ask(now)).collect();
        assert_eq!(asked.len(), MAX_ASKING);
        for (key, ..) in &asked {
            model.unanswered(key, now);
        }
        assert_eq!(ask(&mut model, now, |_| None), 12);
        for round in 1..TRIES {
            let later = now + AGAIN_AFTER * u32::from(round);
            assert_eq!(ask(&mut model, later, |_| None), 20);
        }
        assert_eq!(ask(&mut model, now + Duration::from_secs(600), |_| None), 0);
    }

    #[test]
    fn only_so_many_are_shown_and_the_rest_counted() {
        let (mut model, now) = (Model::default(), Instant::now());
        for i in 0..MAX_TRACKED + 10 {
            model.seen(&named(&format!("{i:04}")), 120, now);
            // A repeated one is not counted twice.
            model.seen(&named(&format!("{i:04}")), 120, now);
        }
        ask(&mut model, now, |name| {
            Some(answer(&format!("mac-{}.local", &name[..4]), 5900, 0))
        });
        let nearby = model.nearby();
        assert_eq!(nearby.found.len(), MAX_SHOWN);
        assert_eq!(nearby.left_out, MAX_TRACKED - MAX_SHOWN + 10);
    }

    #[test]
    fn a_burst_of_changes_is_sent_once() {
        let (mut model, now) = (Model::default(), Instant::now());
        for name in ["a", "b"] {
            model.seen(&named(name), 120, now);
        }
        ask(&mut model, now, |_| Some(answer("studio.local", 5900, 0)));
        assert_eq!(model.news(now + BURST / 2), None);
        assert_eq!(model.news(now + BURST).unwrap().found.len(), 2);
        assert_eq!(model.news(now + BURST * 2), None);
        // Heard again is no change.
        model.seen(&named("a"), 120, now + BURST * 2);
        assert_eq!(model.news(now + BURST * 4), None);
    }

    /// What the thread asked of a scripted provider.
    #[derive(Default)]
    struct Script {
        refuses: Option<Trouble>,
        begun: usize,
        ended: usize,
        events: Vec<Event>,
    }

    struct Scripted(Rc<RefCell<Script>>, SyncSender<Event>);

    impl Provider for Scripted {
        type Query = ();

        fn browse(&mut self) -> Result<(), Trouble> {
            let mut script = self.0.borrow_mut();
            if let Some(trouble) = script.refuses {
                return Err(trouble);
            }
            script.begun += 1;
            for event in script.events.drain(..) {
                self.1.try_send(event).unwrap();
            }
            Ok(())
        }

        fn resolve(&mut self, _: &str, _: u64) -> Option<()> {
            self.0.borrow_mut().begun += 1;
            Some(())
        }

        fn end(&mut self, (): ()) {
            self.0.borrow_mut().ended += 1;
        }

        fn sweep(&mut self) {}

        fn finish(self) -> usize {
            0
        }
    }

    /// Runs the thread's loop until it has sent something, then stops it.
    fn run(script: Script) -> (Nearby, usize, usize) {
        let script = Rc::new(RefCell::new(script));
        let (sender, events) = mpsc::sync_channel(QUEUE);
        let (out, news) = async_channel::bounded(1);
        let stop = Arc::new(AtomicBool::new(false));
        let (stopper, wake) = (Arc::clone(&stop), sender.clone());
        let waiter = thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(10);
            while news.is_empty() && Instant::now() < until {
                thread::sleep(Duration::from_millis(10));
            }
            stopper.store(true, Ordering::Release);
            let _ = wake.try_send(Event::Wake);
            news.try_recv().expect("something is sent")
        });
        work(Scripted(Rc::clone(&script), sender), &events, &stop, &out);
        let nearby = waiter.join().unwrap();
        let script = script.borrow();
        (nearby, script.begun, script.ended)
    }

    #[test]
    fn a_provider_that_refuses_or_breaks_is_reported() {
        let (nearby, begun, ended) = run(Script {
            refuses: Some(Trouble::Denied),
            ..Script::default()
        });
        assert_eq!(nearby.trouble, Some(Trouble::Denied));
        assert_eq!((begun, ended), (0, 0));

        let (nearby, begun, ended) = run(Script {
            events: vec![Event::Broke(Trouble::Failed)],
            ..Script::default()
        });
        assert_eq!(nearby.trouble, Some(Trouble::Failed));
        assert_eq!((begun, ended), (1, 1));
    }

    #[test]
    fn stopping_ends_the_search_and_every_question() {
        let names = (0..20).map(|i| (named(&i.to_string()), 120)).collect();
        // The break makes it send something, with the questions still open.
        let (_, begun, ended) = run(Script {
            events: vec![Event::Seen(names), Event::Broke(Trouble::Failed)],
            ..Script::default()
        });
        assert_eq!((begun, ended), (1 + MAX_ASKING, 1 + MAX_ASKING));
    }
}
