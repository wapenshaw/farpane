//! Updates of Farpane itself: what the feed says, what is fetched, and what has to be
//! true of a file before it is run. Who does what when is in `running/updates.rs`.
//!
//! The feed names the file, its size and its SHA-256, and has a signature of them for one
//! version and one system. Only the holder of the private key can make that, so whoever can
//! change the feed or the files alone cannot decide what is installed. The date and the notes
//! are not signed, and are only shown.
//!
//! A build knows the feed only if `FARPANE_UPDATE_FEED` was set when it was compiled.
//! Without it, nothing here is used, and Check for updates opens the release page. A
//! development build takes the address from `FARPANE_UPDATE_FEED` as it runs too, and
//! may fetch from this PC over plain HTTP.
//!
//! Everything here waits for the disk or the network, so none of it runs on the thread of
//! the windows.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek as _, Write as _};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body, http};

#[cfg_attr(windows, path = "update/windows.rs")]
#[cfg_attr(not(windows), path = "update/linux.rs")]
mod system;
#[cfg(test)]
pub mod tests;

#[cfg(test)]
pub use system::create;
pub use system::{finish, install, place, restart_waiting};

/// What still has to be waited for after [`install`] before Farpane may end. It takes its
/// time, so it runs on a thread of its own.
pub type Started = Box<dyn FnOnce() -> io::Result<()> + Send>;

/// Where the file of an update goes, on a system where this copy of Farpane can put it
/// in place.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// Where it is written while it arrives.
    pub part: PathBuf,
    /// Where it is once it was checked.
    pub ready: PathBuf,
    /// The AppImage that it takes the place of. Windows has an installer instead.
    pub target: Option<PathBuf>,
}

/// What the new Farpane has to be started with, as this one was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Restart {
    /// The folder that was named with `--folder`.
    pub folder: Option<PathBuf>,
    /// `--x11` was given. Only Linux has it.
    pub x11: bool,
}

/// A feed is a few hundred bytes for each version.
const MOST_FEED: u64 = 64 * 1024;
/// Far larger than any build of Farpane.
const MOST_FILE: u64 = 300 * 1024 * 1024;
const MOST_NOTES: usize = 5;
const MOST_NOTE: usize = 90;
const MOST_REDIRECTS: usize = 5;
/// For the whole of one check: the lookup of the name, every address and redirect, and
/// the feed itself. ureq shares it between the addresses, so that a dead first one does
/// not use it all up.
const FEED_WITHIN: Duration = Duration::from_secs(30);
const CONNECTS_WITHIN: Duration = Duration::from_secs(20);
const ANSWERS_WITHIN: Duration = Duration::from_secs(30);
/// For the whole of the file, on a slow line.
const FILE_WITHIN: Duration = Duration::from_secs(60 * 60);
/// A download that brings nothing for this long is given up.
const QUIET: Duration = Duration::from_secs(60);
/// How often a download looks whether the user has given it up.
const LOOKS: Duration = Duration::from_millis(100);

/// Where updates are found, and what of them is taken.
#[derive(Clone)]
pub struct Source {
    pub feed: String,
    /// This PC may be asked over plain HTTP. Only a development build or a test has it.
    pub plain: bool,
    /// Nothing beyond this PC may be reached.
    pub only_here: bool,
    /// Only a version newer than this is taken.
    pub running: Version,
    /// What an update has to be signed for: the public half of an Ed25519 key.
    pub key: [u8; 32],
}

/// The key of Farpane's releases. The other half is with the maintainer and in the workflow
/// that publishes. A Farpane with another one here refuses every update, for ever.
const KEY: &str = include_str!("update/key.txt");

/// What this build was made with, or `None` if it does not update itself.
pub fn source(test_edition: bool) -> Option<Source> {
    let debug = cfg!(debug_assertions);
    let named = debug
        .then(|| std::env::var("FARPANE_UPDATE_FEED").ok())
        .flatten();
    let feed = feed_for(option_env!("FARPANE_UPDATE_FEED"), named, test_edition)?;
    Some(Source {
        feed,
        plain: debug,
        only_here: farpane_session::address::stays_here(),
        running: Version::running(),
        key: hex(KEY.trim())?,
    })
}

