//! A scripted Mac for one connection.
//!
//! Its sign-in, its records and its media protection are its own: SRP uses num-bigint
//! and the rest is written again here, so that one mistake cannot hide in both. From the
//! client it takes only constants, the reader of clipboard archives and the sizes of the
//! video's strips.
//! The SRP half follows rootshell-vnc's test server (MIT, see
//! THIRD_PARTY_NOTICES.md) and is itself checked against corecrypto vectors.

#![forbid(unsafe_code)]

mod board;
pub mod lab;
pub mod media;
pub mod page;
mod shelf;
pub use board::{Answer, Board};
pub use lab::Lab;
pub use shelf::Shelf;

mod tiles;

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aes::Aes128;
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use farpane_protocol::groups::N4096;
use farpane_protocol::pasteboard as clip;
use flate2::{Compress, Compression, FlushCompress};
use num_bigint::BigUint;
use page::Page;
use rsa::pkcs1::EncodeRsaPublicKey;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

pub const USER: &str = "alex";
pub const PASSWORD: &str = "correct horse";
pub const SIZE: (u16, u16) = (64, 48);
pub const SERVER_OPTIONS: &str = "mda=SHA-512,replay_detection,kdf=SALTED-SHA512-PBKDF2";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    None,
    /// Accept the sign-in without being able to prove knowledge of it.
    WrongProof,
    /// Prove knowledge, then refuse in the final result.
    RefusedResult,
    /// Answer SetEncryption with status messages and never a key.
    NoKey,
    /// Carry on in clear instead of sending a key.
    ClearPicture,
    /// Wrap the new key under something other than the SRP key.
    WrongKey,
    /// Damage the second encrypted record.
    DamagedRecord,
    /// Close the connection where the key should come.
    Hangup,
    /// Send a picture although the person at the Mac refused.
    PictureAfterRefusal,
    /// Say, after the picture, that someone at the Mac ended the session.
    EndedThere,
    /// Reset the connection once the lock keys are read, so that it is cut
    /// just as they go.
    ResetOnLock,
    /// Reset the connection once the client has sent a key, as a Mac that
    /// goes away does.
    ResetAfterKey,
    /// Close the connection in order once the client has sent a key, as a Mac
    /// that logs out does.
    CloseAfterKey,
    /// Reset the connection a moment after the picture, whatever the client does.
    ResetSoon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    /// Small, and still after one change.
    Still,
    /// Gate B's test page.
    Scrolling,
    /// A page of text that scrolls this many times a second, as far as `last`.
    Page {
        size: (u16, u16),
        rate: u32,
        last: u64,
    },
    /// Like `Page`, with a second display beside the one of this size. Both are
    /// sent until the client chooses, unless `stubborn`.
    TwoDisplays {
        size: (u16, u16),
        rate: u32,
        stubborn: bool,
    },
    /// Like `Page`, with these displays beside the one of this size.
    Displays {
        size: (u16, u16),
        others: &'static [(u16, u16)],
        rate: u32,
    },
    /// The upper half changes all the time until the client first turns the
    /// pushes off. The lower half changes at that moment, unannounced.
    Pausing,
    /// Still. Before anything else come a pointer shape, a hidden pointer, the same shape
    /// named again, and where the pointer is.
    Shapes,
}

/// The upper and lower halves of [`Desktop::Pausing`] once it has settled.
pub const SETTLED: [u8; 2] = [0x40, 0xc0];

/// What the client did to this Mac, other than move the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    /// The buttons now down, the click count, and where.
    Buttons(u8, u8, (u16, u16)),
    /// The pointer moved with these buttons down.
    Drag(u8, (u16, u16)),
    Key(u32, bool),
    /// Points across and along, the phase, and where.
    Scroll((i32, i32), u32, (u16, u16)),
    ShowDisplay(u32),
    /// The size of the picture after the client had it scaled.
    Scale((u16, u16)),
}

/// Where the client puts its user name in the first SRP message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hello {
    SecondField,
    FirstField,
    AfterDigestAndGroup,
}

pub struct Script {
    pub offered: Vec<u8>,
    pub group: &'static str,
    pub generator: u8,
    pub hello: Hello,
    pub fault: Fault,
    pub desktop: Desktop,
    /// Someone else is using this Mac. Their answers, in order: true to share.
    pub in_use: Option<Vec<bool>>,
    /// Let the client only watch, whatever it asks for.
    pub observe_only: bool,
    /// Offer High Performance, in this way.
    pub media: Option<media::Script>,
    /// How long a page's Mac takes over each key.
    pub slow_keys: Duration,
    /// While this is set, the Mac sends nothing, not even its heartbeat, but
    /// still reads what the client sends. Set it to go silent, clear it to come
    /// back.
    pub silence: Arc<AtomicBool>,
    /// While this is set, a Mac with a page or a picture that stands still reads
    /// nothing of what the client sends.
    pub deaf: Arc<AtomicBool>,
    /// The Mac's clipboard.
    pub board: Board,
    /// Its files.
    pub shelf: Shelf,
    /// It shows Gate G's page instead of `desktop`.
    pub lab: Option<Arc<Lab>>,
}

