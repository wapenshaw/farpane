//! High Performance: a virtual display, then video and sound over UDP. The
//! protection is written out again here, so the client is not checked against
//! itself.

use std::cell::Cell;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aes::cipher::{BlockCipherEncrypt as _, KeyInit as _};
use aes::{Aes128, Aes256};
use farpane_protocol::media::{Codec, strips};
use hmac::{Hmac, Mac as _};
use sha1::Sha1;
use socket2::{Domain, Socket, Type};

use crate::{Displays, Done, Lab, Records, Seen, layout, rectangle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    None,
    /// Lose a packet of the third picture, or of one every two seconds in a
    /// recording.
    LostPacket,
    /// Send the second packet of every slice after the third.
    Shuffled,
    /// Never answer a request for a keyframe or a refresh.
    Deaf,
    /// Another viewer has the stream.
    Busy,
    /// Answer the offer, then send only sound.
    NoVideo,
    /// Go back to the real screen while recording.
    DisplayGone,
    /// In a recording, stop after a second and start again with new keys.
    Restarts,
    /// In a recording, stop after a second, ask for an offer and send nothing.
    StopsForGood,
    /// In a recording, never change the display's size.
    StuckDisplay,
    /// In a recording, send nothing over UDP after a second.
    GoesSilent,
    /// In a recording, send one frame, as if the screen never changed.
    StandsStill,
    /// In a recording, send one strip whose settings are not complete. Then the
    /// screen never changes, so a whole frame comes only if it is asked for.
    Undecodable,
    /// In a recording of strips, send the first frame's other strips only this much
    /// later. The same goes for the first one after a change of size.
    LateStrips(Duration),
    /// The same, but send nothing more until a keyframe is asked for.
    MissingStrips,
    /// In a recording of strips, never send any but the first.
    NeverWhole,
    /// In a recording, answer each offer only once picture `at` has gone, so that
    /// the video comes before the answer. With `restarts`, announce the ports again
    /// meanwhile, as a Mac that restarts its video does.
    LateAnswer {
        at: u32,
        restarts: bool,
    },
    /// In a recording, stop sending sound after 20 pictures, and keep the video.
    SoundStops,
    /// The same, but go on with it 15 seconds after the first picture.
    SoundPauses,
    /// In a recording, send no sound at all, and keep the video.
    NoSound,
    /// In a recording, send sound of another type after 20 pictures.
    OtherSound,
    /// Refuse the video for another reason than another viewer.
    Refused,
}

const AFTER_PICTURES: u32 = 60;

pub struct Script {
    pub codec: Codec,
    pub fault: Fault,
    /// Send this instead of made-up data, which no decoder takes.
    pub recording: Option<Recording>,
    /// The size of its own main monitor, and that of a second one.
    pub monitors: ((u16, u16), Option<(u16, u16)>),
    /// Set once the client shows a picture. What a recording does after a second
    /// waits for it, as a busy PC can take longer for the first.
    pub shown: Arc<AtomicBool>,
    /// The last number of this Mac's address, as 127.0.0.n. Two Macs on this
    /// computer each need their own. The one after it sends the other packets.
    pub host: u8,
    /// The ports to name, instead of free ones. Two Macs may name the same ones.
    pub ports: Option<(u16, u16)>,
}

/// What a real Mac sent.
pub struct Recording {
    /// The parts of each picture. The first is a keyframe.
    pub pictures: Vec<Vec<Vec<u8>>>,
    pub sound: Vec<Vec<u8>>,
    /// How many strips a frame has, each a picture of its own.
    pub strips: usize,
    /// What it sends instead while its virtual display comes in strips.
    pub large: Option<Box<Self>>,
    /// What it sends once a packet was lost, from the next keyframe on.
    pub after_loss: Option<Box<Self>>,
}

impl Recording {
    /// `video` is HEVC with start codes. In `sound` a `u16` length comes before
    /// each unit.
    pub fn new(video: &[u8], mut sound: &[u8]) -> Self {
        let mut pictures: Vec<Vec<Vec<u8>>> = Vec::new();
        let mut open = false;
        let mut starts: Vec<usize> = video
            .windows(4)
            .enumerate()
            .filter_map(|(at, code)| (code == [0, 0, 0, 1]).then_some(at))
            .collect();
        starts.push(video.len());
        for ends in starts.windows(2) {
            let part = video[ends[0] + 4..ends[1]].to_vec();
            let setting = part[0] >> 1 >= 32;
            // Settings, or a slice that is the first of its picture.
            if !open && (setting || part[2] & 0x80 != 0) {
                pictures.push(Vec::new());
            }
            open = setting;
            pictures.last_mut().unwrap().push(part);
        }
        let mut units = Vec::new();
        while let Some((&len, rest)) = sound.split_first_chunk() {
            let (unit, rest) = rest.split_at(u16::from_be_bytes(len).into());
            units.push(unit.to_vec());
            sound = rest;
        }
        Self {
            pictures,
            sound: units,
            strips: 1,
            large: None,
            after_loss: None,
        }
    }

