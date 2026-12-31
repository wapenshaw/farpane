use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::str::FromStr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context as _;

use crate::mdns;

const DEFAULT_PORT: u16 = 5900;
/// For each address a name stands for.
const PATIENCE: Duration = Duration::from_secs(5);

/// Set if nothing beyond this PC may be reached.
static ONLY_HERE: AtomicBool = AtomicBool::new(false);

/// From now on nothing is connected to beyond this PC, and no other name is looked up,
/// whatever the user types or a file says. It is for trying Farpane by a script, with a
/// scripted Mac, and cannot be undone.
pub fn stay_here() {
    ONLY_HERE.store(true, Ordering::Release);
}

/// Whether only this PC may be reached.
pub fn stays_here() -> bool {
    ONLY_HERE.load(Ordering::Acquire)
}

fn not_here() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "this Farpane was started to reach only this PC",
    )
}

/// Every connection to a Mac is opened here.
pub(crate) fn open(address: &SocketAddr, patience: Duration) -> io::Result<TcpStream> {
    if stays_here() && !address.ip().is_loopback() {
        return Err(not_here());
    }
    TcpStream::connect_timeout(address, patience)
}

/// The names that the log must not hold, with the placeholder each one has
/// in it. A placeholder is the same for the whole run, so the log still shows
/// which Mac or user is meant.
static HIDDEN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Keeps `name` out of the log from now on, as `<kind N>`, where N counts the
/// names of that kind in this run. Only the log is changed: the window keeps
/// the real text.
pub fn hide(kind: &str, name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let mut hidden = HIDDEN.lock().expect("no holder panics");
    if hidden.iter().any(|(known, _)| known == name) {
        return;
    }
    let number = hidden
        .iter()
        .filter(|(_, placeholder)| placeholder.starts_with(&format!("<{kind} ")))
        .count()
        + 1;
    hidden.push((name.to_owned(), format!("<{kind} {number}>")));
}

/// `text` with every hidden name replaced by its placeholder. Names are
/// replaced longest first, so that a name inside another is not cut short.
pub fn hidden(text: &str) -> String {
    let mut names = HIDDEN.lock().expect("no holder panics").clone();
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    let mut text = text.to_owned();
    for (name, placeholder) in &names {
        text = replace_word(&text, name, placeholder);
    }
    text
}

/// Replaces `word` in any case, but not inside of a longer word.
pub fn replace_word(text: &str, word: &str, with: &str) -> String {
    // Only ASCII letters change, so every place stays the same.
    let (low, word) = (text.to_ascii_lowercase(), word.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    while let Some(at) = low[done..].find(&word).map(|at| done + at) {
        let end = at + word.len();
        let inside = |outer: Option<char>, inner: Option<char>| {
            outer.is_some_and(is_word) && inner.is_some_and(is_word)
        };
        if inside(low[..at].chars().next_back(), word.chars().next())
            || inside(low[end..].chars().next(), word.chars().next_back())
        {
            let next = at + word.chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[done..next]);
            done = next;
        } else {
            out.push_str(&text[done..at]);
            out.push_str(with);
            done = end;
        }
    }
    out + &text[done..]
}

/// Whether `c` belongs to a word.
pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where a Mac is, as the user wrote it. What a name stands for is only looked up to
/// connect, and never kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// A name, or an address in numbers without brackets. The spelling stays.
    pub host: String,
    pub port: u16,
}

/// What two addresses are compared by.
#[derive(PartialEq)]
enum Host {
    /// With the network interface that the address is on, if it names one.
    Number(IpAddr, Option<String>),
    /// In small letters. A dot at the end stays, as it makes another name of it.
    Name(String),
}

/// Which step to a Mac failed, before it said anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// The system does not know this name.
    LookingUp(String),
    /// The system knows the name, but not where it is.
    NoAddress(String),
    /// None of its addresses let this PC connect.
    Connecting(Address),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LookingUp(host) => write!(f, "looking up {host}"),
            Self::NoAddress(host) => write!(f, "{host} has no address"),
            Self::Connecting(address) => write!(f, "connecting to {address}"),
        }
    }
}

