//! What is shared of this PC's clipboard and the Mac's: text, and pictures if they
//! are switched on too. Nothing is shared until it is switched on.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Clipboard {
    /// Send this PC's text to the Mac.
    pub to_mac: bool,
    /// Take the Mac's text.
    pub from_mac: bool,
    /// Pictures go the same ways as text.
    pub pictures: bool,
}

impl Clipboard {
    pub const ALL: [Self; 4] = [
        Self::shares(true, true),
        Self::shares(true, false),
        Self::shares(false, true),
        Self::shares(false, false),
    ];
    /// What the setting is called, and what it is for.
    pub const NAME: &str = "Clipboard";
    #[cfg(windows)]
    pub const TIP: &str = "Copied text is shared while the Mac's window has the focus";
    #[cfg(not(windows))]
    pub const TIP: &str = "Copied text is shared while the Mac's window has the focus, \
        also a password from a password manager";

    /// The ways that text goes, without pictures.
    pub const fn shares(to_mac: bool, from_mac: bool) -> Self {
        Self {
            to_mac,
            from_mac,
            pictures: false,
        }
    }

    /// Whether the text of both goes the same ways.
    pub fn same_ways(&self, other: &Self) -> bool {
        (self.to_mac, self.from_mac) == (other.to_mac, other.from_mac)
    }

    /// What the switch for pictures is called.
    pub const PICTURES: &str = "Share pictures";

    /// Whether pictures can be shared, with text going these ways, and what to
    /// say of it.
    pub fn pictures_row(&self) -> (bool, &'static str) {
        let linux = cfg!(not(windows));
        match (self.to_mac, self.from_mac) {
            (false, false) => (false, "Turn on Clipboard sharing first"),
            (false, true) if linux => (
                false,
                "On Linux, pictures only go to the Mac, so share that way first",
            ),
            _ if linux => (
                true,
                "Copied pictures go to the Mac. On Linux none come back yet",
            ),
            _ => (
                true,
                "Screenshots and other copied pictures are shared like text",
            ),
        }
    }

    pub fn label(&self) -> &'static str {
        match (self.to_mac, self.from_mac) {
            (true, true) => "Both ways",
            (true, false) => "To the Mac",
            (false, true) => "From the Mac",
            (false, false) => "Not shared",
        }
    }

    /// What it does, if its name does not say it.
    pub fn tip(&self) -> &'static str {
        match (self.to_mac, self.from_mac) {
            // GPUI does not tell on Linux which copies are secret, so they are not left out
            // there, and this says so where the user chooses it.
            #[cfg(not(windows))]
            (true, _) => {
                "The Mac also gets passwords that you copy, such as from a password manager"
            }
            #[cfg(windows)]
            (true, false) => "Text copied here is pasted there",
            (false, true) => "Text copied there is pasted here",
            _ => "",
        }
    }
}
