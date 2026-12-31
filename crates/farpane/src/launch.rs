//! Windows starts Farpane for a link with the link as its one argument. That is told
//! apart before clap sees the command line, so that a link cannot bring switches.

use crate::connection_link::{self, Proposal};

#[derive(Debug, PartialEq)]
pub enum Launch {
    /// Not for a link, so the command line is read as ever.
    Usual,
    Link(Proposal),
    /// For a link that nothing is to be done with.
    Refused,
}

/// `args` come without the program's name. The first Farpane asks again for what a
/// later one hands to it.
pub fn classify(args: &[String]) -> Launch {
    let is_link = |arg: &&String| {
        let start = arg.as_bytes().get(..8);
        start.is_some_and(|start| start.eq_ignore_ascii_case(b"farpane:"))
    };
    let Some(first) = args.first().filter(is_link) else {
        return Launch::Usual;
    };
    // A quote in a link could end the argument early, so that what follows it in the
    // link arrives as switches.
    match connection_link::parse(first) {
        Ok(proposal) if args.len() == 1 => Launch::Link(proposal),
        _ => Launch::Refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(args: &[&str]) -> Launch {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        classify(&args)
    }

    #[test]
    fn one_link_and_nothing_else_is_a_link_launch() {
        for link in ["farpane://studio.local", "FarPane://a:1/?picture=exact"] {
            let proposal = connection_link::parse(link).unwrap();
            assert_eq!(of(&[link]), Launch::Link(proposal));
        }
    }

    #[test]
    fn a_link_cannot_bring_a_switch_or_another_argument() {
        let link = "farpane://a";
        for more in [
            &["--folder", "x"][..],
            &["--picture", "full"],
            &["--connect", "try-1"],
            &["--stats"],
            &["--help"],
            &[""],
            &[link],
        ] {
            let args = [&[link], more].concat();
            assert_eq!(of(&args), Launch::Refused, "{args:?}");
        }
    }

    #[test]
    fn a_bad_link_is_refused_and_not_read_as_a_computer() {
        for link in [
            "farpane:",
            "farpane:a",
            "FARPANE://user@a",
            "farpane://a b",
            "farpane://--connect",
            "farpane://a\u{fffd}",
        ] {
            assert_eq!(of(&[link]), Launch::Refused, "{link:?}");
        }
    }

    #[test]
    fn every_other_command_line_is_read_as_ever() {
        for args in [
            &[][..],
            &["studio.local"],
            &["farpane"],
            &["farpane.local:5901"],
            &["vnc://studio.local"],
            &[" farpane://a"],
            &["--connect", "try-1"],
            &["--folder", "farpane://a"],
            &["--stats", "farpane://a"],
            &["\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}"],
        ] {
            assert_eq!(of(args), Launch::Usual, "{args:?}");
        }
    }
}
