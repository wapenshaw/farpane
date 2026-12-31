//! Asks the local network which addresses a `.local` name has (multicast DNS, RFC 6762).
//!
//! Windows can do that too, but waits for an answer on every network adapter. The
//! virtual ones of Hyper-V and WSL never give one, and each lookup then took 15 seconds,
//! at every connection and every change of the picture.

use std::hash::{BuildHasher as _, RandomState};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs as _, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

const EVERYONE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
/// When to ask, from the start. Packets to everyone get lost easily on Wi-Fi.
const ASKS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(200),
    Duration::from_millis(600),
];
/// Who has not answered by then is not there, or on another network.
const LIMIT: Duration = Duration::from_secs(1);
const LOOK_AGAIN: Duration = Duration::from_millis(5);

const ANSWER: u16 = 0x8000;
const ADDRESS: u16 = 1;
const INTERNET: u16 = 1;
/// In a question it asks for an answer to the sender alone. In an answer it says that
/// there is no other. Neither is part of the class.
const TOP_BIT: u16 = 0x8000;

/// The name without the dot at its end, if it is one that only the local network knows.
/// Names with more parts can be those of a company, which its own servers know.
pub fn local(host: &str) -> Option<&str> {
    let host = host.strip_suffix('.').unwrap_or(host);
    let (name, last) = host.split_once('.')?;
    let is_local = last.eq_ignore_ascii_case("local") && (1..=63).contains(&name.len());
    is_local.then_some(host)
}

/// The IPv4 addresses of this name, or none if nobody answers. It takes a second at most.
pub fn look_up(host: &str) -> io::Result<Vec<Ipv4Addr>> {
    ask(host, &adapters()?, EVERYONE)
}

/// This PC's own address on each network. A question that names none goes out on one
/// network only, which can be a virtual one.
fn adapters() -> io::Result<Vec<Ipv4Addr>> {
    // Windows' own name for all addresses of this PC. Nothing is looked up for it.
    let own = ("..localmachine", 0).to_socket_addrs()?;
    let own = own.filter_map(|address| match address.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
        _ => None,
    });
    Ok(own.collect())
}

/// Asks from each of these addresses at once. The first answer counts.
fn ask(host: &str, from: &[Ipv4Addr], whom: SocketAddr) -> io::Result<Vec<Ipv4Addr>> {
    let mut sockets = Vec::new();
    for ip in from {
        // An adapter can go away meanwhile.
        if let Ok(socket) = UdpSocket::bind((*ip, 0)) {
            socket.set_nonblocking(true)?;
            sockets.push(socket);
        }
    }
    let id = RandomState::new().hash_one(host) as u16;
    let question = question(id, host);
    let began = Instant::now();
    let mut asks = ASKS.iter().peekable();
    let mut packet = [0; 9000];
    while !sockets.is_empty() && began.elapsed() < LIMIT {
        if asks.next_if(|at| **at <= began.elapsed()).is_some() {
            for socket in &sockets {
                // A network that cannot take it must not keep the others from answering.
                let _ = socket.send_to(&question, whom);
            }
        }
        for socket in &sockets {
            // An error says that nothing is there, or that a packet did not arrive.
            while let Ok((length, _)) = socket.recv_from(&mut packet) {
                let found = answers(&packet[..length], id, host).unwrap_or_default();
                if !found.is_empty() {
                    return Ok(found);
                }
            }
        }
        thread::sleep(LOOK_AGAIN);
    }
    Ok(Vec::new())
}

fn question(id: u16, host: &str) -> Vec<u8> {
    let mut packet = Vec::new();
    for field in [id, 0, 1, 0, 0, 0] {
        packet.extend(field.to_be_bytes());
    }
    for label in host.split('.') {
        packet.push(label.len() as u8);
        packet.extend(label.as_bytes());
    }
    packet.push(0);
    packet.extend(ADDRESS.to_be_bytes());
    packet.extend((INTERNET | TOP_BIT).to_be_bytes());
    packet
}

/// The addresses that this packet gives for the name, those that a PC gave itself for
/// want of a better one last. None if it is no answer to this question.
fn answers(packet: &[u8], id: u16, host: &str) -> Option<Vec<Ipv4Addr>> {
    let mut reader = Reader { packet, at: 0 };
    let its_id = reader.number()?;
    let flags = reader.number()?;
    if its_id != id || flags & ANSWER == 0 {
        return None;
    }
    let questions = reader.number()?;
    let mut records = 0;
    for _ in 0..3 {
        records += usize::from(reader.number()?);
    }
    for _ in 0..questions {
        reader.name()?;
        reader.take(4)?;
    }
    let mut found = Vec::new();
    for _ in 0..records {
        let name = reader.name()?;
        let (kind, class) = (reader.number()?, reader.number()? & !TOP_BIT);
        let lives = reader.take(4)? != [0; 4];
        let length = reader.number()?;
        let data = reader.take(length.into())?;
        if (kind, class) != (ADDRESS, INTERNET) || !lives || !name.eq_ignore_ascii_case(host) {
            continue;
        }
        let address = Ipv4Addr::from(<[u8; 4]>::try_from(data).ok()?);
        let is_one = !address.is_unspecified()
            && !address.is_loopback()
            && !address.is_multicast()
            && !address.is_broadcast();
        if is_one && !found.contains(&address) {
            found.push(address);
        }
    }
    found.sort_by_key(Ipv4Addr::is_link_local);
    Some(found)
}

