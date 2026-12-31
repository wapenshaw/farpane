//! How a connection ended, as far as Farpane can tell.

use std::fmt;
use std::io::{self, ErrorKind};

use farpane_protocol::Error;

use crate::address::Failed;

/// The Mac closed the connection between two messages, with nothing cut off. It
/// may be a logout, or the end of a session it chose to close.
#[derive(Debug)]
pub struct ClosedInOrder;

impl fmt::Display for ClosedInOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the Mac closed the connection")
    }
}

impl std::error::Error for ClosedInOrder {}

/// The Mac, or someone at it, decided that this session ends. Its text is what the
/// user is shown.
#[derive(Debug)]
pub struct Decided(pub String);

impl fmt::Display for Decided {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Decided {}

/// Whether the Mac decided so: it ended the session, closed it in order, or
/// refused it. Then nothing connects again unless the user asks for it.
pub fn by_mac(error: &anyhow::Error) -> bool {
    error.is::<ClosedInOrder>()
        || error.is::<Decided>()
        || matches!(
            error.downcast_ref(),
            Some(Error::SignInRefused { .. } | Error::Refused(_))
        )
}

/// The video stopped after it had worked, while the connection to the Mac lives. It
/// is not the mode's fault, and the network may be back, so it may be tried again.
/// Its text is what the user is shown.
#[derive(Debug)]
pub struct Lost(pub String);

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Lost {}

/// FFmpeg did not load on this PC, and the mode needs it.
#[derive(Debug)]
pub struct NoFFmpeg;

impl fmt::Display for NoFFmpeg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("loading FFmpeg")
    }
}

/// What went wrong with a video mode, when the mode itself is at fault. Auto
/// may move to Standard for these, and for no other failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// No video came over UDP, or it stopped for good.
    NoAnswer,
    /// The Mac did not offer or send the video.
    Unsupported,
    /// Another viewer holds the stream.
    Held,
    /// This PC could not decode the video.
    NoDecoder,
}

/// A failure of a video mode. Its text is what the user is shown.
#[derive(Debug)]
pub struct ModeFault {
    pub fault: Fault,
    pub why: String,
}

impl fmt::Display for ModeFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for ModeFault {}

/// A failure of High Performance, which Auto may answer with Standard.
pub fn mode_fault(fault: Fault, why: impl Into<String>) -> anyhow::Error {
    ModeFault {
        fault,
        why: why.into(),
    }
    .into()
}

/// What stopped a connection, by how far it had come. The text for the user says more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// FFmpeg did not load on this PC, so that nothing was connected.
    NoFFmpeg,
    /// Nothing is known by that name here, which does not say that the Mac is off.
    Name,
    /// No address let this PC connect.
    Unreachable,
    /// Something else answers there.
    NotScreenSharing,
    /// The Mac wanted no connection, before any sign-in.
    Refused,
    /// The Mac does not offer the one sign-in that Farpane uses.
    NoSrp,
    /// The Mac did not prove that it knows the account, or not in a safe way.
    NotProved,
    /// The Mac did not accept the account, or does not let it in.
    SignInRefused,
    NotEncrypted,
    /// Anything later, or that says nothing about the connection.
    Other,
}

/// What stopped this connection.
pub fn cause(error: &anyhow::Error) -> Cause {
    if error.is::<NoFFmpeg>() {
        return Cause::NoFFmpeg;
    }
    match error.downcast_ref::<Failed>() {
        Some(Failed::LookingUp(_) | Failed::NoAddress(_)) => return Cause::Name,
        Some(Failed::Connecting(_)) => return Cause::Unreachable,
        None => {}
    }
    match error.downcast_ref::<Error>() {
        Some(Error::NotScreenSharing(_)) => Cause::NotScreenSharing,
        Some(Error::Refused(_)) => Cause::Refused,
        Some(Error::SrpNotOffered { .. }) => Cause::NoSrp,
        Some(
            Error::UntrustedGroup { .. }
            | Error::InvalidServerKey
            | Error::Iterations(_)
            | Error::ServerProofMismatch,
        ) => Cause::NotProved,
        Some(Error::SignInRefused { .. }) => Cause::SignInRefused,
        Some(Error::EncryptionNotStarted(_)) => Cause::NotEncrypted,
        Some(Error::RecordIntegrity { .. } | Error::Malformed(_)) | None => Cause::Other,
    }
}

