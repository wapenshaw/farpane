//! What the start window looks like: the Macs' names, the stage with their screens, the
//! settings needed most often, and what opens over them.

use gpui::{
    AnyElement, App, ClickEvent, Context, Decorations, Div, ElementId, FontWeight, KeyDownEvent,
    MouseButton, MouseMoveEvent, SharedString, Stateful, Window, WindowControlArea, div,
    prelude::*, px,
};
use gpui_base::FocusTrapElement as _;
use gpui_component::input::Input;

use super::panel::{WIDE, dialog};
use super::sheet::Setting;
use super::stage::{Now, SIDE, SIGNING_IN, SMALLEST, STEPS, TITLE};
use super::{Home, NO_SCREENS, Popover, Screens, UNMUTED};
use crate::frame;
use crate::hint;
use crate::icons;
use crate::macs::Mac;
use crate::motion::{self, Stay, lerp, on, ramp, spring, stay, under};
use crate::parts::{
    From, Press, TALL, button, card, centered, icon, icon_button, label, opens, press, root,
    shield, size_text, tool,
};
use crate::running::Running;
use crate::speaker;
use crate::theme::{self, Palette, mix};

/// How far the tools are from the window's lower edge.
const TOOLS: f32 = 36.0;
/// How many saved Macs it takes until they are easier to search than to look through.
const MANY: usize = 5;
/// How many of those that were found are shown, which the smallest window has room for.
/// More letters lead to the others.
const FOUND: usize = 7;
/// How far from the window's upper edge what is about addresses opens, in the smallest
/// window and where there is room.
const PANEL: (f32, f32) = (24.0, 84.0);

/// Where one of these is.
#[derive(Clone, Copy)]
enum At {
    /// It says so itself, as it is beside what opens it.
    Own,
    Middle,
}

type Draw = fn(&Home, &Palette, &mut Context<Home>) -> Stateful<Div>;

/// What opens over the window for a while, with its ID. The last is on top.
const DIALOGS: [(Popover, &str, At, Draw); 8] = [
    (
        Popover::Farpane,
        "farpane-settings",
        At::Own,
        Home::farpane_settings,
    ),
    (Popover::Find, "find-a-mac", At::Own, Home::finder),
    (Popover::Check, "check", At::Middle, Home::check_panel),
    (Popover::Nearby, "nearby", At::Middle, Home::nearby),
    (Popover::Link, "link", At::Middle, Home::link_preview),
    (Popover::Share, "share", At::Middle, Home::share),
    (Popover::Import, "import", At::Middle, Home::import),
    (Popover::Update, "update", At::Middle, Home::update_sheet),
];

/// What the window says about what goes on, and what can be done about it.
#[derive(Clone, PartialEq)]
struct Says {
    kind: Kind,
    text: SharedString,
    asks: Asks,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    Warning,
    Problem,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Asks {
    Nothing,
    /// It is only to be read.
    Close(Closes),
    /// The same for what `running.rs` keeps until the user closes it.
    Heard,
    /// Writing the file may work now.
    Save,
    /// Deleting a password may work now. The next start tries it too.
    Forget,
    SignIn,
    /// How far the way to the Mac is open.
    Check,
    /// The usual sizes of a virtual screen.
    Size,
}

/// What the user has read then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Closes {
    /// That the sound plays here now.
    Sound,
    Problem,
    Save,
    Forget,
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        frame::note(window, cx, &mut self.noted);
        theme::follow(window, cx);
        let palette = Palette::of(cx);
        // Without what a window that draws its own frame keeps for its shadow.
        let mut size = window.viewport_size();
        let frame = gpui_component::window_paddings(window);
        size.width -= frame.left + frame.right;
        size.height -= frame.top + frame.bottom;
        let open = spring("all".into(), on(self.all), motion::SHEET, window, cx);
        let view = (f32::from(size.width), f32::from(size.height));
        let mut now = Now::new(palette, view, open.clamp(0.0, 1.0));
        self.place_alone(&mut now, window, cx);
        if !self.all && now.open == 0.0 {
            // They show what the names were when it was opened.
            self.screen_names.clear();
        }