    /// Send a frame, whose first picture this is. It loses its last packet if it is
    /// to `lose` one.
    fn send(&self, leg: &mut Leg, number: u32, at: usize, lose: bool) {
        self.send_strips(leg, number, at, 0..self.strips, lose);
    }

    /// Send only these strips of it.
    fn send_strips(&self, leg: &mut Leg, number: u32, at: usize, strips: Range<usize>, lose: bool) {
        for strip in strips {
            let lose = lose && strip + 1 == self.strips;
            self.send_strip(
                leg,
                number,
                strip,
                at + strip,
                &self.pictures[at + strip],
                lose,
            );
        }
    }

    /// Send only the first strip of a keyframe, without its PPS. A client that looks
    /// for the SPS takes it for a start.
    fn send_undecodable(&self, leg: &mut Leg, number: u32) {
        let mut parts = self.pictures[0].clone();
        parts.retain(|part| part[0] >> 1 != 34);
        self.send_strip(leg, number, 0, 0, &parts, false);
    }

    fn send_strip(
        &self,
        leg: &mut Leg,
        number: u32,
        strip: usize,
        at: usize,
        parts: &[Vec<u8>],
        lose: bool,
    ) {
        let place = (number * self.strips as u32 + strip as u32).wrapping_add(65_530);
        let place = (self.strips > 1).then_some((place as u16).to_be_bytes());
        let place = place.as_slice().concat();
        leg.on_strip(strip, |leg| {
            Self::send_picture(leg, number, at == 0, parts, lose, &place);
        });
    }

    /// `place` goes before each payload, and says when to decode it.
    fn send_picture(
        leg: &mut Leg,
        number: u32,
        keyframe: bool,
        parts: &[Vec<u8>],
        mut lose: bool,
        place: &[u8],
    ) {
        let timestamp = Encoder::timestamp(number);
        let extension = if keyframe { 0x9311 } else { 0x9301 };
        let settings = parts.iter().take_while(|part| part[0] >> 1 >= 32);
        let mut together = [&[96, 1], place].concat();
        let empty = together.len();
        for part in settings.clone() {
            together.extend_from_slice(&(part.len() as u16).to_be_bytes());
            together.extend_from_slice(part);
        }
        if together.len() > empty {
            leg.send(timestamp, false, &together);
        }
        let slices = &parts[settings.count()..];
        for (i, slice) in slices.iter().enumerate() {
            let pieces: Vec<_> = slice[2..].chunks(1300).collect();
            for (j, piece) in pieces.iter().enumerate() {
                let last = j == pieces.len() - 1;
                let split = u8::from(j == 0) << 7 | u8::from(last) << 6;
                let header = [98, 1, split | slice[0] >> 1];
                let payload = [&header[..], place, piece].concat();
                let end = last && i == slices.len() - 1;
                let packet = leg.seal(timestamp, end, extension, &payload);
                if !std::mem::take(&mut lose) {
                    leg.transmit(&packet);
                }
            }
        }
    }
}

/// Like [`crate::start`], but the two sides have different addresses, because
/// media uses the same port number on both.
pub fn start(script: crate::Script) -> (TcpStream, JoinHandle<Seen>) {
    let mac = TcpListener::bind((Ipv4Addr::new(127, 0, 0, 2), 0)).unwrap();
    let client = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
    let local: SocketAddr = (Ipv4Addr::LOCALHOST, 0).into();
    client.bind(&local.into()).unwrap();
    client.connect(&mac.local_addr().unwrap().into()).unwrap();
    let (stream, _) = mac.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let server = thread::spawn(move || crate::serve_on(stream, &script).unwrap());
    (client.into(), server)
}

/// RFC 3711's keys for one direction. `label` is 0 for media, 3 for reports.
struct Protection {
    key: [u8; 32],
    auth: [u8; 20],
    salt: [u8; 14],
}

fn keystream(key: &[u8; 32], counter: [u8; 16], len: usize) -> Vec<u8> {
    let cipher = Aes256::new(key.into());
    let start = u128::from_be_bytes(counter);
    (0..len.div_ceil(16) as u128)
        .flat_map(|i| {
            let mut block = (start + i).to_be_bytes().into();
            cipher.encrypt_block(&mut block);
            block
        })
        .take(len)
        .collect()
}