impl std::error::Error for Failed {}

impl Address {
    /// Whether both stand for the same host and port, however each is written. Names
    /// are not looked up, so two names of one Mac are two addresses.
    pub fn is_same(&self, other: &Self) -> bool {
        self.port == other.port && self.compared() == other.compared()
    }

    /// Whether this text is the same address, however it is written. Unlike one that is
    /// parsed, it is not hidden in the log from now on: it can be a word that is being typed.
    pub fn is_written(&self, text: &str) -> bool {
        Self::read(text).is_ok_and(|other| self.is_same(&other))
    }

    /// Whether the host needs no lookup. It may name the network interface it is on.
    pub(crate) fn is_number(&self) -> bool {
        number(&self.host).is_some()
    }

    fn compared(&self) -> Host {
        match number(&self.host) {
            Some((ip, scope)) => Host::Number(ip, scope.map(str::to_owned)),
            None => Host::Name(self.host.to_ascii_lowercase()),
        }
    }

    /// What the name stands for now, by the local network or else by the system, which may
    /// take many seconds.
    pub fn resolve(&self) -> io::Result<Vec<SocketAddr>> {
        let near = self.nearby();
        match near.is_empty() {
            true => self.known(),
            false => Ok(near),
        }
    }

    /// What the local network itself says of a name that only it knows. It is asked on
    /// Windows alone, whose own lookup can be slow, and there is none if nobody answers.
    fn nearby(&self) -> Vec<SocketAddr> {
        let Some(name) = mdns::local(&self.host).filter(|_| cfg!(windows) && !stays_here()) else {
            return Vec::new();
        };
        let began = Instant::now();
        let found = mdns::look_up(name).unwrap_or_default();
        log::debug!(
            "the local network gave {} addresses after {} ms",
            found.len(),
            began.elapsed().as_millis()
        );
        let found = found.into_iter().map(|ip| (ip, self.port).into());
        found.collect()
    }

    /// What the system says.
    fn known(&self) -> io::Result<Vec<SocketAddr>> {
        let is_here =
            || self.host.eq_ignore_ascii_case("localhost") || number(&self.host).is_some();
        if stays_here() && !is_here() {
            return Err(not_here());
        }
        let found = (self.host.as_str(), self.port).to_socket_addrs()?;
        Ok(found.collect())
    }

    /// Try every address the name stands for.
    pub fn connect(&self) -> anyhow::Result<TcpStream> {
        let known = || self.known();
        self.reach(self.nearby(), known, |address| open(address, PATIENCE))
    }

    /// Try the addresses of the local network, and if none of them answers, also those that
    /// only the system knows, such as one on another network or an IPv6 one. A Mac that
    /// refuses did answer, so then the slow lookup is spared.
    fn reach<T>(
        &self,
        near: Vec<SocketAddr>,
        known: impl FnOnce() -> io::Result<Vec<SocketAddr>>,
        mut open: impl FnMut(&SocketAddr) -> io::Result<T>,
    ) -> anyhow::Result<T> {
        let looked_up = || known().with_context(|| Failed::LookingUp(self.host.clone()));
        if near.is_empty() {
            return self.first_of(looked_up()?, open);
        }
        let mut refused = false;
        let first = self.first_of(near.clone(), |address| {
            open(address).inspect_err(|error| {
                refused |= error.kind() == io::ErrorKind::ConnectionRefused;
            })
        });
        if first.is_ok() || refused {
            return first;
        }
        let mut others = looked_up().unwrap_or_default();
        others.retain(|address| !near.contains(address));
        log::debug!(
            "no address answered, the system has {} others",
            others.len()
        );
        match others.is_empty() {
            true => first,
            false => self.first_of(others, open),
        }
    }

    /// The first of these that opens, or why the last one did not.
    fn first_of<T>(
        &self,
        found: Vec<SocketAddr>,
        mut open: impl FnMut(&SocketAddr) -> io::Result<T>,
    ) -> anyhow::Result<T> {
        let mut last = None;
        for address in &found {
            match open(address) {
                Ok(opened) => return Ok(opened),
                Err(error) => last = Some(error),
            }
        }
        match last {
            Some(error) => Err(error).with_context(|| Failed::Connecting(self.clone())),
            None => Err(Failed::NoAddress(self.host.clone()).into()),
        }
    }
}