impl Default for Script {
    /// What macOS 27.3 does.
    fn default() -> Self {
        Self {
            offered: vec![30, 33, 36, 35],
            group: N4096,
            generator: 5,
            hello: Hello::SecondField,
            fault: Fault::None,
            desktop: Desktop::Still,
            in_use: None,
            observe_only: false,
            media: None,
            slow_keys: Duration::ZERO,
            silence: Arc::default(),
            deaf: Arc::default(),
            board: Board::default(),
            shelf: Shelf::default(),
            lab: None,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub chosen_type: Option<u8>,
    pub options: String,
    /// Bytes the client sent after the scripted fault, which must be none.
    pub after_fault: usize,
    pub moves: Vec<(u16, u16)>,
    pub protected_moves: Vec<(u16, u16)>,
    pub done: Vec<Done>,
    /// Every push interval the client asked for, in order.
    pub intervals: Vec<u32>,
    /// Who the client said it was, each time it asked to share the screen.
    pub requests: Vec<String>,
    /// The client went on to start encryption, which shows the desktop.
    pub started: bool,
    /// The decodable video and the sound this Mac sent over UDP.
    pub video: Vec<u8>,
    pub sound: Vec<(u32, Vec<u8>)>,
    /// Offers to receive those that it took.
    pub offers: u32,
    /// The most the video could take in each of them, in bits a second.
    pub limits: Vec<u32>,
    /// It was asked for a virtual display.
    pub virtual_display: bool,
    /// The virtual display it was asked for after the first, in pixels and in
    /// points.
    pub display: Option<((u16, u16), (u16, u16))>,
    /// The ids of the clipboard requests, and what it turned its own updates
    /// on and off to.
    pub asks: Vec<u32>,
    pub auto_updates: Vec<bool>,
    /// The text the client sent.
    pub texts: Vec<String>,
    /// How many things in `done` had come before each of them.
    pub texts_after: Vec<usize>,
    /// The pictures the client sent, each a PNG, and the same count for each.
    pub pictures: Vec<Vec<u8>>,
    pub pictures_after: Vec<usize>,
    /// How many display changes it was asked for after the first.
    pub changes: u32,
    /// How many of them came before the layout of the one before. Apple's
    /// capture breaks then, so this must stay 0.
    pub overlaps: u32,
    /// How many offers came while the answer to the one before was held back.
    pub offer_overlaps: u32,
    /// The names in each drag from the client, and how many it let go.
    pub drags: Vec<Vec<String>>,
    pub dropped: usize,
    /// How many of its own drags were let go on the Mac.
    pub let_go: usize,
    /// The most copies that went on at once.
    pub most_copies: usize,
    /// The paths and contents of the files that came. A folder ends with a slash.
    pub files: Vec<(String, Vec<u8>)>,
    /// The copies that the client stopped.
    pub stops: Vec<u32>,
}

pub fn start(script: Script) -> (TcpStream, JoinHandle<Seen>) {
    let (address, server) = listen(script);
    (TcpStream::connect(address).unwrap(), server)
}

/// Wait for one client on an address of this computer.
pub fn listen(script: Script) -> (SocketAddr, JoinHandle<Seen>) {
    // Both sides use the same UDP ports, so they need addresses of their own.
    let last = script.media.as_ref().map_or(1, |media| media.host);
    let listener = TcpListener::bind((Ipv4Addr::new(127, 0, 0, last), 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || serve_one(&listener, &script).unwrap());
    (address, server)
}

pub fn serve_one(listener: &TcpListener, script: &Script) -> io::Result<Seen> {
    serve_on(listener.accept()?.0, script)
}

fn serve_on(stream: TcpStream, script: &Script) -> io::Result<Seen> {
    stream.set_nodelay(true)?;
    let mut seen = Seen::default();
    serve(stream, script, &mut seen)?;
    Ok(seen)
}

/// A Mac that takes one connection after another, also while earlier ones go on.
pub struct Busy {
    pub address: SocketAddr,
    taken: Arc<AtomicUsize>,
    ends: mpsc::Receiver<(usize, io::Result<Seen>)>,
    stops: Arc<AtomicBool>,
}

/// Each connection gets the script in its place. Any more than that end at once, and count.
pub fn listen_for(scripts: Vec<Script>) -> Busy {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let (taken, stops) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (ended, ends) = mpsc::channel();
    let (count, stop) = (Arc::clone(&taken), Arc::clone(&stops));
    thread::spawn(move || {
        let mut scripts = scripts.into_iter();
        for number in 0.. {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            if stop.load(Ordering::Relaxed) {
                return;
            }
            count.fetch_add(1, Ordering::Relaxed);
            if let Some(script) = scripts.next() {
                let ended = ended.clone();
                thread::spawn(move || {
                    let _ = ended.send((number, serve_on(stream, &script)));
                });
            }
        }
    });
    Busy {
        address,
        taken,
        ends,
        stops,
    }
}

impl Busy {
    /// How many connections there were.
    pub fn taken(&self) -> usize {
        self.taken.load(Ordering::Relaxed)
    }

    /// What the next connection that ended has seen, and which one it was, counted from 0.
    pub fn ended(&self, patience: Duration) -> Option<(usize, io::Result<Seen>)> {
        self.ends.recv_timeout(patience).ok()
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.stops.store(true, Ordering::Relaxed);
        // It waits for this.
        let _ = TcpStream::connect(self.address);
    }
}

fn serve(mut stream: TcpStream, script: &Script, seen: &mut Seen) -> io::Result<()> {
    stream.write_all(b"RFB 003.889\n")?;
    assert_eq!(&read::<12>(&mut stream)?, b"RFB 003.889\n");
    stream.write_all(&[script.offered.len() as u8])?;
    stream.write_all(&script.offered)?;
    let Ok([chosen]) = read::<1>(&mut stream) else {
        return Ok(()); // the client left without choosing
    };
    seen.chosen_type = Some(chosen);

    let server = SrpServer::new(
        BigUint::parse_bytes(script.group.as_bytes(), 16).unwrap(),
        script.generator,
        (0..32).collect(),
        PASSWORD,
        1000,
    );
    let session_key = match chosen {
        36 => {
            check_hello(&message(&mut stream)?, script.hello);
            stream.write_all(&prefixed(&server.challenge()))?;
            let proof = message(&mut stream)?;
            let Some((reply, key)) = answer(&server, &proof, script, seen) else {
                return refuse(stream);
            };
            stream.write_all(&prefixed(&reply))?;
            key
        }
        33 => {
            let private = rsa::PrivateKey::new(&mut rand::rng(), 2048).unwrap();
            let der = private.to_public_key().to_pkcs1_der().unwrap();
            let request = message(&mut stream)?;
            assert_eq!(request, b"\x01\x00RSA1\0\0\0\0");
            let mut reply = vec![0, 1];
            reply.extend_from_slice(&prefixed(der.as_bytes()));
            reply.push(0);
            stream.write_all(&prefixed(&reply))?;

            let sealed = envelope(&message(&mut stream)?);
            let hello = private.decrypt(rsa::Pkcs1v15Encrypt, &sealed).unwrap();
            check_hello(&hello, script.hello);
            stream.write_all(&prefixed(&enveloped(&server.challenge())))?;
            let proof = envelope(&message(&mut stream)?);
            let Some((reply, key)) = answer(&server, &proof, script, seen) else {
                return refuse(stream);
            };
            stream.write_all(&prefixed(&enveloped(&reply)))?;
            key
        }
        other => panic!("the client chose sign-in type {other}"),
    };
    if script.fault == Fault::WrongProof {
        let _ = stream.write_all(&[0; 4]);
        seen.after_fault = drain(&stream);
        return Ok(());
    }
    if script.fault == Fault::RefusedResult {
        stream.write_all(&[0, 0, 0, 1])?;
        seen.after_fault = drain(&stream);
        return Ok(());
    }
    stream.write_all(&[0; 4])?;

    let [client_init] = read(&mut stream)?;
    assert_eq!(client_init & !0x40, 0x81);
    let answers = script.in_use.as_ref().filter(|_| client_init & 0x40 != 0);
    let mut init = [SIZE.0.to_be_bytes(), SIZE.1.to_be_bytes()].concat();
    init.extend_from_slice(&[0; 16]);
    let flags = if answers.is_some() { 0x56 } else { 0x52 } | u8::from(script.observe_only);
    let mut name = vec![0, 0, 0, 0, 0, flags, 0xbf, 0xf6, 0xe7, 0x2f, 0xec];
    name.resize(22, 0);
    name.extend_from_slice(b"Fake Mac");
    init.extend_from_slice(&prefixed(&name));
    stream.write_all(&init)?;
    if let Some(answers) = answers
        && !session_choice(&mut stream, answers, script.fault, seen)?
    {
        return Ok(());
    }
    let Ok(prelude) = read::<90>(&mut stream) else {
        return Ok(()); // the client left without starting
    };
    check_prelude(&prelude);
    seen.started = true;

    stream.write_all(&status(4))?;
    match script.fault {
        Fault::NoKey => {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(5) && stream.write_all(&status(4)).is_ok()
            {
                thread::sleep(Duration::from_millis(50));
            }
            seen.after_fault = drain(&stream);
            return Ok(());
        }
        Fault::ClearPicture => {
            stream.write_all(&rectangle((0, 0, 1, 1), 0, &[1, 2, 3, 0]))?;
            seen.after_fault = drain(&stream);
            return Ok(());
        }
        Fault::Hangup => return Ok(()),
        _ => {}
    }
    let (key, iv) = ([0x5a; 16], [0xc3; 16]);
    let wrap = if script.fault == Fault::WrongKey {
        [0; 16]
    } else {
        session_key
    };
    let wrap = Aes128::new(&wrap.into());
    let mut body = vec![0, 0, 0, 1];
    for half in [key, iv] {
        let mut block = half.into();
        wrap.encrypt_block(&mut block);
        body.extend_from_slice(&block);
    }
    stream.write_all(&rectangle((0, 0, 0, 0), 0x44f, &body))?;
    if let Some(lab) = &script.lab {
        lab.connected();
    }
    if let Some(media) = &script.media {
        return media::desktop(stream, key, iv, media, script.lab.clone(), seen);
    }
    if let Some(lab) = &script.lab {
        return lab_desktop(stream, key, iv, lab);
    }
    let (displays, rate, last) = match script.desktop {
        Desktop::Still | Desktop::Shapes => return desktop_with(stream, key, iv, script, seen),
        Desktop::Scrolling => return scrolling_desktop(stream, key, iv, seen),
        Desktop::Pausing => return pausing_desktop(stream, key, iv, seen),
        Desktop::Page { size, rate, last } => (Displays::new(size, None, false), rate, last),
        Desktop::TwoDisplays {
            size,
            rate,
            stubborn,
        } => {
            let displays = Displays::new(size, Some(Displays::SECOND), stubborn);
            (displays, rate, u64::MAX)
        }
        Desktop::Displays { size, others, rate } => {
            let displays = Displays::new(size, others.iter().copied(), false);
            (displays, rate, u64::MAX)
        }
    };
    page_desktop(stream, key, iv, (displays, rate, last), script, seen)
}

/// Gate G's page as pixels, which go out when asked for, and as they change once
/// the client has them pushed.
fn lab_desktop(stream: TcpStream, key: [u8; 16], iv: [u8; 16], lab: &Lab) -> io::Result<()> {
    let (mut outgoing, incoming) = Records::both_ways(stream, key, iv);
    outgoing.body_len = 60_000;
    let received = receive_all(incoming, Arc::default());
    let cipher = Aes128::new(&key.into());
    let mut deflater = Compress::new(Compression::fast(), true);
    let (width, height) = lab.size;
    let (mut asked, mut pushing, mut heartbeat) = (false, false, Instant::now());
    let mut sent = outgoing.send(&layout(lab.size, 0x4));
    while sent.is_ok() {
        for message in lab.outbox() {
            sent = sent.and(outgoing.send(&message));
        }
        match received.recv_timeout(Duration::from_millis(5)) {
            Ok(message) => {
                match message[0] {
                    3 => asked |= message[1] == 0,
                    9 => pushing = message[4..8] != [0xff; 4],
                    _ => {}
                }
                lab.hears(&message, &cipher, lab.size);
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if std::mem::take(&mut asked) || pushing && lab.changed() {
            let area = (0, 0, width, height);
            let picture = zlib_rectangle(&mut deflater, area, &lab.picture(lab.size));
            sent = sent.and(outgoing.send(&picture));
            lab.showing();
        } else if heartbeat.elapsed() > Duration::from_secs(2) {
            heartbeat = Instant::now();
            sent = sent.and(outgoing.send(&status(4)));
        }
    }
    Ok(())
}

/// The displays of a page's Mac, and what the client chose of them.
struct Displays {
    main: (u16, u16),
    /// From left to right, beside the main one.
    others: Vec<(u16, u16)>,
    /// Whether the client's choices do nothing.
    stubborn: bool,
    shown: u32,
    scale: f64,
}

impl Displays {
    const MAIN: u32 = 4;
    const SECOND: (u16, u16) = (640, 400);

    fn new(main: (u16, u16), others: impl IntoIterator<Item = (u16, u16)>, stubborn: bool) -> Self {
        let others = others.into_iter().collect::<Vec<_>>();
        Self {
            main,
            stubborn,
            shown: if others.is_empty() {
                Self::MAIN
            } else {
                u32::MAX
            },
            others,
            scale: 1.0,
        }
    }

    /// The other displays with their IDs, which leave out the main one's.
    fn others(&self) -> impl Iterator<Item = (u32, (u16, u16))> {
        let ids = (1..).filter(|&id| id != Self::MAIN);
        ids.zip(self.others.iter().copied())
    }

    /// The size of the picture.
    fn size(&self) -> (u16, u16) {
        if self.shown == u32::MAX {
            let others = self.others.iter();
            return others.fold(self.main, |all, other| {
                (all.0 + other.0, all.1.max(other.1))
            });
        }
        let shown = match self.shown {
            Self::MAIN => self.main,
            id => {
                let other = self.others().find(|other| other.0 == id);
                other.expect("a display that is there").1
            }
        };
        let scaled = |side: u16| (f64::from(side) * self.scale).round() as u16;
        (scaled(shown.0), scaled(shown.1))
    }

    fn layout(&self) -> Vec<u8> {
        let (width, height) = self.size();
        let mut layout = vec![0, 5, 0, 0, 0, 0];
        layout.extend([width, height].iter().flat_map(|side| side.to_be_bytes()));
        layout.extend(self.shown.to_be_bytes());
        layout.extend([0, 0, 0, 4, 0, 1 + self.others.len() as u8]);
        // Not the main one first.
        let mut left = self.main.0;
        let mut all = Vec::new();
        for (id, size) in self.others() {
            all.push((id, 0, left, size));
            left += size.0;
        }
        all.push((Self::MAIN, 1, 0, self.main));
        for (id, flags, left, size) in all {
            layout.extend(1_f64.to_be_bytes());
            layout.extend(self.scale.to_be_bytes());
            layout.extend(u32::to_be_bytes(id));
            for _ in ["points", "pixels"] {
                let edges = [0, left, size.1, left + size.0];
                layout.extend(edges.iter().flat_map(|edge| edge.to_be_bytes()));
            }
            layout.extend(u32::to_be_bytes(flags));
            layout.extend([0; 16]);
        }
        let mut payload = (layout.len() as u16).to_be_bytes().to_vec();
        payload.extend(layout);
        rectangle((0, 0, 0, 0), 0x451, &payload)
    }

    /// Do as the client asks. True if a new layout follows.
    fn choose(&mut self, message: &[u8], seen: &mut Seen) -> bool {
        if message[0] == 0x0d {
            assert_eq!(message.len(), 8, "SetDisplay");
            let id = u32::from_be_bytes(message[4..].try_into().unwrap());
            seen.done.push(Done::ShowDisplay(id));
            let is_there = id == Self::MAIN || self.others().any(|other| other.0 == id);
            assert!(message[1] == 0 && is_there, "a display");
            if !self.stubborn {
                self.shown = id;
            }
        } else {
            assert_eq!(message.len(), 10, "SetServerScaling");
            let scale = f64::from_be_bytes(message[2..].try_into().unwrap());
            assert!(scale > 0.0 && scale <= 1.0, "a scale of {scale}");
            self.scale = scale;
            seen.done.push(Done::Scale(self.size()));
        }
        !self.stubborn
    }
}

/// Changes reach the client only as it asks for them, like on a real Mac.
fn page_desktop(
    stream: TcpStream,
    key: [u8; 16],
    iv: [u8; 16],
    (mut displays, rate, last): (Displays, u32, u64),
    script: &Script,
    seen: &mut Seen,
) -> io::Result<()> {
    const BANDS: u16 = 4;
    let (mut outgoing, incoming) = Records::both_ways(stream, key, iv);
    outgoing.body_len = 60_000;
    let received = receive_all(incoming, Arc::clone(&script.deaf));
    let cipher = Aes128::new(&key.into());
    let (mut whole, mut pushing, mut adaptive) = (false, false, false);

    let mut size = displays.size();
    let mut page = Page::new((size.0.into(), size.1.into()));
    let mut deflater = Compress::new(Compression::fast(), true);
    let (started, mut number, mut heartbeat) = (Instant::now(), 0, Instant::now());
    let mut sent = outgoing.send(&displays.layout());
    let (answers, to_send) = mpsc::channel();
    let mut files = shelf::Files::new(&script.shelf, answers);
    // The client leaving is the only way this ends.
    while sent.is_ok() {
        if let Ok(answer) = to_send.try_recv() {
            sent = outgoing.send(&answer);
        }
        match received.try_recv() {
            Ok(message) => {
                match message[0] {
                    0x20 | 0x22 => {
                        files.take(&message, seen);
                    }
                    2 if message[4..8] == 0x3f3_i32.to_be_bytes() => {
                        adaptive = true;
                        let tables = prefixed(&tiles::tables());
                        sent = outgoing.send(&rectangle((0, 0, 0, 0), 0x3f3, &tables));
                    }
                    3 => whole |= message[1] == 0,
                    9 => {
                        let interval = u32::from_be_bytes(message[4..8].try_into().unwrap());
                        pushing = interval != u32::MAX;
                        seen.intervals.push(interval);
                    }
                    0x08 | 0x0d => {
                        if displays.choose(&message, seen) {
                            if size != displays.size() {
                                size = displays.size();
                                page = Page::new((size.0.into(), size.1.into()));
                            }
                            // Every layout ends the pushes.
                            pushing = false;
                            sent = outgoing.send(&displays.layout());
                        }
                    }
                    kind => {
                        if kind == 4 {
                            thread::sleep(script.slow_keys);
                        }
                        let before = seen.done.len();
                        record(&message, &cipher, seen);
                        if seen.done.len() > before {
                            files.did(seen.done.last().cloned().as_ref(), seen);
                        }
                    }
                }
                continue;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break,
        }
        let due = ((started.elapsed().as_secs_f64() * f64::from(rate)) as u64).min(last);
        let pushed = pushing && due > number;
        let asked = std::mem::take(&mut whole);
        if asked || pushed {
            number = due;
            let pixels = page.frame(number);
            for band in 0..BANDS {
                // On whole tiles, except for the last.
                let [top, bottom] = [band, band + 1].map(|edge| {
                    let row = u32::from(size.1) * u32::from(edge) / u32::from(BANDS);
                    if edge == BANDS {
                        size.1
                    } else {
                        row as u16 & !7
                    }
                });
                let row = usize::from(size.0) * 4;
                let pixels = &pixels[usize::from(top) * row..usize::from(bottom) * row];
                let area = (0, top, size.0, bottom - top);
                if adaptive {
                    let tiles = prefixed(&tiles::encode(pixels, size.0.into()));
                    sent = sent.and(outgoing.send(&rectangle(area, 0x3f3, &tiles)));
                    continue;
                }
                sent = sent.and(outgoing.send(&zlib_rectangle(&mut deflater, area, pixels)));
            }
        } else if heartbeat.elapsed() > Duration::from_secs(2) {
            heartbeat = Instant::now();
            sent = outgoing.send(&status(4));
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }
    Ok(())
}

fn pausing_desktop(
    stream: TcpStream,
    key: [u8; 16],
    iv: [u8; 16],
    seen: &mut Seen,
) -> io::Result<()> {
    let (mut outgoing, incoming) = Records::both_ways(stream, key, iv);
    let received = receive_all(incoming, Arc::default());
    let (width, half) = (SIZE.0, SIZE.1 / 2);
    let mut sent = outgoing.send(&layout(SIZE, 0x4));
    let mut paint = |lower: bool, shade: u8| {
        let area = (0, if lower { half } else { 0 }, width, half);
        let pixels = vec![shade; usize::from(width) * usize::from(half) * 4];
        outgoing.send(&rectangle(area, 0, &pixels))
    };
    let (mut pushing, mut paused, mut shade) = (false, false, 0_u8);
    while sent.is_ok() {
        match received.recv_timeout(Duration::from_millis(2)) {
            Ok(message) => match message[0] {
                3 if message[1] == 0 => {
                    let [upper, lower] = if paused { SETTLED } else { [shade, 0] };
                    sent = paint(false, upper).and_then(|()| paint(true, lower));
                }
                9 => {
                    let interval = u32::from_be_bytes(message[4..8].try_into().unwrap());
                    seen.intervals.push(interval);
                    paused |= pushing && interval == u32::MAX;
                    pushing = interval != u32::MAX;
                }
                _ => {}
            },
            Err(RecvTimeoutError::Timeout) if pushing && !paused => {
                shade = shade.wrapping_add(1);
                sent = paint(false, shade);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

fn status(code: u8) -> [u8; 8] {
    [0x14, 0, 0, 4, 0, 1, 0, code]
}

/// Offer to ask the person at the Mac or to log in separately, as macOS 27 does,
/// and answer each request. False once the client leaves without consent.
fn session_choice(
    stream: &mut TcpStream,
    answers: &[bool],
    fault: Fault,
    seen: &mut Seen,
) -> io::Result<bool> {
    let mut offer = vec![0, 74, 0, 1, 0, 0, 0, 5, 0, 0, 0, 0];
    offer.extend_from_slice(b"Agent");
    offer.resize(76, 0);
    stream.write_all(&offer)?;
    for &shares in answers {
        let Ok(request) = read::<74>(stream) else {
            return Ok(false);
        };
        assert_eq!(request[..10], [0, 72, 0, 1, 0, 0, 0, 0, 0, 0], "only ask");
        let viewer = request[10..].split(|&byte| byte == 0).next().unwrap();
        seen.requests
            .push(String::from_utf8(viewer.to_vec()).unwrap());
        let mut answer = vec![0, 80, 0, 1, u8::from(!shares), 0];
        if !shares {
            answer.extend_from_slice(&offer);
        }
        answer.resize(82, 0);
        stream.write_all(&answer)?;
        if shares {
            return Ok(true);
        }
        if fault == Fault::PictureAfterRefusal {
            stream.write_all(&rectangle((0, 0, 1, 1), 0, &[1, 2, 3, 0]))?;
        }
    }
    seen.after_fault = drain(stream);
    Ok(false)
}

fn wait_while(flag: &AtomicBool) {
    while flag.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(1));
    }
}

/// The client's messages, until it leaves. A thread reads them, because a socket
/// on Windows is unreliable once a read has timed out.
fn receive_all(mut incoming: Records, deaf: Arc<AtomicBool>) -> mpsc::Receiver<Vec<u8>> {
    let (messages, received) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(message) = incoming.receive() {
            wait_while(&deaf);
            if messages.send(message).is_err() {
                return;
            }
        }
    });
    received
}

/// A screen that never stops changing, with a band that follows the pointer.
/// Like a real Mac, it handles no input while it is sending.
fn scrolling_desktop(
    stream: TcpStream,
    key: [u8; 16],
    iv: [u8; 16],
    seen: &mut Seen,
) -> io::Result<()> {
    const WIDE: (u16, u16) = (1024, 768);
    let (mut outgoing, incoming) = Records::both_ways(stream, key, iv);
    let received = receive_all(incoming, Arc::default());
    outgoing.body_len = 60_000;
    let mut deflater = Compress::new(Compression::fast(), true);
    let mut picture = |outgoing: &mut Records, area: (u16, u16, u16, u16), pixels: &[u8]| {
        outgoing.send(&zlib_rectangle(&mut deflater, area, pixels))
    };
    let (width, height) = WIDE;
    let text = (0, 0, width, height / 3);
    let band = (0, height / 3, width, height / 3);
    let area_len = usize::from(width) * usize::from(height / 3) * 4;
    let mut noise = vec![0; area_len];
    rand::fill(&mut noise[..]);

    if outgoing.send(&layout(WIDE, 0x4)).is_err() {
        return Ok(());
    }
    let (mut interval, mut requested, mut whole) = (u32::MAX, false, false);
    let (mut shade, mut band_changed) = (0x80, false);
    let mut last_sent = Instant::now();
    loop {
        // Take all the input that is waiting before sending again.
        match received.recv_timeout(Duration::from_millis(1)) {
            Ok(message) => {
                match message[0] {
                    3 => {
                        requested = true;
                        whole |= message[1] == 0;
                    }
                    5 => {
                        let x = u16::from_be_bytes([message[2], message[3]]);
                        let now = if x < width / 2 { 0 } else { 0xff };
                        band_changed |= now != shade;
                        shade = now;
                    }
                    9 => {
                        interval = u32::from_be_bytes(message[4..8].try_into().unwrap());
                        seen.intervals.push(interval);
                    }
                    _ => {}
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        let due =
            interval != u32::MAX && last_sent.elapsed() >= Duration::from_micros(interval.into());
        if !due && !requested {
            continue;
        }
        requested = false;
        let sent = if std::mem::take(&mut whole) {
            let pixels = vec![shade; usize::from(width) * usize::from(height) * 4];
            picture(&mut outgoing, (0, 0, width, height), &pixels)
        } else if std::mem::take(&mut band_changed) {
            picture(&mut outgoing, band, &vec![shade; area_len])
        } else {
            noise.rotate_left(4096);
            picture(&mut outgoing, text, &noise)
        };
        if sent.is_err() {
            return Ok(());
        }
        last_sent = Instant::now();
    }
}

/// A display layout message for one display. Flag 1 is a virtual display, 4 the
/// one in use at the Mac.
fn layout((width, height): (u16, u16), flags: u8) -> Vec<u8> {
    let mut layout = vec![0; 0x14 + 0x38];
    layout[1] = 5;
    layout[6..8].copy_from_slice(&width.to_be_bytes());
    layout[8..10].copy_from_slice(&height.to_be_bytes());
    layout[0x11] = flags;
    layout[0x13] = 1;
    let display = &mut layout[0x14..];
    display[..8].copy_from_slice(&1_f64.to_be_bytes());
    // The lower and right edges in points, then in pixels.
    for at in [24, 32] {
        display[at..][..2].copy_from_slice(&height.to_be_bytes());
        display[at + 2..][..2].copy_from_slice(&width.to_be_bytes());
    }
    display[39] = 1; // the main one
    let mut payload = (layout.len() as u16).to_be_bytes().to_vec();
    payload.extend_from_slice(&layout);
    rectangle((0, 0, 0, 0), 0x451, &payload)
}

/// The encrypted part: a layout, a picture in three rectangles, then input.
fn desktop_with(
    stream: TcpStream,
    key: [u8; 16],
    iv: [u8; 16],
    script: &Script,
    seen: &mut Seen,
) -> io::Result<()> {
    let (fault, silence) = (script.fault, &script.silence);
    let (mut outgoing, mut incoming) = Records::both_ways(stream, key, iv);
    let (width, height) = SIZE;

    if matches!(script.desktop, Desktop::Shapes) && send_shapes(&mut outgoing).is_err() {
        return Ok(());
    }
    if outgoing.send(&layout(SIZE, 0x4)).is_err() {
        return Ok(());
    }

    if fault == Fault::DamagedRecord {
        outgoing.damage_next = true;
    }
    let mut deflater = Compress::new(Compression::default(), true);
    let half = height / 2;
    let left = width / 4;
    for area in [
        (0, 0, width, half),
        (left, half, width - left, half),
        (0, half, left, half),
        (4, 4, 8, 8), // an ordinary later change
    ] {
        let picture = zlib_rectangle(&mut deflater, area, &pixels(area));
        if outgoing.send(&picture).is_err() {
            return Ok(());
        }
    }

    if fault == Fault::WrongKey {
        // The two sides hold different keys, so the client's records cannot be
        // read. All that matters is that it closes the connection.
        drain(&incoming.stream);
        return Ok(());
    }
    if fault == Fault::EndedThere {
        let _ = outgoing.send(&status(1));
    }
    if fault == Fault::ResetSoon {
        thread::sleep(Duration::from_millis(300));
        // Linger of zero makes the close a reset.
        socket2::SockRef::from(&*incoming.stream).set_linger(Some(Duration::ZERO))?;
        return Ok(());
    }
    // Answers to the client's requests go out between the heartbeats, which a
    // real Mac sends about every two seconds when nothing changes.
    let (answers, to_send) = mpsc::channel::<Vec<u8>>();
    let mut board = script.board.clone();
    // The Mac reports a change, late enough for the client to have chosen what
    // it allows, and again when the client has turned its updates on or has
    // sent text, which changes the Mac's clipboard too.
    let changed = |answers: &mpsc::Sender<Vec<u8>>, after: u64| {
        let later = answers.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(after));
            let _ = later.send(status(2).to_vec());
        });
    };
    if board.changed {
        changed(&answers, 700);
    }
    let silent = Arc::clone(silence);
    thread::spawn(move || {
        loop {
            let sent = match to_send.recv_timeout(Duration::from_millis(500)) {
                Ok(message) => outgoing.send(&message),
                Err(RecvTimeoutError::Timeout) if silent.load(Ordering::Relaxed) => Ok(()),
                Err(RecvTimeoutError::Timeout) => outgoing.send(&status(4)),
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if sent.is_err() {
                break;
            }
        }
    });

    let cipher = Aes128::new(&key.into());
    let mut files = shelf::Files::new(&script.shelf, answers.clone());
    while let Ok(message) = incoming.receive() {
        wait_while(&script.deaf);
        if files.take(&message, seen) {
            continue;
        }
        let before = seen.done.len();
        match message[0] {
            3 => assert_eq!(message.len(), 10, "FramebufferUpdateRequest"),
            9 => assert_eq!(place(12, &message), SIZE, "AutoFrameBufferUpdate"),
            clip::ASK => {
                let id = u32::from_be_bytes(message[4..8].try_into().unwrap());
                seen.asks.push(id);
                let _ = answers.send(board.archive(id));
            }
            clip::AUTO_UPDATE => {
                if message[3] == 1 && board.changed {
                    changed(&answers, 300);
                }
                record(&message, &cipher, seen);
            }
            clip::ARCHIVE => {
                // What the client sent is on the Mac's clipboard from now on.
                let before = (seen.texts.len(), seen.pictures.len());
                record(&message, &cipher, seen);
                if seen.texts.len() > before.0 {
                    board.text = seen.texts.last().cloned();
                    board.picture = None;
                    changed(&answers, 300);
                }
                if seen.pictures.len() > before.1 {
                    board.text = None;
                    let picture = seen.pictures.last().cloned();
                    board.picture = picture.map(|data| ("public.png", data));
                    changed(&answers, 300);
                }
            }
            _ => record(&message, &cipher, seen),
        }
        if seen.done.len() > before {
            files.did(seen.done.last().cloned().as_ref(), seen);
        }
        let cut = match fault {
            Fault::ResetOnLock => seen.done.contains(&Done::Key(0x71, false)),
            Fault::ResetAfterKey | Fault::CloseAfterKey => seen
                .done
                .iter()
                .any(|done| matches!(done, Done::Key(_, false))),
            _ => false,
        };
        if cut {
            if matches!(fault, Fault::ResetOnLock | Fault::ResetAfterKey) {
                // Linger of zero makes the close a reset, as a Mac that goes away sends.
                socket2::SockRef::from(&*incoming.stream).set_linger(Some(Duration::ZERO))?;
            }
            // Without `answers`, the heartbeat lets go of the connection too.
            return Ok(());
        }
    }
    Ok(())
}

/// The pointer shape of [`Desktop::Shapes`], as it is sent: blue, green, red,
/// then the alpha of each pixel.
pub fn expected_cursor() -> Vec<u8> {
    let colors = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [10, 11, 12]];
    let alpha = [255, 0, 128, 255];
    colors
        .iter()
        .zip(alpha)
        .flat_map(|(color, alpha)| [color[0], color[1], color[2], alpha])
        .collect()
}

/// The shape of 2 × 2 pixels, with its hotspot at (1, 1). Four bytes a pixel,
/// then the alpha bytes, all in one zlib stream.
fn send_shapes(outgoing: &mut Records) -> io::Result<()> {
    let shape = expected_cursor();
    let (pixels, _) = shape.as_chunks::<4>();
    let mut raw: Vec<u8> = pixels
        .iter()
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 0])
        .collect();
    raw.extend(pixels.iter().map(|pixel| pixel[3]));
    let zlib = board::zlib(&raw, FlushCompress::Finish);
    outgoing.send(&shape_rectangle((1, 1, 2, 2), 7, &zlib))?;
    outgoing.send(&shape_rectangle((0, 0, 0, 0), 0, &[]))?;
    outgoing.send(&shape_rectangle((1, 1, 2, 2), 7, &[]))?;
    outgoing.send(&rectangle((10, 12, 0, 0), 0x44c, &[]))
}

/// A shape of the pointer, which without a `body` is the one with this ID again.
fn shape_rectangle(area: (u16, u16, u16, u16), id: u32, body: &[u8]) -> Vec<u8> {
    let long = (body.len() as u32).to_be_bytes();
    rectangle(area, 0x450, &[&id.to_be_bytes(), &long, body].concat())
}

fn place(at: usize, from: &[u8]) -> (u16, u16) {
    let short = |at: usize| u16::from_be_bytes([from[at], from[at + 1]]);
    (short(at), short(at + 2))
}

/// Check a message and keep what the client did.
fn record(message: &[u8], cipher: &Aes128, seen: &mut Seen) {
    match message[0] {
        0 => assert_eq!(message.len(), 20, "SetPixelFormat"),
        2 => assert!(message.len() > 4, "SetEncodings"),
        4 => {
            let keysym = u32::from_be_bytes(message[4..].try_into().unwrap());
            seen.done.push(Done::Key(keysym, message[1] == 1));
        }
        5 if message[1] != 0 => {
            seen.done.push(Done::Drag(message[1], place(2, message)));
        }
        5 => seen.moves.push(place(2, message)),
        0x10 => {
            let mut block: [u8; 16] = message[2..].try_into().unwrap();
            cipher.decrypt_block((&mut block).into());
            assert_eq!((block[0], block[10]), (0, 0xff), "the pointer markers");
            if message[1] == 0 {
                assert_eq!(block[11], 0, "a press without a click count");
                seen.protected_moves.push(place(12, &block));
            } else {
                let click = message[1] >> 1;
                seen.done
                    .push(Done::Buttons(block[11], click, place(12, &block)));
            }
        }
        0x17 => {
            assert_eq!(message[..8], [0x17, 0, 0, 54, 0, 1, 0, 11], "a scroll");
            assert_eq!(message.len(), 58);
            let long = |at: usize| i32::from_be_bytes(message[at..at + 4].try_into().unwrap());
            // A tenth of the distance in lines, as 16.16 fixed point.
            for axis in [0, 4] {
                assert_eq!(long(14 + axis), long(26 + axis) * 65536 / 10);
            }
            assert_eq!(long(50), 2, "a precise scroll");
            seen.done.push(Done::Scroll(
                (long(26), long(30)),
                long(38) as u32,
                place(54, message),
            ));
        }
        clip::AUTO_UPDATE => seen.auto_updates.push(message[3] == 1),
        clip::ARCHIVE => {
            let unpacked = u32::from_be_bytes(message[8..12].try_into().unwrap());
            let packed = u32::from_be_bytes(message[12..16].try_into().unwrap());
            let mut body = &message[16..];
            match clip::read(&mut body, packed.into(), unpacked.into(), true).map(|it| it.received)
            {
                Ok(clip::Received::Text(text)) => {
                    seen.texts.push(text);
                    seen.texts_after.push(seen.done.len());
                }
                Ok(clip::Received::Picture(picture)) if picture.is_png => {
                    seen.pictures.push(picture.data);
                    seen.pictures_after.push(seen.done.len());
                }
                _ => {}
            }
        }
        kind => panic!("the client sent message {kind:#04x}"),
    }
}

/// Blue, green, red, unused. Every pixel in the desktop is different.
fn pixels((x, y, width, height): (u16, u16, u16, u16)) -> Vec<u8> {
    (y..y + height)
        .flat_map(|y| (x..x + width).flat_map(move |x| [0x80, y as u8, x as u8, 0]))
        .collect()
}

/// The same desktop as the client should end up with.
pub fn expected_bgra() -> Vec<u8> {
    (0..SIZE.1)
        .flat_map(|y| (0..SIZE.0).flat_map(move |x| [0x80, y as u8, x as u8, 0xff]))
        .collect()
}

fn rectangle((x, y, width, height): (u16, u16, u16, u16), encoding: i32, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1];
    for value in [x, y, width, height] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    out.extend_from_slice(&encoding.to_be_bytes());
    out.extend_from_slice(body);
    out
}

/// Pixels as the next piece of the connection's zlib stream.
fn zlib_rectangle(deflater: &mut Compress, area: (u16, u16, u16, u16), pixels: &[u8]) -> Vec<u8> {
    rectangle(area, 6, &prefixed(&shelf::pack(deflater, pixels)))
}

fn check_prelude(sent: &[u8; 90]) {
    assert_eq!(sent[..4], [0x21, 0, 0, 62], "ViewerInfo and its length");
    assert_eq!(sent[66..70], [0x0a, 0, 0, 1], "SetMode");
    assert_eq!(sent[70..82], [0x12, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1]);
    assert_eq!(sent[82..], [0x12, 0, 0, 2, 0, 1, 0, 0]);
}

fn check_hello(message: &[u8], layout: Hello) {
    let mut fields = Fields(&message[4..]);
    let (first, second, third) = (fields.long(), fields.long(), fields.long());
    let name = match layout {
        Hello::FirstField => first,
        Hello::SecondField => second,
        Hello::AfterDigestAndGroup => third,
    };
    assert_eq!(name, USER.as_bytes(), "the user name's field");
    fields.short();
    assert!(fields.0.is_empty());
}

fn answer(
    server: &SrpServer,
    message: &[u8],
    script: &Script,
    seen: &mut Seen,
) -> Option<(Vec<u8>, [u8; 16])> {
    let mut fields = Fields(&message[4..]);
    let (public, proof) = (fields.long(), fields.short());
    seen.options = String::from_utf8(fields.long().to_vec()).unwrap();
    fields.short();
    assert!(fields.0.is_empty());

    let (key, mut server_proof) = server.verify(public, proof)?;
    if script.fault == Fault::WrongProof {
        server_proof[63] ^= 1;
    }
    let mut reply = vec![64];
    reply.extend_from_slice(&server_proof);
    reply.push(16);
    reply.extend_from_slice(&[0; 16]);
    reply.extend_from_slice(&[0; 6]); // no options, then a zero buffer size
    let session_key = Sha256::digest(key)[..16].try_into().unwrap();
    Some((prefixed(&reply), session_key))
}

/// A real Mac answers a bad proof with the result word alone and stays open.
fn refuse(mut stream: TcpStream) -> io::Result<()> {
    stream.write_all(&[0, 0, 0, 1])?;
    drain(&stream);
    Ok(())
}

/// Count what the client still sends before it closes.
fn drain(mut stream: &TcpStream) -> usize {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut count = 0;
    let mut buffer = [0; 256];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return count,
            Ok(read) => count += read,
            // How Windows and Unix report a peer that closed with data unread.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                ) =>
            {
                return count;
            }
            Err(error) => panic!("the client left the connection open: {error}"),
        }
    }
}

fn enveloped(message: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 2];
    out.extend_from_slice(&(message.len() as u16).to_be_bytes());
    out.extend_from_slice(message);
    out
}

fn envelope(body: &[u8]) -> Vec<u8> {
    assert_eq!(&body[..8], b"\x01\x00RSA1\0\x02");
    Fields(&body[8..]).long().to_vec()
}

fn message(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut body = vec![0; u32::from_be_bytes(read(stream)?) as usize];
    stream.read_exact(&mut body)?;
    Ok(body)
}

fn read<const N: usize>(stream: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn prefixed(body: &[u8]) -> Vec<u8> {
    [&(body.len() as u32).to_be_bytes(), body].concat()
}

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, count: usize) -> &'a [u8] {
        let (head, rest) = self.0.split_at(count);
        self.0 = rest;
        head
    }

    fn long(&mut self) -> &'a [u8] {
        let len = self.take(2);
        self.take(usize::from(len[0]) << 8 | usize::from(len[1]))
    }

    fn short(&mut self) -> &'a [u8] {
        let len = self.take(1);
        self.take(len[0].into())
    }
}

