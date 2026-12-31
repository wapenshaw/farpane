//! What the tests of whole sessions share. Each file of tests is a program of its own,
//! and does not use all of it.

use std::net::SocketAddr;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use fake_mac::{Seen, USER};
use farpane_session::{Address, Event, Login, Options, Session};

/// A session with its events, and the scripted Mac that it is connected to.
#[allow(dead_code, reason = "files.rs owns its session in a separate fixture")]
pub type Connected = (Session, Receiver<Event>, JoinHandle<Seen>);

/// Connect to the scripted Mac there.
#[allow(
    dead_code,
    reason = "video.rs and observed.rs call start_with directly"
)]
pub fn start(at: SocketAddr, password: &str, options: Options) -> (Session, Receiver<Event>) {
    start_with(at, password, options, |event, events| {
        let _ = events.send(event);
    })
}

/// The same, for a test that does something as an event comes. `hears` passes it on.
pub fn start_with(
    at: SocketAddr,
    password: &str,
    options: Options,
    hears: impl Fn(Event, &Sender<Event>) + Send + 'static,
) -> (Session, Receiver<Event>) {
    let address = Address {
        host: at.ip().to_string(),
        port: at.port(),
    };
    let login = Login {
        username: USER.into(),
        password: password.to_owned().into(),
        viewer: "Farpane on TEST".into(),
    };
    let (sender, events) = mpsc::channel();
    let session = Session::start(address, login, options, move |event| hears(event, &sender));
    (session, events)
}

/// Close the session, and say what the Mac has seen of it.
pub fn close(session: &Session, mac: JoinHandle<Seen>) -> Seen {
    session.close();
    mac.join().expect("the fake Mac's own checks")
}
