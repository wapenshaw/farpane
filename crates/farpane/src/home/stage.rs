//! The stage: the Mac's screens, once it has told of them, the virtual one, and the
//! button that connects to the chosen one. A new Mac's sign-in takes their place.

use std::collections::HashMap;

use farpane_session::{Monitor, Stage};
use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, Entity, FontWeight, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, SharedString, Subscription, TextAlign, Window,
    div, prelude::*, px, rgb, rgba,
};
use gpui_component::input::{Input, InputEvent, InputState};

use super::sheet::ADDRESS;
use super::{Home, Screens};
use crate::icons;
use crate::macs::{self, Mac, Picture};
use crate::monitor_names;
use crate::motion::{self, anew, lerp, on, ramp, spring, stay};
use crate::parts::{
    From, Press, TALL, button, centered, icon, label, opens, press, shadow, size_text, sweep,
    switch_row, toggled, wallpaper,
};
use crate::stage_layout::{GAP, MAX_HEIGHT, Slot, Tile, largest_virtual, stage_layout};
use crate::theme::{self, Palette, mix};
use crate::vault;

/// The smallest window. A screen of 1366 × 768 pixels has about 1093 × 566 for windows, at
/// 125% and with a taskbar.
pub(super) const SMALLEST: (f32, f32) = (1080.0, 560.0);
/// How high the title bar is, and the sheet with all settings.
pub(super) const TITLE: f32 = 52.0;
pub(super) const SHEET: f32 = 344.0;
/// How far below its place the sheet is when it is not there.
const DOWN: f32 = SHEET + 40.0;
/// Beside everything in the start window.
pub(super) const SIDE: f32 = 40.0;
/// How far the line that says what goes on is from the window's lower edge.
pub(super) const LINE: f32 = 150.0;
const WIDEST: f32 = 1440.0;
/// How much smaller the stage is above the sheet, if there is room for that.
const SMALLER: f32 = 0.9;
/// The names under it take this much there, and with the sizes below them.
const UNDER: (f32, f32) = (62.0, 94.0);
/// The air around it all in a low window, in one with all of that, and where there is
/// more room.
const AIR: [f32; 3] = [10.0, 24.0, 64.0];
/// The stage there is not narrower than this, so that the names have their room. In a low
/// window its screens are less tall instead.
const NARROW: f32 = 540.0;
/// How wide the field for a screen's name is, if there is room.
const NAME: f32 = 140.0;
/// The sign-in of a new Mac, which is as large as the chosen screen.
const FORM: (f32, f32) = (602.0, 336.0);
/// How far below the window's upper edge it is at least, so that it is below the names.
const FORM_TOP: f32 = 124.0;
/// How far below the stage's floor the buttons are that add the first Mac.
pub(super) const STEPS: f32 = 68.0;
const HELP: &str = "Add a port if it is not 5900.";
/// Unlike a check of the connection, it uses the password.
const LOOK: &str = "Sign in to find screens";
/// Also while Farpane looks for screens by itself, with a saved password.
pub(super) const SIGNING_IN: &str = "Signing in…";
const SMOOTH_IS_MAIN: &str = "Smooth shows only the main monitor, so Standard is chosen now.";

/// How everything in the window is at this moment.
pub(super) struct Now {
    pub palette: Palette,
    /// The window's size.
    pub view: (f32, f32),
    /// How far the sheet with all settings is open.
    pub open: f32,
    pub frame: Frame,
}

impl Now {
    pub fn new(palette: Palette, view: (f32, f32), open: f32) -> Self {
        let frame = Frame::at(view, open);
        Self {
            palette,
            view,
            open,
            frame,
        }
    }

    /// How much is there of what makes room for the sheet.
    pub fn without_sheet(&self) -> f32 {
        1.0 - ramp(self.open, 0.0, 0.32)
    }

    /// How far the sheet is below its place.
    pub fn below(&self) -> f32 {
        (1.0 - self.open) * DOWN
    }
}

/// Where the stage is. The screens stand on its floor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Frame {
    pub left: f32,
    pub width: f32,
    pub floor: f32,
    /// How tall a screen may be, as a part of the width.
    pub most: f32,
}

impl Frame {
    /// Between the Macs' names and the line that says what goes on.
    fn large((width, height): (f32, f32)) -> Self {
        let middle = (height - 34.0) / 2.0;
        let wide = (width - 2.0 * SIDE)
            .min(WIDEST)
            .min((middle - 120.0) / 0.194)
            .min((height / 2.0 - 188.0) / 0.146)
            .max(1.0);
        Self {
            left: (width - wide) / 2.0,
            width: wide,
            floor: middle + 0.146 * wide,
            most: MAX_HEIGHT,
        }
    }

