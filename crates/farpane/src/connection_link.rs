//! `farpane://` and `vnc://` links, which anyone may have written. One only proposes
//! where a Mac is. Reading it looks nothing up and changes nothing.

use std::fmt;

use farpane_session::Address;

use crate::macs::{Picture, Quality};

/// In UTF-8 bytes.
const MOST_BYTES: usize = 2048;

/// What a link asks for. The user decides what becomes of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub address: Address,
    pub picture: Option<Quality>,
}

/// Why a link cannot be used. It never repeats the link, which can hold a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkError {
    TooLong,
    Scheme,
    Characters,
    UserInfo,
    Fragment,
    Path,
    Parameter,
    Address,
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLong => "The link is too long.",
            Self::Scheme => "A link starts with farpane:// or vnc://.",
            Self::Characters => {
                "The link has spaces, %, \\ or other characters that none may have."
            }
            Self::UserInfo => "The link holds a user name or password, which none may.",
            Self::Fragment => "The link has a # part, which none may.",
            Self::Path => "The link has more after the computer name.",
            Self::Parameter => "The link asks for something that Farpane does not take from one.",
            Self::Address => "The link has no usable computer name or IP address.",
        })
    }
}

impl std::error::Error for LinkError {}

/// How links and portable profiles write a picture.
pub fn picture_word(quality: Quality) -> &'static str {
    match quality {
        Quality::Auto => "auto",
        Quality::Only(Picture::High) => "smooth",
        Quality::Only(Picture::Standard) => "standard",
        Quality::Only(Picture::Full) => "exact",
    }
}

pub fn picture_named(word: &str) -> Option<Quality> {
    let mut all = Quality::ALL.into_iter();
    all.find(|quality| picture_word(*quality) == word)
}

/// The text must be the link and nothing else. Trim what was pasted first.
pub fn parse(text: &str) -> Result<Proposal, LinkError> {
    if text.len() > MOST_BYTES {
        return Err(LinkError::TooLong);
    }
    // No link needs a percent escape, so none can hide anything in one.
    let never = |c: char| c.is_control() || c.is_whitespace() || matches!(c, '%' | '\\');
    if text.contains(never) {
        return Err(LinkError::Characters);
    }
    let after = |scheme: &str| {
        let start = text.get(..scheme.len())?;
        let is_it = start.eq_ignore_ascii_case(scheme);
        is_it.then(|| &text[scheme.len()..])
    };
    let (rest, is_ours) = match (after("farpane://"), after("vnc://")) {
        (Some(rest), _) => (rest, true),
        (None, Some(rest)) => (rest, false),
        (None, None) => return Err(LinkError::Scheme),
    };
    if rest.contains('#') {
        return Err(LinkError::Fragment);
    }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return Err(LinkError::UserInfo);
    }
    let tail = tail.strip_prefix('/').unwrap_or(tail);
    let picture = match tail.strip_prefix('?') {
        None if tail.is_empty() => None,
        None => return Err(LinkError::Path),
        Some(query) => {
            let word = query.strip_prefix("picture=").filter(|_| is_ours);
            Some(word.and_then(picture_named).ok_or(LinkError::Parameter)?)
        }
    };
    Ok(Proposal {
        address: address(authority)?,
        picture,
    })
}

/// [`Address`] also takes what can be typed but is not to be in a link.
fn address(authority: &str) -> Result<Address, LinkError> {
    // Without brackets, a port could not be told from the end of an IPv6 address.
    if !authority.starts_with('[') && authority.matches(':').count() > 1 {
        return Err(LinkError::Address);
    }
    let address: Address = authority.parse().map_err(|_| LinkError::Address)?;
    // Some program could take it for a switch of its command line.
    if address.host.starts_with('-') {
        return Err(LinkError::Address);
    }
    Ok(address)
}

