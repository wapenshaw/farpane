//! On Linux the desktop is asked, through `org.freedesktop.ScreenSaver` on the session
//! bus, to start no screen saver. How far that also keeps the PC from sleeping is the
//! desktop's to say. The request holds until it is taken back, or until the connection
//! that made it goes, so also when Farpane ends.
//!
//! A thread of its own talks to the bus, one request after the other, so nothing waits for
//! it where the windows are. Where there is no bus or no such service, the PC may sleep.

use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use zbus::Connection;

use crate::block_on::within;

/// The name of the service, and of its interface.
const SERVICE: &str = "org.freedesktop.ScreenSaver";
const PATH: &str = "/org/freedesktop/ScreenSaver";
/// How long the bus has for the connection, and the service for each call.
const LIMIT: Duration = Duration::from_secs(10);

/// Asks for this PC to stay awake, or lets go. It does not wait for the answer.
pub fn request(awake: bool) {
    static THERE: OnceLock<Option<Sender<bool>>> = OnceLock::new();
    let requests = THERE.get_or_init(|| {
        let (sender, requests) = mpsc::channel();
        let serves = move || serve(&requests, connect);
        let thread = thread::Builder::new().name("keep-awake".into());
        thread.spawn(serves).ok().map(|_| sender)
    });
    if let Some(requests) = requests {
        let _ = requests.send(awake);
    }
}

fn connect() -> Option<Connection> {
    // A test never reaches the bus of whoever runs it.
    if cfg!(test) {
        return None;
    }
    let bus = zbus::connection::Builder::session()
        .method_timeout(LIMIT)
        .build();
    within(LIMIT, bus)?.ok()
}

/// Do what is asked, in the order in which it was.
fn serve(requests: &Receiver<bool>, mut connect: impl FnMut() -> Option<Connection>) {
    // The connection that holds the request, and the number that takes it back.
    let mut held: Option<(Connection, u32)> = None;
    let mut said = false;
    for awake in requests {
        let done = match (awake, held.take()) {
            // Without a number the connection goes, and with it what it may still be given.
            (true, None) => connect().and_then(|bus| {
                let cookie = inhibit(&bus)?;
                held = Some((bus, cookie));
                Some(())
            }),
            (false, Some((bus, cookie))) => release(&bus, cookie),
            (_, as_it_is) => {
                held = as_it_is;
                Some(())
            }
        };
        if done.is_none() && !std::mem::replace(&mut said, true) {
            log::info!("the desktop's screen saver service did not take the request");
        }
    }
}

fn inhibit(bus: &Connection) -> Option<u32> {
    let why = ("Farpane", "A Mac's screen is visible");
    let ask = bus.call_method(Some(SERVICE), PATH, Some(SERVICE), "Inhibit", &why);
    within(LIMIT, ask)?.ok()?.body().deserialize().ok()
}

fn release(bus: &Connection, cookie: u32) -> Option<()> {
    let ask = bus.call_method(Some(SERVICE), PATH, Some(SERVICE), "UnInhibit", &cookie);
    within(LIMIT, ask)?.ok().map(drop)
}

#[cfg(test)]
mod tests;