impl Protection {
    fn new(master: &[u8], label: u8) -> Self {
        let key: [u8; 32] = master[..32].try_into().unwrap();
        let derive = |label: u8, len: usize| {
            let mut counter = [0; 16];
            counter[..14].copy_from_slice(&master[32..46]);
            counter[7] ^= label;
            keystream(&key, counter, len)
        };
        Self {
            key: derive(label, 32).try_into().unwrap(),
            auth: derive(label + 1, 20).try_into().unwrap(),
            salt: derive(label + 2, 14).try_into().unwrap(),
        }
    }

    fn crypt(&self, ssrc: [u8; 4], index: u32, data: &mut [u8]) {
        let mut counter = [0; 16];
        counter[..14].copy_from_slice(&self.salt);
        for (i, byte) in ssrc.iter().enumerate() {
            counter[4 + i] ^= byte;
        }
        for (i, byte) in index.to_be_bytes().iter().enumerate() {
            counter[10 + i] ^= byte;
        }
        let stream = keystream(&self.key, counter, data.len());
        data.iter_mut().zip(stream).for_each(|(a, b)| *a ^= b);
    }

    fn tag(&self, data: &[u8], after: &[u8]) -> [u8; 10] {
        let mut mac = Hmac::<Sha1>::new_from_slice(&self.auth).unwrap();
        mac.update(data);
        mac.update(after);
        mac.finalize().into_bytes()[..10].try_into().unwrap()
    }
}

/// One stream's socket and its place in the numbering.
struct Leg {
    socket: UdpSocket,
    media: Protection,
    reports: Protection,
    kind: u8,
    ssrc: [u8; 4],
    /// Starts just before the 16-bit number wraps.
    index: u32,
    /// The next index of each further strip, which has a sender of its own.
    strips: [u32; 3],
    /// When the first report came that is protected with other keys.
    foreign: Cell<Option<Instant>>,
}

impl Leg {
    fn new(
        host: Ipv4Addr,
        port: u16,
        client: SocketAddr,
        from_client: &[u8],
        to_client: &[u8],
        kind: u8,
    ) -> Self {
        let socket = UdpSocket::bind((host, port)).unwrap();
        socket.connect((client.ip(), port)).unwrap();
        Self {
            socket,
            media: Protection::new(to_client, 0),
            reports: Protection::new(from_client, 3),
            kind,
            ssrc: [kind, 2, 3, 4],
            index: 65_533,
            strips: [65_500, 7, 65_000],
            foreign: Cell::new(None),
        }
    }

    /// The next packet. `kind` is the type of the Mac's header extension.
    fn seal(&mut self, timestamp: u32, end: bool, kind: u16, payload: &[u8]) -> Vec<u8> {
        let mut data = vec![0x90, self.kind | u8::from(end) << 7];
        data.extend_from_slice(&(self.index as u16).to_be_bytes());
        data.extend_from_slice(&timestamp.to_be_bytes());
        data.extend_from_slice(&self.ssrc);
        data.extend_from_slice(&kind.to_be_bytes());
        data.extend_from_slice(&[0, 1, 0, 1, 0, 1]);
        let start = data.len();
        data.extend_from_slice(payload);
        self.media.crypt(self.ssrc, self.index, &mut data[start..]);
        let rollover = (self.index >> 16).to_be_bytes();
        let tag = self.media.tag(&data, &rollover);
        data.extend_from_slice(&tag);
        self.index += 1;
        data
    }

    /// Send as this strip's sender.
    fn on_strip(&mut self, strip: usize, send: impl FnOnce(&mut Self)) {
        let Some(at) = strip.checked_sub(1) else {
            return send(self);
        };
        let first = (self.ssrc, self.index);
        self.ssrc = (u32::from_be_bytes(first.0) + strip as u32).to_be_bytes();
        self.index = self.strips[at];
        send(self);
        self.strips[at] = self.index;
        (self.ssrc, self.index) = first;
    }

    fn send(&mut self, timestamp: u32, end: bool, payload: &[u8]) {
        let data = self.seal(timestamp, end, 0x9301, payload);
        self.transmit(&data);
    }

    fn transmit(&self, packet: &[u8]) {
        match self.socket.send(packet) {
            // Linux says here that the client has already closed its end.
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {}
            sent => drop(sent.unwrap()),
        }
    }