/// The kind of a failure of a video mode, if it is one.
pub fn fault(error: &anyhow::Error) -> Option<Fault> {
    error.downcast_ref::<ModeFault>().map(|fault| fault.fault)
}

/// What `std` puts before the system's words when a name could not be looked up on
/// Unix. Such an error has no code and no kind of its own.
#[cfg(unix)]
const LOOKUP: &str = "failed to lookup address information: ";

/// The system's words for a lookup that failed.
#[cfg(unix)]
fn lookup_failure(error: &io::Error) -> Option<String> {
    let text = error.get_ref()?.to_string();
    text.strip_prefix(LOOKUP).map(str::to_owned)
}

/// Whether a failed lookup says that there is no such name, and not only that it
/// could not be looked up.
pub fn no_such_name(error: &io::Error) -> bool {
    // Windows' "host not found" and "no data of that kind".
    #[cfg(windows)]
    let none = matches!(error.raw_os_error(), Some(11001 | 11004));
    // Unix gives only the text, so these are glibc's words for the same two. Words
    // of another library, or in another language, count as a lookup that failed,
    // which claims less.
    #[cfg(unix)]
    let none = lookup_failure(error).is_some_and(|why| {
        matches!(
            why.as_str(),
            "Name or service not known" | "No address associated with hostname"
        )
    });
    none
}

/// What Windows also says when the network is gone, and Rust has no kind for:
/// 10052, keep-alives went unanswered, and 11001 to 11004, no name can be looked
/// up, which is so for a while after the network came back.
#[cfg(windows)]
const LOST: [i32; 5] = [10052, 11001, 11002, 11003, 11004];

