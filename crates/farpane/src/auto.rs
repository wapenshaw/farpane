//! Auto: which picture a connection uses, and where to go when Smooth fails.
//! Pure, so that the rules are tested without a window or a Mac.
//!
//! Smooth is chosen wherever it can show what the user wants to see. Standard is
//! there for the rest: another monitor than the main one, and a Mac, a network or a
//! PC that Smooth does not work with. A move that drops a virtual screen shows the
//! Mac's own monitors to whoever sits at the Mac, so it is asked for and never done
//! by itself. Exact is never chosen. `docs/SPEC.md`, section 4, has the reasons.

use farpane_session::Fault;

use crate::macs::{Mac, Picture};

/// What is known about a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// The user chose a virtual screen, which only Smooth makes.
    pub virtual_screen: bool,
    /// The user sees another of the Mac's monitors than the main one, which is the
    /// only one that Smooth shows.
    pub other_monitor: bool,
    /// This PC can decode Smooth's video.
    pub decodes: bool,
}

impl Facts {
    pub fn of(mac: &Mac, decodes: bool) -> Self {
        Self {
            virtual_screen: mac.virtual_screen,
            other_monitor: !mac.virtual_screen && !mac.shows_main(),
            decodes,
        }
    }
}

/// Whether a session with these settings can be in Smooth. The Mac gives that to
/// one viewer only, so any other of this PC has to end first.
pub fn may_be_smooth(mac: &Mac) -> bool {
    match mac.auto {
        true => first(Facts::of(mac, true)).picture == Picture::High,
        false => mac.picture == Picture::High,
    }
}

/// The picture to use, why in plain words, and whether the user must agree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub picture: Picture,
    pub why: String,
    /// The move would drop the virtual screen, so the user decides.
    pub ask: bool,
    /// Why Smooth did not work, if it was tried.
    pub fault: Option<Fault>,
}

/// The picture to try first.
pub fn first(facts: Facts) -> Pick {
    let (picture, why) = if !facts.decodes {
        (Picture::Standard, "This PC cannot decode Smooth.")
    } else if facts.other_monitor {
        (Picture::Standard, "Smooth shows only the main monitor.")
    } else {
        (Picture::High, "Fluid video.")
    };
    Pick {
        picture,
        why: why.into(),
        ask: facts.virtual_screen && picture != Picture::High,
        fault: None,
    }
}

/// The picture to try after `tried` failed with `fault`, if there is one. Only
/// Smooth has one, and Standard is the last choice.
pub fn after(facts: Facts, tried: Picture, fault: Fault) -> Option<Pick> {
    if tried != Picture::High {
        return None;
    }
    let what = match fault {
        Fault::NoAnswer => "no video came over UDP",
        Fault::Unsupported => "the Mac did not send its video",
        Fault::Held => "another viewer holds the Smooth stream",
        Fault::NoDecoder => "this PC could not decode the video",
    };
    Some(Pick {
        picture: Picture::Standard,
        why: format!("Smooth did not start: {what}."),
        ask: facts.virtual_screen,
        fault: Some(fault),
    })
}

#[cfg(test)]
mod tests {
    use farpane_session::Monitor;

    use super::*;

    fn facts(virtual_screen: bool, decodes: bool) -> Facts {
        Facts {
            virtual_screen,
            other_monitor: false,
            decodes,
        }
    }

    /// Every combination of what is known.
    fn all() -> Vec<Facts> {
        let mut all = vec![Facts {
            other_monitor: true,
            ..facts(false, true)
        }];
        for virtual_screen in [false, true] {
            for decodes in [false, true] {
                all.push(facts(virtual_screen, decodes));
            }
        }
        all
    }

    const FAULTS: [Fault; 4] = [
        Fault::NoAnswer,
        Fault::Unsupported,
        Fault::Held,
        Fault::NoDecoder,
    ];

