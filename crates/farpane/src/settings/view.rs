//! How the picture is shown on this PC.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct View {
    pub zoom: Zoom,
    /// Ctrl with the mouse wheel zooms, instead of going to the Mac. Off, as the
    /// Mac's own apps use it too.
    pub ctrl_wheel: bool,
}

impl View {
    /// What the switch for `ctrl_wheel` is called.
    pub const CTRL_WHEEL: &str = "Zoom with Ctrl and wheel";
}

/// How the picture fills the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Zoom {
    /// The whole desktop, as large as the window allows.
    #[default]
    Fit,
    /// The desktop's width fills the window.
    Width,
    /// The desktop's height fills the window.
    Height,
    /// This many percent of the Mac's own pixels, from 50 to 200.
    Percent(u16),
}

impl Zoom {
    /// The least and largest percentage.
    pub const LEAST: u16 = 50;
    pub const MOST: u16 = 200;

    /// A percentage as it may be used, whatever the file says.
    pub fn percent(percent: u16) -> Self {
        Self::Percent(percent.clamp(Self::LEAST, Self::MOST))
    }
}
