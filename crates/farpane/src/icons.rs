//! The icons and letters that go into the program.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};
use gpui_kit_assets::Assets;

/// Drawn for Farpane, in one colour, which is that of the text.
const DRAWN: [(&str, &[u8]); 25] = [
    (CHECK, include_bytes!("../icons/check.svg")),
    (CHEVRON, include_bytes!("../icons/chevron.svg")),
    (CLOSE, include_bytes!("../icons/close.svg")),
    (COPY, include_bytes!("../icons/copy.svg")),
    (DELETE, include_bytes!("../icons/delete.svg")),
    (FARPANE, include_bytes!("../icons/farpane.svg")),
    (FIND, include_bytes!("../icons/find.svg")),
    (FULL_SCREEN, include_bytes!("../icons/full-screen.svg")),
    (HIDDEN, include_bytes!("../icons/hidden.svg")),
    (
        LEAVE_FULL_SCREEN,
        include_bytes!("../icons/leave-full-screen.svg"),
    ),
    (
        LOOK_FOR_SCREENS,
        include_bytes!("../icons/look-for-screens.svg"),
    ),
    (MINIMIZE, include_bytes!("../icons/minimize.svg")),
    (NETWORK, include_bytes!("../icons/network.svg")),
    (ON_TOP, include_bytes!("../icons/on-top.svg")),
    (OPTIONS, include_bytes!("../icons/options.svg")),
    (PLUS, include_bytes!("../icons/plus.svg")),
    (PROBLEM, include_bytes!("../icons/problem.svg")),
    (SCREENSHOT, include_bytes!("../icons/screenshot.svg")),
    (SETTINGS, include_bytes!("../icons/settings.svg")),
    (SHARE, include_bytes!("../icons/share.svg")),
    (SOUND, include_bytes!("../icons/sound.svg")),
    (SOUND_OFF, include_bytes!("../icons/sound-off.svg")),
    (STATISTICS, include_bytes!("../icons/statistics.svg")),
    (VIEW_ONLY, include_bytes!("../icons/view-only.svg")),
    (WARNING, include_bytes!("../icons/warning.svg")),
];

pub const CHECK: &str = "farpane/check.svg";
pub const CHEVRON: &str = "farpane/chevron.svg";
pub const CLOSE: &str = "farpane/close.svg";
pub const COPY: &str = "farpane/copy.svg";
pub const DELETE: &str = "farpane/delete.svg";
pub const FARPANE: &str = "farpane/farpane.svg";
pub const FIND: &str = "farpane/find.svg";
pub const FULL_SCREEN: &str = "farpane/full-screen.svg";
pub const HIDDEN: &str = "farpane/hidden.svg";
pub const LEAVE_FULL_SCREEN: &str = "farpane/leave-full-screen.svg";
pub const LOOK_FOR_SCREENS: &str = "farpane/look-for-screens.svg";
pub const MINIMIZE: &str = "farpane/minimize.svg";
pub const NETWORK: &str = "farpane/network.svg";
pub const ON_TOP: &str = "farpane/on-top.svg";
pub const OPTIONS: &str = "farpane/options.svg";
pub const PLUS: &str = "farpane/plus.svg";
pub const PROBLEM: &str = "farpane/problem.svg";
pub const SCREENSHOT: &str = "farpane/screenshot.svg";
pub const SETTINGS: &str = "farpane/settings.svg";
pub const SHARE: &str = "farpane/share.svg";
pub const SOUND: &str = "farpane/sound.svg";
pub const SOUND_OFF: &str = "farpane/sound-off.svg";
pub const STATISTICS: &str = "farpane/statistics.svg";
pub const VIEW_ONLY: &str = "farpane/view-only.svg";
pub const WARNING: &str = "farpane/warning.svg";

/// The landscape that stands for what is on a screen, as nobody has seen that
/// yet. Each path shows another part of it, so that screens differ.
pub const WALLPAPERS: [&str; 3] = [
    "farpane/wallpaper-middle.svg",
    "farpane/wallpaper-left.svg",
    "farpane/wallpaper-right.svg",
];

fn wallpaper(path: &str) -> Option<String> {
    let index = WALLPAPERS.iter().position(|name| *name == path)?;
    let part = [
        r#"viewBox="0 0 1600 900""#,
        r#"viewBox="0 150 1200 675""#,
        r#"viewBox="500 100 1100 619""#,
    ][index];
    let whole = include_str!("../icons/wallpaper.svg");
    Some(whole.replacen(r#"viewBox="0 0 1600 900""#, part, 1))
}

/// Geist in the three weights the design uses.
pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../fonts/Geist-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../fonts/Geist-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../fonts/Geist-SemiBold.ttf")),
    ]
}

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, drawn)) = DRAWN.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(drawn)));
        }
        if let Some(part) = wallpaper(path) {
            return Ok(Some(Cow::Owned(part.into_bytes())));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut all = Assets.list(path)?;
        let drawn = DRAWN.iter().map(|(name, _)| *name);
        all.extend(drawn.filter(|name| name.starts_with(path)).map(Into::into));
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_wallpaper_shows_another_part() {
        let parts = WALLPAPERS.map(|path| Icons.load(path).unwrap().unwrap());
        assert!(parts[0] != parts[1] && parts[1] != parts[2] && parts[0] != parts[2]);
    }
}
