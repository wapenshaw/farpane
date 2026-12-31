//! The bar at the top of the Mac's picture: its name, its screens, what is needed most
//! often, and the way to everything else.

use farpane_session::Monitor;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, SharedString, Window, div, prelude::*, px,
};
use gpui_base::ElementExt as _;

use super::files::Cuts;
use super::lifecycle::Phase;
use super::on_top;
use super::{BAR_HEIGHT, BAR_TOP, Desktop};
use crate::icons;
use crate::macs::{self, Mac};
use crate::monitor_names;
use crate::motion::{self, on, spring, under};
use crate::parts::{
    Press, TALL, button, floating, icon, icon_button, press, size_text, sweep, text_width, toggled,
    tool, wallpaper,
};
use crate::speaker;
use crate::theme::Palette;

/// Between two tools, and between everything else.
const NEAR: f32 = 2.0;
const GAP: f32 = 6.0;
/// The room beside the tools.
const APART: f32 = 8.0;
/// How far the bar is from the window's sides, with its own edge and padding.
const AROUND: f32 = 38.0;
/// With their words.
const SETTINGS: f32 = 122.0;
const DISCONNECT: f32 = 124.0;

/// What finds room on the bar. The rest is in the panel that it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Room {
    pub screens: bool,
    /// Settings and Disconnect have words.
    words: bool,
    /// Every tool, and not only the sound, full screen and minimize.
    pub tools: bool,
}

/// How many tools there are.
const TOOLS: f32 = if on_top::THERE { 7.0 } else { 6.0 };

/// How much room the tools take, with that beside them.
fn tools(count: f32) -> f32 {
    count * (TALL + NEAR) - NEAR + APART * 2.0
}

/// What the bar takes at the least, without the name, which gets the rest.
fn least() -> f32 {
    AROUND + GAP * 3.0 + tools(3.0) + TALL * 2.0
}

fn room(window: f32, name: f32, screens: f32) -> Room {
    let left = window - AROUND - name - GAP * 3.0;
    let words = tools(TOOLS) + SETTINGS + DISCONNECT;
    Room {
        screens: left >= words + screens + GAP,
        words: left >= words,
        tools: left >= tools(TOOLS) + TALL * 2.0,
    }
}

/// A screen of the Mac, small.
pub(super) struct Small {
    /// Nothing for the virtual one.
    monitor: Option<Monitor>,
    name: SharedString,
    size: SharedString,
    art: usize,
    width: f32,
    chosen: bool,
}

/// How wide these are, side by side.
fn wide(screens: &[Small]) -> f32 {
    screens.iter().map(|screen| screen.width + GAP).sum::<f32>() - GAP
}

