//! The Macs that an installed Tailscale knows of, asked once when the user asks.
//!
//! Its own command line tool says what `tailscaled` knows. Only the fields below are
//! read, so nothing about an owner or an account is taken from the answer, and
//! neither the answer nor what the tool complains of is ever logged.

use std::io::{self, Read};
use std::net::IpAddr;
#[cfg(windows)]
use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use farpane_session::Address;
use serde::Deserialize;
#[cfg(windows)]
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use super::{Candidate, MAX_SHOWN, clean};
#[cfg(windows)]
use crate::user_folders;

/// How much of an answer is read.
const MOST: usize = 4 * 1024 * 1024;
/// How much of a complaint is looked through.
const COMPLAINT: usize = 4096;
/// How long the tool has to answer and end.
const PATIENCE: Duration = Duration::from_secs(5);

/// A Mac of the tailnet. That it is there does not mean that it shares its screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// Its address is the full MagicDNS name, or a private IP where there is none.
    pub candidate: Candidate,
    /// Tailscale's private IP, to be offered where the name does not work.
    pub ip: Option<Address>,
    /// Whether Tailscale says that it is connected now.
    pub online: bool,
}

/// The answer to one question. An empty one is no error.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Peers {
    /// Those online come first.
    pub found: Vec<Peer>,
    /// Macs that are not in `found`, as there are too many.
    pub left_out: usize,
}

/// Why there is no list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPeers {
    NotInstalled,
    Stopped,
    SignedOut,
    Denied,
    TooSlow,
    NotUnderstood,
}

impl NoPeers {
    pub fn why(self) -> &'static str {
        match self {
            Self::NotInstalled => "Tailscale is not installed.",
            Self::Stopped => "Tailscale is not running.",
            Self::SignedOut => "Tailscale is signed out.",
            Self::Denied => "Tailscale does not let this PC see its devices.",
            Self::TooSlow => "Tailscale did not answer in time.",
            Self::NotUnderstood => "Tailscale's answer could not be read.",
        }
    }
}

/// A question under way. Dropping it gives it up.
pub struct Asking {
    cancel: Sender<Message>,
}

impl Drop for Asking {
    /// Only tells the thread, which ends the tool and waits for it.
    fn drop(&mut self) {
        let _ = self.cancel.send(Message::Cancel);
    }
}

/// Asks the installed Tailscale once. One answer comes, unless `Asking` is dropped
/// first.
pub fn ask() -> (Asking, async_channel::Receiver<Result<Peers, NoPeers>>) {
    let (out, answer) = async_channel::bounded(1);
    let (cancel, messages) = mpsc::channel();
    let sender = cancel.clone();
    let results = out.clone();
    if farpane_session::address::stays_here() {
        let _ = out.try_send(Err(NoPeers::Denied));
        return (Asking { cancel }, answer);
    }
    let spawned = thread::Builder::new()
        .name("tailscale".into())
        .spawn(move || {
            let started = Instant::now();
            let asked = match installed() {
                Some(tool) => run(command(tool), PATIENCE, &sender, &messages),
                None => Some(Err(NoPeers::NotInstalled)),
            };
            let Some(said) = asked else {
                return;
            };
            let peers = said.and_then(|json| parse(&json));
            let after = started.elapsed().as_millis();
            match &peers {
                Ok(peers) => log::info!(
                    "Tailscale: {} Macs, {} left out, after {after} ms",
                    peers.found.len(),
                    peers.left_out
                ),
                Err(no) => log::info!("Tailscale: {no:?} after {after} ms"),
            }
            let _ = results.try_send(peers);
        });
    if spawned.is_err() {
        log::warn!("Tailscale: no thread to ask on");
        let _ = out.try_send(Err(NoPeers::NotUnderstood));
    }
    (Asking { cancel }, answer)
}

/// The tool where its installer puts it, which only an administrator can write to.
/// It is not looked for anywhere else.
fn installed() -> Option<PathBuf> {
    #[cfg(windows)]
    let tool = user_folders::program_files()
        .ok()?
        .join(r"Tailscale\tailscale.exe");
    // Where the packages of the distributions put it, which only root can write to.
    #[cfg(not(windows))]
    let tool = PathBuf::from("/usr/bin/tailscale");
    // Not a link, which could lead anywhere.
    tool.symlink_metadata().ok()?.is_file().then_some(tool)
}

