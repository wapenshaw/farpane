//! A feed and a file served on this PC.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead as _, BufReader};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, mpsc};

use ring::signature::{Ed25519KeyPair, KeyPair as _};

use super::*;
use crate::folders::Trial;

/// No step takes nearly as long, also on a slow PC.
const LONG: Duration = Duration::from_secs(30);

pub fn payload() -> Vec<u8> {
    (0..200_000).map(|at| (at % 251) as u8).collect()
}

/// The SHA-256 of `bytes`, as a feed has it.
fn sum_of(bytes: &[u8]) -> String {
    let sum = Sha256::digest(bytes);
    sum.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// That of the file that is served.
fn good() -> String {
    sum_of(&payload())
}

/// A key of the tests' own. `seed` tells them apart.
fn key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn public(seed: u8) -> [u8; 32] {
    key(seed).public_key().as_ref().try_into().unwrap()
}

/// The signature of the key `seed` for a file, as the feed has it.
fn signature(seed: u8, version: &str, system: &str, size: u64, sha256: &str) -> String {
    let version = Version::parse(version).unwrap_or(Version(0, 0, 0));
    let text = signed(version, system, size, &hex(sha256).unwrap_or_default());
    let signature = key(seed).sign(text.as_bytes());
    let bytes = signature.as_ref().iter();
    bytes.map(|byte| format!("{byte:02x}")).collect()
}

/// What a path is answered with.
#[derive(Clone)]
pub enum Answer {
    Ok(Vec<u8>),
    /// A length, and only these bytes before the connection is closed.
    Short(u64, Vec<u8>),
    /// A length, these bytes, and then nothing while the server lives.
    Stall(u64, Vec<u8>),
    Redirect(String),
    Status(u16),
}

/// Answers on this PC, over plain HTTP.
pub struct Server {
    pub address: String,
    answers: Arc<Mutex<HashMap<String, Answer>>>,
    /// The request lines and headers, as they came.
    asked: Arc<Mutex<Vec<String>>>,
}

impl Server {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let answers: Arc<Mutex<HashMap<String, Answer>>> = Arc::default();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let (from, to) = (Arc::clone(&answers), Arc::clone(&asked));
        thread::spawn(move || {
            // Held, so that a stalled connection stays open.
            let mut stalled = Vec::new();
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let mut request = String::new();
                while let Some(Ok(line)) = lines.next() {
                    if line.is_empty() {
                        break;
                    }
                    request.push_str(&line);
                    request.push('\n');
                }
                let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
                to.lock().unwrap().push(request);
                let answer = from.lock().unwrap().get(&path).cloned();
                let answer = answer.unwrap_or(Answer::Status(404));
                let head = |status: &str, length: u64| {
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\
                         Set-Cookie: a=b\r\nConnection: close\r\n\r\n"
                    )
                };
                let (head, body) = match &answer {
                    Answer::Ok(body) => (head("200 OK", body.len() as u64), body.clone()),
                    Answer::Short(length, body) | Answer::Stall(length, body) => {
                        (head("200 OK", *length), body.clone())
                    }
                    Answer::Redirect(to) => (
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\
                             Connection: close\r\n\r\n"
                        ),
                        Vec::new(),
                    ),
                    Answer::Status(status) => (head(&format!("{status} No"), 0), Vec::new()),
                };
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                if matches!(answer, Answer::Stall(..)) {
                    stalled.push(stream);
                }
            }
        });
        Self {
            address,
            answers,
            asked,
        }
    }

    pub fn answer(&self, path: &str, answer: Answer) {
        self.answers.lock().unwrap().insert(path.into(), answer);
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.address)
    }

    pub fn requests(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// Serve a feed that offers `version` with this SHA-256, and the file.
    pub fn offers(&self, version: &str, sha256: &str) {
        let feed = feed(version, &self.url("/file"), payload().len() as u64, sha256);
        self.answer("/feed.json", Answer::Ok(feed.into_bytes()));
        self.answer("/file", Answer::Ok(payload()));
    }

    /// The same, of a newer version with the sum of the file.
    pub fn offers_newer(&self) {
        self.offers("1.1.0", &good());
    }

    /// A source that asks this server, for a Farpane 1.0.0.
    pub fn source(&self) -> Source {
        Source {
            feed: self.url("/feed.json"),
            plain: true,
            only_here: true,
            running: Version(1, 0, 0),
            key: public(1),
        }
    }
}

