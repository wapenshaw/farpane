//! Farpane's colours, light and dark, and its letters.

use std::sync::OnceLock;
use std::time::Instant;

use gpui::{App, Global, Hsla, Pixels, Rgba, SpringState, Window, WindowAppearance, px, rgba};
use gpui_component::{Theme, ThemeMode};

use crate::macs::Look;
use crate::motion;

/// What can be pressed.
pub const BUTTON_RADIUS: Pixels = px(8.0);
/// A screen, and one that is chosen.
pub const TILE_RADIUS: Pixels = px(10.0);
pub const MAIN_RADIUS: Pixels = px(12.0);
/// What opens over the window.
pub const PANEL_RADIUS: Pixels = px(14.0);
pub const BAR_RADIUS: Pixels = px(16.0);

/// How far the look is from light (0) to dark (1), and on its way to which. All
/// windows share it, so that they change together.
#[derive(Clone, Copy)]
struct Shade {
    look: Look,
    dark: SpringState,
    /// When it was last moved on, while it is on its way.
    since: Option<Instant>,
}

impl Global for Shade {}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub panel: Hsla,
    pub line: Hsla,
    pub ink: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,
    pub shadow: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
}

impl Palette {
    pub fn of(cx: &App) -> Self {
        Self::at(cx.global::<Shade>().dark.position.clamp(0.0, 1.0))
    }

    /// The colours of Horizon, from light (0) to dark (1).
    fn at(dark: f32) -> Self {
        let pick = |on_dark: u32, on_light: u32| mix(rgba(on_light), rgba(on_dark), dark);
        Self {
            bg: pick(0x12172cff, 0xf1f2f8ff),
            panel: pick(0x1c2340ff, 0xffffffff),
            line: pick(0x353e66ff, 0xd0d4e5ff),
            ink: pick(0xf4f3f8ff, 0x161b33ff),
            dim: pick(0xa8aeccff, 0x565d7cff),
            accent: pick(0xffb48aff, 0x2f3f93ff),
            accent_soft: pick(0x403148ff, 0xdee2f5ff),
            on_accent: pick(0x2a1522ff, 0xffffffff),
            shadow: pick(0x0306148c, 0x161b3333),
            success: pick(0x6ccb8fff, 0x1b7f37ff),
            warning: pick(0xf5d547ff, 0x8f5a00ff),
            danger: pick(0xff7f8cff, 0xc2261bff),
        }
    }
}

/// The colour that is this part of the way from one to the other.
pub fn mix(from: impl Into<Rgba>, to: impl Into<Rgba>, part: f32) -> Hsla {
    let (from, to) = (from.into(), to.into());
    let mix = |from: f32, to: f32| from + (to - from) * part;
    Hsla::from(Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: mix(from.a, to.a),
    })
}

fn is_dark(look: Look, window: &Window) -> bool {
    match look {
        Look::System => matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
        look => look == Look::Dark,
    }
}

/// The look from the start, without a way there.
pub fn start(look: Look, window: &Window, cx: &mut App) {
    let dark = SpringState {
        position: motion::on(is_dark(look, window)),
        velocity: 0.0,
    };
    cx.set_global(Shade {
        look,
        dark,
        since: None,
    });
    apply(cx);
}

/// Have all windows fade to this look.
pub fn choose(look: Look, cx: &mut App) {
    cx.global_mut::<Shade>().look = look;
    cx.refresh_windows();
}

/// What makes a window darker behind something that has to be answered.
pub fn scrim(strength: f32) -> gpui::Rgba {
    gpui::rgba(0x080a18ff).alpha(strength)
}

/// One step on the way to the look that was chosen, which can also be that of
/// Windows. Every window calls this first when it is drawn.
pub fn follow(window: &mut Window, cx: &mut App) {
    let mut shade = *cx.global::<Shade>();
    let goal = motion::on(is_dark(shade.look, window));
    if shade.dark.position == goal && shade.since.is_none() {
        return;
    }
    let now = cx.background_executor().now();
    let passed = shade.since.map_or(0.0, |since| {
        now.saturating_duration_since(since).as_secs_f32()
    });
    let config = motion::LOOK;
    shade.dark = config.step(shade.dark, goal, passed);
    shade.since = Some(now);
    let near = (shade.dark.position - goal).abs() < 0.002 && shade.dark.velocity.abs() < 0.02;
    if cx.reduce_motion() || near {
        (shade.dark.position, shade.dark.velocity) = (goal, 0.0);
        shade.since = None;
    } else {
        window.request_animation_frame();
    }
    cx.set_global(shade);
    // The library redraws all windows for its colours, which none can do while it
    // is being drawn.
    cx.defer(apply);
}

/// Gives the component library the colours there are now.
fn apply(cx: &mut App) {
    static HAS_GEIST: OnceLock<bool> = OnceLock::new();
    let mode = match cx.global::<Shade>().dark.position > 0.5 {
        true => ThemeMode::Dark,
        false => ThemeMode::Light,
    };
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
    }
    let palette = Palette::of(cx);
    let has_geist = *HAS_GEIST.get_or_init(|| {
        let names = cx.text_system().all_font_names();
        names.iter().any(|name| name == "Geist")
    });
    Theme::update(cx, |theme| {
        theme.font_family = if has_geist { "Geist" } else { "Segoe UI" }.into();
        theme.font_size = px(15.0);
        theme.radius = BUTTON_RADIUS;
        theme.radius_lg = PANEL_RADIUS;
        theme.shadow = false;
        let colors = &mut theme.colors;
        colors.background = palette.bg;
        colors.foreground = palette.ink;
        colors.muted_foreground = palette.dim;
        colors.border = palette.line;
        colors.input = palette.line;
        colors.popover = palette.panel;
        colors.popover_foreground = palette.ink;
        colors.ring = palette.accent;
        colors.caret = palette.accent;
        colors.selection = palette.accent.opacity(0.35);
        colors.primary = palette.accent;
        colors.primary_foreground = palette.on_accent;
        colors.secondary = palette.panel;
        colors.secondary_hover = palette.line;
        colors.secondary_active = palette.line;
        colors.secondary_foreground = palette.ink;
        colors.accent = palette.accent_soft;
        colors.accent_foreground = palette.ink;
        colors.danger = palette.danger;
        colors.danger_foreground = palette.on_accent;
        colors.success = palette.success;
        theme.tokens = theme.colors.into();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How well one colour is read on another, as WCAG has it.
    fn contrast(one: Hsla, other: Hsla) -> f32 {
        let light = |color: Hsla| {
            let color = Rgba::from(color);
            let part = |part: f32| match part <= 0.04045 {
                true => part / 12.92,
                false => ((part + 0.055) / 1.055).powf(2.4),
            };
            0.2126 * part(color.r) + 0.7152 * part(color.g) + 0.0722 * part(color.b)
        };
        let (one, other) = (light(one) + 0.05, light(other) + 0.05);
        one.max(other) / one.min(other)
    }

    #[test]
    fn all_text_can_be_read_in_both_looks() {
        for dark in [0.0, 1.0] {
            let palette = Palette::at(dark);
            for behind in [palette.bg, palette.panel, palette.accent_soft] {
                assert!(contrast(palette.ink, behind) > 7.0);
                assert!(contrast(palette.dim, behind) > 4.5, "{dark}");
            }
            for ink in [palette.danger, palette.warning, palette.accent] {
                assert!(contrast(ink, palette.bg) > 4.5, "{dark}");
                assert!(contrast(ink, palette.panel) > 4.5, "{dark}");
            }
            assert!(contrast(palette.on_accent, palette.accent) > 4.5);
        }
    }
}