fn command(tool: PathBuf) -> Command {
    let mut command = Command::new(&tool);
    command.args(["status", "--json"]);
    if let Some(folder) = tool.parent() {
        command.current_dir(folder);
    }
    command
}

enum Message {
    /// All that it wrote, or nothing if that was too much.
    Said(Option<Vec<u8>>),
    Complained(Vec<u8>),
    Cancel,
}

/// The tool while it runs. It is ended and waited for however `run` is left.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // Neither matters for one that has ended by itself.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs the command and takes what it writes. Nothing if it was cancelled.
fn run(
    mut command: Command,
    patience: Duration,
    sender: &Sender<Message>,
    messages: &Receiver<Message>,
) -> Option<Result<Vec<u8>, NoPeers>> {
    let until = Instant::now() + patience;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Or a console window shows for a moment.
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW.0);
    let mut tool = match command.spawn() {
        Ok(child) => Running(child),
        Err(error) => {
            return Some(Err(match error.kind() {
                io::ErrorKind::NotFound => NoPeers::NotInstalled,
                io::ErrorKind::PermissionDenied => NoPeers::Denied,
                _ => NoPeers::NotUnderstood,
            }));
        }
    };
    let (Some(out), Some(errors)) = (tool.0.stdout.take(), tool.0.stderr.take()) else {
        return Some(Err(NoPeers::NotUnderstood));
    };
    // Each pipe has a thread, as a full one would stop the tool. They are not waited
    // for, as they end when the pipes close.
    let said = sender.clone();
    let complained = sender.clone();
    let readers = thread::Builder::new()
        .spawn(move || {
            let mut all = Vec::new();
            let _ = out.take(MOST as u64 + 1).read_to_end(&mut all);
            let _ = said.send(Message::Said((all.len() <= MOST).then_some(all)));
        })
        .and_then(|_| {
            thread::Builder::new().spawn(move || {
                let _ = complained.send(Message::Complained(complaint(errors)));
            })
        });
    if readers.is_err() {
        return Some(Err(NoPeers::NotUnderstood));
    }
    let (mut said, mut complaint, mut status) = (None, None, None);
    loop {
        if let (Some(_), Some(_), Some(_)) = (&said, &complaint, &status) {
            break;
        }
        match messages.recv_timeout(Duration::from_millis(20)) {
            Ok(Message::Said(Some(all))) => said = Some(all),
            Ok(Message::Said(None)) => return Some(Err(NoPeers::NotUnderstood)),
            Ok(Message::Complained(text)) => complaint = Some(text),
            Ok(Message::Cancel) | Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if status.is_none() {
            status = tool.0.try_wait().ok().flatten();
        }
        if Instant::now() >= until {
            return Some(Err(NoPeers::TooSlow));
        }
    }
    Some(if status.is_some_and(|status| status.success()) {
        Ok(said.unwrap_or_default())
    } else {
        Err(why_it_failed(&complaint.unwrap_or_default()))
    })
}

/// The start of what it wrote to stderr. The rest is read and thrown away.
fn complaint(mut errors: impl Read) -> Vec<u8> {
    let mut start = Vec::new();
    let _ = (&mut errors).take(COMPLAINT as u64).read_to_end(&mut start);
    let _ = io::copy(&mut errors, &mut io::sink());
    start
}

/// Told apart by the words of the tool, which it has no codes for.
fn why_it_failed(complaint: &[u8]) -> NoPeers {
    let text = String::from_utf8_lossy(complaint).to_ascii_lowercase();
    if text.contains("access denied") || text.contains("access is denied") {
        NoPeers::Denied
    } else if text.contains("failed to connect to local tailscale") {
        NoPeers::Stopped
    } else {
        NoPeers::NotUnderstood
    }
}

