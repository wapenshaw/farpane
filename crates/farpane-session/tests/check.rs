//! The check against listeners on this computer. It must send nothing.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use farpane_session::check::{Check, Greeting, Name, Report, Step, Tcp};
use farpane_session::{Address, Login, Mode, Session};

const PATIENCE: Duration = Duration::from_secs(20);

fn listener() -> (TcpListener, Address) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = Address {
        host: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
    };
    (listener, address)
}

fn accept(listener: &TcpListener) -> TcpStream {
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    stream
}

/// Everything that comes until the other side closes.
fn heard(mut stream: TcpStream) -> Vec<u8> {
    let mut all = Vec::new();
    // Closing with a longer greeting than was read resets the connection.
    if let Err(error) = stream.read_to_end(&mut all) {
        assert_eq!(error.kind(), ErrorKind::ConnectionReset, "not closed");
    }
    all
}

fn check(address: &Address) -> (Check, Receiver<Report>) {
    let (tell, reports) = mpsc::channel();
    let check = Check::start(address.clone(), move |report| {
        let _ = tell.send(report);
    });
    (check, reports)
}

fn done(reports: &Receiver<Report>) -> Report {
    loop {
        let report = reports.recv_timeout(PATIENCE).expect("a report");
        if report.done() {
            return report;
        }
    }
}

/// Greet the next to connect, and give what it sent.
fn greet(listener: &TcpListener, greeting: &[u8]) -> Vec<u8> {
    let mut stream = accept(listener);
    stream.write_all(greeting).unwrap();
    heard(stream)
}

#[test]
fn a_check_reads_the_greeting_and_sends_nothing() {
    for (greeting, expected) in [
        (&b"RFB 003.889\n"[..], Greeting::ScreenSharing),
        (b"RFB 003.008\n", Greeting::OtherVnc),
        (b"HTTP/1.1 400\r\n", Greeting::NotVnc),
    ] {
        let (listener, address) = listener();
        let (_check, reports) = check(&address);
        assert_eq!(greet(&listener, greeting), b"");
        let report = done(&reports);
        assert_eq!(report.name.outcome(), Some(Name::Skipped));
        assert_eq!(report.tcp.outcome(), Some(Tcp::Connected));
        assert_eq!(report.greeting.outcome(), Some(expected));
    }
}

#[test]
fn a_silent_service_is_left_after_two_seconds() {
    let (listener, address) = listener();
    let (_check, reports) = check(&address);
    let stream = accept(&listener);
    assert_eq!(heard(stream), b"");
    let Step::Done { outcome, took } = done(&reports).greeting else {
        panic!("done");
    };
    assert_eq!(outcome, Greeting::Silent);
    assert!(took >= Duration::from_secs(2), "{took:?}");
}

#[test]
fn a_port_where_nothing_listens_refuses() {
    let (listener, address) = listener();
    drop(listener);
    let (_check, reports) = check(&address);
    let report = done(&reports);
    assert_eq!(report.tcp.outcome(), Some(Tcp::Refused));
    assert_eq!(report.greeting, Step::NotTested);
}

#[test]
fn dropping_a_check_closes_its_connection_and_silences_it() {
    let (listener, address) = listener();
    let (check, reports) = check(&address);
    let stream = accept(&listener);
    while reports.recv_timeout(PATIENCE).unwrap().tcp == Step::Pending {}
    let began = Instant::now();
    drop(check);
    assert_eq!(heard(stream), b"");
    assert!(began.elapsed() < Duration::from_secs(1));
    assert!(reports.recv_timeout(PATIENCE).is_err(), "nothing more");
}

/// A Mac cuts off whoever connects just as the last connection closes.
#[test]
fn a_refresh_waits_until_the_mac_has_been_left_alone() {
    let (listener, address) = listener();
    let (first, first_reports) = check(&address);
    let stream = accept(&listener);
    drop(first);
    let (_second, reports) = check(&address);
    assert_eq!(heard(stream), b"");
    let closed = Instant::now();
    assert_eq!(greet(&listener, b"RFB 003.889\n"), b"");
    assert!(closed.elapsed() > Duration::from_millis(800));
    assert_eq!(
        done(&reports).greeting.outcome(),
        Some(Greeting::ScreenSharing)
    );
    assert!(first_reports.try_iter().all(|report| !report.done()));
}

#[test]
fn two_checks_of_one_mac_take_turns() {
    let (listener, address) = listener();
    let (_first, first) = check(&address);
    let (_second, second) = check(&address);
    let mut one = accept(&listener);
    listener.set_nonblocking(true).unwrap();
    thread::sleep(Duration::from_millis(300));
    assert!(listener.accept().is_err(), "a second connection at once");
    listener.set_nonblocking(false).unwrap();
    one.write_all(b"RFB 003.889\n").unwrap();
    assert_eq!(heard(one), b"");
    assert_eq!(greet(&listener, b"RFB 003.889\n"), b"");
    for reports in [first, second] {
        assert_eq!(
            done(&reports).greeting.outcome(),
            Some(Greeting::ScreenSharing)
        );
    }
}

#[test]
fn checks_of_two_macs_run_at_once() {
    let (one, one_address) = listener();
    let (other, other_address) = listener();
    let (_first, first) = check(&one_address);
    let (_second, second) = check(&other_address);
    // Both are connected before either is greeted.
    let streams = [accept(&one), accept(&other)];
    for mut stream in streams {
        stream.write_all(b"RFB 003.889\n").unwrap();
        assert_eq!(heard(stream), b"");
    }
    done(&first);
    done(&second);
}

/// A window may connect the moment it drops a check.
#[test]
fn a_session_waits_for_a_check_to_close_and_the_mac_to_rest() {
    let (listener, address) = listener();
    let (check, reports) = check(&address);
    let stream = accept(&listener);
    while reports.recv_timeout(PATIENCE).unwrap().tcp == Step::Pending {}
    drop(check);
    let login = Login {
        username: "alex".into(),
        password: "correct horse".to_owned().into(),
        viewer: "Farpane on TEST".into(),
    };
    let session = Session::start(address, login, Mode::Standard.into(), |_| {});
    assert_eq!(heard(stream), b"");
    let closed = Instant::now();
    let next = accept(&listener);
    assert!(closed.elapsed() > Duration::from_millis(800));
    drop(next);
    session.close();
}