/// One direction of encrypted records over its own copy of the socket.
struct Records {
    stream: Arc<TcpStream>,
    cipher: Aes128,
    previous: [u8; 16],
    sequence: u32,
    damage_next: bool,
    /// Most of a message one record carries. Small, so messages span several.
    body_len: usize,
}

impl Records {
    /// What goes to the client, and what comes from it. They share the socket, as a program
    /// that a test starts meanwhile would get a clone of it too, and keep the connection open
    /// until it ends.
    fn both_ways(stream: TcpStream, key: [u8; 16], iv: [u8; 16]) -> (Self, Self) {
        let stream = Arc::new(stream);
        let one = |stream| Self::new(stream, key, iv);
        (one(Arc::clone(&stream)), one(stream))
    }

    fn new(stream: Arc<TcpStream>, key: [u8; 16], iv: [u8; 16]) -> Self {
        Self {
            stream,
            cipher: Aes128::new(&key.into()),
            previous: iv,
            sequence: 0,
            damage_next: false,
            body_len: 700,
        }
    }

    fn checksum(&mut self, plain: &[u8]) -> Vec<u8> {
        let sum = Sha1::digest([&self.sequence.to_be_bytes(), plain].concat());
        self.sequence += 1;
        sum.to_vec()
    }

    fn send(&mut self, message: &[u8]) -> io::Result<()> {
        for body in message.chunks(self.body_len) {
            let mut plain = (body.len() as u16).to_be_bytes().to_vec();
            plain.extend_from_slice(body);
            while !(plain.len() + 20).is_multiple_of(16) {
                plain.push(0xee); // the client must ignore the filler
            }
            let sum = self.checksum(&plain);
            plain.extend_from_slice(&sum);
            let mut wire = (plain.len() as u16).to_be_bytes().to_vec();
            for chunk in plain.chunks(16) {
                let mixed: [u8; 16] = std::array::from_fn(|i| chunk[i] ^ self.previous[i]);
                let mut block = mixed.into();
                self.cipher.encrypt_block(&mut block);
                self.previous = block.into();
                wire.extend_from_slice(&block);
            }
            if std::mem::take(&mut self.damage_next) {
                *wire.last_mut().unwrap() ^= 1;
            }
            (&*self.stream).write_all(&wire)?;
        }
        Ok(())
    }

