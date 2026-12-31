//! A file about what Farpane did, for the user to hand to someone who helps.
//! It is made only when the user asks, and Farpane sends it nowhere.
//!
//! It says nothing of who and where: addresses, and the names of people, Macs
//! and this PC are replaced.

use std::collections::BTreeSet;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;

use farpane_session::Address;
use farpane_session::address::{is_word, replace_word};
#[cfg(windows)]
use windows::Wdk::System::SystemServices::RtlGetVersion;
#[cfg(windows)]
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

use crate::folders::Folders;
use crate::macs::Mac;
use crate::{logbook, own_names, stats_file};

/// The most of the log that goes in, in bytes, counted from its end.
const LOG: usize = 1 << 20;
/// The most lines of the last statistics. There is one for each second.
const READINGS: usize = 600;

/// What to replace, and with what.
pub struct Names(Vec<(String, String)>);

/// The hosts that a line of the log tells. Their Macs may not be saved any more, so
/// they are known only by what Farpane writes around them.
fn hosts(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    for before in ["looking up ", "Check that "] {
        found.extend(
            line.split(before)
                .skip(1)
                .filter_map(|rest| rest.split(' ').next()),
        );
    }
    let last_word = |text: &str| text.rfind(' ').map_or(0, |at| at + 1);
    for (at, _) in line.match_indices(" has no address") {
        found.push(&line[last_word(&line[..at])..at]);
    }
    for (at, port) in line.match_indices(" port ") {
        let (start, after) = (last_word(&line[..at]), &line[at + port.len()..]);
        let names_one =
            line[..start].ends_with("to ") && after.starts_with(|c: char| c.is_ascii_digit());
        if names_one {
            found.push(&line[start..at]);
        }
    }
    found
        .into_iter()
        .map(|host| host.trim_end_matches([':', ',', '.', ';']))
        // Not what is hidden already, nor an address, which is found by its form.
        .filter(|host| {
            !(host.is_empty() || host.starts_with(['<', '[']) || host.parse::<IpAddr>().is_ok())
        })
        // Not the words of a sentence, such as "to UDP port 5900".
        .filter(|host| {
            let words = ["the", "a", "its", "this", "that", "udp", "tcp"];
            !words.iter().any(|word| host.eq_ignore_ascii_case(word))
        })
        .map(str::to_owned)
        .collect()
}

impl Names {
    /// What the saved Macs and this PC would tell.
    pub fn of(macs: &[Mac]) -> Self {
        let mut names = Vec::new();
        for (index, mac) in macs.iter().enumerate() {
            let number = index + 1;
            names.push((mac.address.trim().to_owned(), format!("<address {number}>")));
            // The name alone too, as errors show it without the port. An earlier version
            // could connect to what is no address any more, and wrote it to the log.
            let host = match mac.address.trim().parse::<Address>() {
                Ok(address) => address.host,
                Err(_) => {
                    let text = mac.address.trim();
                    let host = text.rsplit_once(':').map_or(text, |(host, _)| host);
                    host.to_owned()
                }
            };
            names.push((host, format!("<address {number}>")));
            names.push((mac.user.trim().to_owned(), format!("<user {number}>")));
            names.push((mac.name.trim().to_owned(), format!("<Mac {number}>")));
            for (index, monitor) in mac.monitor_names.iter().enumerate() {
                let name = monitor.name.trim().to_owned();
                names.push((name, format!("<monitor {number}.{}>", index + 1)));
            }
        }
        for (kind, name) in own_names::all() {
            names.push((name, format!("<this {kind}>")));
        }
        Self::new(names)
    }

    fn new(mut names: Vec<(String, String)>) -> Self {
        names.retain(|(name, _)| !name.is_empty());
        // A name can hold another one.
        names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        Self(names)
    }