impl Desktop {
    /// Bring the keyboard to the bar. Escape brings it back to the Mac.
    pub(super) fn enter_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.let_go();
        self.folded = false;
        self.bar.open = true;
        self.bar.soon = None;
        self.focus.focus(window, cx);
        window.focus_next(cx);
        cx.notify();
    }

    /// Do this, and give the keyboard back to the Mac if the mouse was used.
    pub(super) fn pressed(
        cx: &mut Context<Self>,
        does: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, event: &ClickEvent, window, cx| {
            if !event.is_keyboard() {
                this.focus.focus(window, cx);
            }
            does(this, window, cx);
            cx.notify();
        })
    }

    pub(super) fn is_changing(&self) -> bool {
        matches!(self.life.phase(), Phase::Changing(_))
    }

    /// The monitor that is shown, if there is no virtual screen.
    fn shown(&self) -> Option<&Monitor> {
        let known = self.known.as_ref()?;
        let chosen = known.iter().find(|m| Some(m.id) == self.mac.monitor);
        chosen
            .or_else(|| known.iter().find(|monitor| monitor.main))
            .filter(|_| self.mac.new_screen().is_none())
    }

    /// The screens the Mac told about, to go from one to the other. One alone leaves
    /// nothing to choose.
    pub(super) fn screens(&self) -> Vec<Small> {
        let known = self.known.as_deref().unwrap_or_default();
        let names = monitor_names::names(known, &self.mac.monitor_names);
        let shown = self.shown().map(|monitor| monitor.id);
        let width = |(width, height): (u16, u16)| {
            let across = 36.0 * f32::from(width) / f32::from(height.max(1));
            across.clamp(24.0, 86.0).round() + 8.0
        };
        let mut screens = Vec::new();
        for (index, (monitor, name)) in known.iter().zip(names).enumerate() {
            screens.push(Small {
                monitor: Some(*monitor),
                name: name.into(),
                size: size_text(monitor.points),
                art: macs::beside_main(known, index),
                width: width(monitor.points),
                chosen: shown == Some(monitor.id),
            });
        }
        if self.had_virtual {
            screens.push(Small {
                monitor: None,
                name: "Virtual screen".into(),
                size: size_text(self.mac.screen_points()),
                art: 2,
                width: width(self.mac.screen_points()),
                chosen: self.mac.new_screen().is_some(),
            });
        }
        if screens.len() == 1 {
            screens.clear();
        }
        screens
    }

    /// The bar, of which this much shows.
    pub(super) fn bar(
        &mut self,
        shown: f32,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = f32::from(self.room(window).size.width);
        let screens = self.screens();
        let named = text_width(&self.name, 15.0, FontWeight::SEMIBOLD, window, cx) + 28.0;
        let name = named.min(260.0);
        let has = room(view, name, wide(&screens));
        let name = name.min((view - least()).max(TALL));
        self.bar.room = Some(has);

        let says = match self.folded {
            true => "Show the bar",
            false => "Fold the bar",
        };
        let title = press("bar-name", self.name.clone(), palette)
            .aria_expanded(!self.folded)
            .hint(says, "")
            .h(px(TALL))
            .w(px(name.ceil()))
            .px(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().min_w_0().truncate().child(self.name.clone()))
            .on_click(Self::pressed(cx, |this, _, _| {
                this.folded = !this.folded;
                this.panel.close();
            }));

        let fold = spring("fold".into(), on(self.folded), motion::OPEN, window, cx);
        let row = (fold < 1.0).then(|| {
            let row = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(GAP))
                .pl(px(GAP))
                .children(
                    (has.screens && !screens.is_empty())
                        .then(|| self.switcher(screens, "bar", palette, window, cx)),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(NEAR))
                        .mx(px(APART))
                        .children(self.tools(has.tools, true, palette, window, cx)),
                )
                .child(self.settings_button(has.words, palette, cx))
                .child(self.leave_button(has.words, palette, cx));
            let long = std::rc::Rc::clone(&self.bar.long);
            let is = long.get();
            // As it is folded, it is cut off at its end.
            div()
                .flex()
                .flex_none()
                .h(px(TALL))
                .when(fold > 0.0, |clip| {
                    clip.overflow_hidden()
                        .w(px(is * (1.0 - fold)))
                        .opacity(1.0 - motion::ramp(fold, 0.1, 0.8))
                })
                .child(row.on_prepaint(move |bounds, _, _| long.set(bounds.size.width.into())))
        });
        let up = f32::from(BAR_TOP + BAR_HEIGHT) + 50.0;
        let across = std::rc::Rc::clone(&self.bar.across);
        let is_open = self.panel.is_open();
        div()
            .absolute()
            .left_0()
            .top(BAR_TOP - px(up * (1.0 - shown)))
            .w_full()
            .flex()
            .justify_center()
            .child(
                floating(palette)
                    .id("bar")
                    .role(gpui::Role::Toolbar)
                    .flex()
                    .flex_none()
                    .items_center()
                    .p(px(6.0))
                    .child(title)
                    .children(row)
                    .on_prepaint(move |bounds, window, _| {
                        // The panel is beneath it, and goes along.
                        if across.replace(Some(bounds)) != Some(bounds) && is_open {
                            window.request_animation_frame();
                        }
                    })
                    // What is pressed here does its work at once, and a menu closes.
                    .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                        this.close_menu(window, cx);
                    }))
                    .on_hover(cx.listener(|this, over: &bool, _, _| this.bar.over = *over)),
            )
    }

    fn settings_button(&self, words: bool, palette: &Palette, cx: &mut Context<Self>) -> Press {
        let is_open = self.panel.is_open();
        let (id, name, path) = ("settings", "Settings", icons::OPTIONS);
        let button = match words {
            true => tool(id, name, path, palette).child(name),
            false => icon_button(id, name, path, palette).hint(name, ""),
        };
        button
            .track_focus(&self.panel.button)
            .aria_expanded(is_open)
            .chosen(is_open)
            .on_click(Self::pressed(cx, |this, _, cx| this.turn_panel(cx)))
    }

    fn leave_button(&self, words: bool, palette: &Palette, cx: &mut Context<Self>) -> Press {
        let leave = cx.listener(|this, _: &ClickEvent, window, cx| this.disconnect(window, cx));
        let fill = |button: Press| button.filled(palette.ink, palette.bg);
        match words {
            true => fill(button("disconnect", "Disconnect", palette))
                .px(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(leave),
            false => fill(icon_button(
                "disconnect",
                "Disconnect",
                icons::CLOSE,
                palette,
            ))
            .hint("Disconnect", "")
            .on_click(leave),
        }
    }

    /// The tools that are on the bar, or those that did not find room there. Together
    /// they are all.
    pub(super) fn tools(
        &self,
        all: bool,
        on_bar: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let tool = |id: &'static str, path, hint: SharedString, keys: &'static str| {
            icon_button(id, hint.clone(), path, palette).hint(hint, keys)
        };
        let mut tools = Vec::new();
        if on_bar && speaker::there(cx) {
            // On, and yet nothing plays.
            let missing = self.sound.missing().filter(|_| self.mac.sound);
            let (path, says) = match (self.mac.sound, missing) {
                (true, None) => (icons::SOUND, "Mute".into()),
                (true, Some(why)) => (
                    icons::SOUND,
                    format!("{why} To try again, turn the sound off and on.").into(),
                ),
                (false, _) => (icons::SOUND_OFF, SharedString::from("Unmute")),
            };
            tools.push(
                tool("sound", path, says, "")
                    .role(gpui::Role::Switch)
                    .aria_toggled(toggled(self.mac.sound))
                    .when(missing.is_some(), |tool| tool.ink(palette.warning))
                    .on_click(Self::pressed(cx, |this, _, cx| this.toggle_sound(cx)))
                    .into_any_element(),
            );
        }
        if all {
            // This session never asked for control, or the Mac did not give it.
            let refused = !self.life.control() && !self.mac.view_only;
            let says = match (refused, self.mac.view_only && self.mac.lock_after) {
                (true, _) => "This Mac lets you only watch",
                (_, true) => "View only. The Mac will not be locked when you disconnect",
                _ => "View only",
            };
            let watching = self.mac.view_only || refused;
            tools.push(
                tool("view-only", icons::VIEW_ONLY, says.into(), "")
                    .switches(watching)
                    .possible(!refused)
                    .on_click(Self::pressed(cx, |this, window, cx| {
                        this.toggle_view_only(window, cx);
                    }))
                    .into_any_element(),
            );
            tools.push(
                tool("screenshot", icons::SCREENSHOT, "Screenshot".into(), "")
                    .on_click(Self::pressed(cx, |this, _, cx| this.save_shot(cx)))
                    .into_any_element(),
            );
            let counts = self.overlay.is_some();
            tools.push(
                tool(
                    "statistics",
                    icons::STATISTICS,
                    "Statistics".into(),
                    "Ctrl+Alt+I",
                )
                .switches(counts)
                .on_click(Self::pressed(cx, |this, _, cx| this.toggle_overlay(cx)))
                .into_any_element(),
            );
            if on_top::THERE {
                tools.push(
                    tool("on-top", icons::ON_TOP, "Always on top".into(), "")
                        .switches(self.mac.on_top)
                        .on_click(Self::pressed(cx, |this, window, cx| {
                            this.toggle_on_top(window, cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        if on_bar {
            let full = window.is_fullscreen();
            let (path, says) = match full {
                true => (icons::LEAVE_FULL_SCREEN, "Leave full screen"),
                false => (icons::FULL_SCREEN, "Full screen"),
            };
            tools.push(
                tool("full-screen", path, says.into(), "Ctrl+Alt+Enter")
                    .on_click(Self::pressed(cx, |this, window, cx| {
                        this.toggle_full_screen(window, cx);
                    }))
                    .into_any_element(),
            );
            // In full screen no title bar has it.
            tools.push(
                tool("minimize", icons::MINIMIZE, "Minimize".into(), "")
                    .on_click(|_, window, _| window.minimize_window())
                    .into_any_element(),
            );
        }
        tools
    }

    pub(super) fn toggle_view_only(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (self.mac.view_only, self.life.control()) {
            (false, false) => {}
            (true, false) => self.change("control", |mac| mac.view_only = false, window, cx),
            (watching, true) => {
                self.pressed = 0;
                self.release_system_keys();
                self.stop_typing();
                self.mac.view_only = !watching;
                self.session.set_view_only(self.mac.view_only);
                self.clipboard_start_over(cx);
                self.share_system_facts(window);
            }
        }
    }

    /// The Mac's screens, small, with a frame that slides to the chosen one. While
    /// that is on its way, a light goes over it, and the last one stays in the window.
    pub(super) fn switcher(
        &self,
        screens: Vec<Small>,
        id: &'static str,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let changing = self.is_changing();
        let mut from = 0.0;
        let mut frame = None;
        let mut tiles = Vec::new();
        for (index, screen) in screens.into_iter().enumerate() {
            let Small {
                monitor,
                name,
                size,
                art,
                width,
                chosen,
            } = screen;
            if chosen {
                frame = Some((from, width));
            }
            from += width + GAP;
            let lit = spring((id, index).into(), on(chosen), motion::FADE, window, cx);
            let inside = match monitor {
                Some(_) => div().size_full().child(wallpaper(art, 5.0)),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .border_1()
                    .border_dashed()
                    .border_color(palette.dim)
                    .bg(palette.accent_soft.opacity(lit))
                    .child(icon(icons::PLUS, 14.0, palette.ink)),
            };
            let to = name.clone();
            tiles.push(
                press(("screen", index), format!("Show {name}"), palette)
                    .aria_toggled(toggled(chosen))
                    .possible(!changing || chosen)
                    .hint(name, size)
                    .w(px(width))
                    .h(px(TALL))
                    .rounded(px(9.0))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .m(px(2.0))
                            .rounded(px(5.0))
                            .overflow_hidden()
                            .child(inside.opacity(0.55 + 0.45 * lit))
                            .children((changing && chosen).then(|| sweep(palette, cx))),
                    )
                    .on_click(Self::pressed(cx, move |this, window, cx| {
                        if !chosen {
                            this.show_screen(monitor, &to, window, cx);
                        }
                    })),
            );
        }
        let frame = frame.map(|(x, width)| {
            let pace = motion::SLIDE.in_pixels();
            let x = spring(under(&id.into(), "x"), x, pace, window, cx);
            let width = spring(under(&id.into(), "width"), width, pace, window, cx);
            div()
                .absolute()
                .top_0()
                .left(px(x))
                .w(px(width))
                .h(px(TALL))
                .rounded(px(9.0))
                .border_2()
                .border_color(palette.accent)
        });
        let look = (self.known.is_none() && self.had_virtual).then(|| {
            let says = "Look for screens";
            icon_button("look", says, icons::LOOK_FOR_SCREENS, palette)
                .hint(says, "")
                .on_click(Self::pressed(cx, |this, _, cx| this.look_for_screens(cx)))
        });
        div()
            .id(id)
            .relative()
            .flex()
            .flex_none()
            .gap(px(GAP))
            .children(tiles)
            .children(frame)
            .children(look)
    }

    pub(super) fn show_screen(
        &mut self,
        monitor: Option<Monitor>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asked = Cuts::Screen(monitor, name.to_owned().into());
        if self.asks_first(asked, window, cx) {
            return;
        }
        let Some(monitor) = monitor else {
            return self.change("the virtual screen", Mac::use_virtual_screen, window, cx);
        };
        let at = |chosen: &dyn Fn(&Small) -> bool| self.screens().iter().position(chosen);
        let from = at(&|screen| screen.chosen);
        let to = at(&|screen| screen.monitor.is_some_and(|shown| shown.id == monitor.id));
        let mut gave_way = false;
        let show = |mac: &mut Mac| gave_way = mac.show_monitor(&monitor);
        self.change(name, show, window, cx);
        // The picture comes from where the screen is on the bar.
        if self.is_changing() {
            let side = |(from, to)| if to > from { 1.0 } else { -1.0 };
            self.side = from.zip(to).map(side);
        }
        if gave_way {
            self.silent = Some("Smooth shows only the main monitor, so this is Standard.".into());
        }
    }

    /// The Mac's own monitors are off now, so this is what it told about them
    /// just before the virtual screen.
    fn look_for_screens(&mut self, cx: &mut Context<Self>) {
        match self.before.clone() {
            Some(before) => self.saw(before, cx),
            None => {
                let why = "The Mac did not say which screens it has, as someone else is using it.";
                self.silent = Some(why.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::remember::SMALLEST;
    use super::*;

    #[test]
    fn a_narrow_window_first_puts_the_screens_away_then_words_then_tools() {
        let at = |window| {
            let Room {
                screens,
                words,
                tools,
            } = room(window, 74.0, 150.0);
            [screens, words, tools]
        };
        assert_eq!(at(1240.0), [true, true, true]);
        assert_eq!(at(760.0), [false, true, true]);
        assert_eq!(at(560.0), [false, false, true]);
        assert_eq!(at(400.0), [false, false, false]);
        // Whatever goes stays away as the window gets narrower still.
        for window in SMALLEST.0 as u32..1400 {
            let now = room(window as f32, 74.0, 150.0);
            assert!(!now.screens || now.words, "{window}");
            assert!(!now.words || now.tools, "{window}");
        }
    }

    #[test]
    fn the_least_bar_fits_the_smallest_window() {
        assert!(least() + TALL <= SMALLEST.0, "{}", least());
    }
}