    /// The client puts one short message in each record.
    fn receive(&mut self) -> io::Result<Vec<u8>> {
        let len = u16::from_be_bytes(read(&mut &*self.stream)?);
        let mut plain = Vec::new();
        for _ in 0..len / 16 {
            let sent: [u8; 16] = read(&mut &*self.stream)?;
            let mut block = sent.into();
            self.cipher.decrypt_block(&mut block);
            plain.extend((0..16).map(|i| block[i] ^ self.previous[i]));
            self.previous = sent;
        }
        let sum = plain.split_off(plain.len() - 20);
        assert_eq!(self.checksum(&plain), sum, "the client's record checksum");
        let body = usize::from(plain[0]) << 8 | usize::from(plain[1]);
        Ok(plain[2..2 + body].to_vec())
    }
}

pub struct SrpServer {
    n: BigUint,
    g: BigUint,
    salt: Vec<u8>,
    iterations: u64,
    verifier: BigUint,
    b: BigUint,
    public: BigUint,
}

impl SrpServer {
    fn new(n: BigUint, g: u8, salt: Vec<u8>, password: &str, iterations: u32) -> Self {
        let mut stretched = [0; 128];
        pbkdf2::pbkdf2_hmac::<Sha512>(password.as_bytes(), &salt, iterations, &mut stretched);
        let b: Vec<u8> = (0..64).map(|i| 255 - i).collect();
        Self::with_stretched(n, g, salt, &stretched, &b, iterations)
    }