/// The address of the feed: the one that was `named` as Farpane started, which only a
/// development build takes, or the one that was `built` in. Farpane Test only tries the
/// installer out, so it never uses the one that was built in, which is the real one.
fn feed_for(built: Option<&str>, named: Option<String>, test_edition: bool) -> Option<String> {
    let built = built.filter(|_| !test_edition).map(str::to_owned);
    named.or(built).filter(|feed| !feed.trim().is_empty())
}

/// `1.2.3`, and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let number = |part: &str| {
            let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten()
        };
        let mut parts = text.split('.');
        let version = Self(
            number(parts.next()?)?,
            number(parts.next()?)?,
            number(parts.next()?)?,
        );
        parts.next().is_none().then_some(version)
    }

    pub fn running() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self(0, 0, 0))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self(major, minor, patch) = self;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// Why something did not work. What the user is told is a plain sentence, and none of
/// them holds an address or a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Problem {
    /// The address is not one that may be fetched from.
    Refused,
    /// The server could not be reached, or did not answer as it should.
    Unreachable,
    /// The feed is not one that can be read.
    Feed,
    /// What the feed offers is not signed with the key of Farpane's releases.
    Unsigned,
    /// The file is not all there, or larger than it said.
    Size,
    /// The file is not the one of the feed's SHA-256, or not of a newer version.
    Different,
    /// The user gave it up.
    Cancelled,
    /// The disk did not take it.
    Disk,
    /// The installer or the new program could not be started or put in place.
    Start,
}

impl Problem {
    pub fn says(self) -> &'static str {
        match self {
            Self::Refused | Self::Unreachable | Self::Feed => {
                "Farpane could not check for updates."
            }
            Self::Unsigned => {
                "The update is not signed as Farpane's own updates are, so it was not used."
            }
            Self::Size => "The download did not arrive whole.",
            Self::Different => "The download did not match the release and was deleted.",
            Self::Cancelled => "The download was cancelled.",
            Self::Disk => "The update could not be saved.",
            Self::Start => "The update could not be started. Farpane is unchanged.",
        }
    }

    /// The same, for a download.
    pub fn says_of_download(self) -> &'static str {
        match self {
            Self::Refused | Self::Unreachable | Self::Feed => "The update could not be downloaded.",
            other => other.says(),
        }
    }
}

/// A newer Farpane that the feed offers.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub version: Version,
    /// `2027-01-15`, if the feed has one of that form.
    pub date: Option<String>,
    pub notes: Vec<String>,
    pub size: u64,
    url: String,
    sha256: [u8; 32],
}

/// What a check found.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    UpToDate,
    /// The newer version has no file for this system.
    Nothing,
    Newer(Offer),
}

#[derive(Deserialize)]
struct Feed {
    version: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    files: BTreeMap<String, Listed>,
}

#[derive(Deserialize)]
struct Listed {
    url: String,
    size: u64,
    /// In hex, as `sha256sum` and `Get-FileHash` write it.
    sha256: String,
    /// The Ed25519 signature of [`signed`], in hex.
    #[serde(default)]
    signature: String,
}

/// What the feed calls the system that this Farpane is for.
pub const SYSTEM_IN_FEED: &str = if cfg!(windows) {
    "windows-x86_64"
} else {
    "linux-x86_64"
};

/// Bytes as they are written: two hex digits for each, and nothing else.
fn hex<const LENGTH: usize>(text: &str) -> Option<[u8; LENGTH]> {
    let digits = text.len() == LENGTH * 2 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    let mut bytes = [0; LENGTH];
    for (at, byte) in bytes.iter_mut().enumerate().filter(|_| digits) {
        *byte = u8::from_str_radix(text.get(at * 2..at * 2 + 2)?, 16).ok()?;
    }
    digits.then_some(bytes)
}