fn feed(version: &str, url: &str, size: u64, sha256: &str) -> String {
    let signature = signature(1, version, SYSTEM_IN_FEED, size, sha256);
    feed_signed(version, url, size, sha256, &signature)
}

fn feed_signed(version: &str, url: &str, size: u64, sha256: &str, signature: &str) -> String {
    serde_json::json!({
        "version": version,
        "date": "2027-01-15",
        "notes": ["One thing", "Another\u{7}"],
        "somethingNew": { "is": "ignored" },
        "files": { SYSTEM_IN_FEED: { "url": url, "size": size, "sha256": sha256, "signature": signature } },
    })
    .to_string()
}

fn offer(server: &Server) -> Offer {
    match check(&server.source()) {
        Ok(Found::Newer(offer)) => offer,
        other => panic!("no offer: {other:?}"),
    }
}

/// Download what `server` offers, into a folder of its own.
fn fetched(server: &Server, offer: &Offer) -> (Trial, PathBuf, Result<(), Problem>) {
    let trial = Trial::new();
    let part = trial.0.join("update").join("part");
    let cancel = AtomicBool::new(false);
    let done = download(&server.source(), offer, &part, &cancel, &mut |_| {});
    (trial, part, done.map(drop))
}

#[test]
fn a_newer_version_is_offered_downloaded_and_kept() {
    let server = Server::start();
    server.offers_newer();
    let offer = offer(&server);
    assert_eq!(offer.version, Version(1, 1, 0));
    assert_eq!(offer.date.as_deref(), Some("2027-01-15"));
    assert_eq!(offer.notes, ["One thing", "Another"]);
    let trial = Trial::new();
    let part = trial.0.join("update").join("part");
    let (cancel, mut arrived) = (AtomicBool::new(false), Vec::new());
    let done = download(&server.source(), &offer, &part, &cancel, &mut |size| {
        arrived.push(size);
    });
    assert_eq!(done.map(drop), Ok(()));
    assert_eq!(fs::read(&part).unwrap(), payload());
    assert_eq!(arrived.last(), Some(&offer.size));
    for request in server.requests() {
        let request = request.to_lowercase();
        let version = env!("CARGO_PKG_VERSION");
        assert!(request.contains(&format!("user-agent: farpane/{version}\n")));
        assert!(!request.contains("cookie") && !request.contains("authorization"));
    }
}

#[test]
fn the_same_and_an_older_version_are_not_taken() {
    let server = Server::start();
    for version in ["1.0.0", "0.9.0"] {
        server.offers(version, &good());
        assert_eq!(check(&server.source()), Ok(Found::UpToDate));
        // Also not if the file itself is asked about, with its own sum.
        server.offers_newer();
        let mut claims = offer(&server);
        claims.version = Version::parse(version).unwrap();
        let verified = verify(&server.source(), &claims, payload().as_slice());
        assert_eq!(verified, Err(Problem::Different));
    }
}

#[test]
fn a_file_of_another_sum_than_the_feed_says_is_deleted() {
    let server = Server::start();
    let mut other = payload();
    other[1000] ^= 1;
    // The feed has another sum, and then the file is another one.
    for (sha256, served) in [(sum_of(&other), payload()), (good(), other.clone())] {
        server.offers("1.1.0", &sha256);
        server.answer("/file", Answer::Ok(served));
        let (_trial, part, done) = fetched(&server, &offer(&server));
        assert_eq!(done, Err(Problem::Different));
        assert!(!part.exists());
    }
    // As Windows writes it.
    server.offers("1.1.0", &good().to_uppercase());
    let (_trial, _part, done) = fetched(&server, &offer(&server));
    assert_eq!(done, Ok(()));
}