/// The link to copy. It has no user name and no secret, but it does have the address.
/// An address on a named network interface has no link, as that takes a `%`.
pub fn write(address: &Address, picture: Option<Quality>) -> Result<String, LinkError> {
    let Address { host, port } = address;
    let mut link = if host.contains(':') {
        format!("farpane://[{host}]")
    } else {
        format!("farpane://{host}")
    };
    if *port != 5900 {
        link += &format!(":{port}");
    }
    if let Some(quality) = picture {
        link += &format!("?picture={}", picture_word(quality));
    }
    // What is handed out has to come back as it was.
    if parse(&link)?.address != *address {
        return Err(LinkError::Address);
    }
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMOOTH: Quality = Quality::Only(Picture::High);

    fn proposal(host: &str, port: u16, picture: Option<Quality>) -> Proposal {
        let host = host.into();
        Proposal {
            address: Address { host, port },
            picture,
        }
    }

    #[test]
    fn a_link_proposes_an_address_and_maybe_a_picture() {
        let standard = Quality::Only(Picture::Standard);
        let exact = Quality::Only(Picture::Full);
        for (link, host, port, picture) in [
            ("farpane://studio.local", "studio.local", 5900, None),
            ("farpane://studio.local/", "studio.local", 5900, None),
            ("FARPANE://Studio.local:5901", "Studio.local", 5901, None),
            (
                "farpane://[2001:db8::4]:5900?picture=smooth",
                "2001:db8::4",
                5900,
                Some(SMOOTH),
            ),
            (
                "farpane://10.0.0.4/?picture=auto",
                "10.0.0.4",
                5900,
                Some(Quality::Auto),
            ),
            ("farpane://a?picture=standard", "a", 5900, Some(standard)),
            ("farpane://a?picture=exact", "a", 5900, Some(exact)),
            ("vnc://studio.local:5900", "studio.local", 5900, None),
            // A port and no display number.
            ("vnc://studio.local:1/", "studio.local", 1, None),
            ("Vnc://[fe80::1]", "fe80::1", 5900, None),
        ] {
            assert_eq!(parse(link), Ok(proposal(host, port, picture)), "{link}");
        }
    }

    #[test]
    fn a_hostile_link_is_refused_for_what_is_wrong_with_it() {
        use LinkError::*;
        for (link, why) in [
            ("", Scheme),
            ("studio.local", Scheme),
            ("farpane:studio.local", Scheme),
            ("farpane:/studio.local", Scheme),
            ("http://studio.local", Scheme),
            ("file://studio.local", Scheme),
            ("\"farpane://a\"", Scheme),
            ("farpané://a", Scheme),
            (" farpane://a", Characters),
            ("farpane://a ", Characters),
            ("farpane://a\n", Characters),
            ("farpane://a\0", Characters),
            ("farpane://a\u{7f}", Characters),
            ("farpane://a\u{85}", Characters),
            ("farpane://a\u{a0}", Characters),
            ("farpane://a\u{3000}b", Characters),
            ("farpane://a\" --folder \"C:x", Characters),
            ("farpane://a --connect try-1", Characters),
            ("farpane://a%20--stats", Characters),
            ("farpane://a%2Fb", Characters),
            ("farpane://%61", Characters),
            ("farpane://a%40b", Characters),
            ("farpane://a?picture=smooth%26stats", Characters),
            ("farpane://[fe80::1%12]", Characters),
            ("farpane://a\\b", Characters),
            ("farpane:\\\\a", Characters),
            ("farpane://user@a", UserInfo),
            ("farpane://user:secret@a", UserInfo),
            ("farpane://@a", UserInfo),
            ("vnc://user:secret@a:5900", UserInfo),
            ("farpane://a#", Fragment),
            ("farpane://a/#x", Fragment),
            ("farpane://a?picture=auto#x", Fragment),
            ("farpane://a//", Path),
            ("farpane://a/b", Path),
            ("farpane://a/..", Path),
            ("farpane://a/b?picture=auto", Path),
            ("farpane://a?", Parameter),
            ("farpane://a?picture", Parameter),
            ("farpane://a?picture=", Parameter),
            ("farpane://a?picture=Smooth", Parameter),
            ("farpane://a?picture=high", Parameter),
            ("farpane://a?picture=full", Parameter),
            ("farpane://a?Picture=auto", Parameter),
            ("farpane://a?picture=auto&picture=exact", Parameter),
            ("farpane://a?picture=auto&stats=1", Parameter),
            ("farpane://a?folder=x", Parameter),
            ("farpane://a?picture=auto/", Parameter),
            ("farpane://a??picture=auto", Parameter),
            ("vnc://a?picture=auto", Parameter),
            ("vnc://a?", Parameter),
            ("farpane://", Address),
            ("farpane:///a", Path),
            ("farpane://?picture=auto", Address),
            ("farpane://a:", Address),
            ("farpane://a:0", Address),
            ("farpane://a:65536", Address),
            ("farpane://a:+5900", Address),
            ("farpane://a:5900:1", Address),
            ("farpane://fe80::1", Address),
            ("farpane://[a]", Address),
            ("farpane://[fe80::1", Address),
            ("farpane://[fe80::1]x", Address),
            ("farpane://--connect", Address),
            ("farpane://-oProxyCommand", Address),
            ("farpane://a\"b", Address),
            ("farpane://a'b", Address),
            ("farpane://a&calc", Address),
            ("farpane://a;b", Address),
            ("farpane://$(calc)", Address),
            ("farpane://a..b", Address),
            ("farpane://10.1", Address),
            ("farpane://a\u{202e}b", Address),
            ("farpane://a\u{fffd}", Address),
        ] {
            assert_eq!(parse(link), Err(why), "{link:?}");
        }
    }

    #[test]
    fn a_link_has_2048_bytes_at_the_most() {
        let link = |length: usize| {
            let start = "farpane://a:5900?picture=";
            format!("{start}{}", "x".repeat(length - start.len()))
        };
        assert_eq!(parse(&link(2048)), Err(LinkError::Parameter));
        assert_eq!(parse(&link(2049)), Err(LinkError::TooLong));
        // Bytes and not characters.
        let long = format!("farpane://{}", "é".repeat(1020));
        assert_eq!(parse(&long), Err(LinkError::TooLong));
        assert_eq!(parse(&"x".repeat(1_000_000)), Err(LinkError::TooLong));
    }

    #[test]
    fn a_refusal_does_not_repeat_the_link() {
        let error = parse("farpane://someone:secret@studio.local").unwrap_err();
        let said = format!("{error} {error:?}");
        for part in ["someone", "secret", "studio"] {
            assert!(!said.contains(part));
        }
    }

    #[test]
    fn a_written_link_reads_back_as_the_same() {
        for (host, port, picture, link) in [
            ("Studio.local", 5900, None, "farpane://Studio.local"),
            ("studio.local.", 5901, None, "farpane://studio.local.:5901"),
            (
                "2001:db8::4",
                5900,
                Some(SMOOTH),
                "farpane://[2001:db8::4]?picture=smooth",
            ),
            ("::1", 22, None, "farpane://[::1]:22"),
        ] {
            let wanted = proposal(host, port, picture);
            assert_eq!(write(&wanted.address, picture).as_deref(), Ok(link));
            assert_eq!(parse(link), Ok(wanted));
        }
        for quality in Quality::ALL {
            let address = proposal("a", 5900, None).address;
            let link = write(&address, Some(quality)).unwrap();
            assert_eq!(parse(&link).unwrap().picture, Some(quality));
        }
    }

    #[test]
    fn what_no_link_can_hold_is_not_written() {
        for host in ["fe80::1%12", "user@a", "a/b", "a b", "a:5901", "-a", ""] {
            let address = proposal(host, 5900, None).address;
            assert!(write(&address, None).is_err(), "{host:?}");
        }
    }

    #[test]
    fn the_installer_registers_farpane_only_and_never_for_the_test_edition() {
        let script = include_str!("../../../installer/farpane.iss");
        assert!(!script.to_lowercase().contains(r"classes\vnc"));
        assert!(script.contains(r#"ValueData: """{app}\farpane.exe"" ""%1""""#));
        assert!(!script.contains("uninsdeletekey"));
        // Every line that names the key is left out of Farpane Test.
        let mut left_out = Vec::new();
        for line in script.lines() {
            match line.trim() {
                "#ifdef Test" => left_out.push(false),
                "#ifndef Test" => left_out.push(true),
                "#else" => {
                    let last = left_out.last_mut().expect("an open condition");
                    *last = !*last;
                }
                "#endif" => {
                    left_out.pop();
                }
                line if line.contains(r"Software\Classes") || line.contains("Name: links") => {
                    assert!(left_out.contains(&true), "{line}");
                }
                _ => {}
            }
        }
    }
}