/// What is signed for one file. `installer/update-key.ps1` writes the same. The version is in
/// it so that an older file cannot be offered as a newer one, and the system so that the file
/// of another one cannot.
fn signed(version: Version, system: &str, size: u64, sha256: &[u8; 32]) -> String {
    let sum: String = sha256.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("Farpane update\n{version}\n{system}\n{size}\n{sum}\n")
}

fn read_feed(text: &[u8], source: &Source) -> Result<Found, Problem> {
    let feed: Feed = serde_json::from_slice(text).map_err(|_| Problem::Feed)?;
    let version = Version::parse(&feed.version).ok_or(Problem::Feed)?;
    if version <= source.running {
        return Ok(Found::UpToDate);
    }
    let Some(listed) = feed.files.get(SYSTEM_IN_FEED) else {
        return Ok(Found::Nothing);
    };
    if listed.size == 0 || listed.size > MOST_FILE {
        return Err(Problem::Feed);
    }
    allowed(&listed.url, source)?;
    let sha256 = hex(&listed.sha256).ok_or(Problem::Feed)?;
    let signature: [u8; 64] = hex(&listed.signature).ok_or(Problem::Unsigned)?;
    UnparsedPublicKey::new(&ED25519, source.key)
        .verify(
            signed(version, SYSTEM_IN_FEED, listed.size, &sha256).as_bytes(),
            &signature,
        )
        .map_err(|_| Problem::Unsigned)?;
    let date = Some(feed.date).filter(|date| crate::clock::Day::is_written(date));
    let notes = feed.notes.iter().take(MOST_NOTES);
    let notes = notes.map(|note| {
        let note = note.chars().filter(|letter| !letter.is_control());
        note.take(MOST_NOTE).collect::<String>()
    });
    Ok(Found::Newer(Offer {
        version,
        date,
        notes: notes.filter(|note| !note.trim().is_empty()).collect(),
        size: listed.size,
        url: listed.url.clone(),
        sha256,
    }))
}

/// Whether `address` may be fetched: over HTTPS, and in a development build from this
/// PC over plain HTTP too. If nothing beyond this PC may be reached, only the addresses
/// of this PC are good, written as such, so that no name is looked up.
fn allowed(address: &str, source: &Source) -> Result<(), Problem> {
    let uri: http::Uri = address.parse().map_err(|_| Problem::Refused)?;
    let authority = uri.authority().ok_or(Problem::Refused)?;
    if authority.as_str().contains('@') {
        return Err(Problem::Refused);
    }
    let host = authority.host();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let here = bare.eq_ignore_ascii_case("localhost")
        || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    let scheme = match uri.scheme_str() {
        Some("https") => true,
        Some("http") => source.plain && here,
        _ => false,
    };
    (scheme && (here || !source.only_here))
        .then_some(())
        .ok_or(Problem::Refused)
}

/// The TLS that a download is made with. It is chosen here and nowhere else, so that it
/// can be changed in one place.
fn tls() -> TlsConfig {
    // Deliberately `ring`, which builds without more tools than a C compiler on both
    // systems. It has no post-quantum key exchange, which is why ureq marks the way to
    // name a provider as one that can change. A downloaded file is checked against
    // the feed, and what the feed says of it against its signature.
    #[allow(deprecated)]
    TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build()
}

/// Sends nothing about this PC or its user. No cookies are kept, no proxy is taken from
/// the environment, and every redirect is followed here, after [`allowed`] has seen it.
fn agent() -> Agent {
    Agent::config_builder()
        .tls_config(tls())
        .user_agent(concat!("Farpane/", env!("CARGO_PKG_VERSION")))
        .accept_encoding("identity")
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECTS_WITHIN))
        .timeout_recv_response(Some(ANSWERS_WITHIN))
        .timeout_recv_body(Some(FILE_WITHIN))
        .build()
        .into()
}