#[test]
fn a_feed_that_cannot_be_used_is_refused() {
    let server = Server::start();
    let check_of = |body: String| {
        server.answer("/feed.json", Answer::Ok(body.into_bytes()));
        check(&server.source())
    };
    let url = server.url("/file");
    for bad in [
        "not json".to_owned(),
        "{}".into(),
        feed("1.1", &url, 1, &good()),
        feed("v1.1.0", &url, 1, &good()),
        feed("1.1.0", &url, 0, &good()),
        feed("1.1.0", &url, MOST_FILE + 1, &good()),
        feed("1.1.0", &url, 1, ""),
        feed("1.1.0", &url, 1, &good()[1..]),
        feed("1.1.0", &url, 1, &format!("{}0", good())),
        feed("1.1.0", &url, 1, &"g".repeat(64)),
        feed("1.1.0", &url, 1, &"+1".repeat(32)),
        // Larger than a feed is read.
        format!("{{\"version\":\"1.1.0\",\"x\":\"{}\"}}", "a".repeat(70_000)),
    ] {
        assert_eq!(check_of(bad), Err(Problem::Feed));
    }
    let none = r#"{"version":"1.1.0","files":{"other-system":{"url":"","size":1,"sha256":""}}}"#;
    assert_eq!(check_of(none.into()), Ok(Found::Nothing));
    assert_eq!(
        check_of(r#"{"version":"1.1.0"}"#.into()),
        Ok(Found::Nothing)
    );
    server.answer("/feed.json", Answer::Status(500));
    assert_eq!(check(&server.source()), Err(Problem::Unreachable));
}

#[test]
fn a_file_of_another_size_than_the_feed_says_is_not_kept() {
    let server = Server::start();
    server.offers_newer();
    let offer = offer(&server);
    let whole = payload();
    let half = whole[..whole.len() / 2].to_vec();
    let mut longer = whole.clone();
    longer.push(0);
    for answer in [
        // The connection ends early, with and without saying how much there was.
        Answer::Short(whole.len() as u64, half.clone()),
        Answer::Ok(half),
        Answer::Ok(longer),
    ] {
        server.answer("/file", answer);
        let (_trial, part, done) = fetched(&server, &offer);
        assert_eq!(done, Err(Problem::Size));
        assert!(!part.exists());
    }
}

#[test]
fn a_download_that_is_given_up_or_goes_quiet_leaves_no_file() {
    let server = Server::start();
    server.offers_newer();
    let offer = offer(&server);
    let whole = payload();
    let half = whole[..whole.len() / 2].to_vec();
    server.answer("/file", Answer::Stall(whole.len() as u64, half));
    let trial = Trial::new();
    let part = trial.0.join("update").join("part");

    let cancel = Arc::new(AtomicBool::new(false));
    let (done, result) = mpsc::channel();
    let (source, asked, to) = (server.source(), offer.clone(), part.clone());
    let cancels = Arc::clone(&cancel);
    thread::spawn(move || {
        let stop = Arc::clone(&cancels);
        let mut progress = move |_| stop.store(true, Ordering::Relaxed);
        done.send(download(&source, &asked, &to, &cancels, &mut progress).map(drop))
    });
    let result = result
        .recv_timeout(LONG)
        .expect("the cancelled download ends");
    assert_eq!(result, Err(Problem::Cancelled));
    assert!(!part.exists());

    let cancel = AtomicBool::new(false);
    let quiet = Duration::from_millis(300);
    let began = Instant::now();
    let source = server.source();
    let done = download_within(&source, &offer, &part, &cancel, &mut |_| {}, quiet);
    assert_eq!(done.map(drop), Err(Problem::Unreachable));
    assert!(began.elapsed() < LONG);
    assert!(!part.exists());
}

#[test]
fn only_https_is_fetched_from_elsewhere_and_only_this_pc_if_asked() {
    let server = Server::start();
    let release = Source {
        plain: false,
        only_here: false,
        ..server.source()
    };
    let development = Source {
        plain: true,
        ..release.clone()
    };
    let here = Source {
        only_here: true,
        ..development.clone()
    };
    for (address, by_release, by_development, only_here) in [
        ("https://example.test/a", true, true, false),
        ("https://127.0.0.1/a", true, true, true),
        ("https://[::1]:8/a", true, true, true),
        ("http://127.0.0.1/a", false, true, true),
        ("http://localhost:8/a", false, true, true),
        ("http://example.test/a", false, false, false),
        ("http://192.0.2.1/a", false, false, false),
        ("http://127.0.0.1.example.test/a", false, false, false),
        ("https://name@example.test/a", false, false, false),
        ("ftp://127.0.0.1/a", false, false, false),
        ("file:///a", false, false, false),
        ("/a", false, false, false),
    ] {
        let allows = |source| allowed(address, source).is_ok();
        assert_eq!(allows(&release), by_release, "{address}");
        assert_eq!(allows(&development), by_development, "{address}");
        assert_eq!(allows(&here), only_here, "{address}");
    }
}

/// One limit for all of a check, so that a chain of slow redirects does not add up.
#[test]
fn a_check_ends_in_time_whatever_the_server_does() {
    let server = Server::start();
    server.answer("/feed.json", Answer::Stall(100, b"{".to_vec()));
    let within = Duration::from_millis(500);
    let began = Instant::now();
    assert_eq!(
        check_within(&server.source(), within),
        Err(Problem::Unreachable)
    );
    server.answer("/feed.json", Answer::Redirect("/feed.json".into()));
    let spent = check_within(&server.source(), Duration::ZERO);
    assert_eq!(spent, Err(Problem::Unreachable));
    assert!(began.elapsed() < LONG);
}

#[test]
fn every_redirect_is_held_to_the_rule() {
    let server = Server::start();
    server.offers_newer();
    let feed = server.answers.lock().unwrap()["/feed.json"].clone();
    server.answer("/moved", feed);
    server.answer("/feed.json", Answer::Redirect("/moved".into()));
    assert!(matches!(check(&server.source()), Ok(Found::Newer(_))));
    for elsewhere in ["http://192.0.2.1/feed", "https://192.0.2.1/feed"] {
        server.answer("/feed.json", Answer::Redirect(elsewhere.into()));
        assert_eq!(check(&server.source()), Err(Problem::Refused));
    }
    server.answer("/feed.json", Answer::Redirect("/feed.json".into()));
    assert_eq!(check(&server.source()), Err(Problem::Unreachable));
    for (next, to) in [
        ("https://b.test/x", "https://b.test/x"),
        ("//b.test/x", "https://b.test/x"),
        ("/x", "https://a.test/x"),
        ("x", "https://a.test/dir/x"),
    ] {
        let from = "https://a.test/dir/feed.json";
        assert_eq!(resolve(from, next).as_deref(), Ok(to));
    }
}

#[test]
fn nothing_beyond_this_pc_is_asked_if_so_started() {
    let server = Server::start();
    let mut source = server.source();
    // An address that is reserved for documentation, so nothing is there.
    source.feed = "https://192.0.2.1/feed.json".into();
    assert_eq!(check(&source), Err(Problem::Refused));
    // The file that a feed on this PC names is held to it too.
    let feed = feed("1.1.0", "https://192.0.2.1/file", 1, &good());
    server.answer("/feed.json", Answer::Ok(feed.into_bytes()));
    assert_eq!(check(&server.source()), Err(Problem::Refused));
}

#[test]
fn the_checked_file_is_checked_again_before_it_runs() {
    let server = Server::start();
    server.offers_newer();
    let offer = offer(&server);
    let (_trial, part, done) = fetched(&server, &offer);
    assert_eq!(done, Ok(()));
    let checked = check_again(&server.source(), &offer, part.clone(), None).expect("still good");
    #[cfg(windows)]
    assert!(fs::write(&part, "another").is_err(), "it is held");
    drop(checked);
    fs::write(&part, "another").unwrap();
    let again = check_again(&server.source(), &offer, part.clone(), None);
    assert!(again.is_err());
    assert!(!part.exists());
}

#[test]
fn only_what_is_signed_for_this_version_system_and_file_is_offered() {
    let server = Server::start();
    let (url, size, sum) = (server.url("/file"), payload().len() as u64, good());
    let checked = |signature: &str| {
        let feed = feed_signed("1.1.0", &url, size, &sum, signature);
        read_feed(feed.as_bytes(), &server.source())
    };
    let right = signature(1, "1.1.0", SYSTEM_IN_FEED, size, &sum);
    assert!(matches!(checked(&right), Ok(Found::Newer(_))));
    let mut changed = right.clone();
    changed.replace_range(..1, if right.starts_with('0') { "1" } else { "0" });
    for wrong in [
        String::new(),
        right[2..].to_owned(),
        changed,
        // By another key, for an older version, for another system, and for another file.
        signature(2, "1.1.0", SYSTEM_IN_FEED, size, &sum),
        signature(1, "1.0.0", SYSTEM_IN_FEED, size, &sum),
        signature(1, "1.1.0", "other-system", size, &sum),
        signature(1, "1.1.0", SYSTEM_IN_FEED, size + 1, &sum),
        signature(1, "1.1.0", SYSTEM_IN_FEED, size, &sum_of(b"another")),
    ] {
        assert_eq!(checked(&wrong), Err(Problem::Unsigned), "{wrong}");
    }
    // A feed from before there were signatures.
    let without = feed("1.1.0", &url, size, &sum).replace("\"signature\"", "\"before\"");
    let without = read_feed(without.as_bytes(), &server.source());
    assert_eq!(without, Err(Problem::Unsigned));
}

/// The form of what is signed is a promise to every copy that is out.
#[test]
fn what_is_signed_never_changes() {
    let text = signed(Version(1, 2, 3), "windows-x86_64", 45, &[0xab; 32]);
    let sum = "ab".repeat(32);
    let expected = format!("Farpane update\n1.2.3\nwindows-x86_64\n45\n{sum}\n");
    assert_eq!(text, expected);
    assert!(hex::<32>(KEY.trim()).is_some());
}

#[test]
fn a_file_that_is_being_written_is_left_alone() {
    let trial = Trial::new();
    let part = trial.0.join("update").join("part");
    let held = system::create(&part).unwrap();
    remove_unused(&part);
    assert!(part.exists());
    assert!(system::create(&part).is_err(), "only one writes it");
    drop(held);
    remove_unused(&part);
    assert!(!part.exists());
    remove_unused(&part);
}

#[test]
fn farpane_test_never_takes_the_feed_that_was_built_in() {
    let built = Some("https://example.test/feed.json");
    let named = Some("http://127.0.0.1/feed.json".to_owned());
    assert_eq!(feed_for(built, None, false).as_deref(), built);
    assert_eq!(feed_for(built, None, true), None);
    assert_eq!(feed_for(built, named.clone(), true), named);
    assert_eq!(feed_for(built, named.clone(), false), named);
    assert_eq!(feed_for(None, None, false), None);
    assert_eq!(feed_for(Some("  "), None, false), None);
}

#[test]
fn a_build_without_a_feed_address_does_not_update_itself() {
    let named = std::env::var_os("FARPANE_UPDATE_FEED").is_some();
    if option_env!("FARPANE_UPDATE_FEED").is_none() && !named {
        assert!(source(false).is_none());
    }
}

#[test]
fn versions_are_three_numbers() {
    for (text, version) in [
        ("0.1.0", Some(Version(0, 1, 0))),
        ("10.20.30", Some(Version(10, 20, 30))),
        ("1.2", None),
        ("1.2.3.4", None),
        ("1.2.x", None),
        ("+1.2.3", None),
        ("1..3", None),
        ("1.2.3-beta", None),
        ("", None),
    ] {
        assert_eq!(Version::parse(text), version, "{text}");
    }
    assert!(Version(1, 10, 0) > Version(1, 9, 9));
    assert!(Version::parse(env!("CARGO_PKG_VERSION")).is_some());
}

/// The only test that reaches beyond this PC: HTTPS as Farpane does it, with the
/// certificates that this system trusts.
#[test]
#[ignore = "reaches the public network"]
fn a_public_page_is_fetched_over_https() {
    let source = Source {
        plain: false,
        only_here: false,
        ..Server::start().source()
    };
    let deadline = Some(Instant::now() + LONG);
    let body = get(&agent(), "https://www.rust-lang.org/", &source, deadline);
    let mut body = body.expect("an answer");
    let mut first = [0; 16];
    body.as_reader().read_exact(&mut first).expect("some of it");
}

/// Whether what `release.ps1` wrote is accepted with the key that is built in: the feed, and
/// the file beside it.
#[test]
#[ignore = "needs FARPANE_FEED, a feed.json of a release, beside its file"]
fn the_feed_of_a_release_is_accepted() {
    let part = PathBuf::from(std::env::var_os("FARPANE_FEED").expect("FARPANE_FEED"));
    let key = std::env::var("FARPANE_FEED_KEY").unwrap_or_else(|_| KEY.trim().into());
    let source = Source {
        plain: false,
        only_here: false,
        running: Version(0, 0, 0),
        key: hex(&key).expect("a key"),
        ..Server::start().source()
    };
    let text = fs::read(&part).unwrap();
    let Ok(Found::Newer(offer)) = read_feed(&text, &source) else {
        panic!("no offer for this system");
    };
    let name = offer.url.rsplit('/').next().expect("a name");
    let file = File::open(part.with_file_name(name)).unwrap();
    assert_eq!(verify(&source, &offer, file), Ok(()));
}