    #[test]
    fn smooth_is_chosen_wherever_it_can_show_the_picture() {
        for facts in all() {
            let pick = first(facts);
            let smooth = facts.decodes && !facts.other_monitor;
            assert_eq!(pick.picture == Picture::High, smooth, "{facts:?}");
            let asked = facts.virtual_screen && !facts.decodes;
            assert_eq!(pick.ask, asked, "{facts:?}");
            assert!(!pick.why.is_empty() && pick.fault.is_none(), "{facts:?}");
        }
    }

    /// The window has to know this before the choice is made, as two sessions in
    /// Smooth keep each other out.
    #[test]
    fn what_may_be_smooth_is_what_auto_chooses() {
        let main = Monitor {
            id: 3,
            main: true,
            origin: (0, 0),
            points: (1920, 1080),
            pixels: (1920, 1080),
        };
        for auto in [false, true] {
            for picture in [Picture::High, Picture::Standard, Picture::Full] {
                for monitor in [None, Some(3), Some(1)] {
                    for virtual_screen in [false, true] {
                        let mac = Mac {
                            auto,
                            picture,
                            monitor,
                            virtual_screen,
                            monitors: vec![main],
                            sound: false,
                            ..Mac::default()
                        };
                        let chosen = match auto {
                            true => first(Facts::of(&mac, true)).picture,
                            false => picture,
                        };
                        assert_eq!(may_be_smooth(&mac), chosen == Picture::High, "{mac:?}");
                        let shown = virtual_screen || monitor != Some(1);
                        assert!(!auto || may_be_smooth(&mac) == shown, "{mac:?}");
                    }
                }
            }
        }
    }

    /// As the notice about a bad network offers it.
    #[test]
    fn a_change_to_standard_stays_in_standard() {
        let main = Mac::default();
        let other = Mac {
            monitor: Some(1),
            ..main.clone()
        };
        let mut on_virtual = main.clone();
        on_virtual.use_virtual_screen();
        for (mut mac, monitor) in [(main, None), (other, Some(1)), (on_virtual, None)] {
            assert!(mac.auto);
            mac.use_picture(Picture::Standard);
            assert!(!mac.auto && !may_be_smooth(&mac));
            assert_eq!((mac.new_screen(), mac.options().monitor), (None, monitor));
            assert_eq!(mac.mode(), farpane_session::Mode::Standard);
        }
    }

    #[test]
    fn dropping_a_virtual_screen_is_always_asked() {
        assert_eq!(first(facts(true, false)).picture, Picture::Standard);
        assert!(first(facts(true, false)).ask);
    }

    #[test]
    fn a_failed_smooth_moves_to_standard_once_and_says_why() {
        for facts in all() {
            for fault in FAULTS {
                let next = after(facts, Picture::High, fault).expect("Standard is next");
                assert_eq!(next.picture, Picture::Standard, "{facts:?} {fault:?}");
                assert_eq!(next.ask, facts.virtual_screen, "{facts:?} {fault:?}");
                assert_eq!(next.fault, Some(fault));
                assert!(next.why.starts_with("Smooth did not start: "), "{next:?}");
            }
        }
    }

    #[test]
    fn standard_has_no_next_choice_and_exact_is_never_chosen() {
        for facts in all() {
            for fault in FAULTS {
                assert_eq!(after(facts, Picture::Standard, fault), None);
                assert_eq!(after(facts, Picture::Full, fault), None);
            }
            assert_ne!(first(facts).picture, Picture::Full, "{facts:?}");
        }
    }

    #[test]
    fn the_reason_of_each_fault_is_in_plain_words() {
        let facts = facts(false, true);
        let why = |fault| after(facts, Picture::High, fault).unwrap().why;
        assert!(why(Fault::NoAnswer).contains("no video came over UDP"));
        assert!(why(Fault::Held).contains("another viewer"));
        assert!(why(Fault::NoDecoder).contains("could not decode"));
    }
}
