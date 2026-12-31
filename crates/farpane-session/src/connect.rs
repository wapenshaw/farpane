//! Sign-in and the switch to encrypted records.
//!
//! Every failure here ends the connection. Nothing retries with a weaker
//! sign-in or carries on in clear.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

use anyhow::Context;
use farpane_protocol::messages::{self, Answer, Desktop, SessionOffer};
use farpane_protocol::record::{self, InputCipher, Keys, RecordReader, Sealer};
use farpane_protocol::signin::{self, Dialect, Method};
use farpane_protocol::srp::{self, SessionKey};
use farpane_protocol::{Error, Result, read_array};
use socket2::{SockRef, TcpKeepalive};
use zeroize::Zeroizing;

/// How long the network may be still before Windows asks whether the Mac is
/// there.
const ASK_AFTER: Duration = Duration::from_secs(5);
/// How much of a copy Windows may hold until the Mac has it. Less would slow it down
/// on a network with long ways, and more would make a key wait longer.
const UNSENT: usize = 128 << 10;

pub struct Config {
    pub method: Method,
    pub dialect: Dialect,
    /// Hash the user name into the proof. Both reviewed sources leave it out.
    pub name_in_proof: bool,
    pub username: String,
    pub password: Zeroizing<String>,
    /// How long the Mac may stay silent, or take to start encryption.
    pub patience: Duration,
}

/// The connection before encryption.
pub struct Clear {
    reader: BufReader<TcpStream>,
    stream: TcpStream,
    /// Set just before the password proof goes out. From then on a failure may
    /// count against the account.
    pub proof_sent: bool,
}

/// The connection after encryption. There is no way back to [`Clear`].
pub struct Encrypted {
    pub reader: RecordReader<BufReader<TcpStream>>,
    pub writer: Writer,
    pub input: InputCipher,
    pub size: (u16, u16),
}

/// What the Mac says once signed in.
pub struct Opened {
    pub size: (u16, u16),
    pub desktop: Desktop,
    /// Someone else is using the Mac.
    pub offer: Option<SessionOffer>,
}

pub struct Writer {
    stream: TcpStream,
    sealer: Sealer,
    buffer: Vec<u8>,
}

impl Writer {
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        self.buffer.clear();
        self.sealer.seal(message, &mut self.buffer);
        self.stream.write_all(&self.buffer)
    }

    /// Say that nothing more will be sent. The Mac still reads what was.
    pub fn finish(&self) -> io::Result<()> {
        self.stream.shutdown(Shutdown::Write)
    }

    /// For a thread that has much to send. From now on Windows holds only a little of
    /// it, so that a key does not wait long behind that on a slow network.
    pub fn pace(&self) -> io::Result<Pace> {
        SockRef::from(&self.stream).set_send_buffer_size(UNSENT)?;
        self.stream.try_clone().map(Pace)
    }
}

/// Tells when the network takes more.
pub struct Pace(TcpStream);

impl Pace {
    #[cfg(test)]
    pub fn new(stream: TcpStream) -> Self {
        Self(stream)
    }

    /// Wait this long at most. True also once the connection is gone, as sending
    /// then tells why.
    #[cfg(windows)]
    #[allow(unsafe_code)]
    pub fn has_room(&self, wait: Duration) -> bool {
        use std::os::windows::io::AsRawSocket as _;
        use windows::Win32::Networking::WinSock::{POLLWRNORM, SOCKET, WSAPOLLFD, WSAPoll};

        let mut asked = WSAPOLLFD {
            fd: SOCKET(self.0.as_raw_socket() as usize),
            events: POLLWRNORM,
            revents: Default::default(),
        };
        let wait = i32::try_from(wait.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: The socket is open while `self` is borrowed, and the one entry is a
        // local that Windows only uses during the call.
        unsafe { WSAPoll(&raw mut asked, 1, wait) != 0 }
    }

    /// Wait this long at most. True also once the connection is gone, as sending
    /// then tells why.
    #[cfg(unix)]
    #[allow(unsafe_code)]
    pub fn has_room(&self, wait: Duration) -> bool {
        use std::os::fd::AsRawFd as _;

        let mut asked = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        let wait = libc::c_int::try_from(wait.as_millis()).unwrap_or(libc::c_int::MAX);
        // SAFETY: The socket is open while `self` is borrowed, and the one entry is a
        // local that the system only uses during the call.
        let ready = unsafe { libc::poll(&raw mut asked, 1, wait) };
        // A signal that cut the wait short says nothing about room.
        ready != 0
            && !(ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted)
    }
}

impl Clear {
    pub fn new(stream: TcpStream, patience: Duration) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        // Without it, a connection that is gone never ends while there is
        // nothing to send. Windows gives up after 10 of these.
        let alive = TcpKeepalive::new()
            .with_time(ASK_AFTER)
            .with_interval(Duration::from_secs(1));
        SockRef::from(&stream).set_tcp_keepalive(&alive)?;
        // Windows delays the acknowledgment of a single packet. A Mac that waits
        // for it before sending the last piece of an update shows that late.
        #[cfg(windows)]
        SockRef::from(&stream).set_tcp_ack_frequency(1)?;
        stream.set_read_timeout(Some(patience))?;
        stream.set_write_timeout(Some(patience))?;
        Ok(Self {
            reader: BufReader::with_capacity(256 * 1024, stream.try_clone()?),
            stream,
            proof_sent: false,
        })
    }