    /// Between the title bar and the sheet.
    fn small(view: (f32, f32)) -> Self {
        let room = view.1 - TITLE - SHEET;
        let under = lerp(UNDER.0, UNDER.1, has_sizes(view.1));
        let air = lerp(AIR[0], AIR[1], has_sizes(view.1))
            + (AIR[2] - AIR[1]) * ramp(view.1, 700.0, 860.0);
        let high = (room - under - air).max(1.0);
        let wide = (Self::large(view).width * SMALLER).min((high / MAX_HEIGHT).max(NARROW));
        let most = (high / wide).min(MAX_HEIGHT);
        let spare = room - most * wide - under;
        Self {
            left: (view.0 - wide) / 2.0,
            width: wide,
            floor: TITLE + 8.0 + spare / 2.0 + most * wide,
            most,
        }
    }

    /// Where the line that says what goes on is, in a window of this height. In a low one,
    /// a new Mac's form and the help under it take its usual place, and there are no tools
    /// below it then.
    pub fn line(&self, height: f32, is_new: bool) -> f32 {
        let usual = height - LINE;
        match is_new {
            true => usual.max(self.form_foot() + 40.0),
            false => usual,
        }
    }

    /// With nothing else in the window, screens this tall, their names and the buttons below
    /// them are together in its middle.
    fn alone(self, height: f32, tall: f32) -> Self {
        let above = (height - tall - STEPS - TALL) / 2.0;
        Self {
            floor: above + tall,
            ..self
        }
    }

    /// The same as [`Self::line`], below those buttons.
    pub fn line_alone(&self, height: f32) -> f32 {
        (height - LINE).max(self.floor + STEPS + TALL + 8.0)
    }

    /// How far down a new Mac's form goes.
    fn form_foot(&self) -> f32 {
        self.floor.max(FORM_TOP + FORM.1)
    }

    fn at(view: (f32, f32), open: f32) -> Self {
        let (large, small) = (Self::large(view), Self::small(view));
        Self {
            left: lerp(large.left, small.left, open),
            width: lerp(large.width, small.width, open),
            floor: lerp(large.floor, small.floor, open),
            most: lerp(large.most, small.most, open),
        }
    }
}

/// The middle and the width of what a screen's name may take, with this gap to the next
/// screen. No name is ever over another. The virtual screen is the last, so that its name
/// may go on to the right.
fn room_for_name(at: Slot, gap: f32, is_last: bool, lit: f32) -> (f32, f32) {
    let middle = at.x + at.w / 2.0;
    let between = gap - 8.0;
    if !is_last {
        return (middle, at.space + between);
    }
    let room = (at.w + between).max(lerp(104.0, NAME, lit));
    let from = (middle - room / 2.0).max(at.x - between / 2.0);
    (from + room / 2.0, room)
}

/// How much of the screens' sizes is there above the sheet, in a window of this height.
/// The screens themselves need the room more.
fn has_sizes(height: f32) -> f32 {
    ramp(height, 600.0, 700.0)
}

#[derive(Default)]
pub(super) struct Motion {
    /// Counts the times screens were found, so that each find slides out anew.
    finds: usize,
    /// The next picture is the first with them.
    arriving: bool,
    pub drag: Option<Drag>,
}

/// Where a drag of the virtual screen's corner began, and its size there.
#[derive(Clone, Copy)]
pub(super) struct Drag {
    from: Point<Pixels>,
    size: (u16, u16),
}

impl Motion {
    pub fn arrive(&mut self) {
        self.finds += 1;
        self.arriving = true;
    }
}

/// The fields for the screens' names, by the monitor's ID. They are there as long as
/// all settings are open. Each keeps its subscription, which saves the name.
pub(super) type ScreenNames = HashMap<u32, (Entity<InputState>, Subscription)>;

/// What one tile on the stage stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Means {
    /// The screens nobody has asked for yet.
    Unknown,
    /// The monitor with this place in the list.
    Monitor(usize),
    Virtual,
}

/// One tile, as it is drawn now.
struct Shown {
    means: Means,
    id: SharedString,
    name: SharedString,
    /// It only shows where screens will be, as there is no Mac yet.
    stands_in: bool,
    chosen: bool,
    /// How far it is on its way to being the chosen one.
    lit: f32,
    there: f32,
    /// Its place in the window. The stage's floor is below it.
    at: Slot,
    top: f32,
}

impl Home {
    /// Where the stage is while there is no Mac, and on the way there and back.
    pub(super) fn place_alone(&self, now: &mut Now, window: &mut Window, cx: &mut Context<Self>) {
        let is_empty = on(self.is_empty(cx));
        let part = spring("alone".into(), is_empty, motion::GLIDE, window, cx);
        if part > 0.0 {
            let (tiles, lead) = self.tiles(&[]);
            let sizes = tiles.iter().map(|(_, tile)| *tile).collect::<Vec<_>>();
            let tall = stage_layout(&sizes, lead, now.frame.most)[lead].h * now.frame.width;
            let alone = now.frame.alone(now.view.1, tall);
            now.frame.floor = lerp(now.frame.floor, alone.floor, part);
        }
    }