    pub fn with_stretched(
        n: BigUint,
        g: u8,
        salt: Vec<u8>,
        stretched: &[u8],
        b: &[u8],
        iterations: u32,
    ) -> Self {
        let g = BigUint::from(g);
        let len = n.to_bytes_be().len();
        let x = BigUint::from_bytes_be(&sha512(&[&salt, &sha512(&[b":", stretched])]));
        let verifier = g.modpow(&x, &n);
        let b = BigUint::from_bytes_be(b);
        let k = BigUint::from_bytes_be(&sha512(&[&n.to_bytes_be(), &pad(&g, len)]));
        let public = (k * &verifier + g.modpow(&b, &n)) % &n;
        Self {
            n,
            g,
            salt,
            iterations: iterations.into(),
            verifier,
            b,
            public,
        }
    }

    fn challenge(&self) -> Vec<u8> {
        let long = |value: &[u8]| [&(value.len() as u16).to_be_bytes(), value].concat();
        let n = self.n.to_bytes_be();
        let mut fields = vec![0];
        fields.extend(long(&n));
        fields.extend(long(&self.g.to_bytes_be()));
        fields.push(self.salt.len() as u8);
        fields.extend_from_slice(&self.salt);
        fields.extend(long(&pad(&self.public, n.len())));
        fields.extend_from_slice(&self.iterations.to_be_bytes());
        fields.extend(long(SERVER_OPTIONS.as_bytes()));
        prefixed(&fields)
    }