impl Address {
    /// As a user would type it, which [`str::parse`] reads back.
    pub fn typed(&self) -> String {
        let Self { host, port } = self;
        match (host.contains(':'), *port == DEFAULT_PORT) {
            (_, true) => host.clone(),
            (true, false) => format!("[{host}]:{port}"),
            (false, false) => format!("{host}:{port}"),
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} port {}", self.host, self.port)
    }
}

impl FromStr for Address {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> anyhow::Result<Self> {
        let address = Self::read(text)?;
        hide("Mac", &address.host);
        Ok(address)
    }
}

impl Address {
    /// `host`, `host:port`, `[v6]`, `[v6]:port` or a bare IPv6 address, which can have
    /// the interface it is on, as in `fe80::1%12`. The errors never repeat the text, as
    /// it can hold a password that was pasted with it.
    fn read(text: &str) -> anyhow::Result<Self> {
        let text = text.trim();
        anyhow::ensure!(
            !text.contains("://"),
            "leave out the part up to ://, and enter only the name or IP address"
        );
        anyhow::ensure!(
            !text.contains('@'),
            "enter the user name in its own field, without @ here"
        );
        let (host, port) = if let Some(rest) = text.strip_prefix('[') {
            let (host, after) = rest.split_once(']').context("missing ] in the address")?;
            anyhow::ensure!(is_v6(host), "only an IPv6 address goes between [ and ]");
            match after.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if after.is_empty() => (host, None),
                None => anyhow::bail!("unexpected text after ]"),
            }
        } else if is_v6(text) {
            (text, None)
        } else {
            let (host, port) = match text.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (text, None),
            };
            anyhow::ensure!(
                port.is_none_or(|port| !port.contains(':')),
                "this is no IPv6 address. One with a port goes in brackets, as in [2001:db8::4]:5900"
            );
            check_name(host)?;
            (host, port)
        };
        let port = match port {
            Some(port) => parse_port(port).context("the port must be from 1 to 65535")?,
            None => DEFAULT_PORT,
        };
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }
}

/// Digits only, as Rust also takes a plus sign.
fn parse_port(text: &str) -> Option<u16> {
    let is_number = (1..=5).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|port| is_number && *port != 0)
}

/// An address in numbers, and the interface it is on.
fn number(host: &str) -> Option<(IpAddr, Option<&str>)> {
    if let Ok(ip) = host.parse() {
        return Some((ip, None));
    }
    let (ip, scope) = host.split_once('%')?;
    let ip = ip.parse::<Ipv6Addr>().ok()?;
    // Windows has numbers for them, and other systems names such as `eth0.10`.
    let is_scope = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    (!scope.is_empty() && scope.chars().all(is_scope)).then_some((ip.into(), Some(scope)))
}

fn is_v6(host: &str) -> bool {
    matches!(number(host), Some((IpAddr::V6(_), _)))
}

/// Whether this can be the name of a computer, or an IPv4 address.
fn check_name(host: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!host.is_empty(), "the address has no computer name");
    // A dot at the end says that nothing is to be added to the name.
    let name = host.strip_suffix('.').unwrap_or(host);
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
    anyhow::ensure!(
        name.chars().all(is_part),
        "a computer name has only letters, digits, hyphens and dots"
    );
    let fits = |label: &str| (1..=63).contains(&label.len());
    anyhow::ensure!(
        name.len() <= 253 && name.split('.').all(fits),
        "this is no computer name. Check its dots and its length"
    );
    // Some systems read 10.1 as 10.0.0.1, and others look it up as a name.
    let is_ip = host.parse::<Ipv4Addr>().is_ok();
    anyhow::ensure!(
        is_ip || !name.split('.').all(is_numeric),
        "an IP address has four numbers up to 255, as in 192.0.2.10"
    );
    Ok(())
}

