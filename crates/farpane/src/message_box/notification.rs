//! Messages on Linux, through the desktop's notification service on the session bus. The
//! notification is critical and does not expire. A question has two buttons, and only a
//! press of one of them answers it.
//!
//! Where there is no bus or no service, where it cannot show buttons for a question, and
//! where it goes while Farpane waits, nothing was shown. The text then goes to the error
//! output. It can name a Mac, so it is never logged.

use std::collections::HashMap;
use std::future::poll_fn;
use std::io::Write as _;
use std::pin::Pin;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use zbus::export::futures_core::Stream as _;
use zbus::message::Type;
use zbus::zvariant::DynamicType;
use zbus::{Connection, Message, MessageStream, Variant};

use super::{Answer, Asks};
use crate::block_on::{block_on, within};

/// The name of the service, and of its interface.
const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const BUS: &str = "org.freedesktop.DBus";
/// How long the bus has for the connection, and the service for each call. The user has as
/// long as they like.
const LIMIT: Duration = Duration::from_secs(10);
/// How often a question is asked that the user closes without pressing a button.
const ASKS: usize = 3;
/// Messages that may wait to be read. The service tells every program about the
/// notifications of all of them.
const QUEUED: usize = 1024;
/// The buttons of the question, as `running.rs` puts it: what each is, and what it says.
const BUTTONS: [&str; 4] = ["yes", "Try again", "no", "Close without saving"];
/// How a service says that the user closed a notification.
const DISMISSED: u32 = 2;

/// Show this until the user answers. None if nothing did.
pub fn show(text: &str, asks: Asks) -> Option<Answer> {
    // A test never reaches the bus of whoever runs it.
    let bus = if cfg!(test) { None } else { connect() };
    let answer = bus.and_then(|bus| on(&bus, text, asks));
    if answer.is_none() {
        // A closed terminal must not end Farpane.
        let _ = writeln!(std::io::stderr(), "Farpane: {text}");
        log::warn!("no notification got an answer, so the message went to the error output");
    }
    answer
}

fn connect() -> Option<Connection> {
    let bus = zbus::connection::Builder::session()
        .max_queued(QUEUED.try_into().expect("not zero"))
        .method_timeout(LIMIT)
        .build();
    within(LIMIT, bus)?.ok()
}

/// The same on this bus.
fn on(bus: &Connection, text: &str, asks: Asks) -> Option<Answer> {
    // The connection to the bus is read by threads of its own.
    let park = || {
        thread::park();
        true
    };
    block_on(ask(bus, text, asks), park)?
}

async fn call<B: Serialize + DynamicType>(
    bus: &Connection,
    name: &str,
    path: &str,
    method: &str,
    body: &B,
) -> Option<Message> {
    let reply = bus.call_method(Some(name), path, Some(name), method, body);
    reply.await.ok()
}

async fn ask(bus: &Connection, text: &str, asks: Asks) -> Option<Answer> {
    // Before anything is asked for, so that nothing it says is missed.
    let mut messages = MessageStream::from(bus);
    let rules = [
        format!("type='signal',sender='{SERVICE}',interface='{SERVICE}',path='{PATH}'"),
        format!("type='signal',sender='{BUS}',member='NameOwnerChanged',arg0='{SERVICE}'"),
    ];
    for rule in rules {
        call(bus, BUS, "/org/freedesktop/DBus", "AddMatch", &rule).await?;
    }
    // This also starts a service that the bus starts when it is first asked.
    let can = call(bus, SERVICE, PATH, "GetCapabilities", &()).await?;
    let can: Vec<String> = can.body().deserialize().ok()?;
    let has = |what: &str| can.iter().any(|can| can == what);
    if asks == Asks::YesOrNo && !has("actions") {
        return None;
    }
    // Names of Macs can hold what markup would take for its own.
    let text = match has("body-markup") {
        true => escaped(text),
        false => text.to_owned(),
    };
    let buttons: &[&str] = match asks {
        Asks::Nothing => &[],
        Asks::YesOrNo => &BUTTONS,
    };
    let tries = match asks {
        Asks::Nothing => 1,
        Asks::YesOrNo => ASKS,
    };
    for _ in 0..tries {
        let hints = HashMap::from([("urgency", Variant::U8(2))]);
        let what = (
            "Farpane",
            0_u32,
            "dialog-warning",
            "Farpane",
            text.as_str(),
            buttons,
            hints,
            0_i32,
        );
        let sent = call(bus, SERVICE, PATH, "Notify", &what).await?;
        let id: u32 = sent.body().deserialize().ok()?;
        loop {
            let next = poll_fn(|cx| Pin::new(&mut messages).poll_next(cx));
            // None once the bus is gone.
            let message = next.await?.ok()?;
            match heard(&message, id) {
                Some(Heard::Pressed(answer)) if asks == Asks::YesOrNo => return Some(answer),
                Some(Heard::Closed(why)) if asks == Asks::Nothing => {
                    return (why == DISMISSED).then_some(Answer::Read);
                }
                // No button was pressed, so it is asked again.
                Some(Heard::Closed(_)) => break,
                Some(Heard::Gone) => return None,
                _ => {}
            }
        }
    }
    None
}

/// What a signal says about the notification that is waited for.
enum Heard {
    Pressed(Answer),
    Closed(u32),
    /// The service is gone, or another one has taken its place.
    Gone,
}

fn heard(message: &Message, id: u32) -> Option<Heard> {
    let header = message.header();
    if header.message_type() != Type::Signal {
        return None;
    }
    let (interface, member) = (header.interface()?.as_str(), header.member()?.as_str());
    let body = message.body();
    match (interface, member) {
        (BUS, "NameOwnerChanged") => {
            let (name, old, _): (String, String, String) = body.deserialize().ok()?;
            (name == SERVICE && !old.is_empty()).then_some(Heard::Gone)
        }
        (SERVICE, "ActionInvoked") => {
            let (of, button): (u32, String) = body.deserialize().ok()?;
            let answer = match button.as_str() {
                "yes" => Answer::Yes,
                "no" => Answer::No,
                // Such as a click beside the buttons.
                _ => return None,
            };
            (of == id).then_some(Heard::Pressed(answer))
        }
        (SERVICE, "NotificationClosed") => {
            let (of, why): (u32, u32) = body.deserialize().ok()?;
            (of == id).then_some(Heard::Closed(why))
        }
        _ => None,
    }
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests;
