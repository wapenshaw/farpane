//! The ports that High Performance's video and sound come through.

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use socket2::{Domain, Protocol, Socket as RawSocket, Type};

/// A keyframe arrives in one burst, larger than the usual buffer.
const BUFFER: usize = 8 << 20;
/// Datagrams that may wait for one session, about what the socket itself holds.
/// One that falls further behind loses the newest, as a full socket would.
const WAITING: usize = 8192;
/// How long a socket that was just given up may take to be free again. Its thread
/// can be the last to let go of it, a moment after its last session.
const FREED_BY: Duration = Duration::from_millis(250);

/// The socket for each local address and port, while a session uses it. Windows
/// gives each packet to one socket only, so two sessions to two Macs cannot each
/// bind the same port. They share one socket instead.
static SOCKETS: Mutex<Vec<Weak<Socket>>> = Mutex::new(Vec::new());

/// The port a Mac sends to is the one named to it, so it is bound here as well.
/// One socket serves every session that uses this local address and port.
struct Socket {
    socket: UdpSocket,
    local: SocketAddr,
    /// Each session's Mac, and the queue to its session.
    sessions: Mutex<Vec<(SocketAddr, SyncSender<Vec<u8>>)>>,
}

/// A session's port: what its Mac sends, and where its reports go.
pub struct Port {
    socket: Arc<Socket>,
    mac: SocketAddr,
    inbox: Receiver<Vec<u8>>,
}

impl Port {
    pub fn open((local, mac): (SocketAddr, SocketAddr), port: u16) -> anyhow::Result<Self> {
        let with_port = |mut address: SocketAddr| {
            address.set_port(port);
            address
        };
        let (local, mac) = (with_port(local), with_port(mac));
        let socket = shared(local, port)?;
        let (queue, inbox) = mpsc::sync_channel(WAITING);
        {
            let mut sessions = socket.sessions.lock().expect("no holder panics");
            anyhow::ensure!(
                !sessions.iter().any(|(peer, _)| same(peer, &mac)),
                "UDP port {port} is already used for a session to this Mac"
            );
            sessions.push((mac, queue));
        }
        Ok(Self { socket, mac, inbox })
    }

    /// Reports are sent again anyway, and may fail before the Mac listens.
    pub fn send(&self, report: &[u8]) {
        let _ = self.socket.socket.send_to(report, self.mac);
    }

    /// As if Windows could not read the socket any more.
    #[cfg(test)]
    pub fn give_up(&self) {
        give_up(&self.socket);
    }

    /// One datagram from the Mac, or `None` after a short wait if none came yet.
    pub fn receive(&self) -> io::Result<Option<Vec<u8>>> {
        match self.inbox.recv_timeout(Duration::from_micros(500)) {
            Ok(data) => Ok(Some(data)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                Err(io::Error::other("the UDP port stopped receiving"))
            }
        }
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        let mac = self.mac;
        let mut sessions = self.socket.sessions.lock().expect("no holder panics");
        sessions.retain(|(peer, _)| !same(peer, &mac));
    }
}

/// Whether both are the same Mac's port. The other parts of an IPv6 address may
/// differ between what was connected to and what a packet says.
fn same(a: &SocketAddr, b: &SocketAddr) -> bool {
    (a.ip(), a.port()) == (b.ip(), b.port())
}

/// The socket for this local address and port, which is opened if no session
/// uses it yet.
fn shared(local: SocketAddr, port: u16) -> anyhow::Result<Arc<Socket>> {
    let mut sockets = SOCKETS.lock().expect("no holder panics");
    sockets.retain(|socket| socket.strong_count() > 0);
    let open = sockets
        .iter()
        .filter_map(Weak::upgrade)
        .find(|socket| socket.local == local);
    if let Some(socket) = open {
        return Ok(socket);
    }
    let raw = RawSocket::new(Domain::for_address(local), Type::DGRAM, Some(Protocol::UDP))?;
    raw.set_recv_buffer_size(BUFFER)?;
    let began = Instant::now();
    while let Err(error) = raw.bind(&local.into()) {
        if error.kind() != io::ErrorKind::AddrInUse || began.elapsed() > FREED_BY {
            return Err(error).with_context(|| {
                format!("opening UDP port {port}, which another program may be using")
            });
        }
        thread::sleep(Duration::from_millis(1));
    }
    // No read timeout: on Windows a packet that arrives as one runs out is lost.
    raw.set_nonblocking(true)?;
    let socket = Arc::new(Socket {
        socket: raw.into(),
        local,
        sessions: Mutex::new(Vec::new()),
    });
    let weak = Arc::downgrade(&socket);
    thread::spawn(move || receive(weak));
    sockets.push(Arc::downgrade(&socket));
    Ok(socket)
}