    /// The next report within `time`, decrypted, once its protection and sender
    /// are checked.
    fn report(&self, sender: [u8; 4], time: Duration) -> Option<Vec<u8>> {
        let mut buffer = [0; 2048];
        self.socket.set_read_timeout(Some(time)).unwrap();
        let len = self.socket.recv(&mut buffer).ok()?;
        let (body, tag) = buffer[..len].split_at(len - 10);
        if self.reports.tag(body, &[]) != tag {
            // Those of a new offer can overtake it, as it comes over TCP.
            let since = self.foreign.get().unwrap_or_else(Instant::now);
            self.foreign.set(Some(since));
            let brief = since.elapsed() < Duration::from_secs(2);
            assert!(brief, "the reports' protection");
            return None;
        }
        assert_eq!(body[4..8], sender, "the sender named in the offer");
        let (report, index) = body.split_at(body.len() - 4);
        let index = u32::from_be_bytes(index.try_into().unwrap());
        assert_eq!(index >> 31, 1, "reports are encrypted");
        let mut report = report.to_vec();
        self.reports
            .crypt(sender, index & 0x7fff_ffff, &mut report[8..]);
        Some(report)
    }

    /// False if none came, though the client is still there to send one.
    fn await_receiver_report(&self, sender: [u8; 4], left: &AtomicBool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let report = self.report(sender, Duration::from_millis(50));
            if report.is_some_and(|report| report[1] == 201) {
                return true;
            }
            // Where closing a session ends its streams at once, none comes any more.
            if left.load(Ordering::Acquire) {
                return true;
            }
        }
        false
    }
}

/// What the Mac's encoder makes its next picture from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    Nothing,
    Previous,
    /// The newest acknowledged picture.
    Kept(u32),
}

/// Decides the next picture as the Mac does: a request brings a keyframe or a
/// refresh, unless it comes too soon after the last keyframe.
#[derive(Default)]
struct Encoder {
    acknowledged: Option<u32>,
    last_keyframe: Option<Instant>,
}

/// Stands in for the Mac's one second.
const LEAST_GAP: Duration = Duration::from_millis(60);

impl Encoder {
    fn timestamp(number: u32) -> u32 {
        number.wrapping_mul(400).wrapping_sub(1000)
    }

    /// Read what the client sent since the last picture.
    fn next(&mut self, leg: &Leg, sender: [u8; 4], number: u32, codec: Codec, deaf: bool) -> From {
        let mut from = From::Previous;
        while let Some(report) = leg.report(sender, Duration::from_millis(1)) {
            match report[..4] {
                [0x80, 201, 0, 1] => {}
                [0x80, 204, 0, 7] => assert_eq!(report[8..12], *b"RCTL"),
                [0x80, 204, 0, 3] => {
                    assert_eq!(codec, Codec::Hevc, "H.264 has no acknowledgements");
                    assert_eq!(report[8..12], [0, 0, 0, 5]);
                    let sent = |&n: &u32| Self::timestamp(n).to_be_bytes() == report[12..16];
                    let picture = (0..number).rev().find(sent);
                    self.acknowledged = Some(picture.expect("a picture this Mac sent"));
                }
                [form @ (0x81 | 0x82), 206, 0, words] => {
                    assert_eq!(report[8..12], leg.ssrc, "the stream it is about");
                    assert_eq!(words, if form == 0x81 { 2 } else { 3 });
                    let soon = self
                        .last_keyframe
                        .is_some_and(|last| last.elapsed() < LEAST_GAP);
                    if soon || deaf {
                        continue;
                    }
                    from = From::Nothing;
                    if form == 0x82 {
                        assert_eq!(report[12..], [15, 0, 8, 112], "3840 by 2160");
                        from = self.acknowledged.map_or(From::Nothing, From::Kept);
                    }
                }
                _ => panic!("an unknown report {report:x?}"),
            }
        }
        if number == 0 {
            from = From::Nothing;
        }
        if from == From::Nothing {
            self.last_keyframe = Some(Instant::now());
        }
        from
    }
}

/// The sender number in an offer: field 1 of the stream, inside the deflated
/// part of a property list.
fn sender(offer: &[u8], stream_field: u8) -> ([u8; 4], Vec<u8>) {
    let at = offer
        .windows(2)
        .position(|bytes| bytes == [0x78, 0x9c])
        .expect("deflated data");
    let mut blob = Vec::new();
    let mut inflate = flate2::read::ZlibDecoder::new(&offer[at..]);
    io::Read::read_to_end(&mut inflate, &mut blob).unwrap();
    assert_eq!(blob[..5], [8, 1, 16, 1, stream_field << 3 | 2]);
    let mut rest = &blob[5..];
    while rest[0] & 0x80 != 0 {
        rest = &rest[1..]; // the stream's length
    }
    assert_eq!(rest[1], 8, "field 1");
    let value = rest[2..]
        .iter()
        .take(5)
        .scan(true, |more, byte| {
            let take = *more;
            *more = byte & 0x80 != 0;
            take.then_some(byte)
        })
        .enumerate()
        .fold(0u64, |sum, (i, byte)| {
            sum | u64::from(byte & 0x7f) << (7 * i)
        });
    ((value as u32).to_be_bytes(), blob)
}

