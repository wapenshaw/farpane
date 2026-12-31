//! The settings of a session, as plain lines in one panel under the bar. What has a few
//! choices opens a menu beside its line, which is not in the panel, as that ends sooner.

use farpane_session::input::{Chord, Input};
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, FocusHandle, FontWeight, KeyDownEvent, Pixels,
    ScrollHandle, SharedString, Window, div, prelude::*, px,
};

use super::files::Cuts;
use super::{BAR_TOP, Desktop, zoom};
use crate::drop_down::{Openers, from_right, line, menu, pick_row, place};
use crate::macs::{Data, Picture, Quality};
use crate::motion::{stay, under};
use crate::parts::{Choice, From, TALL, floating, fold, label, opens, press, shield};
use crate::settings::clipboard::Clipboard;
use crate::theme::Palette;

const WIDTH: f32 = 340.0;
/// How far it is below the top of the bar, and at least above the bottom of the window.
const DOWN: f32 = 66.0;
const ABOVE: f32 = 16.0;
/// Between its lines and its edge, and between two groups of them.
const INSIDE: (f32, f32) = (18.0, 10.0);
const GROUPS: f32 = 12.0;
/// The least that a line is high, and what a note between them takes, with two lines.
const LEAST: f32 = 32.0;
const NOTE: f32 = 46.0;

const CHORDS: [(Chord, &str, &str); 5] = [
    (Chord::CommandTab, "Command+Tab", ""),
    (Chord::CommandSpace, "Command+Space", ""),
    (Chord::MissionControl, "Mission Control", "Control+Up"),
    (Chord::ForceQuit, "Force Quit", "Option+Command+Escape"),
    (Chord::LockScreen, "Lock Screen", "Control+Command+Q"),
];

/// A line that opens a menu. The last two do something on the Mac at once, and have no
/// chosen one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Quality,
    NetworkLimit,
    Zoom,
    Clipboard,
    Press,
    Type,
}

impl Pick {
    const ALL: [Self; 6] = [
        Self::Quality,
        Self::NetworkLimit,
        Self::Zoom,
        Self::Clipboard,
        Self::Press,
        Self::Type,
    ];

    /// Its ID and its name.
    fn says(self) -> (&'static str, &'static str) {
        match self {
            Self::Quality => ("quality", Quality::NAME),
            Self::NetworkLimit => ("network-limit", Data::NAME),
            Self::Zoom => ("zoom", "Zoom"),
            Self::Clipboard => ("clipboard", Clipboard::NAME),
            Self::Press => ("press-on-mac", "Press on the Mac"),
            Self::Type => ("type-on-mac", "Type on the Mac"),
        }
    }

    fn acts(self) -> bool {
        matches!(self, Self::Press | Self::Type)
    }
}

/// The menu that is open.
struct Menu {
    pick: Pick,
    /// Its lines, and where the keyboard was before it went there.
    lines: Vec<FocusHandle>,
    before: Option<FocusHandle>,
    scroll: ScrollHandle,
}

impl Menu {
    fn go_to(&self, index: usize, window: &mut Window, cx: &mut Context<Desktop>) {
        self.lines[index].focus(window, cx);
        self.scroll.scroll_to_item(index);
    }
}

pub(super) struct State {
    is_open: bool,
    menu: Option<Menu>,
    openers: Openers,
    /// The button that opens the panel.
    pub button: FocusHandle,
}

impl State {
    pub(super) fn new(cx: &gpui::App) -> Self {
        Self {
            is_open: false,
            menu: None,
            openers: Openers::default(),
            button: cx.focus_handle(),
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.is_open
    }

    /// With its menu, which would be left alone.
    pub(super) fn close(&mut self) {
        self.is_open = false;
        self.menu = None;
    }

    /// Where its first and its last line are.
    #[cfg(test)]
    pub(super) fn first_and_last(&self) -> (Bounds<Pixels>, Bounds<Pixels>) {
        let place = |pick: Pick| self.openers.place(pick.says().0);
        (place(Pick::Quality), place(Pick::Type))
    }

    /// The menu of this line, if it is open.
    fn menu_of(&self, pick: Pick) -> Option<&Menu> {
        self.menu.as_ref().filter(|menu| menu.pick == pick)
    }
}

/// How high each of so many lines is, with this much room for all of them. In a low window
/// they are closer together, so that none has to be scrolled to.
fn tall(room: f32, lines: usize) -> f32 {
    (room / lines as f32).floor().clamp(LEAST, TALL)
}

impl Desktop {
    pub(super) fn turn_panel(&mut self, cx: &mut Context<Self>) {
        let opens = !self.panel.is_open;
        self.panel.close();
        self.panel.is_open = opens;
        // It may have been saved since the window opened.
        self.remember_saved_password(cx);
    }