/// Reads the socket and hands each datagram on to the session of its Mac, until
/// no session uses the socket.
fn receive(socket: Weak<Socket>) {
    let mut buffer = vec![0; 65_536];
    while let Some(open) = socket.upgrade() {
        match open.socket.recv_from(&mut buffer) {
            Ok((len, from)) => open.hand_on(from, &buffer[..len]),
            Err(error) => match error.kind() {
                io::ErrorKind::WouldBlock => {
                    drop(open);
                    thread::sleep(Duration::from_micros(500));
                }
                // Windows reports here that an earlier report found no one listening yet.
                io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused => {}
                _ => {
                    log::error!("the UDP socket stopped: {error}");
                    return give_up(&open);
                }
            },
        }
    }
}

/// No later session gets this socket, and those it has see that their queue has ended.
/// Once they have let go of it, its port can be opened again.
fn give_up(socket: &Arc<Socket>) {
    let mut sockets = SOCKETS.lock().expect("no holder panics");
    sockets.retain(|other| !std::ptr::eq(other.as_ptr(), Arc::as_ptr(socket)));
    drop(sockets);
    socket.sessions.lock().expect("no holder panics").clear();
}

impl Socket {
    /// Queue a datagram for the session of its sender. Never waits, so the lock
    /// is held only briefly.
    fn hand_on(&self, from: SocketAddr, data: &[u8]) {
        let sessions = self.sessions.lock().expect("no holder panics");
        if let Some((_, queue)) = sessions.iter().find(|(peer, _)| same(peer, &from)) {
            let _ = queue.try_send(data.to_vec());
        }
    }
}

/// True once every `interval`, starting now.
pub struct Every {
    interval: Duration,
    last: Option<Instant>,
}

impl Every {
    pub fn new(interval: Duration) -> Self {
        let last = None;
        Self { interval, last }
    }

    pub fn due(&mut self, now: Instant) -> bool {
        let due = self
            .last
            .is_none_or(|last| now.duration_since(last) >= self.interval);
        if due {
            self.last = Some(now);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    fn address(last: u8, port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::new(127, 0, 0, last), port))
    }

    /// The next datagram, for which it waits a while.
    fn next(port: &Port) -> Vec<u8> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline, "no packet came");
            if let Some(data) = port.receive().unwrap() {
                return data;
            }
        }
    }

    /// Two Macs on different addresses that name the same port, and two sessions
    /// to them on one local address. Each session gets only its own Mac's packets.
    #[test]
    fn two_macs_that_name_the_same_port_share_it_here() {
        let mac_a = UdpSocket::bind(address(2, 0)).unwrap();
        let port = mac_a.local_addr().unwrap().port();
        let mac_b = UdpSocket::bind(address(3, port)).unwrap();
        let local = address(1, 0);
        let (a, b) = (
            Port::open((local, address(2, 0)), port).unwrap(),
            Port::open((local, address(3, 0)), port).unwrap(),
        );
        mac_a.send_to(b"from a", address(1, port)).unwrap();
        mac_b.send_to(b"from b", address(1, port)).unwrap();
        assert_eq!(next(&a), b"from a");
        assert_eq!(next(&b), b"from b");

        // Reports go back to the Mac of their session.
        a.send(b"report a");
        let mut answer = [0; 64];
        let (len, _) = mac_a.recv_from(&mut answer).unwrap();
        assert_eq!(&answer[..len], b"report a");

        // Closing one session leaves the other one working.
        drop(a);
        mac_b.send_to(b"still b", address(1, port)).unwrap();
        assert_eq!(next(&b), b"still b");
    }

    #[test]
    fn a_port_whose_socket_stopped_can_be_opened_again() {
        let mac = UdpSocket::bind(address(5, 0)).unwrap();
        let port = mac.local_addr().unwrap().port();
        let open = || Port::open((address(1, 0), address(5, 0)), port).unwrap();
        let first = open();
        first.give_up();
        assert!(first.receive().is_err());
        drop(first);
        let second = open();
        mac.send_to(b"again", address(1, port)).unwrap();
        assert_eq!(next(&second), b"again");
    }

    /// A new limit closes the port and opens it again at once, while packets come.
    #[test]
    fn a_port_opens_again_at_once_while_its_mac_still_sends() {
        let mac = UdpSocket::bind(address(4, 0)).unwrap();
        let port = mac.local_addr().unwrap().port();
        let (stop, stopped) = mpsc::channel::<()>();
        let sender = thread::spawn(move || {
            while stopped.try_recv() == Err(mpsc::TryRecvError::Empty) {
                let _ = mac.send_to(&[7; 1200], address(1, port));
            }
        });
        for _ in 0..500 {
            let open = Port::open((address(1, 0), address(4, 0)), port);
            let _ = open.expect("the port").receive();
        }
        drop(stop);
        sender.join().unwrap();
    }
}
