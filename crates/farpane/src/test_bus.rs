//! For tests of what talks to a service on the session bus: two ends of a socket, with no
//! bus and no desktop. The test plays the services at the other end.

use std::future::poll_fn;
use std::os::unix::net::UnixStream;
use std::pin::Pin;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use zbus::export::futures_core::Stream as _;
use zbus::message::Type;
use zbus::zvariant::DynamicType;
use zbus::{Connection, Guid, Message, MessageStream};

use crate::block_on::within;

const WITHIN: Duration = Duration::from_secs(10);

/// The end that plays the services.
pub struct Peer {
    bus: Connection,
    messages: MessageStream,
}

/// The end that is under test, and the other one.
pub fn pair() -> (Connection, Peer) {
    let (ours, theirs) = UnixStream::pair().expect("a pair of sockets");
    let serves = thread::spawn(move || {
        let messages = zbus::connection::Builder::unix_stream(theirs)
            .server(Guid::generate())
            .p2p()
            .build_message_stream();
        let messages = within(WITHIN, messages).expect("in time").expect("a peer");
        let bus = Connection::from(&messages);
        Peer { bus, messages }
    });
    let ours = zbus::connection::Builder::unix_stream(ours)
        .p2p()
        .method_timeout(WITHIN)
        .build();
    let ours = within(WITHIN, ours)
        .expect("in time")
        .expect("a connection");
    (ours, serves.join().expect("the other end"))
}

impl Peer {
    /// The next method call, or None once the other end is gone.
    pub fn call(&mut self) -> Option<Message> {
        loop {
            let next = poll_fn(|cx| Pin::new(&mut self.messages).poll_next(cx));
            let message = within(WITHIN, next).expect("a call or the end")?.ok()?;
            if message.header().message_type() == Type::MethodCall {
                return Some(message);
            }
        }
    }

    pub fn reply<B: Serialize + DynamicType>(&self, to: &Message, body: &B) {
        let header = to.header();
        let reply = self.bus.reply(&header, body);
        within(WITHIN, reply).expect("in time").expect("replied");
    }

    /// As a bus does for what nobody offers.
    pub fn refuse(&self, to: &Message) {
        let name = "org.freedesktop.DBus.Error.ServiceUnknown";
        let header = to.header();
        let error = self.bus.reply_error(&header, name, &"there is none");
        within(WITHIN, error).expect("in time").expect("refused");
    }

    pub fn signal<B: Serialize + DynamicType>(&self, name: &str, member: &str, body: &B) {
        // The paths of the services here all follow from their names.
        let path = format!("/{}", name.replace('.', "/"));
        let signal = self.bus.emit_signal(None::<()>, path, name, member, body);
        within(WITHIN, signal).expect("in time").expect("sent");
    }
}