/// `deadline` is for all of it, with every redirect and the reading of what comes.
fn get(
    agent: &Agent,
    address: &str,
    source: &Source,
    deadline: Option<Instant>,
) -> Result<Body, Problem> {
    let mut address = address.to_owned();
    for _ in 0..=MOST_REDIRECTS {
        allowed(&address, source)?;
        let mut request = agent.get(&address);
        if let Some(deadline) = deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Problem::Unreachable);
            }
            request = request.config().timeout_global(Some(left)).build();
        }
        let answer = request.call().map_err(|error| {
            // Its kind only, as some of them name the address.
            log::info!("the request for an update failed: {}", kind(&error));
            Problem::Unreachable
        })?;
        let status = answer.status();
        if status.is_success() {
            return Ok(answer.into_body());
        }
        if !status.is_redirection() {
            log::info!("the server for updates answered {}", status.as_u16());
            return Err(Problem::Unreachable);
        }
        let next = answer.headers().get(http::header::LOCATION);
        let next = next.and_then(|next| next.to_str().ok());
        address = resolve(&address, next.ok_or(Problem::Unreachable)?)?;
    }
    Err(Problem::Unreachable)
}

fn kind(error: &ureq::Error) -> &'static str {
    match error {
        ureq::Error::Timeout(_) => "no answer in time",
        ureq::Error::HostNotFound => "the server was not found",
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed => "no connection",
        ureq::Error::Rustls(_) | ureq::Error::Tls(_) => "not a trusted connection",
        _ => "another error",
    }
}

/// Where a redirect from `address` to `next` leads.
fn resolve(address: &str, next: &str) -> Result<String, Problem> {
    let base: http::Uri = address.parse().map_err(|_| Problem::Refused)?;
    let (Some(scheme), Some(authority)) = (base.scheme_str(), base.authority()) else {
        return Err(Problem::Refused);
    };
    if next.contains("://") {
        Ok(next.to_owned())
    } else if next.starts_with("//") {
        Ok(format!("{scheme}:{next}"))
    } else if next.starts_with('/') {
        Ok(format!("{scheme}://{authority}{next}"))
    } else {
        let folder = base
            .path()
            .rsplit_once('/')
            .map_or("", |(folder, _)| folder);
        Ok(format!("{scheme}://{authority}{folder}/{next}"))
    }
}

/// Ask the feed whether there is a newer version.
pub fn check(source: &Source) -> Result<Found, Problem> {
    check_within(source, FEED_WITHIN)
}

fn check_within(source: &Source, within: Duration) -> Result<Found, Problem> {
    let deadline = Some(Instant::now() + within);
    let mut body = get(&agent(), &source.feed, source, deadline)?;
    let mut text = Vec::new();
    let reader = body.as_reader();
    let read = reader.take(MOST_FEED + 1).read_to_end(&mut text);
    read.map_err(|_| Problem::Unreachable)?;
    if text.len() as u64 > MOST_FEED {
        return Err(Problem::Feed);
    }
    read_feed(&text, source)
}

/// Delete a file of an earlier update, by its exact name, unless another Farpane has it.
pub fn remove_unused(path: &Path) {
    let Ok(file) = system::options().write(true).open(path) else {
        return;
    };
    if file.try_lock().is_ok() && system::can_be_left(&file, path) {
        system::remove(file, path);
    }
}