        let title_bar = self.title_bar(&palette, window, cx);
        let header = self.header(&now, window, cx);
        let stage = self.stage(&now, window, cx);
        let line = self.line(&now, window, cx);
        let sheet = self.sheet(&now, window, cx);
        let tools = self.tools(&now, window, cx);
        let first_steps = self.first_steps(&now, window, cx);
        let over = self.over(&now, window, cx);
        let frame = now.frame;
        root(&palette, cx)
            .relative()
            .bg(palette.bg)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let held = &event.keystroke.modifiers;
                if held.control && !held.alt && !held.shift && event.keystroke.key == "f" {
                    this.open_find(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key != "escape" {
                    return;
                }
                if this.popover.is_some() {
                    this.close_popover(window, cx);
                    cx.stop_propagation();
                } else if this.all {
                    this.signed_in(window, cx);
                    cx.stop_propagation();
                } else if this.adds_first(cx) {
                    this.stop_adding(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.drag_corner(event, frame, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.motion.drag = None),
            )
            .child(title_bar)
            .children(header)
            .children(stage)
            .children(line)
            .children(sheet)
            .children(tools)
            .children(first_steps)
            .children(over)
            .child(hint::Layer)
    }
}

/// What the user has to decide before anything else.
#[derive(Debug, Clone, PartialEq)]
enum Question {
    Delete {
        id: String,
        title: SharedString,
    },
    /// Why something is not saved.
    Unsaved(SharedString),
}

impl Home {
    /// The window's own title bar. Windows still handles it as one, with its menu
    /// and its layouts for the maximize button.
    fn title_bar(
        &self,
        palette: &Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mark = div()
            .flex_1()
            .h_full()
            .pl(px(20.0))
            .flex()
            .items_center()
            .window_control_area(WindowControlArea::Drag)
            .child(icon(icons::FARPANE, 22.0, palette.ink));
        // Windows handles the bar and its buttons itself. Elsewhere Farpane does, and
        // only where the desktop left the frame to it.
        let bare = matches!(window.window_decorations(), Decorations::Client { .. });
        let mark = frame::drags(mark, bare);
        let home = cx.weak_entity();
        let closes = move |window: &mut Window, cx: &mut App| {
            // Not `remove_window` alone, which would not ask about unsaved changes.
            let may = home.update(cx, |home, cx| home.may_close(window, cx));
            if may.unwrap_or(true) {
                window.remove_window();
            }
        };
        div()
            .id("title-bar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TITLE))
            .flex()
            .items_center()
            .child(mark)
            .children(self.update_mark(palette, cx))
            .child(
                icon_button("settings", "Farpane settings", icons::SETTINGS, palette)
                    .aria_expanded(self.popover == Some(Popover::Farpane))
                    .hint("Farpane settings", "")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_popover(Popover::Farpane, window, cx);
                    })),
            )
            .children(
                (cfg!(windows) || bare)
                    .then(|| frame::buttons(window, TITLE, palette, closes))
                    .into_iter()
                    .flatten(),
            )
    }

