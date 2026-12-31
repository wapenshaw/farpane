//! With a scripted system: lookups, connections and a clock that only they move.

use std::collections::VecDeque;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, Sender};

use super::*;

const PATIENT: Duration = Duration::from_secs(20);

#[derive(Clone)]
struct Clock {
    base: Instant,
    passed: Arc<AtomicU64>,
}

impl Clock {
    fn new() -> Self {
        Self {
            base: Instant::now(),
            passed: Arc::default(),
        }
    }

    fn pass(&self, time: Duration) {
        let time = u64::try_from(time.as_millis()).unwrap();
        self.passed.fetch_add(time, Ordering::SeqCst);
    }

    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.passed.load(Ordering::SeqCst))
    }
}

/// What one read of a scripted connection gives.
#[derive(Clone, Copy)]
enum Says {
    Bytes(&'static [u8]),
    End,
    Reset,
}

/// Says these, and then nothing, while time passes.
struct Line {
    says: VecDeque<Says>,
    clock: Clock,
}

impl Read for Line {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.says.pop_front() {
            Some(Says::Bytes(bytes)) => {
                let length = bytes.len().min(buffer.len());
                buffer[..length].copy_from_slice(&bytes[..length]);
                Ok(length)
            }
            Some(Says::End) => Ok(0),
            Some(Says::Reset) => Err(ErrorKind::ConnectionReset.into()),
            None => {
                self.clock.pass(Duration::from_millis(100));
                Err(ErrorKind::WouldBlock.into())
            }
        }
    }
}