/// Fetch the file of `offer` to `part`, and keep it only if it has the size and the
/// SHA-256 that the offer says. `progress` hears how much has arrived. Nothing is left behind
/// if it does not work out. Whoever has what this returns has the file to itself.
pub fn download(
    source: &Source,
    offer: &Offer,
    part: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> Result<File, Problem> {
    download_within(source, offer, part, cancel, progress, QUIET)
}

fn download_within(
    source: &Source,
    offer: &Offer,
    part: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    quiet: Duration,
) -> Result<File, Problem> {
    let mut file = system::create(part).map_err(|_| Problem::Disk)?;
    let arrived = fetch(source, offer, &mut file, cancel, progress, quiet);
    // Read back through the handle that wrote it: antivirus looks at a file as it is
    // closed, and can hold it against being opened again.
    let trusted = arrived.and_then(|()| check_held(source, offer, &file, part));
    match trusted {
        Ok(()) => Ok(file),
        Err(problem) => {
            system::remove(file, part);
            Err(problem)
        }
    }
}

/// Whether `held` is what the feed said, and also what `path` leads to.
fn check_held(source: &Source, offer: &Offer, mut held: &File, path: &Path) -> Result<(), Problem> {
    held.rewind().map_err(|_| Problem::Disk)?;
    verify(source, offer, held)?;
    system::is_at(held, path)
        .then_some(())
        .ok_or(Problem::Different)
}

/// The network is read on a thread of its own, as a read that nothing comes for cannot be
/// left. Given up, the thread ends by itself once its read does.
fn fetch(
    source: &Source,
    offer: &Offer,
    file: &mut File,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    quiet: Duration,
) -> Result<(), Problem> {
    let (chunks, arrived) = mpsc::sync_channel::<Result<Vec<u8>, Problem>>(4);
    let (source, url) = (source.clone(), offer.url.clone());
    let reads = move || {
        let body = get(&agent(), &url, &source, None);
        let mut body = match body {
            Ok(body) => body,
            Err(problem) => {
                let _ = chunks.send(Err(problem));
                return;
            }
        };
        let mut reader = body.as_reader();
        loop {
            let mut chunk = vec![0; 64 * 1024];
            let read = match reader.read(&mut chunk) {
                Ok(read) => read,
                Err(_) => {
                    let _ = chunks.send(Err(Problem::Size));
                    return;
                }
            };
            chunk.truncate(read);
            // An empty one says that all is there.
            if chunks.send(Ok(chunk)).is_err() || read == 0 {
                return;
            }
        }
    };
    thread::Builder::new()
        .name("farpane-update-read".into())
        .spawn(reads)
        .map_err(|_| Problem::Disk)?;
    let mut size = 0;
    let mut heard = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Problem::Cancelled);
        }
        let chunk = match arrived.recv_timeout(LOOKS) {
            Ok(chunk) => chunk?,
            Err(RecvTimeoutError::Timeout) if heard.elapsed() < quiet => continue,
            Err(_) => return Err(Problem::Unreachable),
        };
        heard = Instant::now();
        if chunk.is_empty() {
            break;
        }
        size += chunk.len() as u64;
        if size > offer.size {
            return Err(Problem::Size);
        }
        file.write_all(&chunk).map_err(|_| Problem::Disk)?;
        progress(size);
    }
    if size != offer.size {
        return Err(Problem::Size);
    }
    file.sync_all().map_err(|_| Problem::Disk)
}

/// Whether `file` holds what the feed said it would. A version that is not newer than the
/// running one is refused.
pub fn verify(source: &Source, offer: &Offer, mut file: impl Read) -> Result<(), Problem> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut size = 0;
    loop {
        let read = file.read(&mut buffer).map_err(|_| Problem::Disk)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > offer.size {
            return Err(Problem::Size);
        }
        hasher.update(&buffer[..read]);
    }
    if size != offer.size {
        return Err(Problem::Size);
    }
    if hasher.finalize().as_slice() != offer.sha256 || offer.version <= source.running {
        return Err(Problem::Different);
    }
    Ok(())
}

/// A file that was checked, and is held so that it stays the one that was checked.
pub struct Checked {
    pub path: PathBuf,
    /// On Windows, others cannot change or delete the file as long as this is. On Linux,
    /// `path` is compared with it before it is used, and another Farpane leaves it alone.
    pub held: File,
}

/// Check the file once more, right before it is run. `held` is it, if it was kept open
/// since it arrived.
pub fn check_again(
    source: &Source,
    offer: &Offer,
    path: PathBuf,
    held: Option<File>,
) -> Result<Checked, Problem> {
    let held = match held {
        Some(held) => held,
        None => system::hold(&path).map_err(|_| Problem::Disk)?,
    };
    if let Err(problem) = check_held(source, offer, &held, &path) {
        system::remove(held, &path);
        return Err(problem);
    }
    Ok(Checked { path, held })
}