/// Whether some system takes this part of a name for a number.
fn is_numeric(label: &str) -> bool {
    match label.strip_prefix("0x").or(label.strip_prefix("0X")) {
        Some(hex) => hex.bytes().all(|b| b.is_ascii_hexdigit()),
        None => label.bytes().all(|b| b.is_ascii_digit()),
    }
}

#[cfg(test)]
mod tests {
    use socket2::{Domain, Socket, Type};

    use super::*;

    #[test]
    fn addresses_take_an_optional_port() {
        for (text, host, port) in [
            ("studio.local", "studio.local", 5900),
            ("10.0.0.4:5901", "10.0.0.4", 5901),
            ("fe80::1", "fe80::1", 5900),
            ("[fe80::1]", "fe80::1", 5900),
            ("[fe80::1]:5902", "fe80::1", 5902),
            // As they are written, apart from the space around them.
            ("  Studio.local ", "Studio.local", 5900),
            ("studio.local:5901\t", "studio.local", 5901),
            ("studio.example.test", "studio.example.test", 5900),
            ("studio.example.test.", "studio.example.test.", 5900),
            ("studio.example.test.:5901", "studio.example.test.", 5901),
            ("studio", "studio", 5900),
            ("al_mac-2", "al_mac-2", 5900),
            ("büro.local", "büro.local", 5900),
            ("4studio.7", "4studio.7", 5900),
            ("192.0.2.10:5900", "192.0.2.10", 5900),
            ("192.0.2.10:1", "192.0.2.10", 1),
            ("192.0.2.10:65535", "192.0.2.10", 65535),
            ("[2001:db8::4]:5901", "2001:db8::4", 5901),
            ("2001:DB8::4", "2001:DB8::4", 5900),
            // All of it is the address, as a port needs brackets.
            ("2001:db8::4:5901", "2001:db8::4:5901", 5900),
            ("::ffff:192.0.2.10", "::ffff:192.0.2.10", 5900),
            ("fe80::1%12", "fe80::1%12", 5900),
            ("[fe80::1%eth0.10]:5901", "fe80::1%eth0.10", 5901),
        ] {
            let host = host.to_owned();
            let address = Address { host, port };
            assert_eq!(text.parse::<Address>().unwrap(), address);
            assert_eq!(address.typed().parse::<Address>().unwrap(), address);
        }
        for bad in [
            "",
            ":5900",
            "mac:",
            "mac:0",
            "mac:70000",
            "[fe80::1",
            "[::1]x",
            "   ",
            ".",
            ".local",
            "a..b",
            "studio.local..",
            "mac:00",
            "mac:+5900",
            "mac:-1",
            "mac: 5900",
            "mac:065536",
            "mac:5900:1",
            "mac:five",
            "[mac]:5900",
            "[192.0.2.10]:5900",
            "[]:5900",
            "[::1]:",
            "[::1]:0",
            "[[::1]]",
            "::1]",
            "fe80::zz",
            "fe80::1%",
            "[fe80::1%a b]",
            "192.0.2.10%2",
            "studio.local/desk",
            "studio.local\\desk",
            "studio.local?x",
            "studio.local#x",
            "stu%64io.local",
            "two names",
            "stu\u{0}dio",
            "stu\ndio",
            "stu\u{202e}dio",
            "al:secret@studio.local",
            "al@studio.local",
            "vnc://studio.local",
            "farpane://studio.local",
            "http://studio.local/",
            // Not an IP address, though some system takes it for one.
            "300.1.1.1",
            "10.1",
            "192.0.2.10.",
            "192.0.2",
            "0x7f.1",
            "5900",
            &"a".repeat(64),
            &"a.".repeat(128),
        ] {
            let error = bad.parse::<Address>().expect_err(bad);
            let told = format!("{error:#}");
            assert!(!told.contains("secret") && !told.contains("al@"), "{told}");
        }
    }