    pub(super) fn stage(
        &mut self,
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = &now.palette;
        let Frame {
            left, width, floor, ..
        } = now.frame;
        let is_new = self.adds(cx);
        let foot = now.frame.form_foot();
        let as_form = spring("foot".into(), on(is_new), motion::GLIDE, window, cx);
        let line = div()
            .absolute()
            .left(px(left))
            .top(px(lerp(floor, foot, as_form)))
            .w(px(width))
            .h(px(1.0))
            .bg(palette.line);
        let mut parts = vec![line.into_any_element()];
        if !is_new {
            self.screens(now, &mut parts, window, cx);
        }
        let form = stay("new-mac", is_new.then_some(()), window, cx);
        parts.extend(form.map(|form| {
            let top = foot - FORM.1;
            let place = div()
                .absolute()
                .left(px((now.view.0 - FORM.0) / 2.0))
                .top(px(top))
                .w(px(FORM.0))
                .child(self.sign_in_form(palette, cx))
                .child(
                    div()
                        .absolute()
                        .left(px(-120.0))
                        .right(px(-120.0))
                        .top(px(FORM.1 + 12.0))
                        .text_center()
                        .text_color(palette.dim)
                        .child(
                            "Turn on Screen Sharing on the Mac, in System Settings under \
                             General, Sharing. The Mac's local name is there too.",
                        ),
                );
            opens(&form, From::Below, place).into_any_element()
        }));
        parts
    }

    /// The tiles, from the back to the front, and their names.
    fn screens(
        &mut self,
        now: &Now,
        parts: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Frame {
            left, width, floor, ..
        } = now.frame;
        let known = self.seen().known().to_vec();
        let (tiles, lead) = self.tiles(&known);
        let sizes = tiles.iter().map(|(_, tile)| *tile).collect::<Vec<_>>();
        let slots = stage_layout(&sizes, lead, now.frame.most);
        let main = known.iter().position(|monitor| monitor.main).unwrap_or(0);
        let from = slots[main].x;
        // Screens that were just found start behind the main one, unseen.
        let arriving = std::mem::take(&mut self.motion.arriving);
        if arriving {
            window.request_animation_frame();
        }
        // Another Mac's screens fade in as a whole.
        let comes = anew("shown-mac", self.mac.id.clone(), window, cx);
        let looking = spring(
            "looks".into(),
            on(self.is_looking()),
            motion::FADE,
            window,
            cx,
        );
        let names = monitor_names::names(&known, &self.mac.monitor_names);
        let dragged = self.motion.drag.is_some();
        let stands_in = self.is_empty(cx);
        let (mut screens, mut labels) = (Vec::new(), Vec::new());
        for (index, ((means, _), slot)) in tiles.iter().zip(slots).enumerate() {
            let means = *means;
            let key = match means {
                Means::Unknown => format!("unknown-{}", self.mac.id),
                Means::Virtual => format!("virtual-{}", self.mac.id),
                Means::Monitor(index) => {
                    format!("{}-{}-{}", self.mac.id, self.motion.finds, known[index].id)
                }
            };
            let hidden = arriving && matches!(means, Means::Monitor(_));
            let pace = motion::GLIDE.travels(!(dragged && means == Means::Virtual));
            let mut follow = |name: &str, to: f32, pace| {
                let id = ElementId::from(SharedString::from(format!("{key}-{name}")));
                spring(id, to, pace, window, cx)
            };
            let at = Slot {
                x: follow("x", if hidden { from } else { slot.x }, pace),
                w: follow("w", slot.w, pace).max(0.0),
                h: follow("h", slot.h, pace).max(0.0),
                space: follow("space", slot.space, pace).max(0.0),
            };
            let there = follow("there", on(!hidden), motion::FADE).clamp(0.0, 1.0);
            let chosen = index == lead;
            let lit = follow("lit", on(chosen), motion::FADE).clamp(0.0, 1.0);
            let name: SharedString = match means {
                Means::Unknown => "Screens on the Mac".into(),
                Means::Virtual => "Virtual screen".into(),
                Means::Monitor(index) => names[index].clone().into(),
            };
            let shown = Shown {
                means,
                id: match means {
                    Means::Unknown => "screens".into(),
                    Means::Virtual => "screen-virtual".into(),
                    Means::Monitor(index) => format!("screen-{index}").into(),
                },
                name,
                stands_in,
                chosen,
                lit,
                there: there * comes,
                at: Slot {
                    x: left + at.x * width,
                    w: at.w * width,
                    h: at.h * width,
                    space: at.space * width,
                },
                top: floor - at.h * width,
            };
            let tile = self.tile(&shown, looking, &known, now, window, cx);
            screens.push(tile);
            labels.extend(self.label(&shown, &known, now, window, cx));
        }
        // The chosen one casts its shadow over the others, but not over the names.
        let lead = screens.remove(lead);
        parts.extend(screens);
        parts.push(lead);
        parts.extend(labels);
    }