/// How an address answers, and after how long.
type Answer = (Duration, Result<&'static [Says], ErrorKind>);

const GREETS: &[Says] = &[Says::Bytes(messages::VERSION)];
const AT_ONCE: Duration = Duration::ZERO;

fn addresses(count: u16) -> Vec<SocketAddr> {
    (1..=count)
        .map(|port| SocketAddr::from(([192, 0, 2, 1], port)))
        .collect()
}

/// A system whose lookup gives `found`, and whose address N answers as the Nth of
/// `answers`. Also gives the patience each attempt got.
fn system(
    clock: &Clock,
    found: impl Fn(&Clock) -> io::Result<Vec<SocketAddr>> + Send + Sync + 'static,
    answers: Vec<Answer>,
) -> (Net, Receiver<Duration>) {
    let (tried, patiences) = mpsc::channel();
    let (looking, opening, telling) = (clock.clone(), clock.clone(), clock.clone());
    let net = Net {
        look_up: Arc::new(move |_| found(&looking)),
        open: Box::new(move |address, patience| {
            let _ = tried.send(patience);
            let (takes, answer) = answers[usize::from(address.port()) - 1];
            opening.pass(takes.min(patience));
            if takes > patience {
                return Err(ErrorKind::TimedOut.into());
            }
            let says = answer?.iter().copied().collect();
            let clock = opening.clone();
            Ok(Box::new(Line { says, clock }) as Box<dyn Read>)
        }),
        now: Box::new(move || telling.now()),
        lookups: Arc::default(),
    };
    (net, patiences)
}

/// Each test names a Mac of its own, as claims on a Mac count in the whole run.
fn mac(name: &str) -> Address {
    name.parse().unwrap()
}

fn start(net: Net, address: Address) -> (Check, Receiver<Report>) {
    let (tell, reports): (Sender<Report>, _) = mpsc::channel();
    let check = Check::start_on(net, address, move |report| {
        let _ = tell.send(report);
    });
    (check, reports)
}

/// Every report until the check is done.
fn all(net: Net, address: Address) -> Vec<Report> {
    let (_check, reports) = start(net, address);
    let mut all = Vec::new();
    while all.last().is_none_or(|report: &Report| !report.done()) {
        all.push(reports.recv_timeout(PATIENT).expect("another report"));
    }
    all
}

fn last(net: Net, name: &str) -> Report {
    *all(net, mac(name)).last().unwrap()
}

#[test]
fn each_stage_is_reported_as_it_is_known() {
    let clock = Clock::new();
    let found = |clock: &Clock| {
        clock.pass(Duration::from_secs(1));
        Ok(addresses(1))
    };
    let (net, _) = system(&clock, found, vec![(Duration::from_secs(2), Ok(GREETS))]);
    let done = |outcome, seconds| Step::Done {
        outcome,
        took: Duration::from_secs(seconds),
    };
    let name = done(Name::Found { count: 1 }, 1);
    let tcp = Step::Done {
        outcome: Tcp::Connected,
        took: Duration::from_secs(2),
    };
    let greeting = Step::Done {
        outcome: Greeting::ScreenSharing,
        took: Duration::ZERO,
    };
    let pending = Step::Pending;
    let report = |name, tcp, greeting| Report {
        name,
        tcp,
        greeting,
    };
    assert_eq!(
        all(net, mac("stages.test")),
        [
            report(name, pending, Step::Pending),
            report(name, tcp, Step::Pending),
            report(name, tcp, greeting),
        ]
    );
}

#[test]
fn an_address_in_numbers_is_not_looked_up() {
    for host in ["192.0.2.7", "2001:db8::4", "fe80::1%12"] {
        let clock = Clock::new();
        let found = |_: &Clock| Ok(addresses(1));
        let (net, _) = system(&clock, found, vec![(AT_ONCE, Ok(GREETS))]);
        let report = last(net, host);
        assert_eq!(report.name.outcome(), Some(Name::Skipped), "{host}");
        assert_eq!(report.tcp.outcome(), Some(Tcp::Connected), "{host}");
    }
}

#[test]
fn a_name_that_leads_nowhere_ends_the_check() {
    type Found = fn(&Clock) -> io::Result<Vec<SocketAddr>>;
    let mut cases: Vec<(Found, Name)> = vec![
        (|_| Ok(Vec::new()), Name::Unknown),
        (|_| Err(io::Error::other("no luck")), Name::Failed),
    ];
    if cfg!(windows) {
        cases.push((|_| Err(io::Error::from_raw_os_error(11001)), Name::Unknown));
        cases.push((|_| Err(io::Error::from_raw_os_error(11002)), Name::Failed));
    }
    if cfg!(unix) {
        // As `std` words them, with no code.
        cases.push((
            |_| {
                Err(io::Error::other(
                    "failed to lookup address information: Name or service not known",
                ))
            },
            Name::Unknown,
        ));
        cases.push((
            |_| {
                Err(io::Error::other(
                    "failed to lookup address information: Temporary failure in name resolution",
                ))
            },
            Name::Failed,
        ));
    }
    for (found, expected) in cases {
        let clock = Clock::new();
        let (net, tried) = system(&clock, found, Vec::new());
        let report = last(net, "nowhere.test");
        assert_eq!(report.name.outcome(), Some(expected));
        assert_eq!(report.tcp, Step::NotTested);
        assert_eq!(report.greeting, Step::NotTested);
        assert_eq!(tried.try_iter().count(), 0);
    }
}

/// A lookup that answers only once it is released.
fn stuck(clock: &Clock, takes: Duration) -> (Net, Sender<()>) {
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let found = move |clock: &Clock| {
        clock.pass(takes);
        let _ = lock(&released).recv_timeout(PATIENT);
        Ok(addresses(1))
    };
    let (net, _) = system(clock, found, vec![(AT_ONCE, Ok(GREETS))]);
    (net, release)
}

#[test]
fn a_lookup_has_five_seconds() {
    let clock = Clock::new();
    let (net, release) = stuck(&clock, LOOKUP);
    let report = last(net, "slow-name.test");
    assert_eq!(report.name.outcome(), Some(Name::TimedOut));
    assert_eq!(report.tcp, Step::NotTested);
    drop(release);
}

#[test]
fn late_lookups_are_limited_in_number() {
    let clock = Clock::new();
    let running = Arc::new(AtomicUsize::new(LOOKUPS));
    let found = |_: &Clock| panic!("no place for this one");
    let (mut net, _) = system(&clock, found, Vec::new());
    net.lookups = Arc::clone(&running);
    let (_check, reports) = start(net, mac("crowd.test"));
    assert!(reports.recv_timeout(Duration::from_millis(100)).is_err());
    clock.pass(LOOKUP);
    let report = reports.recv_timeout(PATIENT).unwrap();
    assert_eq!(report.name.outcome(), Some(Name::TimedOut));
    assert_eq!(running.load(Ordering::SeqCst), LOOKUPS);

    // A late one keeps its place until the system answers.
    let (mut net, release) = stuck(&clock, AT_ONCE);
    let running = Arc::clone(&net.lookups);
    net.lookups = Arc::clone(&running);
    let (check, _reports) = start(net, mac("late.test"));
    let until = Instant::now() + PATIENT;
    while running.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < until);
        thread::sleep(LOOK);
    }
    drop(check);
    assert_eq!(running.load(Ordering::SeqCst), 1);
    release.send(()).unwrap();
    while running.load(Ordering::SeqCst) > 0 {
        assert!(Instant::now() < until);
        thread::sleep(LOOK);
    }
}