    #[test]
    fn an_address_is_the_same_however_it_is_written() {
        let same = |one: &str, other: &str| {
            let [one, other] = [one, other].map(|text| text.parse::<Address>().unwrap());
            assert_eq!(one.is_same(&other), other.is_same(&one));
            one.is_same(&other)
        };
        for (one, other) in [
            ("Studio.LOCAL", "studio.local:5900"),
            ("192.0.2.10", "192.0.2.10:5900"),
            ("2001:db8::4", "[2001:0DB8:0:0::0004]:5900"),
            ("fe80::1%12", "[FE80:0::1%12]"),
        ] {
            assert!(same(one, other), "{one} {other}");
        }
        for (one, other) in [
            ("studio.local", "studio.local:5901"),
            // The first can get the network's own ending.
            ("studio.example.test", "studio.example.test."),
            ("studio", "studio.local"),
            ("fe80::1%12", "fe80::1%13"),
            ("fe80::1%12", "fe80::1"),
            ("192.0.2.10", "::ffff:192.0.2.10"),
        ] {
            assert!(!same(one, other), "{one} {other}");
        }
    }

    /// A name whose first address leads nowhere, as with IPv6 on many networks.
    #[test]
    fn the_next_address_is_tried_when_one_leads_nowhere() {
        let address: Address = "studio.example.test:5901".parse().unwrap();
        let v6: SocketAddr = "[2001:db8::4]:5901".parse().unwrap();
        let v4: SocketAddr = "192.0.2.10:5901".parse().unwrap();
        let mut tried = Vec::new();
        let opened = address.first_of(vec![v6, v4], |at| {
            tried.push(*at);
            match at.is_ipv4() {
                true => Ok(*at),
                false => Err(io::ErrorKind::NetworkUnreachable.into()),
            }
        });
        assert_eq!((opened.unwrap(), tried), (v4, vec![v6, v4]));

        // Once one opens, no other is tried.
        let first = address.first_of(vec![v6, v4], |at| Ok(*at));
        assert_eq!(first.unwrap(), v6);

        let refused = || io::Error::from(io::ErrorKind::ConnectionRefused);
        let error = address.first_of(vec![v6, v4], |_| Err::<(), _>(refused()));
        let error = error.expect_err("none opened");
        let cause = error.root_cause().downcast_ref::<io::Error>();
        assert_eq!(cause.unwrap().kind(), io::ErrorKind::ConnectionRefused);
        let none = address.first_of(Vec::new(), |_| Ok(()));
        assert!(none.unwrap_err().to_string().ends_with("has no address"));
    }

    /// The Mac is on two networks, or can only be reached over IPv6.
    #[test]
    fn the_system_is_asked_too_when_nobody_answers_at_the_addresses_of_the_local_network() {
        use io::ErrorKind::{ConnectionRefused, HostUnreachable, TimedOut};
        let address: Address = "studio.local".parse().unwrap();
        let at = |text: &str| -> SocketAddr { text.parse().unwrap() };
        let (near, other) = (at("192.0.2.10:5900"), at("192.0.2.11:5900"));
        let (known, v6) = (at("198.51.100.4:5900"), at("[2001:db8::4]:5900"));
        // What the local network gives, what the system gives, who answers, then the
        // addresses that are tried and whether the system is asked.
        type Row = (
            Vec<SocketAddr>,
            Vec<SocketAddr>,
            Vec<SocketAddr>,
            Vec<SocketAddr>,
            bool,
        );
        let rows: [Row; 6] = [
            (vec![near], vec![v6], vec![near, v6], vec![near], false),
            (vec![near], vec![near, v6], vec![v6], vec![near, v6], true),
            (
                vec![near, other],
                vec![known],
                vec![known],
                vec![near, other, known],
                true,
            ),
            (vec![], vec![known, v6], vec![v6], vec![known, v6], true),
            // No address is tried twice, and nothing new leaves the first answer.
            (vec![near], vec![near], vec![], vec![near], true),
            (vec![near], vec![], vec![], vec![near], true),
        ];
        for (near, known, answers, expected, asks) in rows {
            let (mut tried, mut asked) = (Vec::new(), false);
            let system = || {
                asked = true;
                Ok(known.clone())
            };
            let opened = address.reach(near.clone(), system, |at| {
                tried.push(*at);
                match answers.contains(at) {
                    true => Ok(*at),
                    false => Err(TimedOut.into()),
                }
            });
            assert_eq!((&tried, asked), (&expected, asks), "{near:?} {known:?}");
            match answers.is_empty() {
                true => assert!(opened.unwrap_err().to_string().starts_with("connecting to")),
                false => assert_eq!(opened.unwrap(), *expected.last().unwrap()),
            }
        }

        // The Mac is there and Screen Sharing is off, also if one more address is dead.
        for kinds in [[ConnectionRefused, TimedOut], [TimedOut, ConnectionRefused]] {
            let mut kinds = kinds.into_iter();
            let system = || panic!("the system was asked");
            let open = |_: &SocketAddr| Err::<(), _>(io::Error::from(kinds.next().unwrap()));
            assert!(address.reach(vec![near, other], system, open).is_err());
        }

        // A lookup that fails afterwards does not hide that the Mac was found.
        let unknown = || Err(io::ErrorKind::NotFound.into());
        let open = |_: &SocketAddr| Err::<(), _>(io::Error::from(HostUnreachable));
        let error = address.reach(vec![near], unknown, open).unwrap_err();
        assert!(error.to_string().starts_with("connecting to"), "{error}");
        let error = address.reach(vec![], unknown, open).unwrap_err();
        assert!(error.to_string().starts_with("looking up"), "{error}");
    }