/// Whether a lost connection may be tried again. Only a failure of the network
/// is: the Mac refused the sign-in or changed, ended the session, or closed it in order,
/// which may be a logout. Anything that is not a plain network error is not.
pub fn transient(error: &anyhow::Error) -> bool {
    if error.is::<ClosedInOrder>() {
        return false;
    }
    if error.root_cause().is::<Lost>() {
        return true;
    }
    let Some(error) = error.root_cause().downcast_ref::<io::Error>() else {
        // A message of Farpane's own, which says why.
        return false;
    };
    #[cfg(windows)]
    if error
        .raw_os_error()
        .is_some_and(|code| LOST.contains(&code))
    {
        return true;
    }
    // As on Windows, any lookup that failed, also of a name that is not known.
    #[cfg(unix)]
    if lookup_failure(error).is_some() {
        return true;
    }
    // An error wrapped by Farpane is not one of the network.
    if error.get_ref().is_some() {
        return false;
    }
    matches!(
        error.kind(),
        // A Mac that starts up refuses every connection for a while.
        ErrorKind::ConnectionRefused
            | ErrorKind::TimedOut
            | ErrorKind::WouldBlock
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::NetworkDown
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_mac_decided_is_never_a_lost_network() {
        let refused = Error::SignInRefused {
            step: "result",
            code: 1,
        };
        for error in [
            anyhow::Error::new(Decided("someone at the Mac ended the session".into())),
            anyhow::Error::new(ClosedInOrder),
            anyhow::Error::new(refused),
            anyhow::Error::new(Error::Refused("too many".into())),
        ] {
            assert!(by_mac(&error) && !transient(&error), "{error}");
        }
        let lost = anyhow::Error::from(io::Error::from(ErrorKind::ConnectionReset));
        assert!(!by_mac(&lost.context("reading")));
        assert!(!by_mac(&anyhow::anyhow!("a decoder failed")));
    }

    #[test]
    fn each_step_to_a_mac_has_a_cause_of_its_own() {
        let network = |failed| {
            let error = io::Error::from(ErrorKind::TimedOut);
            anyhow::Error::from(error).context(failed)
        };
        let host = || "studio.local".to_owned();
        let address = "studio.local".parse().unwrap();
        let refused = Error::SignInRefused {
            step: "result",
            code: 1,
        };
        for (error, is) in [
            (network(Failed::LookingUp(host())), Cause::Name),
            (Failed::NoAddress(host()).into(), Cause::Name),
            (
                anyhow::anyhow!("not found").context(NoFFmpeg),
                Cause::NoFFmpeg,
            ),
            (network(Failed::Connecting(address)), Cause::Unreachable),
            (
                Error::NotScreenSharing(host()).into(),
                Cause::NotScreenSharing,
            ),
            (Error::Refused(host()).into(), Cause::Refused),
            (
                Error::SrpNotOffered { offered: vec![2] }.into(),
                Cause::NoSrp,
            ),
            (Error::ServerProofMismatch.into(), Cause::NotProved),
            (refused.into(), Cause::SignInRefused),
            (
                Error::EncryptionNotStarted(host()).into(),
                Cause::NotEncrypted,
            ),
            (anyhow::Error::new(ClosedInOrder), Cause::Other),
            (
                anyhow::Error::from(io::Error::from(ErrorKind::ConnectionReset)),
                Cause::Other,
            ),
        ] {
            assert_eq!(cause(&error), is, "{error:#}");
        }
    }

    #[test]
    fn only_a_lost_network_is_tried_again() {
        let network = |kind| anyhow::Error::from(io::Error::from(kind));
        for kind in [
            ErrorKind::ConnectionRefused,
            ErrorKind::TimedOut,
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::BrokenPipe,
        ] {
            assert!(transient(&network(kind)), "{kind:?}");
        }
        #[cfg(windows)]
        for code in LOST {
            let error = anyhow::Error::from(io::Error::from_raw_os_error(code));
            assert!(transient(&error.context("connecting to a.local")), "{code}");
        }
        // Closed without a reason is not a loss of the network.
        assert!(!transient(&network(ErrorKind::UnexpectedEof)));
        assert!(!transient(&anyhow::Error::new(ClosedInOrder)));
        let refused = Error::SignInRefused {
            step: "result",
            code: 1,
        };
        assert!(!transient(&anyhow::Error::from(refused)));
        assert!(!transient(&anyhow::anyhow!(
            "someone at the Mac ended the session"
        )));
        let wrapped = io::Error::other(Error::Malformed("a damaged record".into()));
        assert!(!transient(&anyhow::Error::from(wrapped)));
        let lost = Lost("the Mac stopped sending its video".into());
        assert!(transient(&anyhow::Error::from(lost)));
        // Farpane's own refusal to leave this PC comes with the same context as a
        // failed lookup.
        let here = io::Error::new(
            ErrorKind::PermissionDenied,
            "this Farpane was started to reach only this PC",
        );
        let here = anyhow::Error::from(here).context(Failed::LookingUp("a".into()));
        assert!(!transient(&here));
        assert!(!transient(&anyhow::Error::from(io::Error::other(
            "no luck"
        ))));
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_lookup_is_tried_again_and_only_some_say_that_there_is_no_such_name() {
        for (why, unknown) in [
            ("Name or service not known", true),
            ("No address associated with hostname", true),
            ("Temporary failure in name resolution", false),
            ("Non-recoverable failure in name resolution", false),
            ("words of another library", false),
        ] {
            let error = io::Error::other(format!("{LOOKUP}{why}"));
            assert_eq!(no_such_name(&error), unknown, "{why}");
            let error = anyhow::Error::from(error).context(Failed::LookingUp("a".into()));
            assert!(transient(&error), "{why}");
        }
        // The same words without what `std` puts before them are not a lookup's.
        let other = io::Error::other("Name or service not known");
        assert!(!no_such_name(&other));
        assert!(!transient(&anyhow::Error::from(other)));
    }

    /// The other tests make these errors themselves. This one sees that the system's
    /// resolver and `std` still make them so.
    #[test]
    #[ignore = "asks the system's resolver, so it needs a network"]
    fn a_name_that_does_not_exist_is_known_as_that_from_the_real_resolver() {
        use std::net::ToSocketAddrs as _;

        // Nothing is ever under `.invalid`.
        let error = ("nothing.invalid", 5900).to_socket_addrs().unwrap_err();
        let shape = format!(
            "kind {:?}, code {:?}, {error}",
            error.kind(),
            error.raw_os_error()
        );
        println!("{shape}");
        assert!(no_such_name(&error), "{shape}");
        assert!(transient(&anyhow::Error::from(error)), "{shape}");
    }
}