    /// Escape was pressed. False if there was nothing to close.
    pub(super) fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.close_menu(window, cx) {
            return true;
        }
        let was_open = self.panel.is_open;
        if was_open {
            self.leave_panel(window, cx);
        }
        was_open
    }

    fn leave_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel.close();
        // Whoever goes through it by keyboard is back where they opened it.
        if !self.focus.is_focused(window) {
            self.panel.button.focus(window, cx);
        }
        cx.notify();
    }

    /// False if none was open.
    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.panel.menu.take() else {
            return false;
        };
        // Whoever goes through it by keyboard is back at its line.
        if let Some(before) = menu.before
            && menu.lines.iter().any(|line| line.is_focused(window))
        {
            before.focus(window, cx);
        }
        cx.notify();
        true
    }

    /// The keyboard goes to the menu only with whoever uses it. With the mouse it stays
    /// with the Mac, as it does while the panel is open.
    fn open_menu(
        &mut self,
        pick: Pick,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (choices, chosen) = self.choices(pick);
        let menu = Menu {
            pick,
            lines: choices.iter().map(|_| cx.focus_handle()).collect(),
            before: window.focused(cx).filter(|_| event.is_keyboard()),
            scroll: ScrollHandle::new(),
        };
        if event.is_keyboard() {
            menu.go_to(chosen.unwrap_or_default(), window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        self.panel.menu = Some(menu);
        cx.notify();
    }

    /// Whoever goes through the menu by keyboard stays in it.
    fn menu_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.panel.menu else {
            return;
        };
        let lines = menu.lines.len();
        let mut all = menu.lines.iter();
        let Some(now) = all.position(|line| line.is_focused(window)) else {
            return;
        };
        let next = match &*event.keystroke.key {
            "tab" if event.keystroke.modifiers.shift => now + lines - 1,
            "up" => now + lines - 1,
            "down" | "tab" => now + 1,
            _ => return,
        };
        menu.go_to(next % lines, window, cx);
        cx.stop_propagation();
    }

    /// The panel, if it is open or on its way, with its menus.
    pub(super) fn settings(
        &mut self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let stay = stay("panel", self.panel.is_open.then_some(()), window, cx)?;
        // Its line is gone, or can no longer be pressed.
        let open = self.panel.menu.as_ref().map(|menu| menu.pick);
        if open.is_some_and(|pick| !self.is_possible(pick)) {
            self.close_menu(window, cx);
        }
        let room = self.room(window);
        let view = room.size;
        let width = WIDTH.min(f32::from(view.width) - 24.0);
        let most = (f32::from(view.height) - f32::from(BAR_TOP) - DOWN - ABOVE).max(80.0);
        // Its right side is that of the bar, if the window has the room for it.
        let bar = self.bar.across.get().unwrap_or_default();
        let left = (f32::from(bar.right() - room.origin.x) - width).max(12.0);
        let lines = div()
            .flex()
            .flex_col()
            .gap(px(GROUPS))
            .px(px(INSIDE.0))
            .py(px(INSIDE.1))
            .children(self.lines(most - 2.0, palette, window, cx));
        let panel = floating(palette)
            .id("panel")
            .role(gpui::Role::Group)
            .aria_label("Settings of this session")
            .absolute()
            .left(px(left))
            .top(BAR_TOP + px(DOWN))
            .w(px(width))
            .overflow_hidden()
            .child(
                div()
                    .id("lines")
                    // Within the edge of the panel.
                    .max_h(px(most - 2.0))
                    .overflow_y_scroll()
                    .child(lines),
            )
            // The first click beside a menu only closes it.
            .when(self.panel.menu.is_some(), |panel| {
                let close = cx.listener(|this, _, window, cx| _ = this.close_menu(window, cx));
                panel.child(shield().id("behind-menu").on_any_mouse_down(close))
            });
        let menus = self.menus(palette, window, cx);
        Some(
            div()
                .absolute()
                .inset_0()
                .child(opens(&stay, From::Above, panel))
                .children(menus),
        )
    }

    /// The first click beside the panel only closes it, or its menu. This is below the
    /// bar, whose buttons do what they do at once.
    pub(super) fn behind_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.panel.is_open.then(|| {
            shield()
                .id("behind-panel")
                .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    if !this.close_menu(window, cx) {
                        this.panel.close();
                        cx.notify();
                    }
                }))
        })
    }

    /// What is in the panel, for which there is this much room.
    fn lines(
        &mut self,
        room: f32,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut groups = Vec::new();
        // What a narrow bar has no room for.
        if let Some(room) = self.bar.room {
            let mut rest = Vec::new();
            let screens = self.screens();
            if !room.screens && !screens.is_empty() {
                let screens = self.switcher(screens, "panel-screens", palette, window, cx);
                rest.push(screens.into_any_element());
            }
            if !room.tools {
                let tools = self.tools(true, false, palette, window, cx);
                rest.push(div().flex().gap(px(2.0)).children(tools).into_any_element());
            }
            if !rest.is_empty() {
                let rest = div().flex().flex_col().gap(px(10.0)).children(rest);
                // They have an edge around them, and lines have none.
                groups.push(rest.mx(px(-4.0)).pt(px(4.0)));
            }
        }
        let (is_left_out, why) = self.clipboard_left_out();
        let note = if is_left_out { NOTE } else { 0.0 };
        let free = room - 2.0 * INSIDE.1 - 2.0 * GROUPS - note;
        let tall = px(tall(free, 9 + usize::from(self.is_smooth())));
        let pick = |pick, cx: &mut _| self.pick_row(pick, tall, palette, cx);
        let limit = pick(Pick::NetworkLimit, cx);
        let [mac_like, terminal] = self.keys_rows(palette, cx).map(|row| row.h(tall));
        let left_out = label(why, palette).pb(px(10.0));
        groups.extend([
            div()
                .child(pick(Pick::Quality, cx))
                .child(fold("limit", self.is_smooth(), limit))
                .child(pick(Pick::Zoom, cx))
                .child(self.wheel_row(palette, cx).h(tall)),
            div()
                .child(mac_like)
                .child(terminal)
                .child(pick(Pick::Press, cx)),
            div()
                .child(pick(Pick::Clipboard, cx))
                .child(self.pictures_row(palette, cx).h(tall))
                .child(fold("left-out", is_left_out, left_out))
                .child(pick(Pick::Type, cx)),
        ]);
        groups.into_iter().map(Div::into_any_element).collect()
    }

    /// Only Smooth keeps to a limit.
    fn is_smooth(&self) -> bool {
        Picture::from(self.session.mode) == Picture::High
    }

    /// Whether there is something to choose, or to do on the Mac.
    fn is_possible(&self, pick: Pick) -> bool {
        match pick {
            Pick::NetworkLimit => self.is_smooth(),
            // Without control, none of these can reach the Mac.
            Pick::Press | Pick::Type => self.takes_input(),
            Pick::Quality | Pick::Zoom | Pick::Clipboard => true,
        }
    }

    /// A line with what is chosen now.
    fn pick_row(&self, pick: Pick, tall: Pixels, palette: &Palette, cx: &mut Context<Self>) -> Div {
        let (id, name) = pick.says();
        let is_open = self.panel.menu_of(pick).is_some();
        let (choices, chosen) = self.choices(pick);
        let chosen = chosen.map(|index| &choices[index]);
        let value = match pick {
            Pick::Zoom => zoom::zoom_name(self.mac.view.zoom),
            _ => chosen.map_or_else(SharedString::default, |one| one.label.clone()),
        };
        let does = match pick {
            Pick::Quality => chosen.map_or_else(SharedString::default, |one| one.does.clone()),
            Pick::NetworkLimit => Data::TIP.into(),
            Pick::Clipboard => Clipboard::TIP.into(),
            Pick::Press | Pick::Type if self.mac.view_only => {
                "The Mac gets no keys with View only on".into()
            }
            _ => SharedString::default(),
        };
        // What Auto has chosen.
        let is_auto = pick == Pick::Quality && self.mac.quality() == Quality::Auto;
        let now = (is_auto && !self.is_changing())
            .then(|| format!("{} now", Picture::from(self.session.mode).label()));
        let says = match (value.is_empty(), &now) {
            (true, _) => name.to_owned(),
            (_, None) => format!("{name}: {value}"),
            (_, Some(now)) => format!("{name}: {value}, {now}"),
        };
        let value = div()
            .flex()
            .gap(px(6.0))
            .child(value)
            .children(now.map(|now| {
                div()
                    .text_color(palette.dim)
                    .font_weight(FontWeight::NORMAL)
                    .child(now)
            }));
        let button = press(id, says, palette)
            .aria_expanded(is_open)
            .possible(self.is_possible(pick))
            .on_click(cx.listener(move |this, event, window, cx| {
                this.open_menu(pick, event, window, cx);
            }));
        let button = pick_row(button, div().child(name), value, is_open, palette)
            .h(tall)
            .hint(does, "");
        self.panel.openers.note(id, is_open, button)
    }

    /// What there is to choose, and what is chosen now.
    fn choices(&self, pick: Pick) -> (Vec<Choice>, Option<usize>) {
        match pick {
            Pick::Quality => self.qualities(),
            Pick::NetworkLimit => (
                Data::ALL.map(|data| Choice::new(data.label())).into(),
                Data::ALL.iter().position(|data| *data == self.mac.data),
            ),
            Pick::Zoom => zoom::zooms(self.mac.view.zoom),
            Pick::Clipboard => {
                let now = self.clipboard_shared();
                let all = Clipboard::ALL.map(|one| Choice::new(one.label()).does(one.tip()));
                let chosen = Clipboard::ALL.iter().position(|one| *one == now);
                (all.into(), chosen)
            }
            Pick::Press => {
                let all = CHORDS.map(|(_, name, keys)| Choice::new(name).does(keys));
                (all.into(), None)
            }
            Pick::Type => {
                let [text, password] = self.may_type();
                let all = vec![
                    Choice::new("Clipboard text").possible(text),
                    Choice::new("Saved password").possible(password),
                ];
                (all, None)
            }
        }
    }

    /// Connects again with this quality, if it is another one.
    pub(super) fn choose_quality(
        &mut self,
        quality: Quality,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if quality == self.mac.quality()
            || self.is_changing()
            || self.asks_first(Cuts::Quality(quality), window, cx)
        {
            return;
        }
        self.change(quality.label(), |mac| mac.use_quality(quality), window, cx);
    }

    /// Auto and the pictures. Another one means connecting again.
    fn qualities(&self) -> (Vec<Choice>, Option<usize>) {
        let chosen = self.mac.quality();
        let is_virtual = self.mac.new_screen().is_some();
        let changing = self.is_changing();
        let all = Quality::ALL.map(|quality| {
            // Another picture would drop the virtual screen without a word.
            let drops = matches!(quality, Quality::Only(picture) if picture != Picture::High);
            let does = match &self.pick {
                Some(pick) if quality == chosen => SharedString::from(pick.why.clone()),
                _ if drops && is_virtual => "A virtual screen needs Smooth".into(),
                _ => quality.tip().into(),
            };
            Choice::new(quality.label())
                .does(does)
                .possible((!changing || quality == chosen) && !(drops && is_virtual))
        });
        let index = Quality::ALL.iter().position(|quality| *quality == chosen);
        (all.into(), index)
    }

    fn choose(&mut self, pick: Pick, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            Pick::Quality => self.choose_quality(Quality::ALL[index], window, cx),
            Pick::NetworkLimit => {
                self.mac.data = Data::ALL[index];
                self.session.set_limit(self.mac.data.most_bits());
            }
            Pick::Zoom => self.choose_zoom(index, cx),
            Pick::Clipboard => self.clipboard_share(&Clipboard::ALL[index], cx),
            Pick::Press => self.send(Input::Chord(CHORDS[index].0), cx),
            Pick::Type if index == 0 => self.pick_paste(window, cx),
            Pick::Type => self.ask_password(),
        }
        cx.notify();
    }

    /// The menus that are open or on their way out.
    fn menus(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let room = self.room(window);
        let view = room.size;
        let mut menus = Vec::new();
        for pick in Pick::ALL {
            let (id, name) = pick.says();
            let open = self.panel.menu_of(pick);
            let button = open.map(|_| self.panel.openers.place(id));
            let Some(stay) = stay(under(&id.into(), "menu"), button, window, cx) else {
                continue;
            };
            let (choices, chosen) = self.choices(pick);
            // Measured in the window, and drawn in the room for the picture.
            let button = Bounds::new(stay.what.origin - room.origin, stay.what.size);
            let place = place(button, choices.len(), view.height.into());
            let items = choices.into_iter().enumerate().map(|(index, choice)| {
                let is_on = (!pick.acts()).then_some(chosen == Some(index));
                line(choice, is_on, palette)
                    .when_some(open, |item, open| item.track_focus(&open.lines[index]))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if !event.is_keyboard() {
                            this.focus.focus(window, cx);
                        }
                        match pick.acts() {
                            true => this.leave_panel(window, cx),
                            false => _ = this.close_menu(window, cx),
                        }
                        this.choose(pick, index, window, cx);
                    }))
            });
            let menu = menu(name, items.collect(), palette)
                .top(px(place.top))
                .right(from_right(button, view.width.into()))
                .max_h(px(place.high))
                .overflow_y_scroll()
                .when_some(open, |menu, open| menu.track_scroll(&open.scroll))
                .on_key_down(cx.listener(Self::menu_key));
            menus.push(opens(&stay, place.from, menu).into_any_element());
        }
        menus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_closer_together_only_where_they_would_not_fit() {
        assert_eq!(tall(700.0, 10), TALL);
        assert_eq!(tall(440.0, 10), TALL);
        for room in [439.0, 400.0, 383.0, 337.0, 320.0] {
            let tall = tall(room, 10);
            assert!(tall < TALL && tall * 10.0 <= room, "{room}: {tall}");
        }
        assert_eq!(tall(100.0, 10), LEAST);
    }
}