    /// What stands on the stage, and which of it is chosen.
    fn tiles(&self, known: &[Monitor]) -> (Vec<(Means, Tile)>, usize) {
        let tile = |(width, height): (u16, u16), is_virtual| Tile {
            width: width.into(),
            height: height.into(),
            is_virtual,
        };
        let mut tiles = Vec::new();
        for (index, monitor) in known.iter().enumerate() {
            tiles.push((Means::Monitor(index), tile(monitor.points, false)));
        }
        if known.is_empty() {
            tiles.push((Means::Unknown, tile((16, 9), false)));
        }
        let main = known.iter().position(|monitor| monitor.main).unwrap_or(0);
        let shown = known.iter().position(|m| Some(m.id) == self.mac.monitor);
        let is_virtual = self.mac.new_screen().is_some();
        let lead = match is_virtual {
            true => tiles.len(),
            false => shown.unwrap_or(main),
        };
        // Not to its own scale until it is chosen, as it has any size.
        let size = match is_virtual {
            true => self.mac.screen_points(),
            false => (16, 9),
        };
        tiles.push((Means::Virtual, tile(size, true)));
        (tiles, lead)
    }

    fn tile(
        &self,
        shown: &Shown,
        looking: f32,
        known: &[Monitor],
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = &now.palette;
        let (means, lit) = (shown.means, shown.lit);
        let layer = || div().absolute().inset_0();
        let round = lerp(10.0, 12.0, lit);
        let mut tile = div()
            .absolute()
            .left(px(shown.at.x))
            .top(px(shown.top))
            .w(px(shown.at.w))
            .h(px(shown.at.h))
            .opacity(shown.there);
        if lit > 0.0 {
            let falls = shadow(palette.shadow.opacity(lit), 18.0, 40.0);
            tile = tile.child(layer().rounded(px(round)).shadow(falls));
        }
        tile = match means {
            Means::Monitor(index) => {
                let (inset, inside) = (lerp(1.0, 5.0, lit), lerp(9.0, 7.0, lit));
                let picture = div()
                    .absolute()
                    .inset(px(inset))
                    .overflow_hidden()
                    .child(
                        wallpaper(macs::beside_main(known, index), inside)
                            .opacity(lerp(0.5, 1.0, lit) * lerp(1.0, 0.3, looking)),
                    )
                    .when(looking > 0.0 && shown.chosen, |picture| {
                        picture.child(div().size_full().opacity(looking).child(sweep(palette, cx)))
                    });
                let edge = palette.line.opacity(1.0 - lit);
                tile.child(layer().rounded(px(round)).bg(palette.bg))
                    .child(picture)
                    .child(layer().rounded(px(round)).border_1().border_color(edge))
            }
            Means::Virtual => tile
                .child(
                    layer()
                        .rounded(px(round))
                        .border_2()
                        .border_dashed()
                        .border_color(palette.dim.opacity(1.0 - lit))
                        .bg(mix(palette.bg, palette.accent_soft, lit)),
                )
                .when(lit < 1.0 && !shown.stands_in, |tile| {
                    let plus = icon(icons::PLUS, 20.0, palette.ink).opacity(1.0 - lit);
                    tile.child(centered().child(plus))
                }),
            Means::Unknown => tile.child(
                layer()
                    .rounded(px(round))
                    .overflow_hidden()
                    .border_2()
                    .border_dashed()
                    .border_color(palette.dim)
                    .bg(palette.panel)
                    // So that it looks like a screen, but not like one that is there.
                    .when(shown.stands_in, |tile| {
                        tile.child(wallpaper(0, round).opacity(0.3))
                    })
                    .when(looking > 0.0, |tile| {
                        tile.child(div().size_full().opacity(looking).child(sweep(palette, cx)))
                    }),
            ),
        };
        if lit > 0.0 && means != Means::Unknown {
            let ring = palette.accent.opacity(lit);
            tile = tile.child(layer().rounded(px(round)).border_2().border_color(ring));
        }
        if shown.stands_in {
            return tile.into_any_element();
        }
        let (name, busy) = (&shown.name, self.attempt.is_some() || self.is_looking());
        if means != Means::Unknown || !shown.chosen {
            // It gives and lights up as every button does.
            let label = match means {
                Means::Unknown => LOOK.into(),
                _ => SharedString::from(format!("{name}, screen")),
            };
            let light = gpui::white().opacity(0.0);
            let ring = if shown.chosen {
                palette.ink
            } else {
                palette.accent
            };
            let cover = press(shown.id.clone(), label, palette)
                .role(gpui::Role::RadioButton)
                .aria_toggled(toggled(shown.chosen))
                .absolute()
                .inset_0()
                .rounded(px(round))
                .filled(light, gpui::white())
                .ring(ring)
                .when(busy || shown.chosen, Press::still)
                .when(means == Means::Unknown, |cover| {
                    let cover = cover.ink(palette.ink).hint(LOOK, "");
                    cover.icon(icons::LOOK_FOR_SCREENS, 24.0)
                })
                .when(!busy, |cover| {
                    cover.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if means == Means::Unknown {
                            return this.look_for_screens(window, cx);
                        }
                        this.choose(means, cx);
                        if event.click_count() == 2 {
                            this.connect(window, cx);
                        }
                    }))
                });
            tile = tile.child(cover);
        }
        if shown.chosen {
            tile = tile
                .child(self.on_the_chosen(shown, looking, now, cx))
                .children(self.connecting(shown, palette, window, cx))
                .children(
                    (means == Means::Virtual && now.without_sheet() > 0.0)
                        .then(|| self.corner(lit * now.without_sheet(), palette, cx)),
                );
        }
        tile.into_any_element()
    }

    /// The button on the chosen screen, which is what the window is for.
    fn on_the_chosen(&self, shown: &Shown, looking: f32, now: &Now, cx: &mut Context<Self>) -> Div {
        let palette = &now.palette;
        let unknown = shown.means == Means::Unknown;
        // What is known of an unseen screen is that it can be used.
        let ready = self.is_ready() || self.is_open(cx);
        let part = match unknown {
            true => 1.0,
            false => 1.0 - looking,
        };
        let part = part * shown.lit * now.without_sheet() * on(self.attempt.is_none());
        if part <= 0.0 {
            return div();
        }
        let connects = match self.is_open(cx) {
            true => "Show",
            false => "Connect",
        };
        let does = match (unknown, ready) {
            (_, true) => {
                let connect = large("connect", connects, palette).child(connects);
                let connect = match shown.means {
                    Means::Monitor(_) => connect
                        .filled(gpui::white(), rgb(0x101318).into())
                        .ring(palette.accent)
                        .shadow(shadow(rgba(0x00000047).into(), 6.0, 18.0)),
                    Means::Unknown | Means::Virtual => connect.strong(palette),
                };
                connect.on_click(cx.listener(|this, _, window, cx| this.connect(window, cx)))
            }
            (true, false) => self.look_button("connect", palette, cx),
            (false, false) => return div(),
        };
        centered().opacity(part).child(does.min_w(px(124.0)))
    }

    /// Asks the Mac which screens it has, for the first time or again.
    fn look_button(&self, id: &'static str, palette: &Palette, cx: &mut Context<Self>) -> Press {
        let label = match self.seen() {
            Screens::Looking(_) => SIGNING_IN,
            Screens::Failed { .. } => "Try again",
            _ => LOOK,
        };
        let looks = large(id, label, palette)
            .gap(px(10.0))
            .icon(icons::LOOK_FOR_SCREENS, 20.0)
            .child(label);
        match self.is_looking() {
            true => looks.filled(palette.accent_soft, palette.ink).still(),
            false => looks
                .strong(palette)
                .on_click(cx.listener(|this, _, window, cx| this.look_for_screens(window, cx))),
        }
    }

    /// What goes on while it connects, over the whole of the chosen screen.
    fn connecting(
        &self,
        shown: &Shown,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let step = self.attempt.as_ref().map(|attempt| step(attempt.stage));
        let step = stay("connecting", step, window, cx)?;
        let has_room = has_room_for_step(shown.at.w, shown.at.h);
        let cancel = button("cancel", "Cancel", palette)
            .filled(gpui::white().opacity(0.18), gpui::white())
            .ring(gpui::white())
            .px(px(22.0))
            .font_weight(FontWeight::SEMIBOLD)
            .when(!step.leaves, |cancel| {
                cancel.on_click(cx.listener(|this, _, _, cx| {
                    this.attempt = None;
                    cx.notify();
                }))
            });
        let over = centered()
            .occlude()
            .flex_col()
            .gap(px(18.0))
            .m(px(5.0))
            .rounded(px(7.0))
            .bg(rgba(0x0e1228c7))
            .opacity(step.part)
            .text_color(gpui::white())
            .when(has_room, |over| {
                over.child(
                    div()
                        .id("step")
                        .role(gpui::Role::Status)
                        .text_size(px(20.0))
                        .line_height(px(28.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(step.what),
                )
            })
            .child(cancel);
        Some(over)
    }

    /// The name and the size under a tile. With all settings open, the name is a field.
    fn label(
        &mut self,
        shown: &Shown,
        known: &[Monitor],
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = now.palette;
        let ink = mix(palette.dim, palette.ink, shown.lit);
        let gap = GAP * now.frame.width;
        let (middle, room) = room_for_name(shown.at, gap, shown.means == Means::Virtual, shown.lit);
        let line = |wide: f32, down: f32| {
            div()
                .absolute()
                .left(px(middle - wide / 2.0))
                .top(px(now.frame.floor + down))
                .w(px(wide))
                .opacity(shown.there)
        };
        let is_field = ramp(now.open, 0.35, 0.9);
        let wide = room.min(NAME);
        let field = match shown.means {
            _ if now.open <= 0.0 => None,
            Means::Monitor(index) if known.len() > 1 => {
                let state = self.name_field(known, index, window, cx);
                let field = Input::new(&state).aria_label("Name of this screen");
                let field = Styled::h(field, px(TALL))
                    .text_align(TextAlign::Center)
                    .font_weight(FontWeight::MEDIUM)
                    .bg(palette.panel);
                Some(field.into_any_element())
            }
            Means::Virtual if shown.chosen => {
                let is_on = self.mac.follow_window;
                let does = "The virtual screen takes the size of the window";
                let fits = button("follow-window", "Fit to window", &palette)
                    .raised(&palette)
                    .switches(is_on)
                    .hint(does, "")
                    .w_full()
                    .px(px(6.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(cx, |mac| mac.follow_window = !is_on);
                    }));
                Some(fits.into_any_element())
            }
            _ => None,
        };
        let as_text = if field.is_some() { 1.0 - is_field } else { 1.0 };
        let name = line(room, lerp(0.0, 12.0, now.open))
            .h(px(TALL))
            .flex()
            .items_center()
            .justify_center()
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .opacity(as_text)
                    .child(shown.name.clone()),
            );
        let mut parts = vec![name.into_any_element()];
        parts.extend(field.filter(|_| is_field > 0.0).map(|field| {
            let place = line(wide, 12.0 * now.open);
            place
                .opacity(shown.there * is_field)
                .child(field)
                .into_any_element()
        }));
        let detail: SharedString = match (shown.means, self.seen()) {
            (Means::Monitor(index), _) => size_text(known[index].points),
            (Means::Virtual, _) if shown.chosen => size_text(self.mac.screen_points()),
            (Means::Virtual, _) => "Any size".into(),
            (Means::Unknown, _) if shown.stands_in => "Not connected".into(),
            (Means::Unknown, Screens::NotChecked) => "Not checked yet".into(),
            // The button does not say it, if it connects without waiting for that.
            (Means::Unknown, Screens::Looking(_)) if self.is_ready() => SIGNING_IN.into(),
            (Means::Unknown, _) => "".into(),
        };
        let detail = line(room.max(NAME), lerp(32.0, 58.0, now.open))
            .text_center()
            .text_size(px(13.0))
            .line_height(px(18.0))
            .text_color(palette.dim)
            .whitespace_nowrap()
            .opacity(shown.there * lerp(1.0, has_sizes(now.view.1), now.open))
            .child(detail);
        parts.push(detail.into_any_element());
        parts
    }

    /// The field for a screen's name, which starts with what it is called now.
    fn name_field(
        &mut self,
        known: &[Monitor],
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let monitor = known[index];
        if let Some((state, _)) = self.screen_names.get(&monitor.id) {
            return state.clone();
        }
        let name = monitor_names::names(known, &self.mac.monitor_names).remove(index);
        // What it is called without a name of its own.
        let counted = monitor_names::names(known, &[]).remove(index);
        let state = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let mac = self.mac.id.clone();
        let subscription =
            cx.subscribe_in(&state, window, move |this, state, event, window, cx| {
                // Another Mac may be shown by now.
                if this.mac.id != mac {
                    return;
                }
                let text = state.read(cx).value().trim().to_owned();
                match event {
                    InputEvent::Change => {
                        let own = if text == counted { "" } else { &text };
                        this.change(cx, |mac| monitor_names::set(mac, &monitor, own));
                    }
                    InputEvent::PressEnter { .. } => this.signed_in(window, cx),
                    InputEvent::Blur if text.is_empty() => {
                        let counted = counted.clone();
                        state.update(cx, |state, cx| state.set_value(counted, window, cx));
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                }
            });
        let field = (state.clone(), subscription);
        self.screen_names.insert(monitor.id, field);
        state
    }

    fn choose(&mut self, means: Means, cx: &mut Context<Self>) {
        self.hint = None;
        match means {
            Means::Unknown => {}
            Means::Virtual => {
                if !self.mac.auto && self.mac.picture != Picture::High {
                    self.hint = Some("A virtual screen needs Smooth, so that is on now.".into());
                }
                self.change(cx, Mac::use_virtual_screen);
            }
            Means::Monitor(index) => {
                let Some(monitor) = self.seen().known().get(index).copied() else {
                    return;
                };
                let mut gave_way = false;
                self.change(cx, |mac| gave_way = mac.show_monitor(&monitor));
                if gave_way {
                    self.hint = Some(SMOOTH_IS_MAIN.into());
                }
            }
        }
        cx.notify();
    }

    /// What the virtual screen's size is changed by.
    fn corner(&self, part: f32, palette: &Palette, cx: &mut Context<Self>) -> Div {
        let corner = press(
            "corner",
            "Resize the virtual screen. Use the arrow keys.",
            palette,
        )
        .size(px(TALL))
        .rounded(px(22.0))
        .cursor_nesw_resize()
        .child(
            div()
                .size(px(18.0))
                .rounded_full()
                .border(px(3.0))
                .border_color(palette.bg)
                .bg(palette.accent),
        )
        .when(self.attempt.is_none(), |corner| {
            corner
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.motion.drag = Some(Drag {
                            from: event.position,
                            size: this.mac.screen_points(),
                        });
                        cx.notify();
                    }),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    let step = f32::from(macs::STEP);
                    let (right, up) = match &*event.keystroke.key {
                        "right" => (step, 0.0),
                        "left" => (-step, 0.0),
                        "up" => (0.0, step),
                        "down" => (0.0, -step),
                        _ => return,
                    };
                    let (width, height) = this.mac.screen_points();
                    this.resize(f32::from(width) + right, f32::from(height) + up, cx);
                    cx.stop_propagation();
                }))
        });
        div()
            .absolute()
            .right(px(-22.0))
            .top(px(-22.0))
            .opacity(part)
            .child(corner)
    }

    pub(super) fn drag_corner(
        &mut self,
        event: &MouseMoveEvent,
        stage: Frame,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.motion.drag else {
            return;
        };
        // It was let go outside the window.
        if event.pressed_button != Some(MouseButton::Left) {
            self.motion.drag = None;
            return;
        }
        let scale = f32::from(macs::LARGEST.0) / (largest_virtual(stage.most) * stage.width);
        let moved = event.position - drag.from;
        self.resize(
            f32::from(drag.size.0) + f32::from(moved.x) * scale,
            f32::from(drag.size.1) - f32::from(moved.y) * scale,
            cx,
        );
    }

    fn resize(&mut self, width: f32, height: f32, cx: &mut Context<Self>) {
        let size = macs::screen_size(width, height);
        if size != self.mac.screen_points() {
            self.hint = None;
            self.change(cx, |mac| mac.screen_size = Some(size));
        }
    }

    /// Whether the chosen tile is too small for what goes on while it connects.
    pub(super) fn step_beside_tile(&self, now: &Now) -> Option<&'static str> {
        let attempt = self.attempt.as_ref()?;
        let (tiles, lead) = self.tiles(self.seen().known());
        let sizes = tiles.iter().map(|(_, tile)| *tile).collect::<Vec<_>>();
        let slot = stage_layout(&sizes, lead, now.frame.most)[lead];
        let width = now.frame.width;
        (!has_room_for_step(slot.w * width, slot.h * width)).then(|| step(attempt.stage))
    }

    /// Where a new Mac's address and sign-in are typed.
    fn sign_in_form(&self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let fields = &self.fields;
        let field = |label, state| self.field(label, state, palette, cx);
        let (address, user) = (
            field(ADDRESS, &fields.address),
            field("User on the Mac", &fields.user),
        );
        let password = field("Password", &fields.password);
        div()
            .id("sign-in-form")
            .role(gpui::Role::Form)
            .aria_label("New Mac")
            .h(px(FORM.1))
            .px(px(32.0))
            .py(px(28.0))
            .flex()
            .flex_col()
            .justify_between()
            .rounded(theme::MAIN_RADIUS)
            .bg(palette.panel)
            .child(address.child(self.ways_in(palette, cx)))
            .child(
                div()
                    .flex()
                    .gap(px(16.0))
                    .child(div().flex_1().min_w_0().child(user))
                    .child(div().flex_1().min_w_0().child(password)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().w(px(240.0)).child(self.remember_row(
                        "Remember the password",
                        palette,
                        cx,
                    )))
                    .child(self.look_button("look", palette, cx)),
            )
    }

    /// Under the address of a new Mac, how else it can be filled in.
    fn ways_in(&self, palette: &Palette, cx: &mut Context<Self>) -> Div {
        let small = |id: &'static str, text: &'static str| {
            press(id, text, palette)
                .ink(palette.ink)
                .h(px(32.0))
                .px(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .whitespace_nowrap()
                .child(text)
        };
        let find = small("find-macs", "Find Macs")
            .hint("Macs nearby that share their screen", "")
            .on_click(cx.listener(|this, _, window, cx| this.open_nearby(window, cx)));
        let check = small("check-new", "Check connection")
            .hint("Without signing in", "")
            .possible(!self.mac.address.trim().is_empty())
            .on_click(cx.listener(|this, _, window, cx| this.open_check(window, cx)));
        let file = small("open-file", "Open file…")
            .hint("A Mac that was saved with Share", "")
            .on_click(cx.listener(|this, _, window, cx| this.open_profile(window, cx)));
        div()
            .flex()
            .items_center()
            .child(label(HELP, palette).flex_1())
            .child(find)
            .child(check)
            .child(file.mr(px(-10.0)))
    }

    /// Whether the system keeps the password.
    pub(super) fn remember_row(
        &self,
        label: &'static str,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Press {
        let is_on = self.mac.remember;
        switch_row("remember", label, vault::KEEPER_KEEPS, is_on, palette)
            .on_click(cx.listener(move |this, _, window, cx| this.set_remember(!is_on, window, cx)))
    }
}