/// The most the video may take: field 2 of the limit whose field 3 says that it
/// is for the screen.
fn limit(blob: &[u8]) -> u32 {
    let mark = [0x18, 0x80, 0x80, 0x10];
    let end = blob.windows(4).position(|bytes| bytes == mark);
    let end = end.expect("a limit for the screen");
    let start = blob[..end]
        .windows(3)
        .rposition(|bytes| bytes == [8, 0, 0x10]);
    let digits = blob[start.expect("its value") + 3..end].iter().rev();
    digits.fold(0, |sum, byte| sum << 7 | u32::from(byte & 0x7f))
}

fn virtual_layout(pixels: (u16, u16), points: (u16, u16)) -> Vec<u8> {
    let mut message = layout(pixels, 0x5);
    let display = message.len() - 0x38;
    let density = f64::from(pixels.0) / f64::from(points.0);
    message[display..][..8].copy_from_slice(&density.to_be_bytes());
    for (at, edge) in [
        (24, points.1),
        (26, points.0),
        (32, pixels.1),
        (34, pixels.0),
    ] {
        message[display + at..][..2].copy_from_slice(&edge.to_be_bytes());
    }
    message
}

/// A sender report, as a Mac sends on each stream. The client takes it for one by
/// its type alone, so the protection is left out.
fn sender_report(ssrc: [u8; 4]) -> Vec<u8> {
    let mut report = vec![0x80, 200, 0, 6];
    report.extend_from_slice(&ssrc);
    report.resize(28, 0);
    report.extend_from_slice(&[0; 10]);
    report
}

/// Send only what a Mac with a still screen does, until the client leaves.
fn heartbeat(outgoing: &mut Records) -> io::Result<()> {
    while outgoing.send(&[2]).is_ok() {
        thread::sleep(Duration::from_millis(500));
    }
    Ok(())
}