struct Reader<'a> {
    packet: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let taken = self.packet.get(self.at..)?.get(..count)?;
        self.at += count;
        Some(taken)
    }

    fn number(&mut self) -> Option<u16> {
        self.take(2)
            .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// A name can go on at an earlier place in the packet. Each jump has to go further
    /// back, so it ends.
    fn name(&mut self) -> Option<String> {
        let mut name = String::new();
        let mut back = None;
        let mut before = self.at;
        loop {
            let length = usize::from(self.take(1)?[0]);
            match length {
                0 => break,
                1..=63 => {
                    if !name.is_empty() {
                        name.push('.');
                    }
                    name.push_str(&String::from_utf8_lossy(self.take(length)?));
                }
                0xc0.. => {
                    let to = (length & 0x3f) << 8 | usize::from(self.take(1)?[0]);
                    if to >= before {
                        return None;
                    }
                    back.get_or_insert(self.at);
                    (before, self.at) = (to, to);
                }
                _ => return None,
            }
        }
        self.at = back.unwrap_or(self.at);
        Some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "studio.local";
    const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;

    /// An answer to `question` with these records, whose names point at the question's.
    fn answer(question: &[u8], records: &[(u16, u32, &[u8])]) -> Vec<u8> {
        let mut packet = question.to_vec();
        packet[2] = 0x84;
        packet[7] = records.len() as u8;
        for (kind, lives, data) in records {
            packet.extend([0xc0, 12]);
            packet.extend(kind.to_be_bytes());
            packet.extend((INTERNET | TOP_BIT).to_be_bytes());
            packet.extend(lives.to_be_bytes());
            packet.extend((data.len() as u16).to_be_bytes());
            packet.extend(*data);
        }
        packet
    }

    #[test]
    fn only_names_of_the_local_network_are_asked_for_there() {
        for host in ["studio.local", "Studio.LOCAL", "studio.local."] {
            assert_eq!(local(host), Some(host.trim_end_matches('.')), "{host}");
        }
        let long = format!("{}.local", "a".repeat(64));
        for host in [
            "studio",
            "local",
            ".local",
            "mac.corp.local",
            "studio.example",
            &long,
        ] {
            assert_eq!(local(host), None, "{host}");
        }
    }

    #[test]
    fn an_answer_gives_the_addresses_of_the_name_that_was_asked_for() {
        let asked = question(7, NAME);
        let given = answer(
            &asked,
            &[
                (28, 120, &[0xfe; 16]),
                (ADDRESS, 120, &[169, 254, 3, 4]),
                (ADDRESS, 120, &[192, 0, 2, 10]),
                (ADDRESS, 120, &[192, 0, 2, 10]),
                // It is on its way out.
                (ADDRESS, 0, &[192, 0, 2, 11]),
                (ADDRESS, 120, &[127, 0, 0, 1]),
            ],
        );
        let expected = vec![Ipv4Addr::new(192, 0, 2, 10), Ipv4Addr::new(169, 254, 3, 4)];
        assert_eq!(answers(&given, 7, "Studio.Local"), Some(expected));
        assert_eq!(answers(&given, 7, "other.local"), Some(vec![]));
        assert_eq!(answers(&given, 8, NAME), None, "another question");
        assert_eq!(answers(&asked, 7, NAME), None, "the question itself");
    }

    #[test]
    fn nonsense_never_panics_or_goes_on_forever() {
        let good = answer(&question(7, NAME), &[(ADDRESS, 120, &[192, 0, 2, 10])]);
        for at in 0..good.len() {
            let _ = answers(&good[..at], 7, NAME);
            for value in [0, 1, 0x3f, 0x40, 0xc0, 0xff] {
                let mut bad = good.clone();
                bad[at] = value;
                let _ = answers(&bad, 7, NAME);
            }
        }
        // A name that points at itself.
        let mut circle = good;
        let at = question(7, NAME).len();
        circle[at..at + 2].copy_from_slice(&[0xc0, at as u8]);
        assert_eq!(answers(&circle, 7, NAME), None);
    }

    #[test]
    fn a_lost_question_is_asked_again_and_what_is_no_answer_is_passed_over() {
        let mac = UdpSocket::bind("127.0.0.1:0").unwrap();
        mac.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let whom = mac.local_addr().unwrap();
        let answering = thread::spawn(move || {
            let mut packet = [0; 512];
            mac.recv_from(&mut packet).unwrap();
            let (length, from) = mac.recv_from(&mut packet).unwrap();
            let asked = &packet[..length];
            let given = answer(asked, &[(ADDRESS, 120, &[192, 0, 2, 10])]);
            let mut other = given.clone();
            other[0] ^= 1;
            for sent in [&b"nonsense"[..], &other, &given] {
                mac.send_to(sent, from).unwrap();
            }
        });
        assert_eq!(
            ask(NAME, &[HERE], whom).unwrap(),
            [Ipv4Addr::new(192, 0, 2, 10)]
        );
        answering.join().unwrap();
    }

    #[test]
    fn nobody_is_waited_for_longer_than_a_second() {
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let began = Instant::now();
        let found = ask(NAME, &[HERE], silent.local_addr().unwrap()).unwrap();
        assert!(found.is_empty(), "{found:?}");
        let took = began.elapsed();
        assert!(took >= LIMIT && took < LIMIT * 5, "{took:?}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_says_which_addresses_this_pc_has() {
        let own = adapters().unwrap();
        assert!(own.iter().all(|ip| !ip.is_loopback()), "{}", own.len());
        for ip in own {
            assert!(UdpSocket::bind((ip, 0)).is_ok());
        }
    }
}