/// The button that the window is for, without its words yet.
fn large(id: &'static str, label: &'static str, palette: &Palette) -> Press {
    press(id, label, palette)
        .h(px(52.0))
        .px(px(26.0))
        .rounded(theme::TILE_RADIUS)
        .text_size(px(16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
}

fn has_room_for_step(wide: f32, high: f32) -> bool {
    wide >= 470.0 && high >= 120.0
}

fn step(stage: Stage) -> &'static str {
    match stage {
        Stage::Connecting => "Connecting…",
        Stage::SigningIn => SIGNING_IN,
        Stage::WaitingForPerson => "Waiting for the person at the Mac to agree…",
        Stage::Securing => "Starting encryption…",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USUAL: (f32, f32) = (1240.0, 860.0);
    const LOW: (f32, f32) = (1080.0, 700.0);

    #[test]
    fn the_stage_is_where_the_design_has_it() {
        for (view, width, floor) in [(USUAL, 1160.0, 582.4), (LOW, 1000.0, 479.0)] {
            let large = Frame::at(view, 0.0);
            assert!((large.width - width).abs() < 0.5, "{large:?}");
            assert!((large.floor - floor).abs() < 0.5, "{large:?}");
        }
        for (view, width, floor) in [(USUAL, 900.0, 398.0), (LOW, 547.0, 258.0)] {
            let small = Frame::at(view, 1.0);
            assert!((small.width - width).abs() < 0.5, "{small:?}");
            assert!((small.floor - floor).abs() < 0.5, "{small:?}");
        }
    }

    /// Also below the small stage, where they are fields.
    #[test]
    fn no_name_is_over_another() {
        let screen = |width, height| Tile {
            width,
            height,
            is_virtual: false,
        };
        let (wide, tall) = (screen(2560, 1440), screen(1080, 1920));
        let virtual_screen = Tile {
            is_virtual: true,
            ..screen(1280, 720)
        };
        let sets = [vec![wide], vec![wide, tall], vec![tall, wide, tall]];
        for height in (SMALLEST.1 as u16..=1200).step_by(20) {
            for (set, open) in sets.iter().flat_map(|set| [(set, 0.0), (set, 1.0)]) {
                let tiles = [set.as_slice(), &[virtual_screen]].concat();
                let stage = Frame::at((SMALLEST.0, height.into()), open);
                for lead in 0..tiles.len() {
                    let mut ends = f32::MIN;
                    for (index, slot) in stage_layout(&tiles, lead, stage.most)
                        .into_iter()
                        .enumerate()
                    {
                        let at = Slot {
                            x: slot.x * stage.width,
                            w: slot.w * stage.width,
                            h: slot.h * stage.width,
                            space: slot.space * stage.width,
                        };
                        let lit = on(index == lead);
                        let is_last = tiles[index].is_virtual;
                        let (middle, room) = room_for_name(at, GAP * stage.width, is_last, lit);
                        let what = format!("{height} {open} {lead} {index}");
                        assert!(middle - room / 2.0 >= ends - 0.01, "{what}");
                        assert!(
                            room >= if index == lead { NAME } else { 70.0 },
                            "{what}: {room}"
                        );
                        ends = middle + room / 2.0;
                    }
                }
            }
        }
    }

    #[test]
    fn the_stage_has_its_room_in_every_window() {
        for width in (SMALLEST.0 as u16..=3840).step_by(40) {
            for height in (SMALLEST.1 as u16..=2160).step_by(20) {
                let view = (width as f32, height as f32);
                let large = Frame::at(view, 0.0);
                assert!(large.left >= SIDE - 0.1);
                assert!(large.floor - MAX_HEIGHT * large.width >= 116.0, "{view:?}");
                assert!(large.floor + 50.0 <= view.1 - LINE, "{view:?}");
                let small = Frame::at(view, 1.0);
                assert!(small.floor - small.most * small.width >= TITLE, "{view:?}");
                let names = lerp(56.0, 76.0, has_sizes(view.1));
                assert!(small.floor + names <= view.1 - SHEET, "{view:?}");
                assert!(small.width <= large.width);
                // So that the names can still be typed in.
                assert!(small.width >= NARROW, "{view:?}");

                assert!(large.form_foot() - FORM.1 >= 120.0, "{view:?}");
                let sizes = [(16, 9, false), (16, 9, true)];
                let sizes = sizes.map(|(width, height, is_virtual)| Tile {
                    width,
                    height,
                    is_virtual,
                });
                let tall = stage_layout(&sizes, 0, large.most)[0].h * large.width;
                let alone = large.alone(view.1, tall);
                let (above, foot) = (alone.floor - tall, alone.floor + STEPS + TALL);
                assert!((above - (view.1 - foot)).abs() < 0.1, "{view:?}");
                assert!(above >= TITLE + 40.0, "{view:?}");
                let line = alone.line_alone(view.1);
                assert!(line >= foot && line + TALL + 8.0 <= view.1, "{view:?}");

                let line = large.line(view.1, true);
                assert!(large.form_foot() + 34.0 < line, "{view:?}");
                assert!(line + TALL + 12.0 <= view.1, "{view:?}");
            }
        }
    }
}