    /// The Macs, by their names. The one that is shown is the title of the window.
    fn header(
        &self,
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let palette = &now.palette;
        let part = now.without_sheet();
        let is_saved = self.is_saved(cx);
        let known = is_saved && !self.seen().known().is_empty();
        let known = known && self.mac.new_screen().is_none() && self.attempt.is_none();
        let again = stay("again", known.then(|| self.is_looking()), window, cx);
        if part <= 0.0 {
            return None;
        }
        let busy = self.attempt.is_some();
        let unsaved = self.adds(cx).then_some(&*self.mac);
        let mut names = Vec::new();
        let macs = self.macs(cx);
        let has_many = macs.len() >= MANY;
        let titled = |mac: &Mac| {
            let title = match unsaved.is_some() && mac.id == self.mac.id {
                // Its address is being typed.
                true => mac.given_name().unwrap_or("New Mac"),
                false => mac.title(),
            };
            (mac.id.clone(), SharedString::from(title.to_owned()))
        };
        let macs: Vec<_> = macs.iter().chain(unsaved).map(titled).collect();
        for (mac, title) in macs {
            let chosen = mac == self.mac.id;
            let id = SharedString::from(format!("mac-{mac}"));
            let lit = SharedString::from(format!("mac-{mac}-lit"));
            let lit = spring(lit.into(), on(chosen), motion::FADE, window, cx);
            let is_open = self.running.read(cx).is_open(&mac);
            names.push(
                press(id, title.clone(), palette)
                    .role(gpui::Role::Tab)
                    .aria_selected(chosen)
                    .ink(mix(palette.dim, palette.ink, lit))
                    .h(px(52.0))
                    .max_w(px(420.0))
                    .px(px(8.0))
                    .gap(px(12.0))
                    .text_size(px(34.0))
                    .line_height(px(44.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().min_w_0().truncate().child(title))
                    .when(is_open, |name| {
                        name.hint("Connected", "").child(
                            div()
                                .flex_none()
                                .size(px(10.0))
                                .rounded_full()
                                .bg(palette.success),
                        )
                    })
                    .when(chosen && !is_open, Press::still)
                    .when(!busy, |name| {
                        name.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.go_to(&mac, window, cx);
                            if event.click_count() == 2 {
                                this.connect(window, cx);
                            }
                        }))
                    }),
            );
        }
        let names = div()
            .id("macs")
            .role(gpui::Role::TabList)
            .track_scroll(&self.macs_scroll)
            .min_w_0()
            .flex()
            .gap(px(10.0))
            .overflow_x_scroll()
            .children(names);
        let cancel = self.adds_first(cx).then(|| {
            icon_button("stop-adding", "Cancel", icons::CLOSE, palette)
                .ink(palette.dim)
                .ml(px(6.0))
                .hint("Cancel", "Esc")
                .possible(!busy)
                .on_click(cx.listener(|this, _, window, cx| this.stop_adding(window, cx)))
        });
        let plus = is_saved.then(|| {
            press("add", "Add a Mac", palette)
                .ink(palette.dim)
                .size(px(TALL))
                .ml(px(6.0))
                .icon(icons::PLUS, 24.0)
                .hint("Add a Mac", "")
                .possible(!busy)
                .on_click(cx.listener(|this, _, window, cx| this.add_new(window, cx)))
        });
        let find = (is_saved && has_many).then(|| {
            icon_button("find", "Find a saved Mac", icons::FIND, palette)
                .ink(palette.dim)
                .aria_expanded(self.popover == Some(Popover::Find))
                .hint("Find a saved Mac", "Ctrl+F")
                .possible(!busy)
                .on_click(cx.listener(|this, _, window, cx| this.open_find(window, cx)))
        });
        let again = again.map(|again| {
            let label = match again.what {
                true => SIGNING_IN,
                false => "Look for screens again",
            };
            tool("look-again", label, icons::LOOK_FOR_SCREENS, palette)
                .ink(palette.dim)
                .ml_auto()
                .opacity(again.part)
                .when(!again.what, |button| {
                    button.hint("Signs in to the Mac again", "")
                })
                .child(label)
                .when(!again.what && !again.leaves, |button| {
                    button.on_click(
                        cx.listener(|this, _, window, cx| this.look_for_screens(window, cx)),
                    )
                })
        });
        Some(
            div()
                .absolute()
                .top(px(64.0 - 14.0 * (1.0 - part)))
                .left(px(SIDE - 10.0))
                .right(px(SIDE - 14.0))
                .h(px(52.0))
                .flex()
                .items_center()
                .opacity(part)
                .child(names)
                .children(cancel)
                .children(plus)
                .children(find)
                .children(again),
        )
    }

    fn says(&self, now: &Now, cx: &App) -> Option<Says> {
        let running = self.running.read(cx);
        let says = |kind, text: &SharedString, asks| {
            Some(Says {
                kind,
                text: text.clone(),
                asks,
            })
        };
        // First, as nothing else says it again, and Farpane does not end before it was shown.
        if let Some(warning) = running.warning() {
            return says(Kind::Warning, &warning, Asks::Heard);
        }
        // Anything else can wait, as nothing connects by itself until this is read.
        if running.store().unmuted && speaker::there(cx) {
            return says(Kind::Warning, &UNMUTED.into(), Asks::Close(Closes::Sound));
        }
        if let Some(problem) = &self.problem {
            let asks = match (problem.sign_in, self.is_saved(cx)) {
                (true, true) => Asks::SignIn,
                // It is right above.
                (true, false) => Asks::Nothing,
                (false, _) => Asks::Close(Closes::Problem),
            };
            return says(Kind::Problem, &problem.text, asks);
        }
        if self.attempt.is_some() {
            let step = self.step_beside_tile(now)?;
            return says(Kind::Plain, &step.into(), Asks::Nothing);
        }
        if let Some((why, can_retry)) = running.save_problem() {
            let asks = if can_retry {
                Asks::Save
            } else {
                Asks::Close(Closes::Save)
            };
            return says(Kind::Problem, why, asks);
        }
        if let Some((why, can_retry)) = running.forget_problem() {
            let asks = if can_retry {
                Asks::Forget
            } else {
                Asks::Close(Closes::Forget)
            };
            return says(Kind::Problem, &why, asks);
        }
        if self.mac.new_screen().is_some() {
            let off = || "The Mac's own screens are off while you use this one.".into();
            let text = self.hint.clone().unwrap_or_else(off);
            return says(Kind::Plain, &text, Asks::Size);
        }
        if let Some(hint) = &self.hint {
            return says(Kind::Plain, hint, Asks::Nothing);
        }
        match self.seen() {
            Screens::Failed { reached, why } => {
                let asks = match (*reached, why.as_ref() == NO_SCREENS) {
                    (true, false) => Asks::SignIn,
                    (true, true) => Asks::Nothing,
                    (false, _) => Asks::Check,
                };
                says(Kind::Problem, why, asks)
            }
            Screens::InUse => {
                let asked = "Someone else is using this Mac. They are asked when you connect.";
                says(Kind::Plain, &asked.into(), Asks::Nothing)
            }
            Screens::Found(_) | Screens::NotChecked | Screens::Looking(_) => None,
        }
    }

    /// What goes on, above the tools. Its room is always kept, so nothing moves.
    fn line(
        &self,
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let says = stay("says", self.says(now, cx), window, cx)?;
        let part = says.part * now.without_sheet();
        if part <= 0.0 {
            return None;
        }
        let palette = &now.palette;
        let Says { kind, text, asks } = says.what.clone();
        if asks == Asks::Heard && !says.leaves {
            self.running.update(cx, |running, _| running.heard());
        }
        let (mark, ink) = match kind {
            Kind::Plain => (None, palette.dim),
            Kind::Warning => (Some((icons::WARNING, palette.warning)), palette.ink),
            Kind::Problem => (Some((icons::PROBLEM, palette.danger)), palette.ink),
        };
        let small =
            |id: &'static str, label: &'static str| button(id, label, palette).raised(palette);
        let asks: Vec<Press> = match asks {
            Asks::Nothing => Vec::new(),
            Asks::Close(closes) => vec![
                small("close-line", "Close")
                    .on_click(cx.listener(move |this, _, _, cx| this.close_line(closes, cx))),
            ],
            Asks::Heard => {
                vec![
                    small("close-warning", "Close").on_click(cx.listener(|this, _, _, cx| {
                        this.running.update(cx, Running::close_warning);
                    })),
                ]
            }
            Asks::Save => vec![
                small("save-again", "Try again")
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            ],
            Asks::Forget => vec![
                small("forget-again", "Try again").on_click(cx.listener(|this, _, _, cx| {
                    this.running.update(cx, Running::forget_again);
                })),
                small("close-line", "Close")
                    .on_click(cx.listener(|this, _, _, cx| this.close_line(Closes::Forget, cx))),
            ],
            Asks::SignIn => vec![
                small("edit-sign-in", "Edit sign-in")
                    .on_click(cx.listener(|this, _, window, cx| this.open_sign_in(window, cx))),
            ],
            Asks::Check => vec![
                small("check-line", "Check connection")
                    .on_click(cx.listener(|this, _, window, cx| this.open_check(window, cx))),
            ],
            Asks::Size => {
                let sizes = [(1920, 1080), (2560, 1440), (3440, 1440)];
                let sizes = sizes.map(|size: (u16, u16)| {
                    let label = size_text(size);
                    button(label.clone(), label, palette)
                        .raised(palette)
                        .chosen(size == self.mac.screen_points())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hint = None;
                            this.change(cx, |mac| mac.screen_size = Some(size));
                        }))
                });
                sizes.into()
            }
        };
        let top = match self.is_empty(cx) {
            true => now.frame.line_alone(now.view.1),
            false => now.frame.line(now.view.1, self.adds(cx)),
        };
        let line = div()
            .absolute()
            .left(px(SIDE))
            .right(px(SIDE))
            .top(px(top))
            .h(px(TALL))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(14.0))
            .children(mark.map(|(path, color)| icon(path, 20.0, color)))
            .child(
                div()
                    .id("line")
                    .role(match kind {
                        Kind::Plain => gpui::Role::Status,
                        Kind::Warning | Kind::Problem => gpui::Role::Alert,
                    })
                    .min_w_0()
                    .max_w(px(760.0))
                    .text_color(ink)
                    .child(text),
            )
            .child(div().flex_none().flex().gap(px(8.0)).children(asks));
        let moves = Stay { part, ..says };
        Some(opens(&moves, From::Below, line))
    }

    /// The user has read what the line says.
    pub(super) fn close_line(&mut self, closes: Closes, cx: &mut Context<Self>) {
        let running = self.running.clone();
        match closes {
            Closes::Sound => self.knows_of_sound(cx),
            Closes::Problem => self.problem = None,
            Closes::Save => running.update(cx, |running, _| running.close_save_problem()),
            Closes::Forget => running.update(cx, |running, _| running.close_forget_problem()),
        }
        cx.notify();
    }

    /// What is changed most often, and the way to everything else.
    fn tools(
        &self,
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let there = stay("tools", self.is_saved(cx).then_some(()), window, cx)?;
        let part = there.part * now.without_sheet();
        if part <= 0.0 {
            return None;
        }
        let palette = &now.palette;
        let idle = self.attempt.is_none() && !self.all && !there.leaves;
        // They look as they do at rest while the sheet comes and goes.
        let possible = idle || now.open > 0.0;
        let quality = self.quality_button(now, possible, cx);
        let toggle = |setting: Setting, path: &'static str| {
            let (id, label, does) = setting.says();
            tool(id, label, path, palette)
                .switches(self.is_on(setting))
                .hint(does, "")
                .child(label)
                .possible(possible)
                .on_click(cx.listener(move |this, _, _, cx| this.turn(setting, cx)))
        };
        let sound = match self.mac.sound {
            true => icons::SOUND,
            false => icons::SOUND_OFF,
        };
        let name = "All settings";
        let all = tool("all-settings-button", name, icons::OPTIONS, palette)
            .track_focus(&self.all_button)
            .ml(px(12.0))
            .child(name)
            .possible(possible)
            .on_click(cx.listener(|this, _, window, cx| this.open_all(window, cx)));
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(TOOLS))
                .flex()
                .justify_center()
                .gap(px(6.0))
                .opacity(part)
                .child(quality.mr(px(12.0)))
                .children(speaker::there(cx).then(|| toggle(Setting::Sound, sound)))
                .child(toggle(Setting::FullScreen, icons::FULL_SCREEN))
                .child(toggle(Setting::ViewOnly, icons::VIEW_ONLY))
                .child(all),
        )
    }

    /// How the first Mac is added, right below the stage.
    fn first_steps(
        &self,
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let there = stay("first-steps", self.is_empty(cx).then_some(()), window, cx)?;
        let palette = &now.palette;
        let find = tool("find-first", "Find Macs", icons::FIND, palette)
            .hint("Macs nearby that share their screen", "")
            .child("Find Macs")
            .when(!there.leaves, |find| {
                find.on_click(cx.listener(|this, _, window, cx| this.open_nearby(window, cx)))
            });
        let add = tool("add-first", "Add a Mac", icons::PLUS, palette)
            .track_focus(&self.add_button)
            .hint("By its name or address", "")
            .child("Add a Mac")
            .when(!there.leaves, |add| {
                add.on_click(cx.listener(|this, _, window, cx| this.add_new(window, cx)))
            });
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(now.frame.floor + STEPS))
                .flex()
                .justify_center()
                .gap(px(6.0))
                .opacity(there.part)
                .child(find)
                .child(add),
        )
    }

    /// What is open over the window, and what is still on its way out.
    fn over(&mut self, now: &Now, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let palette = &now.palette;
        // It only looks for as long as the user does.
        if self.popover != Some(Popover::Nearby) {
            self.search.stop();
        }
        if self.popover != Some(Popover::Check) {
            self.checking.stop();
        }
        let question = match &self.popover {
            Some(Popover::Delete { id, title }) => Some(Question::Delete {
                id: id.clone(),
                title: title.clone(),
            }),
            Some(Popover::Unsaved) => {
                let why = self.running.read(cx).save_problem();
                why.map(|(why, _)| Question::Unsaved(why.clone()))
            }
            _ => None,
        };
        let asked = stay("question", question, window, cx);
        let mut over = Vec::new();
        // What is behind it takes the first click only to close it.
        if self.popover.is_some() && asked.is_none() {
            let close = cx.listener(|this, _, window, cx| this.close_popover(window, cx));
            let behind = shield().id("behind").on_any_mouse_down(close);
            over.push(behind.into_any_element());
        }
        over.extend(self.menus(now, window, cx));
        let middle = px((now.view.0 - WIDE) / 2.0);
        let top = lerp(PANEL.0, PANEL.1, ramp(now.view.1, SMALLEST.1, 700.0));
        for (popover, id, place, draw) in DIALOGS {
            let is_open = self.popover.as_ref() == Some(&popover);
            let Some(stay) = stay(id, is_open.then_some(()), window, cx) else {
                continue;
            };
            let dialog = draw(self, palette, cx);
            let dialog = match place {
                At::Own => dialog,
                At::Middle => dialog.left(middle).top(px(top)),
            };
            let dialog = opens(&stay, From::Above, dialog);
            over.push(self.keeps_focus(under(&id.into(), "focus"), dialog));
        }
        over.extend(asked.map(|stay| {
            let cancel = button("keep", "Cancel", palette)
                .track_focus(&self.keep_button)
                .on_click(cx.listener(|this, _, window, cx| this.close_popover(window, cx)));
            let question = match stay.what.clone() {
                Question::Delete { id, title } => {
                    let delete = button("delete-it", "Delete", palette)
                        .filled(palette.danger, palette.on_accent)
                        .ring(palette.ink)
                        .font_weight(FontWeight::SEMIBOLD)
                        .px(px(18.0))
                        .when(!stay.leaves, |delete| {
                            delete.on_click(cx.listener(move |this, _, window, cx| {
                                this.close_popover(window, cx);
                                this.delete(&id, window, cx);
                            }))
                        });
                    let what = "Its settings and its saved password are deleted from this PC.";
                    let buttons = vec![cancel, delete];
                    card(format!("Delete {title}?"), what, buttons, palette)
                }
                Question::Unsaved(why) => {
                    let close = button("close-unsaved", "Close without saving", palette).when(
                        !stay.leaves,
                        |close| {
                            close.on_click(cx.listener(|this, _, window, cx| {
                                this.close_unsaved(window, cx);
                            }))
                        },
                    );
                    let again = button("save-and-close", "Try again", palette)
                        .strong(palette)
                        .px(px(18.0))
                        .when(!stay.leaves, |again| {
                            again.on_click(cx.listener(|this, _, window, cx| {
                                this.save_and_close(window, cx);
                            }))
                        });
                    let buttons = vec![cancel, close, again];
                    card("Close without your last changes?", why, buttons, palette)
                }
            };
            let question = opens(&stay, From::Below, question);
            centered()
                .occlude()
                .bg(theme::scrim(0.6 * stay.part))
                .child(self.keeps_focus("delete-focus", question))
                .into_any_element()
        }));
        over
    }

    /// The saved Macs that fit what is typed. Enter shows the first.
    fn finder(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut found = self.found(cx);
        let more = found.len().saturating_sub(FOUND);
        found.truncate(FOUND);
        let rest = match (found.is_empty(), more) {
            (true, _) => Some("No saved Mac has this name or address.".to_owned()),
            (false, 0) => None,
            (false, 1) => Some("1 more. Type more to find it.".to_owned()),
            (false, more) => Some(format!("{more} more. Type more to find them.")),
        };
        let items = found.into_iter().map(|mac| {
            let title = SharedString::from(mac.title().to_owned());
            let address = SharedString::from(mac.address.trim().to_owned());
            let id = SharedString::from(format!("found-{}", mac.id));
            // Two can have the same name.
            let told = format!("{title}, {address}");
            press(id, told, palette)
                .aria_selected(mac.id == self.mac.id)
                .h(px(TALL))
                .px(px(10.0))
                .gap(px(16.0))
                .justify_between()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.clone()),
                )
                .when(address != title, |row| {
                    let address = div().text_color(palette.dim).child(address);
                    row.child(address.min_w_0().max_w(px(200.0)).truncate())
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.go_to(&mac.id, window, cx);
                }))
        });
        let input = Input::new(&self.find).aria_label("Name or address of a saved Mac");
        let input = Styled::h(input, px(TALL)).bg(palette.bg);
        dialog("finder", "Find a saved Mac", palette)
            .top(px(124.0))
            .left(px(SIDE))
            .w(px(440.0))
            .p(px(12.0))
            .child(div().mb(px(8.0)).child(input))
            .children(items)
            .children(rest.map(|rest| {
                label(rest, palette)
                    .id("found-rest")
                    .role(gpui::Role::Status)
                    .px(px(10.0))
                    .py(px(8.0))
            }))
    }

    /// Whoever goes through what is open by keyboard stays in it.
    pub(super) fn keeps_focus<E>(&self, id: impl Into<ElementId>, what: E) -> AnyElement
    where
        E: Element + InteractiveElement + ParentElement + Styled + 'static,
    {
        what.on_key_down(|event, window, cx| {
            match &*event.keystroke.key {
                "down" => window.focus_next(cx),
                "up" => window.focus_prev(cx),
                _ => return,
            }
            cx.stop_propagation();
        })
        .focus_trap(id, &self.inside)
        .into_any_element()
    }
}
