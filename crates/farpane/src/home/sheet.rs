//! All settings of the Mac that is shown, in one sheet under a smaller stage. Nothing
//! in it scrolls. Each setting is a line: its name, and on the right what it is set to.

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, MouseButton, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputState};

use super::Home;
use super::picks::Pick;
use super::stage::{Now, SHEET, SIDE};
use crate::auto::may_be_smooth;
use crate::desktop;
use crate::icons;
use crate::motion::{self, lerp, on, ramp, spring};
use crate::parts::{Press, TALL, button, label, press, row, shield, switch_row};
use crate::settings::clipboard::Clipboard;
use crate::settings::keys::Preset;
use crate::settings::view::View;
use crate::speaker;
use crate::theme::Palette;
use crate::words;
use crate::words::LOGO_KEY;

/// What the field is called where a Mac is added or changed.
pub(super) const ADDRESS: &str = "Computer name or IP address";

/// How wide the names are that stand before a field.
const NAMES: f32 = 80.0;
/// How high a field is within its row.
const WELL: f32 = 38.0;
/// How far below its place a part of the sheet starts.
const RISES: f32 = 22.0;
/// Wider than this, the sheet would have its names far from their values.
const WIDEST: f32 = 1440.0;

/// What is on or off for a Mac.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Setting {
    Sound,
    FullScreen,
    ViewOnly,
    Statistics,
    EveryPixel,
    LockAfter,
    Awake,
    CtrlWheel,
}

impl Setting {
    /// Its ID, its name, and what it does while it is on.
    pub fn says(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Sound => ("sound", "Sound", "Play the Mac's sound on this PC"),
            Self::FullScreen => ("full-screen", "Full screen", "Open over the whole screen"),
            Self::ViewOnly => (
                "view-only",
                "View only",
                "Watch only. Your mouse and keys stay on this PC",
            ),
            Self::Statistics => (
                "statistics",
                "Statistics",
                "Show speed and delay over the picture",
            ),
            Self::EveryPixel => (
                "every-pixel",
                "Every pixel",
                "The Mac sends its full size, even to a smaller window",
            ),
            Self::LockAfter => (
                "lock-after",
                "Lock when disconnecting",
                "Lock the Mac when you disconnect",
            ),
            Self::Awake => ("keep-awake", "Keep this PC awake", words::KEEPS_AWAKE),
            Self::CtrlWheel => (
                "ctrl-wheel",
                View::CTRL_WHEEL,
                "Otherwise the Mac gets them",
            ),
        }
    }

    fn of(self, mac: &mut crate::macs::Mac) -> &mut bool {
        match self {
            Self::Sound => &mut mac.sound,
            Self::FullScreen => &mut mac.full_screen,
            Self::ViewOnly => &mut mac.view_only,
            Self::Statistics => &mut mac.stats,
            Self::EveryPixel => &mut mac.full_size,
            Self::LockAfter => &mut mac.lock_after,
            Self::Awake => &mut mac.awake.keep,
            Self::CtrlWheel => &mut mac.view.ctrl_wheel,
        }
    }
}

/// A setting that cannot be had here, such as the sound where nothing can play it: why
/// stands in place of the switch, as beside it there is no room. What is saved stays as it
/// is.
fn why_not_row(
    id: &'static str,
    name: &'static str,
    why: &'static str,
    palette: &Palette,
) -> Press {
    let said = div().min_w_0().truncate().text_color(palette.dim);
    row(press(id, format!("{name}. {why}"), palette))
        .justify_between()
        .gap(px(12.0))
        .hint(why, "")
        .child(name)
        .child(said.child(why))
        .possible(false)
}

impl Home {
    pub(super) fn is_on(&self, setting: Setting) -> bool {
        *setting.of(&mut self.mac.clone())
    }

    pub(super) fn turn(&mut self, setting: Setting, cx: &mut Context<Self>) {
        self.change(cx, |mac| {
            let is_on = setting.of(mac);
            *is_on = !*is_on;
        });
        if setting == Setting::Sound {
            self.knows_of_sound(cx);
        }
    }