    pub fn hide(&self, text: &str) -> String {
        // A host that one line tells can be in any other, as an address or in the
        // advice that follows an error.
        let hosts: BTreeSet<String> = text
            .lines()
            .flat_map(hosts)
            .map(|host| host.to_ascii_lowercase())
            .collect();
        let mut hosts = Vec::from_iter(hosts);
        // Those of saved Macs have a number.
        hosts.retain(|host| {
            !self
                .0
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(host))
        });
        hosts.sort_by_key(|host| std::cmp::Reverse(host.len()));
        text.lines()
            .map(|line| self.hide_in_line(line, &hosts) + "\n")
            .collect()
    }

    fn hide_in_line(&self, line: &str, hosts: &[String]) -> String {
        let mut line = line.to_owned();
        // The Mac names whoever uses it, and Farpane cannot know that name.
        for marker in [" is using this Mac", " did not agree"] {
            if let Some(end) = line.find(marker) {
                let start = line[..end].rfind(": ").map_or(0, |at| at + 2);
                line.replace_range(start..end, "<someone>");
            }
        }
        // A version before 25 December 2026 wrote which screen was chosen, by the name
        // that the user gave it. That name may be another one by now.
        let marker = "desktop: changing to ";
        if let Some(start) = line.find(marker).map(|at| at + marker.len()) {
            let end = [": AtOnce", ": Between("]
                .iter()
                .filter_map(|after| line.rfind(after))
                .filter(|&end| end >= start)
                .max();
            line.replace_range(start..end.unwrap_or(line.len()), "<setting>");
        }
        // GPUI wrote the path of a file that Explorer did not show, which can name the Mac.
        // Versions from 26 December 2026 on do not use that.
        let marker = "Revealing path ";
        if let Some(start) = line.find(marker).map(|at| at + marker.len()) {
            let end = line.rfind(" in explorer").filter(|&end| end >= start);
            line.replace_range(start..end.unwrap_or(line.len()), "<file>");
        }
        for host in hosts {
            line = replace_word(&line, host, "<address>");
        }
        for (name, shown) in &self.0 {
            line = replace_word(&line, name, shown);
        }
        hide_addresses(&line)
    }
}

/// Replaces every address in numbers. The port stays.
fn hide_addresses(text: &str) -> String {
    let is_part = |c: char| is_word(c) || matches!(c, '.' | ':' | '%');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(is_part) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let (part, after) = rest.split_at(end);
        // Such as at the end of a sentence.
        let bare = part.trim_end_matches(['.', ':']);
        let plain = bare.split('%').next().unwrap_or(bare);
        if plain.parse::<IpAddr>().is_ok() {
            out.push_str("<address>");
            out.push_str(&part[bare.len()..]);
        } else if let Ok(address) = bare.parse::<SocketAddr>() {
            out.push_str(&format!("<address>:{}", address.port()));
            out.push_str(&part[bare.len()..]);
        } else {
            out.push_str(part);
        }
        rest = after;
    }
    out + rest
}

/// Which Windows this is, by its numbers.
#[cfg(windows)]
pub fn system() -> String {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: The structure is whole and says how large it is.
    if unsafe { RtlGetVersion(&mut version) }.is_err() {
        return "unknown".into();
    }
    format!(
        "{}.{}.{}",
        version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
    )
}

/// Which Linux this is, by the name that the distribution gives itself and by the kernel.
#[cfg(not(windows))]
pub fn system() -> String {
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map_or("unknown", |name| name.trim_matches('"'));
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    format!("{name}, kernel {}", kernel.trim())
}

/// The end of a file, from the start of a line.
fn end_of(path: &Path, most: usize) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let mut end = &bytes[bytes.len().saturating_sub(most)..];
    if end.len() < bytes.len() {
        let line = end.iter().position(|byte| *byte == b'\n');
        end = &end[line.map_or(0, |at| at + 1)..];
    }
    Some(String::from_utf8_lossy(end).into_owned())
}

/// The end of the log, over as many days as that takes.
fn end_of_log(folder: &Path) -> String {
    let mut log = String::new();
    for file in logbook::files(folder).iter().rev() {
        let room = LOG.saturating_sub(log.len());
        if room == 0 {
            break;
        }
        if let Some(before) = end_of(file, room) {
            log = before + &log;
        }
    }
    log
}

/// The statistics that were written last.
fn last_statistics(folder: &Path) -> Option<String> {
    let text = fs::read(stats_file::files(folder).last()?).ok()?;
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.lines();
    let columns = lines.next()?;
    let lines: Vec<_> = lines.collect();
    let last = &lines[lines.len().saturating_sub(READINGS)..];
    Some(format!("{columns}\n{}\n", last.join("\n")))
}