/// What is read of `tailscale status --json`, as `ipnstate.Status` has it.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(rename = "Self")]
    this_pc: Option<serde_json::Value>,
    /// By public key. Each is read on its own, so that one does not spoil the rest.
    peer: Option<serde_json::Map<String, serde_json::Value>>,
    current_tailnet: Option<Tailnet>,
}

#[derive(Deserialize)]
struct Tailnet {
    #[serde(rename = "MagicDNSEnabled")]
    magic_dns: Option<bool>,
}

/// As `ipnstate.PeerStatus` has it. Go writes an empty list as `null`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Device {
    #[serde(rename = "HostName")]
    host_name: String,
    #[serde(rename = "DNSName")]
    dns_name: String,
    #[serde(rename = "OS")]
    os: String,
    #[serde(rename = "TailscaleIPs")]
    ips: Option<Vec<String>>,
    #[serde(rename = "Online")]
    online: bool,
    /// Only there so that it can connect to this PC. Tailscale does not show it.
    #[serde(rename = "ShareeNode")]
    sharee: bool,
    /// Its key has run out, so it cannot be reached.
    #[serde(rename = "Expired")]
    expired: bool,
}

fn parse(json: &[u8]) -> Result<Peers, NoPeers> {
    if json.len() > MOST {
        return Err(NoPeers::NotUnderstood);
    }
    let status: Status = serde_json::from_slice(json).map_err(|_| NoPeers::NotUnderstood)?;
    match status.backend_state.as_str() {
        "Running" => {}
        "Stopped" | "Starting" | "NoState" => return Err(NoPeers::Stopped),
        "NeedsLogin" => return Err(NoPeers::SignedOut),
        // Not approved yet, or another user of this PC has it.
        "NeedsMachineAuth" | "InUseOtherUser" => return Err(NoPeers::Denied),
        _ => return Err(NoPeers::NotUnderstood),
    }
    let this_pc = status
        .this_pc
        .and_then(|value| serde_json::from_value::<Device>(value).ok())
        .map(|device| device.dns_name)
        .unwrap_or_default();
    let listed = status.peer.unwrap_or_default();
    let count = listed.len();
    let devices: Vec<Device> = listed
        .into_values()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect();
    if count > 0 && devices.is_empty() {
        return Err(NoPeers::NotUnderstood);
    }
    if devices.len() < count {
        log::warn!("Tailscale: {} peers not read", count - devices.len());
    }
    let magic_dns = status
        .current_tailnet
        .and_then(|tailnet| tailnet.magic_dns)
        .unwrap_or(true);
    let mut macs: Vec<(String, Device)> = devices
        .into_iter()
        .filter(|d| d.os.eq_ignore_ascii_case("macOS") && !d.sharee)
        .filter(|d| this_pc.is_empty() || d.dns_name != this_pc)
        .map(|d| (label(&d), d))
        .collect();
    macs.sort_by_cached_key(|(label, d)| {
        let online = d.online && !d.expired;
        (!online, label.to_lowercase(), d.dns_name.clone())
    });
    let mut peers = Peers::default();
    for (label, device) in macs {
        if peers.found.len() == MAX_SHOWN {
            peers.left_out += 1;
        } else if let Some(peer) = peer(label, &device, magic_dns) {
            peers.found.push(peer);
        }
    }
    Ok(peers)
}

/// The name that Tailscale shows it by: the start of its MagicDNS name, or else
/// what it calls itself.
fn label(device: &Device) -> String {
    let first = device.dns_name.split('.').next().unwrap_or_default();
    let label = clean(first);
    if label.is_empty() {
        clean(&device.host_name)
    } else {
        label
    }
}

/// Nothing if it has no address that can be used.
fn peer(label: String, device: &Device, magic_dns: bool) -> Option<Peer> {
    let ips = device.ips.iter().flatten();
    let ip = ips
        .filter_map(|text| text.parse::<IpAddr>().ok())
        .find(private)
        .and_then(|ip| ip.to_string().parse::<Address>().ok());
    let name = device.dns_name.strip_suffix('.');
    let name = name.unwrap_or(&device.dns_name);
    // A full name, and nothing that would be read as a port or an IP address.
    let full = name.contains('.') && name.parse::<IpAddr>().is_err();
    let named = (magic_dns && full && !name.contains([':', '[', ']']))
        .then(|| name.parse::<Address>().ok())
        .flatten();
    let address = named.or_else(|| ip.clone())?;
    Some(Peer {
        candidate: Candidate::new(label, address, None),
        ip,
        online: device.online && !device.expired,
    })
}