pub fn desktop(
    stream: TcpStream,
    key: [u8; 16],
    iv: [u8; 16],
    script: &Script,
    lab: Option<Arc<Lab>>,
    seen: &mut Seen,
) -> io::Result<()> {
    let opening = virtual_layout((3840, 2160), (1920, 1080));
    let client = stream.peer_addr()?;
    let (mut outgoing, mut incoming) = Records::both_ways(stream, key, iv);
    let host = Ipv4Addr::new(127, 0, 0, script.host);
    let free_port = || {
        let socket = UdpSocket::bind((host, 0)).unwrap();
        socket.local_addr().unwrap().port()
    };
    let (sound_port, video_port) = script.ports.unwrap_or_else(|| (free_port(), free_port()));
    let reply = |body: &[u8]| {
        let mut sized = (body.len() as u16).to_be_bytes().to_vec();
        sized.extend_from_slice(body);
        rectangle((0, 0, 0, 0), 1010, &sized)
    };

    let name_ports = {
        let mut ports = vec![0, 1, 0, 1, 0, 0, 0, 0];
        for port in [sound_port, video_port] {
            ports.extend_from_slice(&port.to_be_bytes());
            ports.extend_from_slice(&[0, 0, 0, 1]);
        }
        ports.resize(36, 0);
        reply(&ports)
    };
    let accept = reply(&[0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

    let (main, second) = script.monitors;
    // Display changes asked for, and not yet answered with a layout.
    let (unanswered, overlaps) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let mut monitors = Displays::new(main, second, false);
    let mut announced = false;
    let early = Aes128::new(&key.into());
    let offer = loop {
        let Ok(message) = incoming.receive() else {
            return Ok(());
        };
        // What it is asked to watch before the offer counts too.
        if let Some(lab) = &lab {
            lab.hears(&message, &early, main);
        }
        match message[0] {
            0x1d => {
                seen.virtual_display = true;
                assert_eq!(message.len(), 12 + 0x9c + 5 * 0x1c);
                assert_eq!(message[12 + 0x9c..][..8], [0, 0, 15, 0, 0, 0, 8, 112]);
                outgoing.send(&opening)?;
            }
            // Someone who only looks, or uses another mode.
            2 if message[4..8] != 1010i32.to_be_bytes() => outgoing.send(&monitors.layout())?,
            0x0d if monitors.choose(&message, seen) => outgoing.send(&monitors.layout())?,
            2 if !announced => {
                if !seen.virtual_display {
                    outgoing.send(&monitors.layout())?;
                }
                announced = true;
                if matches!(script.fault, Fault::Busy | Fault::Refused) {
                    let mut no = [0, 3, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1];
                    // The code, of which 1 says that another viewer has it.
                    no[15] += u8::from(script.fault == Fault::Refused);
                    outgoing.send(&reply(&no))?;
                    continue;
                }
                outgoing.send(&name_ports)?;
            }
            0x1c => break message,
            _ => {}
        }
    };
    // Set once the client's connection has ended.
    let left = Arc::new(AtomicBool::new(false));
    let legs = |offer: &[u8], recording: Option<&Recording>| {
        let short = |at: usize| usize::from(u16::from_be_bytes([offer[at], offer[at + 1]]));
        let video = 0x80 + short(0x0a);
        let (sound_sender, _) = sender(&offer[0x80..video], 3);
        let (video_sender, blob) = sender(&offer[video + 92..], 5);
        let offers_hevc = blob.windows(5).any(|bytes| bytes == b"POSE:");
        assert_eq!(offers_hevc, script.codec == Codec::Hevc);
        if let Some(recording) = recording {
            // Fields 6 and 7 of the stream: how many strips, and 1.
            let strips = [6 << 3, recording.strips as u8, 7 << 3, 1];
            assert!(blob.windows(4).any(|bytes| bytes == strips), "strips");
        }
        let sound = Leg::new(
            host,
            sound_port,
            client,
            &offer[0x24..0x52],
            &offer[0x52..0x80],
            101,
        );
        let picture = Leg::new(
            host,
            video_port,
            client,
            &offer[video..video + 46],
            &offer[video + 46..video + 92],
            script.codec.payload_type(),
        );
        // A firewall lets the Mac's packets in only once this side has sent.
        assert!(sound.await_receiver_report(sound_sender, &left));
        assert!(picture.await_receiver_report(video_sender, &left));
        (sound, picture, video_sender, limit(&blob))
    };
    let (mut sound, mut picture, mut video_sender, allowed) =
        legs(&offer, script.recording.as_ref());
    seen.offers = 1;
    seen.limits.push(allowed);
    // Answered at once, unless the script holds the answer back.
    let (answer_at, restarts) = match script.fault {
        Fault::LateAnswer { at, restarts } => (at, restarts),
        _ => (0, false),
    };
    let mut held = answer_at > 0;
    if !held {
        outgoing.send(&accept)?;
    }

    // Another Mac, whose packets reach the same port.
    let other = UdpSocket::bind((Ipv4Addr::new(127, 0, 0, script.host + 10), video_port)).unwrap();
    // Every message from the client is read, so that it never blocks.
    let (more_offers, offers) = mpsc::channel();
    let (typing, typed) = mpsc::channel();
    let (answering, overlapping) = (Arc::clone(&unanswered), Arc::clone(&overlaps));
    let gone = Arc::clone(&left);
    let (hearing, cipher) = (lab.clone(), Aes128::new(&key.into()));
    if let Some(lab) = &lab {
        lab.streams();
    }
    thread::spawn(move || {
        while let Ok(message) = incoming.receive() {
            if let Some(lab) = &hearing {
                lab.hears(&message, &cipher, main);
            }
            match message[0] {
                4 => {
                    let keysym = u32::from_be_bytes(message[4..8].try_into().unwrap());
                    let _ = typing.send(Done::Key(keysym, message[1] == 1));
                }
                0x1c => {
                    let _ = more_offers.send(message);
                }
                0x1d => {
                    if answering.fetch_add(1, Ordering::SeqCst) > 0 {
                        overlapping.fetch_add(1, Ordering::SeqCst);
                    }
                    let _ = more_offers.send(message);
                }
                _ => {}
            }
        }
        gone.store(true, Ordering::Release);
    });
    let mut encoder = Encoder::default();
    if let Some(usual) = &script.recording {
        let mut recording = usual;
        let (began, mut at) = (Instant::now(), 0);
        let (mut restarted, mut lost) = (false, false);
        // The next frame is the first of its size, and the last one lacked strips.
        let (mut first, mut lacks) = (true, false);
        for number in 0.. {
            // An answer held back is sent once its picture has gone.
            if held && number >= answer_at {
                outgoing.send(&accept)?;
                held = false;
            }
            if restarts && held && number == 3 {
                outgoing.send(&name_ports)?;
            }
            let mut asked = offers.try_recv().ok();
            // A new offer takes the place of the streams at once.
            if let Some(offer) = asked.take_if(|message| message[0] == 0x1c) {
                // Offers come before the answer to the last one, which the client
                // must not send.
                seen.offer_overlaps += u32::from(held);
                drop((sound, picture));
                let allowed;
                (sound, picture, video_sender, allowed) = legs(&offer, Some(recording));
                seen.offers += 1;
                seen.limits.push(allowed);
                held = number < answer_at;
                if !held {
                    outgoing.send(&accept)?;
                }
                encoder = Encoder::default();
            }
            let resize = asked;
            let later = number >= AFTER_PICTURES && script.shown.load(Ordering::Acquire);
            let restarts = matches!(script.fault, Fault::Restarts | Fault::StopsForGood)
                && later
                && !restarted;
            if resize.is_some() || restarts {
                restarted |= restarts;
                drop((sound, picture));
                if let Some(message) = resize {
                    assert_eq!(message[12 + 0x7d], 1, "dynamic");
                    let side = |at: usize| u16::from_be_bytes([message[at + 2], message[at + 3]]);
                    let size = (side(12 + 0x9c), side(12 + 0xa0));
                    let points = (side(12 + 0xa4), side(12 + 0xa8));
                    seen.display = Some((size, points));
                    // It also keeps to the most that it was told.
                    let most = (side(12 + 0x8a), side(12 + 0x8e));
                    let fits = size.0 <= most.0 && size.1 <= most.1;
                    if script.fault == Fault::StuckDisplay || !fits {
                        outgoing.send(&opening)?;
                        outgoing.send(&name_ports)?;
                        return heartbeat(&mut outgoing);
                    }
                    let large = usual.large.as_deref().filter(|_| strips(size) > 1);
                    recording = large.unwrap_or(usual);
                    (at, first) = (0, true);
                    outgoing.send(&virtual_layout(size, points))?;
                    unanswered.fetch_sub(1, Ordering::SeqCst);
                    seen.changes += 1;
                    seen.overlaps = overlaps.load(Ordering::SeqCst);
                }
                outgoing.send(&name_ports)?;
                let Ok(offer) = offers.recv() else {
                    return Ok(());
                };
                seen.offers += 1;
                if script.fault == Fault::StopsForGood {
                    return heartbeat(&mut outgoing);
                }
                let allowed;
                (sound, picture, video_sender, allowed) = legs(&offer, Some(recording));
                seen.limits.push(allowed);
                outgoing.send(&accept)?;
                encoder = Encoder::default();
            }
            if later && script.fault == Fault::GoesSilent
                || number > 0 && script.fault == Fault::StandsStill
            {
                return heartbeat(&mut outgoing);
            }
            // A recording has no refreshes to answer with.
            let mut from = encoder.next(&picture, video_sender, number, script.codec, false);
            let waits = number > 0 && script.fault == Fault::Undecodable || lacks;
            while waits && from != From::Nothing {
                if outgoing.send(&[2]).is_err() {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(5));
                from = encoder.next(&picture, video_sender, number, script.codec, false);
            }
            if from != From::Previous {
                at = 0;
            }
            if at == 0 && lost {
                recording = recording.after_loss.as_deref().unwrap_or(recording);
            }
            let lose = script.fault == Fault::LostPacket && number % 120 == 119;
            lost |= lose;
            let starts = std::mem::take(&mut first) && recording.strips > 1;
            lacks = starts && script.fault == Fault::MissingStrips;
            match script.fault {
                Fault::NoVideo => {}
                Fault::Undecodable if number == 0 => {
                    recording.send_undecodable(&mut picture, number);
                }
                Fault::NeverWhole if recording.strips > 1 => {
                    recording.send_strips(&mut picture, number, at, 0..1, lose);
                }
                Fault::MissingStrips if starts => {
                    recording.send_strips(&mut picture, number, at, 0..1, lose);
                }
                Fault::LateStrips(late) if starts => {
                    recording.send_strips(&mut picture, number, at, 0..1, lose);
                    thread::sleep(late);
                    recording.send_strips(&mut picture, number, at, 1..recording.strips, lose);
                }
                _ => recording.send(&mut picture, number, at, lose),
            }
            at = (at + recording.strips) % recording.pictures.len();
            let time = Duration::from_micros(u64::from(number) * 16_667);
            let sound_stops = match script.fault {
                Fault::SoundStops => number >= 20,
                // By the clock, as a slow PC sends fewer pictures a second.
                Fault::SoundPauses => number >= 20 && began.elapsed() < Duration::from_secs(15),
                fault => fault == Fault::NoSound,
            };
            // Another offer has its own numbering, and goes on with the other type.
            if script.fault == Fault::OtherSound && number >= 20 {
                sound.kind = 102;
            }
            while !recording.sound.is_empty()
                && !sound_stops
                && Duration::from_millis(u64::from(sound.index - 65_533) * 10) <= time
            {
                let count = sound.index - 65_533;
                let unit = &recording.sound[count as usize % recording.sound.len()];
                sound.send(count * 480, true, unit);
            }
            // Reports on both streams about every second, which is how the client
            // knows that a stream is alive.
            if number % 60 == 0 {
                sound.transmit(&sender_report(sound.ssrc));
                picture.transmit(&sender_report(picture.ssrc));
            }
            if let Some(lab) = &lab {
                for message in lab.outbox() {
                    let _ = outgoing.send(&message);
                }
            }
            if outgoing.send(&[2]).is_err() {
                break;
            }
            thread::sleep((began + time).saturating_duration_since(Instant::now()));
        }
        // The client has left, so this ends.
        seen.done.extend(typed);
        return Ok(());
    }
    for tick in 0..2000u32 {
        let unit = vec![tick as u8; 40];
        let _ = other.send_to(&[0x90; 200], (client.ip(), video_port));
        sound.send(tick * 480, true, &unit);
        seen.sound.push((tick * 480, unit));
        if script.fault == Fault::DisplayGone && tick == 10 {
            let _ = outgoing.send(&layout((6016, 3384), 0x4));
        }
        if tick % 2 == 0 && script.fault != Fault::NoVideo {
            let number = tick / 2;
            let deaf = script.fault == Fault::Deaf;
            let from = encoder.next(&picture, video_sender, number, script.codec, deaf);
            send_picture(&mut picture, script, number, from, seen);
        }
        thread::sleep(Duration::from_millis(5));
        if outgoing.send(&[2]).is_err() {
            break; // the client has left
        }
    }
    Ok(())
}

/// A picture's parts, as a decoder should get them. The slice says which picture
/// it is and which one it needs.
fn parts(codec: Codec, number: u32, from: From) -> Vec<Vec<u8>> {
    let needs = match from {
        From::Nothing => "nothing".to_owned(),
        From::Previous => (number - 1).to_string(),
        From::Kept(number) => number.to_string(),
    };
    let mut body = format!("picture {number} needs {needs};").into_bytes();
    body.resize(3000, number as u8 | 1);
    let slice = |header: &[u8]| [header, &body].concat();
    match (codec, from == From::Nothing) {
        (Codec::Hevc, true) => vec![vec![64, 1, 1], vec![66, 1, 2], slice(&[38, 1])],
        (Codec::Hevc, false) => vec![slice(&[2, 1])],
        (Codec::H264, true) => vec![vec![0x67, 1], vec![0x68, 2], slice(&[0x65])],
        (Codec::H264, false) => vec![slice(&[0x41])],
    }
}

/// Read back the number of a slice [`parts`] made, and the one it needs.
pub fn read_slice(slice: &[u8]) -> Option<(u32, Option<u32>)> {
    let start = slice.windows(8).position(|bytes| bytes == b"picture ")?;
    let end = slice.iter().position(|&byte| byte == b';')?;
    let text = std::str::from_utf8(&slice[start + 8..end]).ok()?;
    let (number, needs) = text.split_once(" needs ")?;
    Some((number.parse().ok()?, needs.parse().ok()))
}

/// The settings the way each codec carries them, then the slice in three pieces.
fn send_picture(leg: &mut Leg, script: &Script, number: u32, from: From, seen: &mut Seen) {
    let codec = script.codec;
    let timestamp = Encoder::timestamp(number);
    let extension = match from {
        From::Nothing => 0x9311,
        From::Previous => 0x9301,
        From::Kept(_) => 0x9331,
    };
    let parts = parts(codec, number, from);
    for part in &parts {
        seen.video.extend_from_slice(&[0, 0, 0, 1]);
        seen.video.extend_from_slice(part);
    }
    let (slice, settings) = parts.split_last().unwrap();
    if let [first, second] = settings {
        let payload = match codec {
            Codec::Hevc => [&[96, 1, 0, 3][..], first, &[0, 3], second].concat(),
            Codec::H264 => {
                let head = b"\x92\0\0\0....avcC\x01\x64\0\x33\xff\xe1\0\x02";
                [&head[..], first, &[1, 0, 2], second].concat()
            }
        };
        leg.send(timestamp, false, &payload);
    }
    let (header, body) = slice.split_at(if codec == Codec::Hevc { 2 } else { 1 });
    let pieces: Vec<_> = body.chunks(1000).collect();
    let mut packets = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        let last = i == pieces.len() - 1;
        let split = u8::from(i == 0) << 7 | u8::from(last) << 6;
        let payload = match codec {
            Codec::Hevc => [&[98, 1, split | header[0] >> 1][..], piece].concat(),
            Codec::H264 => [
                &[header[0] & 0xe0 | 28, split | header[0] & 0x1f][..],
                piece,
            ]
            .concat(),
        };
        packets.push(leg.seal(timestamp, last, extension, &payload));
    }
    match script.fault {
        Fault::LostPacket if number == 2 => drop(packets.remove(1)),
        Fault::Shuffled => packets.swap(1, 2),
        _ => {}
    }
    for packet in packets {
        leg.transmit(&packet);
    }
}