#[test]
fn a_cancelled_lookup_is_not_reported_even_when_it_answers() {
    let clock = Clock::new();
    let (net, release) = stuck(&clock, AT_ONCE);
    let (check, reports) = start(net, mac("cancel-name.test"));
    drop(check);
    release.send(()).unwrap();
    assert_eq!(
        reports.recv_timeout(PATIENT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn each_way_a_connection_fails_is_told_apart() {
    for (kind, expected) in [
        (ErrorKind::ConnectionRefused, Tcp::Refused),
        (ErrorKind::TimedOut, Tcp::TimedOut),
        (ErrorKind::HostUnreachable, Tcp::Unreachable),
        (ErrorKind::NetworkUnreachable, Tcp::Unreachable),
        (ErrorKind::PermissionDenied, Tcp::Failed),
    ] {
        let clock = Clock::new();
        let found = |_: &Clock| Ok(addresses(1));
        let (net, _) = system(&clock, found, vec![(AT_ONCE, Err(kind))]);
        let report = last(net, &format!("tcp-{kind:?}.test"));
        assert_eq!(report.tcp.outcome(), Some(expected), "{kind:?}");
        assert_eq!(report.greeting, Step::NotTested);
    }
}

#[test]
fn the_next_address_is_tried_after_one_that_refused() {
    let clock = Clock::new();
    let found = |_: &Clock| Ok(addresses(2));
    let answers = vec![
        (AT_ONCE, Err(ErrorKind::ConnectionRefused)),
        (AT_ONCE, Ok(GREETS)),
    ];
    let (net, tried) = system(&clock, found, answers);
    let report = last(net, "mixed.test");
    assert_eq!(report.name.outcome(), Some(Name::Found { count: 2 }));
    assert_eq!(report.tcp.outcome(), Some(Tcp::Connected));
    assert_eq!(report.greeting.outcome(), Some(Greeting::ScreenSharing));
    assert_eq!(tried.try_iter().count(), 2);
}

#[test]
fn of_several_failures_the_most_telling_is_reported() {
    let clock = Clock::new();
    let found = |_: &Clock| Ok(addresses(3));
    let answers = vec![
        (AT_ONCE, Err(ErrorKind::HostUnreachable)),
        (AT_ONCE, Err(ErrorKind::ConnectionRefused)),
        (AT_ONCE, Err(ErrorKind::TimedOut)),
    ];
    let (net, _) = system(&clock, found, answers);
    assert_eq!(last(net, "all.test").tcp.outcome(), Some(Tcp::Refused));
}

#[test]
fn a_slow_lookup_and_a_silent_address_leave_time_for_another() {
    let clock = Clock::new();
    let found = |clock: &Clock| {
        clock.pass(LOOKUP - Duration::from_millis(1));
        Ok(addresses(3))
    };
    let answers = vec![(IN_ALL, Ok(GREETS)); 3];
    let (net, tried) = system(&clock, found, answers);
    let report = last(net, "budget.test");
    assert_eq!(report.tcp.outcome(), Some(Tcp::TimedOut));
    let given: Vec<_> = tried.try_iter().collect();
    // The third gets none, and the greeting's time is kept to the end.
    assert_eq!(given, [PATIENCE, Duration::from_millis(3001)]);
}

#[test]
fn only_a_whole_greeting_of_screen_sharing_counts() {
    use Says::{Bytes, End, Reset};
    let cases: [(&'static [Says], Greeting); 10] = [
        (GREETS, Greeting::ScreenSharing),
        (
            &[Bytes(b"RF"), Bytes(b"B 003.8"), Bytes(b"89\n")],
            Greeting::ScreenSharing,
        ),
        (&[Bytes(b"RFB 003.008\n")], Greeting::OtherVnc),
        (&[Bytes(b"RFB 003.008 x")], Greeting::NotVnc),
        (&[Bytes(b"SSH-2.0-Some")], Greeting::NotVnc),
        (&[Bytes(b"220\r\n")], Greeting::NotVnc),
        (&[], Greeting::Silent),
        (&[Bytes(b"RFB 003")], Greeting::Silent),
        (&[End], Greeting::Closed),
        (&[Bytes(b"RFB "), Reset], Greeting::Closed),
    ];
    for (number, (says, expected)) in cases.into_iter().enumerate() {
        let clock = Clock::new();
        let found = |_: &Clock| Ok(addresses(1));
        let (net, _) = system(&clock, found, vec![(AT_ONCE, Ok(says))]);
        let report = last(net, &format!("greeting{number}.test"));
        assert_eq!(report.greeting.outcome(), Some(expected), "case {number}");
        if expected == Greeting::Silent {
            let Step::Done { took, .. } = report.greeting else {
                panic!("done");
            };
            assert!(took >= GREETING && took < GREETING * 2, "{took:?}");
        }
    }
}

#[test]
fn a_report_may_drop_its_own_check() {
    let clock = Clock::new();
    let found = |_: &Clock| Ok(addresses(1));
    let (net, _) = system(&clock, found, vec![(AT_ONCE, Ok(GREETS))]);
    let own: Arc<Mutex<Option<Check>>> = Arc::default();
    let (tell, reports) = mpsc::channel();
    let holder = Arc::clone(&own);
    let mut slot = lock(&own);
    *slot = Some(Check::start_on(net, mac("own.test"), move |report| {
        drop(lock(&holder).take());
        let _ = tell.send(report);
    }));
    drop(slot);
    reports.recv_timeout(PATIENT).unwrap();
    assert_eq!(
        reports.recv_timeout(PATIENT),
        Err(RecvTimeoutError::Disconnected)
    );
}