/// Whether this is an address of a private network, as Tailscale's own are.
fn private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            // 100.64.0.0/10, which Tailscale takes its own from.
            let [first, second, ..] = ip.octets();
            ip.is_private() || (first == 100 && (64..128).contains(&second))
        }
        IpAddr::V6(ip) => ip.is_unique_local(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use serde_json::{Value, json};

    use super::*;

    const SUFFIX: &str = "example-tailnet.ts.net";

    fn mac(name: &str, last: u8) -> Value {
        json!({
            "HostName": name,
            "DNSName": format!("{name}.{SUFFIX}."),
            "OS": "macOS",
            "TailscaleIPs": [format!("100.64.0.{last}"), "fd7a:115c:a1e0::1"],
            "Online": true,
        })
    }

    fn status(state: &str, peers: Vec<Value>) -> Value {
        let peers: serde_json::Map<String, Value> = peers
            .into_iter()
            .enumerate()
            .map(|(i, peer)| (format!("nodekey:{i:04}"), peer))
            .collect();
        json!({
            "Version": "1.0.0",
            "BackendState": state,
            "Self": {
                "HostName": "this-pc",
                "DNSName": format!("this-pc.{SUFFIX}."),
                "OS": "windows",
            },
            "CurrentTailnet": { "MagicDNSEnabled": true },
            "Peer": peers,
        })
    }

    fn read(status: &Value) -> Result<Peers, NoPeers> {
        parse(status.to_string().as_bytes())
    }

    fn running(peers: Vec<Value>) -> Peers {
        read(&status("Running", peers)).unwrap()
    }

    fn shown(peers: &Peers) -> Vec<(&str, &str, bool)> {
        let found = peers.found.iter();
        found
            .map(|p| {
                let candidate = &p.candidate;
                (&*candidate.label, &*candidate.address.host, p.online)
            })
            .collect()
    }

    #[test]
    fn the_macs_are_listed_by_their_full_names() {
        let mut linux = mac("server", 3);
        linux["OS"] = json!("linux");
        let peers = running(vec![mac("studio", 1), linux, mac("Air", 2)]);
        assert_eq!(
            shown(&peers),
            [
                ("Air", "Air.example-tailnet.ts.net", true),
                ("studio", "studio.example-tailnet.ts.net", true),
            ]
        );
        let studio = &peers.found[1];
        assert_eq!(studio.candidate.address.port, 5900);
        assert_eq!(studio.ip.as_ref().unwrap().host, "100.64.0.1");
    }

    #[test]
    fn no_peers_is_an_empty_list() {
        assert_eq!(running(Vec::new()), Peers::default());
        let mut none = status("Running", Vec::new());
        none["Peer"] = Value::Null;
        assert_eq!(read(&none), Ok(Peers::default()));
    }

    #[test]
    fn a_backend_that_does_not_run_says_why() {
        for (state, why) in [
            ("Stopped", NoPeers::Stopped),
            ("Starting", NoPeers::Stopped),
            ("NoState", NoPeers::Stopped),
            ("NeedsLogin", NoPeers::SignedOut),
            ("NeedsMachineAuth", NoPeers::Denied),
            ("InUseOtherUser", NoPeers::Denied),
            ("Dreaming", NoPeers::NotUnderstood),
        ] {
            // The last list is not shown, whatever the answer still holds.
            let said = status(state, vec![mac("studio", 1)]);
            assert_eq!(read(&said), Err(why), "{state}");
            assert!(!why.why().is_empty());
        }
    }

    #[test]
    fn unknown_fields_are_passed_over_and_no_account_is_taken() {
        let mut studio = mac("studio", 1);
        studio["UserID"] = json!(12345);
        studio["Somewhere"] = json!({ "new": [1, 2] });
        let mut said = status("Running", vec![studio]);
        said["User"] = json!({ "12345": { "LoginName": "owner@example.test" } });
        said["Later"] = json!(true);
        let peers = read(&said).unwrap();
        assert_eq!(peers.found.len(), 1);
        assert!(!format!("{peers:?}").contains("owner"));
    }

    #[test]
    fn a_mac_with_missing_fields_is_taken_at_its_word() {
        let mut no_os = mac("unknown", 1);
        no_os.as_object_mut().unwrap().remove("OS");
        // Nothing but a system and a name, so it is not said to be online.
        let bare = json!({ "OS": "macOS", "DNSName": format!("bare.{SUFFIX}.") });
        let nothing = json!({ "OS": "macOS", "HostName": "nowhere" });
        let peers = running(vec![no_os, bare, nothing]);
        assert_eq!(
            shown(&peers),
            [("bare", "bare.example-tailnet.ts.net", false)]
        );
        assert_eq!(peers.found[0].ip, None);
    }

    #[test]
    fn without_a_usable_name_the_private_ip_is_taken() {
        let mut unnamed = mac("unnamed", 7);
        unnamed["DNSName"] = json!("");
        unnamed["HostName"] = json!("Al\u{2019}s\u{202e} Mac");
        let mut odd = mac("odd", 8);
        odd["DNSName"] = json!("odd name:22.example.test.");
        odd["TailscaleIPs"] = json!(["192.0.2.1", "not one", "fd7a:115c:a1e0::8"]);
        let mut numbered = mac("numbered", 9);
        numbered["DNSName"] = json!("192.0.2.10.");
        let peers = running(vec![unnamed, odd, numbered]);
        assert_eq!(
            shown(&peers),
            [
                ("192", "100.64.0.9", true),
                ("Al\u{2019}s Mac", "100.64.0.7", true),
                ("odd name:22", "fd7a:115c:a1e0::8", true),
            ]
        );

        let mut without = status("Running", vec![mac("studio", 1)]);
        without["CurrentTailnet"]["MagicDNSEnabled"] = json!(false);
        assert_eq!(
            shown(&read(&without).unwrap()),
            [("studio", "100.64.0.1", true)]
        );
    }

    #[test]
    fn those_offline_or_expired_come_last_and_say_so() {
        let mut away = mac("a-away", 1);
        away["Online"] = json!(false);
        let mut expired = mac("b-expired", 2);
        expired["Expired"] = json!(true);
        let mut sharee = mac("c-sharee", 3);
        sharee["ShareeNode"] = json!(true);
        let mut this_pc = mac("this-pc", 4);
        this_pc["OS"] = json!("macOS");
        let peers = running(vec![away, expired, sharee, this_pc, mac("z-here", 5)]);
        let states: Vec<_> = shown(&peers).iter().map(|p| (p.0, p.2)).collect();
        assert_eq!(
            states,
            [("z-here", true), ("a-away", false), ("b-expired", false)]
        );
    }

    #[test]
    fn machines_with_the_same_name_are_all_listed() {
        let mut first = mac("studio", 1);
        first["DNSName"] = json!("");
        let mut second = mac("studio", 2);
        second["DNSName"] = json!("");
        assert_eq!(running(vec![first, second]).found.len(), 2);
    }

    #[test]
    fn a_thousand_peers_are_cut_to_what_can_be_shown() {
        let many = (0..1000).map(|i| mac(&format!("mac-{i:04}"), 1)).collect();
        let peers = running(many);
        assert_eq!(peers.found.len(), MAX_SHOWN);
        assert_eq!(peers.left_out, 1000 - MAX_SHOWN);
    }

    #[test]
    fn wrong_types_truncation_and_too_much_are_not_understood() {
        let good = status("Running", vec![mac("studio", 1)]).to_string();
        let no = Err(NoPeers::NotUnderstood);
        for bad in [
            "",
            "null",
            "[]",
            "{}",
            "not JSON",
            r#"{"BackendState": 6}"#,
            r#"{"BackendState": "Running", "Peer": []}"#,
            r#"{"BackendState": "Running", "Peer": {"k": {"OS": 1}}}"#,
            &good[..good.len() - 1],
            &format!("{good}{{}}"),
            &format!("{good}{}", " ".repeat(MOST)),
        ] {
            assert_eq!(parse(bad.as_bytes()), no, "{} bytes", bad.len());
        }
        // One that cannot be read does not hide the others.
        let mut broken = mac("broken", 2);
        broken["Online"] = json!("yes");
        assert_eq!(running(vec![broken, mac("studio", 1)]).found.len(), 1);
    }

    const STAND_IN: &str = "FARPANE_STAND_IN";

    /// Plays the tool in the tests below, which run this test binary in its place.
    #[test]
    #[ignore = "a stand-in that the other tests run, and does nothing by itself"]
    fn stand_in() {
        let Ok(part) = std::env::var(STAND_IN) else {
            return;
        };
        let mut out = io::stdout();
        match &*part {
            "answers" => out.write_all(b"the answer").unwrap(),
            "hangs" => thread::sleep(Duration::from_secs(120)),
            "floods" => {
                let block = [b'x'; 64 * 1024];
                while out.write_all(&block).is_ok() {}
            }
            "refuses" => {
                io::stderr().write_all(b"Access denied: status").unwrap();
                std::process::exit(1);
            }
            _ => {}
        }
        std::process::exit(0);
    }

    fn standing_in(part: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "nearby::tailscale::tests::stand_in"])
            .args(["--ignored", "--nocapture", "--quiet"])
            .env(STAND_IN, part);
        command
    }

    fn played(part: &str, patience: u64) -> Option<Result<Vec<u8>, NoPeers>> {
        let (sender, messages) = mpsc::channel();
        let patience = Duration::from_secs(patience);
        run(standing_in(part), patience, &sender, &messages)
    }

    #[test]
    fn what_the_tool_writes_is_taken() {
        let said = played("answers", 30).unwrap().unwrap();
        // The test harness writes a heading of its own before it.
        assert!(said.ends_with(b"the answer"));
    }

    #[test]
    fn a_tool_that_fails_says_why() {
        assert_eq!(played("refuses", 30), Some(Err(NoPeers::Denied)));
        for (words, why) in [
            (
                "failed to connect to local tailscaled process; is the Tailscale service running?",
                NoPeers::Stopped,
            ),
            (
                "Failed to connect to local Tailscale daemon for /localapi/v0/status; Error: x",
                NoPeers::Stopped,
            ),
            (
                "failed to connect to local tailscaled: Access is denied.",
                NoPeers::Denied,
            ),
            ("flag provided but not defined", NoPeers::NotUnderstood),
        ] {
            assert_eq!(why_it_failed(words.as_bytes()), why, "{words}");
        }
    }

    /// The stand-in would go on for minutes, and `run` waits for it to end before it
    /// returns, so returning in time shows that it was killed.
    #[test]
    fn a_tool_that_is_too_slow_or_writes_too_much_is_ended() {
        let started = Instant::now();
        assert_eq!(played("hangs", 1), Some(Err(NoPeers::TooSlow)));
        assert_eq!(played("floods", 60), Some(Err(NoPeers::NotUnderstood)));
        assert!(started.elapsed() < Duration::from_secs(60));
    }

    #[test]
    fn a_question_that_is_given_up_ends_the_tool() {
        let (sender, messages) = mpsc::channel();
        let asking = Asking {
            cancel: sender.clone(),
        };
        let started = Instant::now();
        let dropper = thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            drop(asking);
        });
        let patience = Duration::from_secs(90);
        let said = run(standing_in("hangs"), patience, &sender, &messages);
        assert_eq!(said, None);
        assert!(started.elapsed() < Duration::from_secs(60));
        dropper.join().unwrap();
    }

    #[test]
    fn a_tool_that_is_not_there_is_not_installed() {
        let (sender, messages) = mpsc::channel();
        let tool = std::env::temp_dir().join("farpane no such program.exe");
        let said = run(command(tool), PATIENCE, &sender, &messages);
        assert_eq!(said, Some(Err(NoPeers::NotInstalled)));
    }
}
