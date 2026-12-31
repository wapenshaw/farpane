//! Has a process of its own, as this cannot be undone.

use std::net::TcpListener;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use farpane_session::{Address, Event, Login, Mode, Session, address};

#[test]
fn nothing_beyond_this_pc_is_reached() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let at = |host: &str| format!("{host}:{port}").parse::<Address>().unwrap();
    address::stay_here();
    for host in ["127.0.0.1", "localhost"] {
        assert!(at(host).connect().is_ok(), "{host}");
    }
    // Numbers that nobody has, a name that would be looked up, and every address of this
    // PC but the ones that lead only to itself.
    let hosts = [
        "192.0.2.10",
        "[2001:db8::4]",
        "0.0.0.0",
        "studio.example.test",
    ];
    for host in [&hosts[..], &["localhost.example.test"]].concat() {
        let began = Instant::now();
        let why = format!("{:#}", at(host).connect().unwrap_err());
        assert!(why.contains("only this PC"), "{host}: {why}");
        assert!(began.elapsed() < Duration::from_secs(1), "{host} was tried");
    }

    let login = Login {
        username: "agent".into(),
        password: "none".to_owned().into(),
        viewer: "Farpane".into(),
    };
    let (sender, events) = mpsc::channel();
    let _session = Session::start(
        at("192.0.2.10"),
        login,
        Mode::Standard.into(),
        move |event| {
            let _ = sender.send(event);
        },
    );
    let ended = loop {
        match events.recv_timeout(Duration::from_secs(5)).expect("an end") {
            Event::Ended { why, .. } => break why,
            _ => continue,
        }
    };
    assert!(!ended.is_empty());
}