    /// Sign in with SRP. Returns only after the Mac has proved it knows the
    /// account and has accepted the sign-in.
    pub fn sign_in(
        &mut self,
        config: &Config,
        note: &mut dyn FnMut(String),
    ) -> anyhow::Result<SessionKey> {
        let version: [u8; 12] = self.array().context("reading the Mac's version")?;
        if &version != messages::VERSION {
            let version = String::from_utf8_lossy(&version).trim_end().to_owned();
            return Err(Error::NotScreenSharing(format!("it answered {version:?}")).into());
        }
        self.stream.write_all(messages::VERSION)?;

        let offered = self.security_types()?;
        note(format!("Sign-in types offered: {offered:?}"));
        config.method.select(&offered)?;

        let (method, dialect) = (config.method, config.dialect);
        let key = match method {
            Method::Srp => None,
            Method::RsaSrp => {
                self.stream.write_all(&signin::key_request())?;
                let key = signin::parse_key(&self.message("key request")?)?;
                let fingerprint: String =
                    key.fingerprint.iter().map(|b| format!("{b:02x}")).collect();
                note(format!("Mac RSA key SHA-256 (for Gate G): {fingerprint}"));
                Some(key)
            }
        };
        let hello = signin::hello(method, dialect, &config.username, key.as_ref())?;
        self.stream.write_all(&hello)?;

        let challenge = signin::parse_challenge(method, &self.message("user name")?)?;
        note(format!(
            "SRP challenge: {}-byte group, {} iterations, options {:?}",
            challenge.prime.len(),
            challenge.iterations,
            challenge.options
        ));
        let identity = if config.name_in_proof {
            config.username.as_str()
        } else {
            ""
        };
        let response = srp::respond(&challenge, &config.password, identity)?;
        let proof = signin::proof(method, dialect, &challenge, &response)?;
        self.proof_sent = true;
        self.stream.write_all(&proof)?;

        let server_proof = signin::parse_server_proof(method, &self.message("password")?)?;
        let session_key = response.verify(&server_proof)?;
        match u32::from_be_bytes(self.array().context("reading the sign-in result")?) {
            0 => Ok(session_key),
            code => Err(Error::SignInRefused {
                step: "result",
                code,
            }
            .into()),
        }
    }

    /// Ask for encryption and wait for the key.
    pub fn encrypt(
        mut self,
        session_key: &SessionKey,
        patience: Duration,
        note: &mut dyn FnMut(String),
    ) -> anyhow::Result<Encrypted> {
        let (size, desktop) = self.open(messages::CLIENT_INIT, note)?;
        if desktop.session_choice_follows() {
            return Err(
                Error::Malformed("a session choice this client did not ask for".into()).into(),
            );
        }
        self.start_encryption(session_key, size, patience)
    }

    /// Ask for the desktop, and for a choice if someone else is using the Mac.
    /// Without an offer, starting encryption would show whatever is on screen.
    pub fn open_with_choice(&mut self, note: &mut dyn FnMut(String)) -> anyhow::Result<Opened> {
        let (size, desktop) = self.open(messages::CLIENT_INIT | messages::OFFER_CHOICE, note)?;
        let offer = if desktop.session_choice_follows() {
            let body = self.short_message().context("reading the Mac's offer")?;
            Some(SessionOffer::parse(&body)?)
        } else {
            None
        };
        Ok(Opened {
            size,
            desktop,
            offer,
        })
    }