    /// The sheet, if it is open or on its way.
    pub(super) fn sheet(
        &self,
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.all && now.open <= 0.0 {
            return None;
        }
        let palette = &now.palette;
        // The smallest window has no room to spare.
        let room = ramp(now.view.0, 1080.0, 1240.0);
        let (side, gap) = (lerp(32.0, SIDE, room), lerp(28.0, 52.0, room));
        let top = ramp(now.open, 0.3, 0.7);
        // Each has the room that its longest line needs in the smallest window.
        let columns = [
            (1.07, self.sign_in(now, cx)),
            (0.87, self.picture_and_sound(now, window, cx)),
            (1.02, self.connection(now, cx)),
            (1.04, self.keyboard_and_mouse(now, window, cx)),
        ];
        let columns = columns.map(|(share, column)| {
            div()
                .flex_grow(share)
                .flex_shrink(1.0)
                .flex_basis(px(0.0))
                .min_w_0()
                .child(column)
        });
        let sheet = div()
            .id("all-settings")
            .role(gpui::Role::Group)
            .aria_label("All settings of this Mac")
            .absolute()
            .occlude()
            .left_0()
            .right_0()
            .top(px(now.view.1 - SHEET + now.below()))
            .h(px(SHEET))
            .bg(palette.panel)
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(WIDEST))
                    .px(px(side))
                    .pt(px(14.0))
                    .child(rises(top, self.top_row(now, cx)))
                    .child(div().mt(px(16.0)).flex().gap(px(gap)).children(columns)),
            )
            // Nothing in it is for pressing while it leaves.
            .when(!self.all, |sheet| sheet.child(shield()));
        Some(sheet.into_any_element())
    }

    /// The Mac's name, and what can be done with the Mac as a whole.
    fn top_row(&self, now: &Now, cx: &mut Context<Self>) -> Div {
        let palette = &now.palette;
        let name = Input::new(&self.fields.name).aria_label("Name of this Mac");
        let name = Styled::h(name, px(TALL))
            .text_size(px(22.0))
            .line_height(px(30.0))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(palette.bg);
        let wide = lerp(240.0, 280.0, ramp(now.view.0, 1080.0, 1240.0));
        // It has no room to close it there, so the start window says it again.
        let warning = self.running.read(cx).warning();
        let says = self.problem.as_ref().map(|problem| &problem.text);
        let unsaved = self.running.read(cx).save_problem();
        let says = says.or(unsaved.map(|(why, _)| why)).or(self.hint.as_ref());
        let says = warning.or_else(|| says.cloned());
        div()
            .h(px(TALL))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(div().w(px(wide)).flex_none().child(name))
            .child(
                div()
                    .id("sheet-says")
                    .role(gpui::Role::Status)
                    .flex_1()
                    .min_w_0()
                    .px(px(14.0))
                    .text_size(px(14.0))
                    .line_height(px(19.0))
                    .text_color(palette.dim)
                    .children(says),
            )
            .child(self.more_button(palette, cx).mr(px(8.0)))
            .child(
                button("done", "Done", palette)
                    .track_focus(&self.done_button)
                    .strong(palette)
                    .px(px(22.0))
                    .on_click(cx.listener(|this, _, window, cx| this.signed_in(window, cx))),
            )
    }

    fn sign_in(&self, now: &Now, cx: &mut Context<Self>) -> Div {
        let (palette, part) = (&now.palette, column(0, now.open));
        let mut field = |name, told, state| self.field_row(name, told, state, palette, cx);
        let fields = [
            field("Address", ADDRESS, &self.fields.address),
            field("User", "User", &self.fields.user),
            field("Password", "Password", &self.fields.password),
        ];
        rises(part, heading("Sign in"))
            .children(fields)
            .child(self.remember_row("Remember password", palette, cx))
    }

    fn picture_and_sound(&self, now: &Now, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let part = column(1, now.open);
        // Only Smooth has a limit, and only the others can be asked for more than the
        // window shows.
        let smooth = may_be_smooth(&self.mac);
        let limit = self.pick_row(Pick::NetworkLimit, now, cx);
        let pixels = self.row(Setting::EveryPixel, now, cx);
        let one = either("limit-or-pixels", smooth, limit, pixels, window, cx);
        rises(part, heading("Picture and sound"))
            .child(self.pick_row(Pick::Quality, now, cx))
            .child(one)
            .child(match speaker::there(cx) {
                true => self.row(Setting::Sound, now, cx),
                false => {
                    let (id, name, _) = Setting::Sound.says();
                    why_not_row(id, name, speaker::why_not(cx), &now.palette)
                }
            })
            .child(self.row(Setting::Statistics, now, cx))
            .child(self.row(Setting::FullScreen, now, cx))
    }

    fn connection(&self, now: &Now, cx: &mut Context<Self>) -> Div {
        let part = column(2, now.open);
        let cannot = "The Mac cannot be locked with View only on";
        let lock = match self.mac.view_only {
            false => self.row(Setting::LockAfter, now, cx),
            true => {
                let (id, label, _) = Setting::LockAfter.says();
                switch_row(id, label, cannot, false, &now.palette).possible(false)
            }
        };
        rises(part, heading("Connection"))
            .child(self.row(Setting::ViewOnly, now, cx))
            .child(self.pick_row(Pick::Clipboard, now, cx))
            .child(self.pictures_row(now, cx))
            .child(self.row(Setting::Awake, now, cx))
            .child(lock)
    }

    /// Pictures on the clipboard, which go only where text does.
    fn pictures_row(&self, now: &Now, cx: &mut Context<Self>) -> Press {
        let (possible, does) = self.mac.clipboard.pictures_row();
        let is_on = possible && self.mac.clipboard.pictures;
        let row = switch_row("pictures", Clipboard::PICTURES, does, is_on, &now.palette);
        if !possible {
            return row.possible(false);
        }
        row.on_click(cx.listener(|this, _, _, cx| {
            this.change(cx, |mac| mac.clipboard.pictures = !mac.clipboard.pictures);
        }))
    }

    fn keyboard_and_mouse(&self, now: &Now, window: &Window, cx: &mut Context<Self>) -> Div {
        let (palette, part) = (&now.palette, column(3, now.open));
        let mac_like = self.mac.keys.preset == Preset::Mac;
        let does = match mac_like {
            true if cfg!(windows) => {
                "Ctrl is Control, Alt is Option and the Windows key is Command"
            }
            true => "Ctrl is Control, Alt is Option and the Super key is Command",
            false => "Ctrl+C is Command+C, so Ctrl+C does not stop a terminal",
        };
        let mac_like = switch_row("mac-keys", Preset::NAME, does, mac_like, palette).on_click(
            cx.listener(|this, _, _, cx| {
                this.change(cx, |mac| mac.keys.preset = mac.keys.preset.other());
            }),
        );
        // Where the system's own keys cannot go to the Mac, its line says why.
        let system_keys = match desktop::why_not_system_keys(window) {
            None => self.pick_row(Pick::SystemKeys, now, cx).into_any_element(),
            Some(why) => why_not_row("system-keys", LOGO_KEY, why, palette).into_any_element(),
        };
        rises(part, heading("Keyboard and mouse"))
            .child(system_keys)
            .child(self.pick_row(Pick::Wheel, now, cx))
            .child(self.pick_row(Pick::Touchpad, now, cx))
            .child(mac_like)
            .child(self.row(Setting::CtrlWheel, now, cx))
    }

    fn row(&self, setting: Setting, now: &Now, cx: &mut Context<Self>) -> Press {
        let (id, label, does) = setting.says();
        switch_row(id, label, does, self.is_on(setting), &now.palette)
            .on_click(cx.listener(move |this, _, _, cx| this.turn(setting, cx)))
    }

    /// A line to type in, with its name before the field.
    fn field_row(
        &self,
        name: &'static str,
        told: &'static str,
        state: &Entity<InputState>,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        // Its edge is only to be seen while it has the keyboard.
        let input = Input::new(state).aria_label(told);
        let input = Styled::h(input, px(WELL))
            .text_size(px(15.0))
            .bg(palette.bg)
            .border_color(palette.bg);
        let input = match (
            state == &self.fields.address,
            state == &self.fields.password,
        ) {
            (true, _) => input.suffix(
                small("check-saved", "Check connection", icons::NETWORK, palette)
                    .hint("Check connection, without signing in", "")
                    .on_click(cx.listener(|this, _, window, cx| this.open_check(window, cx))),
            ),
            (_, true) => input.suffix(self.eye(palette, cx)),
            _ => input,
        };
        let field = state.clone();
        let name = div()
            .id(name)
            .w(px(NAMES))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .cursor_text()
            .child(name)
            // A press on the name is one on the field.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                field.update(cx, |field, cx| field.focus(window, cx));
                window.prevent_default();
            });
        div()
            .h(px(TALL))
            .flex()
            .items_center()
            .child(name)
            .child(div().flex_1().min_w_0().child(input))
    }

    /// Something to type in, with its name above it.
    pub(super) fn field(
        &self,
        name: &'static str,
        state: &Entity<InputState>,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> Div {
        let input = Input::new(state).aria_label(name);
        // The input's own `h` is only for those with several lines.
        let input = Styled::h(input, px(TALL)).bg(palette.bg);
        let input = match *state == self.fields.password {
            false => input,
            true => input.suffix(self.eye(palette, cx)),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(label(name, palette))
            .child(input)
    }

    /// Shows the password that is being typed, or hides it again.
    fn eye(&self, palette: &Palette, cx: &Context<Self>) -> Press {
        let (path, name) = match self.password_seen {
            false => (icons::VIEW_ONLY, "Show password"),
            true => (icons::HIDDEN, "Hide password"),
        };
        small("eye", name, path, palette).on_click(cx.listener(|this, _, window, cx| {
            this.show_password(!this.password_seen, window, cx);
        }))
    }
}

/// A button at the end of a field.
fn small(id: &'static str, name: &'static str, path: &'static str, palette: &Palette) -> Press {
    press(id, name, palette)
        .ink(palette.dim)
        .size(px(36.0))
        .mr(px(-8.0))
        .icon(path, 20.0)
}

fn heading(text: &'static str) -> Div {
    div()
        .mb(px(6.0))
        .text_size(px(17.0))
        .line_height(px(24.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// How much of a column is there. They come one a little after the other, each as a whole.
fn column(index: u8, open: f32) -> f32 {
    let from = 0.3 + 0.03 * f32::from(index);
    ramp(open, from, from + 0.4)
}

/// A part of the sheet that comes a little later than the sheet itself.
fn rises(part: f32, first: impl IntoElement) -> Div {
    div()
        .relative()
        .top(px((1.0 - part) * RISES))
        .opacity(part)
        .child(first)
}

/// Two lines that share one place, as only one of them ever applies. The first leaves
/// it before the other comes.
fn either(
    id: &'static str,
    is_first: bool,
    first: impl IntoElement,
    second: impl IntoElement,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Div {
    let along = spring(id.into(), on(!is_first), motion::FADE, window, cx);
    let line = |part: f32, off: f32, applies: bool, line: AnyElement| {
        (part > 0.0).then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(off))
                .opacity(part)
                .child(line)
                .when(!applies, |line| line.child(shield()))
        })
    };
    let (gone, comes) = (ramp(along, 0.0, 0.5), ramp(along, 0.5, 1.0));
    div()
        .relative()
        .h(px(TALL))
        .children(line(
            1.0 - gone,
            -6.0 * along,
            is_first,
            first.into_any_element(),
        ))
        .children(line(
            comes,
            6.0 * (1.0 - along),
            !is_first,
            second.into_any_element(),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macs::Mac;

    #[test]
    fn each_setting_changes_its_own_part_of_a_mac() {
        let all = [
            Setting::Sound,
            Setting::FullScreen,
            Setting::ViewOnly,
            Setting::Statistics,
            Setting::EveryPixel,
            Setting::LockAfter,
            Setting::Awake,
            Setting::CtrlWheel,
        ];
        for setting in all {
            let mut mac = Mac::default();
            let is_on = setting.of(&mut mac);
            *is_on = !*is_on;
            for other in all {
                let was = *other.of(&mut Mac::default());
                let same = *other.of(&mut mac) == was;
                assert_eq!(same, other != setting, "{setting:?} {other:?}");
            }
        }
    }
}