    /// The shared key and the server's proof, if the client's proof is right.
    pub fn verify(&self, client_public: &[u8], proof: &[u8]) -> Option<([u8; 64], [u8; 64])> {
        let n = self.n.to_bytes_be();
        let a = BigUint::from_bytes_be(client_public);
        let (padded_a, padded_b) = (pad(&a, n.len()), pad(&self.public, n.len()));
        let u = BigUint::from_bytes_be(&sha512(&[&padded_a, &padded_b]));
        let shared = (a * self.verifier.modpow(&u, &self.n)).modpow(&self.b, &self.n);
        let key = sha512(&[&pad(&shared, n.len())]);
        let (hash_n, hash_g) = (sha512(&[&n]), sha512(&[&pad(&self.g, n.len())]));
        let mixed: [u8; 64] = std::array::from_fn(|i| hash_n[i] ^ hash_g[i]);
        let expected = sha512(&[&mixed, &sha512(&[]), &self.salt, &padded_a, &padded_b, &key]);
        (expected == proof).then(|| (key, sha512(&[&padded_a, proof, &key])))
    }
}

fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    Sha512::digest(parts.concat()).into()
}

fn pad(value: &BigUint, len: usize) -> Vec<u8> {
    let bytes = value.to_bytes_be();
    [vec![0; len - bytes.len()], bytes].concat()
}