/// All of the file. `facts` are lines such as which Windows this is.
pub fn report(facts: &[(&str, String)], folders: &Folders, names: &Names) -> String {
    let mut text = String::from(
        "Farpane diagnostics\n\
         Addresses and names are left out. Read it before you hand it on.\n\n",
    );
    for (what, is) in facts {
        text += &format!("{what}: {is}\n");
    }
    text += "\n== Log ==\n";
    text += &match end_of_log(&folders.logs()) {
        log if log.is_empty() => "There is none.\n".to_owned(),
        log => log,
    };
    if let Some(statistics) = last_statistics(&folders.statistics()) {
        text += "\n== The last statistics ==\n";
        text += &statistics;
    }
    names.hide(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::Trial;

    fn names() -> Names {
        let pair = |name: &str, shown: &str| (name.to_owned(), shown.to_owned());
        Names::new(vec![
            pair("al", "<user 1>"),
            pair("studio.local", "<address 1>"),
            pair("Studio", "<Mac 1>"),
            pair("", "<user 2>"),
            pair("Zoë", "<this user>"),
        ])
    }

    /// This text of one line, as the report has it.
    fn hidden(line: &str) -> String {
        names().hide(line).trim_end_matches('\n').to_owned()
    }

    #[test]
    fn a_host_goes_from_every_line_once_one_line_tells_it() {
        let text = "ended: connecting to orchard.local port 5901: timed out\n\
                    Timed out, while connecting to orchard.local port 5901. Check that \
                    orchard.local is right, that the Mac is awake\n\
                    session 2 with Orchard.local. The orchard stays\n\
                    Check that meadow is right, that the Mac is awake\n\
                    meadow was here\n";
        let shown = names().hide(text);
        assert!(!shown.to_lowercase().contains("orchard.local"), "{shown}");
        assert!(!shown.contains("meadow"), "{shown}");
        assert!(shown.contains("Check that <address> is right, that the Mac is awake"));
        assert!(shown.contains("The orchard stays"));
        // A saved Mac keeps its number.
        assert_eq!(
            hidden("connecting to Studio.local port 5900. Check that studio.local is right"),
            "connecting to <address 1> port 5900. Check that <address 1> is right"
        );
        let same = "a firewall may block what goes to UDP port 5900, or to <address> port 5901";
        assert_eq!(hidden(same), same);
    }

    #[test]
    fn the_path_of_a_file_that_was_not_shown_goes() {
        let path = r"C:\Pictures\Design-Confidential in explorer 2026-12-26 14.05.09.png";
        let line = format!("ERROR gpui: Revealing path {path} in explorer");
        assert_eq!(
            hidden(&line),
            "ERROR gpui: Revealing path <file> in explorer"
        );
    }

    #[test]
    fn the_former_name_of_a_monitor_goes() {
        let line = |to: &str| format!("INFO  farpane::desktop: changing to {to}");
        for (name, next) in [
            ("Alice Artwork", ": AtOnce"),
            ("Bob: AtOnce", ": Between(5s)"),
            ("Standard", ": Between(0ns)"),
        ] {
            assert_eq!(
                hidden(&line(&format!("{name}{next}"))),
                line(&format!("<setting>{next}"))
            );
        }
        // A line that was cut off.
        assert_eq!(hidden(&line("Alice Art")), line("<setting>"));
    }

    #[test]
    fn each_host_is_looked_for_once_however_often_it_comes() {
        let text = "connecting to one.lan port 1\nconnecting to TWO.lan port 1\n".repeat(5000);
        let began = std::time::Instant::now();
        let shown = names().hide(&text);
        assert!(!shown.to_lowercase().contains(".lan"));
        // It took minutes when each line added its host again.
        assert!(began.elapsed() < std::time::Duration::from_secs(20));
    }

    #[test]
    fn names_go_but_words_that_hold_them_stay() {
        assert_eq!(
            hidden("al signs in, also Al"),
            "<user 1> signs in, also <user 1>"
        );
        assert_eq!(hidden("signal local al_x"), "signal local al_x");
        assert_eq!(hidden("to STUDIO.local."), "to <address 1>.");
        assert_eq!(hidden("Studio’s"), "<Mac 1>’s");
        assert_eq!(hidden(r"C:\Users\Zoë\x"), r"C:\Users\<this user>\x");
        assert_eq!(hidden("ZoëZoë Zoë"), "ZoëZoë <this user>");
    }

    #[test]
    fn whoever_uses_the_mac_goes() {
        let line = "ERROR farpane::home: ended: Jo Doe is using this Mac, and it does not offer";
        let shown =
            "ERROR farpane::home: ended: <someone> is using this Mac, and it does not offer";
        assert_eq!(hidden(line), shown);
    }

    #[test]
    fn the_address_of_a_mac_that_is_not_saved_goes() {
        for (line, shown) in [
            (
                "connects to old-mac port 5900",
                "connects to <address> port 5900",
            ),
            (
                "connecting to a.b port 1: timed out",
                "connecting to <address> port 1: timed out",
            ),
            ("to take video from port 9", "to take video from port 9"),
        ] {
            assert_eq!(hidden(line), shown);
        }
    }

    #[test]
    fn a_custom_port_keeps_the_host_out_of_a_real_connection_error() {
        // A port that nothing listens on, so that the connection is refused.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let address: Address = format!("localhost:{port}").parse().unwrap();
        let error = address.connect().expect_err("nothing listens there");
        let line = format!("ERROR farpane_session::session: ended: {error:#}");
        let mac = Mac {
            name: "Studio".into(),
            user: "Jo Doe".into(),
            address: format!("localhost:{port}"),
            ..Mac::default()
        };
        let shown = Names::of(&[mac]).hide(&line);
        assert!(!shown.contains("localhost"), "{shown}");
        assert!(shown.contains(&format!("port {port}")), "{shown}");
    }

    #[test]
    fn a_saved_text_that_is_no_address_any_more_goes_too() {
        let mac = Mac {
            address: "al@old-studio:5901".into(),
            ..Mac::default()
        };
        assert!(mac.address.parse::<Address>().is_err());
        let line = "INFO farpane::home: al@old-studio took 5 s";
        let shown = Names::of(&[mac]).hide(line);
        assert!(!shown.contains("old-studio"), "{shown}");
    }

    #[test]
    fn a_host_that_is_no_longer_saved_and_repeated_names_go() {
        let line = "ERROR farpane::home: could not open the Mac: looking up old-mac.lan: \
                    no such host, and old-mac.lan has no address";
        let shown = hidden(line);
        assert!(!shown.contains("old-mac"), "{shown}");
        assert_eq!(
            hidden("to old-mac.lan port 5901, then to old-mac.lan port 5902"),
            "to <address> port 5901, then to <address> port 5902"
        );
    }

    #[test]
    fn a_refusal_names_the_console_user_whatever_the_name() {
        let line =
            "ERROR farpane_session::session: ended: Jo Doe did not agree to share the screen";
        assert_eq!(
            hidden(line),
            "ERROR farpane_session::session: ended: <someone> did not agree to share the screen"
        );
    }

    #[test]
    fn addresses_go_and_the_rest_of_the_log_stays() {
        for (line, shown) in [
            (
                "connected from 192.168.1.7:49735 to 10.0.0.2:5900",
                "connected from <address>:49735 to <address>:5900",
            ),
            ("at 10.0.0.2.", "at <address>."),
            ("to [fe80::1%12]:5900", "to [<address>]:5900"),
            ("fd00:1:2::9 port 5900", "<address> port 5900"),
            ("::ffff:10.0.0.2", "<address>"),
        ] {
            assert_eq!(hide_addresses(line), shown);
        }
        for line in [
            "2026-12-25 04:53:22.535 36400 session 1 DEBUG farpane_session::session: x",
            "INFO  farpane::desktop: Farpane 0.1.0 (release) on 10.0.26300",
            "farpane_session::video (1920, 1080) 1.5.",
            "farpane_media::ffmpeg: loaded FFmpeg: libavcodec 63.24.101, libavutil 61.19.100",
            "farpane_media::ffmpeg: Nvidia failed, so Intel decodes: FFmpeg: Invalid argument",
            "farpane::desktop: drawing on a layer of its own",
        ] {
            assert_eq!(hide_addresses(line), line);
        }
    }

    #[test]
    fn the_report_holds_the_end_of_the_log_and_the_last_statistics() {
        let trial = Trial::new();
        let folders = Folders::below(trial.0.clone());
        fs::create_dir(folders.logs()).unwrap();
        fs::create_dir(folders.statistics()).unwrap();
        let log = |name: &str, text: &str| fs::write(folders.logs().join(name), text).unwrap();
        log("farpane.old.log", "too old\n");
        log(
            "farpane.log",
            &format!("too old\n{}", "before\n".repeat(LOG / 7)),
        );
        log("farpane-2026-12-26.log", "al came\n");
        log("farpane-2026-12-27.log", "al at 10.0.0.2\n");
        log("notes.txt", "private");
        let statistics = "seconds,mode\n1,x\n2,Smooth\n";
        fs::write(
            folders.statistics().join("stats-2026-12-27T120000Z.csv"),
            statistics,
        )
        .unwrap();
        let facts = [
            ("Farpane", "0.1.0".to_owned()),
            ("Mac", "Studio".to_owned()),
        ];
        let text = report(&facts, &folders, &names());
        assert!(text.contains("Farpane: 0.1.0\nMac: <Mac 1>\n"));
        assert!(text.contains("before\n<user 1> came\n<user 1> at <address>\n"));
        assert!(text.contains(statistics));
        assert!(!text.contains("too old") && !text.contains("private"));

        let empty = report(&[], &Folders::below(trial.0.join("none")), &names());
        assert!(empty.contains("There is none."));
    }
}