    /// The same with real sockets, on this computer only.
    #[test]
    fn a_refused_address_does_not_keep_the_next_from_opening() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let open = listener.local_addr().unwrap();
        // Taken, so that no other test listens there, but it does not listen either.
        let reserved = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        reserved.bind(&any.into()).unwrap();
        let closed = reserved.local_addr().unwrap().as_socket().unwrap();
        let address: Address = format!("localhost:{}", open.port()).parse().unwrap();
        let connect = |at: &SocketAddr| TcpStream::connect_timeout(at, PATIENCE);
        let stream = address.first_of(vec![closed, open], connect).unwrap();
        assert_eq!(stream.peer_addr().unwrap(), open);
    }

    #[test]
    fn numbers_are_resolved_without_a_lookup() {
        for text in ["192.0.2.10:5901", "[2001:db8::4]:5901"] {
            let address: Address = text.parse().unwrap();
            assert_eq!(address.resolve().unwrap(), [text.parse().unwrap()]);
        }
        // Windows counts its interfaces, and 1 is always the loopback.
        let scoped: Address = "[fe80::1%1]:5901".parse().unwrap();
        match scoped.resolve().unwrap()[..] {
            [SocketAddr::V6(found)] => assert_eq!(found.scope_id(), 1),
            ref other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_hidden_name_has_the_same_placeholder_every_time() {
        // Only this test uses the kind, so its numbers are this test's own.
        hide("Lane", "lane-one.test");
        hide("Lane", "lane-two.test");
        hide("Lane", "lane-one.test");
        let text = hidden("connecting to lane-one.test port 5901, lane-two.test, lane-one.test");
        assert_eq!(text, "connecting to <Lane 1> port 5901, <Lane 2>, <Lane 1>");
        assert_eq!(hidden("Lane-ONE.test"), "<Lane 1>", "any case");
        // What is only compared, such as a word that is being typed, hides nothing.
        let saved: Address = "lane-saved.test".parse().unwrap();
        assert!(saved.is_written("LANE-saved.test:5900") && !saved.is_written("lane-typed"));
        assert_eq!(hidden("lane-typed"), "lane-typed");
        // A short name stays inside of other words, or no line could be read.
        hide("Lane", "xq");
        assert_eq!(
            hidden("xqueue of xq, C:\\Users\\xq\\a"),
            "xqueue of <Lane 3>, C:\\Users\\<Lane 3>\\a"
        );
    }

    #[test]
    fn a_real_connection_error_holds_no_hidden_name() {
        // Loopback only: a port that nothing listens on, so the connection is refused.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let address: Address = format!("localhost:{port}").parse().unwrap();
        let error = address.connect().expect_err("nothing listens there");
        let text = hidden(&format!("{error:#}"));
        assert!(!text.contains("localhost"), "{text}");
        assert!(text.contains(&format!(" port {port}")), "{text}");
        assert!(text.contains("<Mac "), "{text}");
    }
}