    /// Have the Mac ask whoever is using it, and wait for their answer.
    pub fn ask_to_share(&mut self, viewer: &str, wait: Duration) -> anyhow::Result<Answer> {
        self.stream.set_read_timeout(Some(wait))?;
        self.stream.write_all(&messages::ask_to_share(viewer))?;
        let body = self
            .short_message()
            .context("waiting for the person at the Mac")?;
        Ok(Answer::parse(&body)?)
    }

    /// Check that the Mac sends nothing for `time`.
    pub fn stays_silent(&mut self, time: Duration) -> anyhow::Result<()> {
        self.stream.set_read_timeout(Some(time))?;
        match self.reader.fill_buf() {
            Err(error) if is_timeout(&error) => Ok(()),
            Err(error) => Err(error.into()),
            Ok([]) => Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            Ok(_) => anyhow::bail!("the Mac sent data after the refusal"),
        }
    }

    /// A message with a `u16` length, as the session choice uses.
    fn short_message(&mut self) -> anyhow::Result<Vec<u8>> {
        let len = u16::from_be_bytes(self.array()?);
        self.body(len.into(), 1024)
    }

    fn open(
        &mut self,
        client_init: u8,
        note: &mut dyn FnMut(String),
    ) -> anyhow::Result<((u16, u16), Desktop)> {
        self.stream.write_all(&[client_init])?;
        let head: [u8; 24] = self.array().context("reading the desktop's details")?;
        let size = (
            u16::from_be_bytes([head[0], head[1]]),
            u16::from_be_bytes([head[2], head[3]]),
        );
        let len = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
        let desktop = Desktop::parse(&self.body(len, 0x1_0000)?)?;
        note(format!(
            "Desktop {}x{}, control {}, screen capture {}",
            size.0,
            size.1,
            if desktop.observe_only() {
                "refused"
            } else {
                "allowed"
            },
            if desktop.capture_blocked() {
                "blocked"
            } else {
                "allowed"
            },
        ));
        if !desktop.accepts(messages::SET_ENCRYPTION) {
            return Err(
                Error::EncryptionNotStarted("it does not list SetEncryption".into()).into(),
            );
        }
        Ok((size, desktop))
    }

    pub fn start_encryption(
        mut self,
        session_key: &SessionKey,
        size: (u16, u16),
        patience: Duration,
    ) -> anyhow::Result<Encrypted> {
        self.stream.write_all(&messages::start_encryption())?;
        let keys = self.await_key(session_key, patience)?;
        // The deadline shortened the socket's timeout.
        self.stream.set_read_timeout(Some(patience))?;
        Ok(Encrypted {
            reader: RecordReader::new(self.reader, &keys),
            writer: Writer {
                stream: self.stream,
                sealer: Sealer::new(&keys),
                buffer: Vec::new(),
            },
            input: InputCipher::new(&keys),
            size,
        })
    }

