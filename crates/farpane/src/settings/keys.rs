//! How this PC's keyboard and mouse act on the Mac.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Keys {
    pub preset: Preset,
    pub wheel: Scrolling,
    pub touchpad: Scrolling,
    pub system: SystemKeys,
}

/// Which of the system's own keys, such as Windows' or the desktop's, the Mac gets while
/// the window has them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemKeys {
    /// None. This PC keeps them all.
    Local,
    /// Only in full screen, which is the default.
    #[default]
    FullScreen,
    /// Whenever the window is in front.
    Focused,
}

impl SystemKeys {
    /// Whether they go to the Mac, while its picture has the keyboard.
    pub fn takes(self, full_screen: bool) -> bool {
        match self {
            Self::Local => false,
            Self::FullScreen => full_screen,
            Self::Focused => true,
        }
    }
}

/// Which of this PC's keys become which of the Mac's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Preset {
    /// Ctrl+C is Command+C, so the usual editing keys work as on Windows.
    #[default]
    Windows,
    /// Ctrl is Control, Alt is Option and the Windows key is Command.
    Mac,
}

impl Preset {
    /// What the switch for `Mac` is called.
    pub const NAME: &str = "Mac-like keys";

    /// The other one of the two.
    pub fn other(self) -> Self {
        match self {
            Self::Windows => Self::Mac,
            Self::Mac => Self::Windows,
        }
    }

    /// Whether Ctrl with a letter becomes Command.
    pub fn ctrl_edits(self) -> bool {
        self == Self::Windows
    }
}

/// How one kind of scrolling, a mouse wheel or a touchpad, reaches the Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Saved", into = "Saved")]
pub struct Scrolling {
    /// How far it goes for the same movement, in percent.
    pub speed: u16,
    /// The other way round.
    pub reverse: bool,
}

impl Default for Scrolling {
    fn default() -> Self {
        Self {
            speed: Self::NORMAL,
            reverse: false,
        }
    }
}

impl Scrolling {
    pub const NORMAL: u16 = 100;
    pub const TWICE: u16 = 200;
    /// The speeds to choose from, the slowest first.
    pub const SPEEDS: [u16; 6] = [25, 50, Self::NORMAL, 150, Self::TWICE, 300];

    /// The scroll that reaches the Mac for one that the PC made.
    pub fn apply(self, by: f32) -> f32 {
        let by = by * f32::from(self.speed) / f32::from(Self::NORMAL);
        match self.reverse {
            true => -by,
            false => by,
        }
    }
}

/// `Scrolling` as the file has it. A Farpane that only knows `faster` reads that, and
/// keeps it when it saves, so twice as fast and more is written there too.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    faster: bool,
    reverse: bool,
    /// Only where `faster` does not say it all.
    #[serde(skip_serializing_if = "Option::is_none")]
    speed: Option<u16>,
}

impl From<Saved> for Scrolling {
    fn from(saved: Saved) -> Self {
        let usual = match saved.faster {
            true => Self::TWICE,
            false => Self::NORMAL,
        };
        let [slowest, .., fastest] = Self::SPEEDS;
        Self {
            speed: saved.speed.unwrap_or(usual).clamp(slowest, fastest),
            reverse: saved.reverse,
        }
    }
}

impl From<Scrolling> for Saved {
    fn from(Scrolling { speed, reverse }: Scrolling) -> Self {
        Self {
            faster: speed >= Scrolling::TWICE,
            reverse,
            speed: (speed != Scrolling::NORMAL && speed != Scrolling::TWICE).then_some(speed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systems_keys_go_to_the_mac_as_the_setting_says() {
        assert_eq!(
            [
                SystemKeys::Local,
                SystemKeys::FullScreen,
                SystemKeys::Focused
            ]
            .map(|setting| (setting.takes(false), setting.takes(true))),
            [(false, false), (false, true), (true, true)]
        );
    }

    #[test]
    fn scrolling_is_as_it_was_unless_changed() {
        assert_eq!(Scrolling::default().apply(1.5), 1.5);
        assert_eq!(Scrolling::default().apply(-3.0), -3.0);
    }

    #[test]
    fn speed_and_reverse_change_each_scroll() {
        let at = |speed, reverse| Scrolling { speed, reverse };
        assert_eq!(at(25, false).apply(2.0), 0.5);
        assert_eq!(at(300, false).apply(1.5), 4.5);
        assert_eq!(at(100, true).apply(1.5), -1.5);
        assert_eq!(at(200, true).apply(-2.0), 4.0);
    }

    /// A Farpane with only the switch for "faster" ignores `speed`, and goes on with that.
    #[test]
    fn a_speed_is_kept_and_twice_and_more_is_faster_for_an_earlier_farpane() {
        for speed in Scrolling::SPEEDS {
            let scrolling = Scrolling {
                speed,
                reverse: true,
            };
            let saved = serde_json::to_value(scrolling).unwrap();
            assert_eq!(saved["faster"], speed >= 200, "{speed}");
            let read: Scrolling = serde_json::from_value(saved).unwrap();
            assert_eq!(read, scrolling);
        }
    }

    #[test]
    fn an_old_file_without_scrolling_keeps_the_defaults() {
        let keys: Keys = serde_json::from_str("{}").unwrap();
        assert_eq!(keys.wheel, Scrolling::default());
        assert_eq!(keys.touchpad, Scrolling::default());
    }
}