    /// The key arrives as a one-rectangle screen update. Only a bell or a
    /// status message may come before it, and those do not extend the deadline.
    fn await_key(&mut self, session_key: &SessionKey, patience: Duration) -> Result<Keys> {
        let refused = |why: String| Error::EncryptionNotStarted(why);
        let deadline = Instant::now() + patience;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(refused(format!("no key arrived within {patience:?}")));
            }
            let step = (|| {
                self.stream.set_read_timeout(Some(left))?;
                let [kind] = self.array()?;
                match kind {
                    0 => {
                        let head: [u8; 15] = self.array()?;
                        let count = u16::from_be_bytes([head[1], head[2]]);
                        let encoding = i32::from_be_bytes([head[11], head[12], head[13], head[14]]);
                        if count != 1 || encoding != messages::ENCODING_REKEY {
                            return Ok(Err(refused(format!(
                                "it sent {count} unencrypted rectangle(s), encoding {encoding:#x}"
                            ))));
                        }
                        let body: [u8; record::REKEY_LEN] = self.array()?;
                        Ok(Ok(Some(record::unwrap_rekey(session_key, &body))))
                    }
                    2 => Ok(Ok(None)),
                    0x14 => {
                        let [_, high, low] = self.array()?;
                        let len = u16::from_be_bytes([high, low]);
                        io::copy(&mut self.reader.by_ref().take(len.into()), &mut io::sink())?;
                        Ok(Ok(None))
                    }
                    kind => Ok(Err(refused(format!(
                        "it sent unencrypted message {kind:#04x}"
                    )))),
                }
            })();
            match step {
                Ok(Ok(Some(keys))) => return Ok(keys),
                Ok(Ok(None)) => {}
                Ok(Err(error)) => return Err(error),
                Err(error) if is_timeout(&error) => {
                    return Err(refused(format!("no key arrived within {patience:?}")));
                }
                Err(error) => return Err(refused(describe(&error))),
            }
        }
    }

    fn security_types(&mut self) -> anyhow::Result<Vec<u8>> {
        let [count] = self.array().context("reading the sign-in types")?;
        if count > 0 {
            let mut types = vec![0; count.into()];
            self.reader.read_exact(&mut types)?;
            return Ok(types);
        }
        // A reason may follow, though not every Mac sends one.
        let reason = self
            .array()
            .map_err(anyhow::Error::from)
            .and_then(|len| self.body(u32::from_be_bytes(len), 4096));
        let reason = reason.map_or_else(
            |_| "no reason given".into(),
            |text| String::from_utf8_lossy(&text).into_owned(),
        );
        Err(Error::Refused(reason).into())
    }

    /// One sign-in message. `step` names what the Mac is answering.
    fn message(&mut self, step: &'static str) -> anyhow::Result<Vec<u8>> {
        let len = self
            .array()
            .with_context(|| format!("waiting for the Mac to answer the {step}"))?;
        match u32::from_be_bytes(len) {
            code if code < signin::MIN_MESSAGE => Err(Error::SignInRefused { step, code }.into()),
            len => self.body(len, signin::MAX_MESSAGE),
        }
    }

    fn body(&mut self, len: u32, limit: u32) -> anyhow::Result<Vec<u8>> {
        if len > limit {
            return Err(Error::Malformed(format!(
                "a {len}-byte message where at most {limit} bytes are expected"
            ))
            .into());
        }
        let mut body = vec![0; len as usize];
        self.reader.read_exact(&mut body)?;
        Ok(body)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        read_array(&mut self.reader)
    }
}

pub fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

/// Say what a connection error means, since the system's wording differs.
pub fn describe(error: &io::Error) -> String {
    match error.kind() {
        _ if is_timeout(error) => "the Mac stopped answering".into(),
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => "the Mac closed the connection".into(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// A sender and the Mac's end of its connection, which reads nothing by itself.
    fn pair() -> (Pace, TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        SockRef::from(&listener)
            .set_recv_buffer_size(UNSENT)
            .unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        SockRef::from(&stream).set_send_buffer_size(UNSENT).unwrap();
        stream.set_nonblocking(true).unwrap();
        (Pace::new(stream.try_clone().unwrap()), stream, peer)
    }

    /// Send until there has been no room for a while, as the system goes on moving
    /// what it holds to the other end for a moment.
    fn fill(pace: &Pace, mut stream: &TcpStream) {
        let until = Instant::now() + Duration::from_secs(10);
        let part = [0; 16 << 10];
        let mut sent = 0;
        while pace.has_room(Duration::from_millis(250)) {
            assert!(
                Instant::now() < until && sent < 64 << 20,
                "there is still room after {sent} bytes"
            );
            match stream.write(&part) {
                Ok(more) => sent += more,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("after {sent} bytes: {}", error.kind()),
            }
        }
    }

    #[test]
    fn there_is_no_room_while_the_mac_reads_nothing_and_room_again_once_it_does() {
        let (pace, stream, mut peer) = pair();
        assert!(pace.has_room(Duration::from_secs(5)));
        fill(&pace, &stream);
        let wait = Duration::from_millis(100);
        let began = Instant::now();
        assert!(!pace.has_room(wait));
        assert!(began.elapsed() >= wait / 2, "it did not wait");

        peer.set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let mut part = vec![0; 64 << 10];
        let mut read = 0;
        while !pace.has_room(Duration::ZERO) {
            assert!(
                Instant::now() < until,
                "still no room after the Mac read {read} bytes"
            );
            match peer.read(&mut part) {
                Ok(more) => read += more,
                Err(error) if is_timeout(&error) => {}
                Err(error) => panic!("after {read} bytes: {}", error.kind()),
            }
        }
    }

    #[test]
    fn a_connection_that_is_gone_counts_as_room_so_that_sending_tells_why() {
        let (pace, stream, peer) = pair();
        fill(&pace, &stream);
        // With data that it has not read, closing resets the connection.
        drop(peer);
        assert!(pace.has_room(Duration::from_secs(5)));
    }
}
