//! What both windows are made of.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, BoxShadow, ClickEvent, Div, ElementId,
    FontWeight, Hsla, Img, IntoElement, MouseButton, ObjectFit, Pixels, Refineable as _,
    RenderOnce, SharedString, Stateful, StyleRefinement, Svg, Toggled, Window, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, relative, svg,
};
use gpui_base::ElementExt as _;

use crate::hint;
use crate::icons::{self, WALLPAPERS};
use crate::motion::{self, Pose, Stay, on, spring, under};
use crate::theme::{self, Palette, mix};

/// How far a button's fill draws in while it is pressed, in pixels.
const GIVES: f32 = 1.5;
/// Around every button, for the ring when it is reached by keyboard.
pub const RING: f32 = 2.0;
/// How much wider than its words a line's fill is, on each side.
pub const OUT: f32 = 10.0;
/// How high a button is, and a line of settings.
pub const TALL: f32 = 44.0;
/// How far a panel is from its place when it starts to open.
const SLIDES: f32 = 10.0;

pub fn icon(path: &'static str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(path)
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// Fills a screen's tile. `index` counts the screens from the main one.
pub fn wallpaper(index: usize, radius: f32) -> Img {
    // The tile clips to a rectangle, so the picture has corners of its own.
    img(WALLPAPERS[index % WALLPAPERS.len()])
        .absolute()
        .inset_0()
        .size_full()
        .object_fit(ObjectFit::Cover)
        .rounded(px(radius))
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

enum Part {
    Icon(&'static str, f32),
    /// Turned by this part of a half turn, as a drop-down's arrow while it is open.
    Arrow(f32, bool),
    Other(AnyElement),
}

/// Every button there is. It lights up under the pointer, gives a little when it is
/// pressed, and its icon moves once. Nothing else in the app does that in another way.
#[derive(IntoElement)]
pub struct Press {
    id: ElementId,
    base: Stateful<Div>,
    parts: Vec<Part>,
    click: Option<OnClick>,
    hint: Option<(SharedString, SharedString)>,
    beside: bool,
    possible: bool,
    is_on: bool,
    /// Its fill at rest, under the pointer, and while what it stands for is on.
    rest: Hsla,
    lit: Hsla,
    chosen: Hsla,
    ink: Hsla,
    ring: Hsla,
}

/// Something to press, with a ring when it is reached by keyboard.
pub fn press(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Press {
    let id = id.into();
    let base = div()
        .id(id.clone())
        .role(gpui::Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(theme::BUTTON_RADIUS)
        .border(px(RING))
        .border_color(gpui::transparent_black())
        .cursor_pointer();
    Press {
        id,
        base,
        parts: Vec::new(),
        click: None,
        hint: None,
        beside: false,
        possible: true,
        is_on: false,
        rest: palette.line.alpha(0.0),
        lit: palette.line.opacity(0.6),
        chosen: palette.accent_soft,
        ink: palette.ink,
        ring: palette.accent,
    }
}

impl Press {
    /// It has a fill of its own.
    pub fn filled(mut self, fill: Hsla, ink: Hsla) -> Self {
        self.rest = fill;
        self.lit = mix(fill, ink, 0.12);
        self.ink = ink;
        self
    }

    /// The one button that matters most in its place.
    pub fn strong(self, palette: &Palette) -> Self {
        let ring = palette.ink;
        let mut this = self.filled(palette.accent, palette.on_accent);
        this.ring = ring;
        this.font_weight(FontWeight::SEMIBOLD)
    }

    /// The color of the ring when it is reached by keyboard, where the usual one is not
    /// to be seen.
    pub fn ring(mut self, ring: impl Into<Hsla>) -> Self {
        self.ring = ring.into();
        self
    }

    /// Its fill under the pointer.
    pub fn lit(mut self, lit: Hsla) -> Self {
        self.lit = lit;
        self
    }

    /// The color of its text and icons.
    pub fn ink(mut self, ink: Hsla) -> Self {
        self.ink = ink;
        self
    }

    /// Whether what it stands for is on, or is the chosen one.
    pub fn chosen(mut self, is_on: bool) -> Self {
        self.is_on = is_on;
        self
    }

    /// It turns something on or off, and shows which it is.
    pub fn switches(self, is_on: bool) -> Self {
        self.role(gpui::Role::Switch)
            .aria_toggled(toggled(is_on))
            .chosen(is_on)
    }

    /// It has the colour of a panel, where it stands on something else.
    pub fn raised(self, palette: &Palette) -> Self {
        self.filled(palette.panel, palette.ink)
    }

    pub fn possible(mut self, possible: bool) -> Self {
        self.possible = possible;
        self
    }

    /// It has a hint, but there is nothing to press.
    pub fn still(mut self) -> Self {
        self.lit = self.rest;
        self.cursor_default()
    }

    /// An icon, which moves in its own way when the pointer comes.
    pub fn icon(mut self, path: &'static str, size: f32) -> Self {
        self.parts.push(Part::Icon(path, size));
        self
    }

    /// The arrow of a drop-down.
    pub fn arrow(mut self, size: f32, is_open: bool) -> Self {
        self.parts.push(Part::Arrow(size, is_open));
        self
    }

    /// Shows this when the pointer rests there, with the keys that do the same. Without a
    /// text there is nothing to show.
    pub fn hint(mut self, text: impl Into<SharedString>, keys: impl Into<SharedString>) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.hint = Some((text, keys.into()));
        }
        self
    }

    /// Its hint goes beside it, as beneath it is the next one to choose.
    pub fn beside(mut self) -> Self {
        self.beside = true;
        self
    }

    pub fn on_click(mut self, does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.click = Some(Box::new(does));
        self
    }
}

impl Styled for Press {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Press {
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Press {}

impl ParentElement for Press {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.parts.extend(elements.into_iter().map(Part::Other));
    }
}

impl RenderOnce for Press {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            mut base,
            parts,
            click,
            hint,
            beside,
            possible,
            is_on,
            rest,
            lit,
            chosen,
            ink,
            ring,
        } = self;
        let touch = window.use_keyed_state(under(&id, "touch"), cx, |_, _| hint::Touch::default());
        let first = parts.iter().find_map(|part| match part {
            Part::Icon(path, _) => Some(*path),
            _ => None,
        });
        let pose = touch.update(cx, |touch, cx| touch.pose(first, window, cx));
        let (over, down) = {
            let touch = touch.read(cx);
            (touch.over && possible, touch.down && possible)
        };
        let touch_pace = motion::TOUCH;
        let over = spring(under(&id, "over"), on(over), touch_pace, window, cx);
        let down = spring(under(&id, "down"), on(down), touch_pace, window, cx);
        let is_on = spring(under(&id, "on"), on(is_on), touch_pace, window, cx);
        let may = spring(under(&id, "may"), on(possible), motion::FADE, window, cx);
        let fill = mix(mix(rest, lit, over), mix(chosen, ink, over * 0.06), is_on);
        if let Some((text, keys)) = hint {
            let says = hint::Says { text, keys, beside };
            hint::offer(&touch, says, window, cx);
        }

        let corners = base.style().corner_radii.clone();
        let shadow = base.style().box_shadow.take();
        let fill = (fill.a > 0.001 || shadow.is_some()).then(|| {
            let mut fill = div().absolute().inset(px(GIVES * down - RING)).bg(fill);
            fill.style().corner_radii.refine(&corners);
            fill.style().box_shadow = shadow;
            fill
        });
        let turned = |is_open: bool, window: &mut Window, cx: &mut App| {
            let turned = spring(under(&id, "turned"), on(is_open), motion::FLIP, window, cx);
            Pose::REST.turned(turned * std::f32::consts::PI)
        };
        let mut children = Vec::with_capacity(parts.len());
        for part in parts {
            children.push(match part {
                Part::Icon(path, size) => icon(path, size, ink)
                    .with_transformation(pose.into_transformation())
                    .into_any_element(),
                Part::Arrow(size, is_open) => icon(icons::CHEVRON, size, ink)
                    .with_transformation(turned(is_open, window, cx).into_transformation())
                    .into_any_element(),
                Part::Other(element) => element,
            });
        }
        let view = window.current_view();
        let [entered, pressed, let_go, away, placed] = std::array::from_fn(|_| touch.clone());
        base.when(may < 1.0, |base| base.opacity(0.45 + 0.55 * may))
            // GPUI cannot tell a screen reader that a button is disabled.
            .when(!possible, |base| {
                base.cursor_default().aria_description("Not available now")
            })
            .text_color(ink)
            .focus_visible(move |style| style.border_color(ring))
            .children(fill)
            .children(children)
            .on_prepaint(move |bounds, _, cx| {
                // Read by the hint in the next frame, so nothing has to be drawn for it.
                placed.update(cx, |touch, _| touch.place = bounds);
            })
            .on_hover(move |over, window, cx| hint::entered(&entered, *over, view, window, cx))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                hint::pressed(&pressed, true, cx);
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                hint::pressed(&let_go, false, cx);
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                if away.read(cx).down {
                    hint::pressed(&away, false, cx);
                }
            })
            .when_some(click.filter(|_| possible), |base, click| {
                base.on_click(move |event, window, cx| click(event, window, cx))
            })
    }
}

/// One of a few, side by side.
pub struct Choice {
    pub label: SharedString,
    /// What it does, for the hint.
    pub does: SharedString,
    pub possible: bool,
}

impl Choice {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            does: SharedString::default(),
            possible: true,
        }
    }

    pub fn does(mut self, does: impl Into<SharedString>) -> Self {
        self.does = does.into();
        self
    }

    pub fn possible(mut self, possible: bool) -> Self {
        self.possible = possible;
        self
    }
}

type OnChoose = std::rc::Rc<dyn Fn(&usize, &mut Window, &mut App)>;

/// A few to choose one of, side by side. What marks the chosen one slides to the next.
#[derive(IntoElement)]
pub struct Choices {
    id: ElementId,
    all: Vec<Choice>,
    chosen: usize,
    palette: Palette,
    choose: OnChoose,
}

/// `choose` is told which one was pressed, also if that is the chosen one already.
pub fn choices(
    id: impl Into<ElementId>,
    all: Vec<Choice>,
    chosen: usize,
    palette: &Palette,
    choose: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Choices {
    Choices {
        id: id.into(),
        all,
        chosen,
        palette: *palette,
        choose: std::rc::Rc::new(choose),
    }
}

/// Where the options are on their track, as they were last drawn: from where to where,
/// as parts of its width.
#[derive(Default)]
struct Places {
    track: gpui::Bounds<Pixels>,
    options: Vec<(f32, f32)>,
}

impl RenderOnce for Choices {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            all,
            chosen,
            palette,
            choose,
        } = self;
        let places = window.use_keyed_state(under(&id, "places"), cx, |_, _| Places::default());
        let pill = places.read(cx).options.get(chosen).copied();
        let pill = pill.map(|(from, to)| {
            let x = spring(under(&id, "x"), from, motion::SLIDE, window, cx);
            let w = spring(under(&id, "w"), to - from, motion::SLIDE, window, cx);
            div()
                .absolute()
                .top(px(3.0))
                .bottom(px(3.0))
                .left(relative(x))
                .w(relative(w))
                .rounded(px(7.0))
                .bg(palette.accent_soft)
        });
        let count = all.len();
        let options = all.into_iter().enumerate().map(|(index, choice)| {
            let (choose, places) = (std::rc::Rc::clone(&choose), places.clone());
            let option = press(index, choice.label.clone(), &palette)
                .role(gpui::Role::RadioButton)
                .aria_toggled(toggled(chosen == index))
                .flex_grow(1.0)
                .h(px(TALL))
                .px(px(3.0))
                .rounded(px(7.0))
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .whitespace_nowrap()
                .possible(choice.possible)
                // What marks it stays to be seen under the pointer.
                .when(chosen == index, |option| {
                    option.lit(palette.ink.alpha(0.06))
                })
                .hint(choice.does, "")
                .child(choice.label)
                .on_click(move |_, window, cx| choose(&index, window, cx));
            // Its place is outside the button, which draws in while it is pressed.
            div()
                .flex()
                .flex_grow(1.0)
                .on_prepaint(move |bounds, window, cx| {
                    let moved = places.update(cx, |places, _| {
                        let track = places.track;
                        let part = |x: Pixels| (x - track.left()) / track.size.width.max(px(1.0));
                        let now = (part(bounds.left()), part(bounds.right()));
                        places.options.resize(count, (0.0, 0.0));
                        let was = std::mem::replace(&mut places.options[index], now);
                        (was.0 - now.0).abs() + (was.1 - now.1).abs() > 1e-3
                    });
                    if moved {
                        window.request_animation_frame();
                    }
                })
                .child(option)
        });
        let placed = places.clone();
        div()
            .id(id)
            .role(gpui::Role::RadioGroup)
            .relative()
            .flex()
            .gap(px(2.0))
            .p(px(3.0))
            // First, as what follows is measured on it.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(10.0))
                    .bg(palette.bg)
                    .on_prepaint(move |bounds, _, cx| {
                        placed.update(cx, |places, _| places.track = bounds);
                    }),
            )
            .children(pill)
            .children(options)
    }
}

/// Something that is on or off, on its own.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    is_on: bool,
    palette: Palette,
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.palette;
        let along = spring(
            under(&self.id, "switch"),
            on(self.is_on),
            motion::FLIP,
            window,
            cx,
        );
        let is_on = along.clamp(0.0, 1.0);
        div()
            .flex_none()
            .relative()
            .w(px(40.0))
            .h(px(24.0))
            .rounded_full()
            .bg(mix(palette.line, palette.accent, is_on))
            .child(
                div()
                    .absolute()
                    .top(px(4.0))
                    .left(px(4.0 + 16.0 * along))
                    .size(px(16.0))
                    .rounded_full()
                    .bg(mix(palette.ink, palette.on_accent, is_on)),
            )
    }
}

/// A button that is a line among others. Its fill is wider than its words, which align
/// with what is above.
pub fn row(button: Press) -> Press {
    button
        .h(px(TALL))
        .mx(px(-OUT))
        .px(px(OUT - RING))
        .whitespace_nowrap()
}

/// Something to turn on or off. What it does is its hint, unless the name says it all.
pub fn switch_row(
    id: &'static str,
    label: &'static str,
    does: impl Into<SharedString>,
    is_on: bool,
    palette: &Palette,
) -> Press {
    let does = does.into();
    let aria = match does.is_empty() {
        true => SharedString::from(label),
        false => format!("{label}. {does}").into(),
    };
    let switch = Switch {
        id: id.into(),
        is_on,
        palette: *palette,
    };
    row(press(id, aria, palette))
        .role(gpui::Role::Switch)
        .aria_toggled(toggled(is_on))
        .justify_between()
        .gap(px(12.0))
        .hint(does, "")
        .child(label)
        .child(switch)
}

/// One line of a drop-down, with a tick if it is the chosen one.
pub fn menu_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    is_on: bool,
    palette: &Palette,
) -> Press {
    let label = label.into();
    let id = id.into();
    let tick = Tick {
        id: id.clone(),
        is_on,
        color: palette.ink,
    };
    press(id, label.clone(), palette)
        .role(gpui::Role::MenuItemRadio)
        .aria_toggled(toggled(is_on))
        .justify_between()
        .h(px(TALL))
        .px(px(12.0 - RING))
        .gap(px(18.0))
        .font_weight(FontWeight::MEDIUM)
        .child(div().min_w_0().truncate().child(label))
        .child(tick)
}

/// Says which one is chosen.
#[derive(IntoElement)]
struct Tick {
    id: ElementId,
    is_on: bool,
    color: Hsla,
}

impl RenderOnce for Tick {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let there = spring(
            under(&self.id, "tick"),
            on(self.is_on),
            motion::FLIP,
            window,
            cx,
        );
        let pose = Pose::REST.scaled(0.6 + 0.4 * there);
        icon(icons::CHECK, 18.0, self.color)
            .opacity(there.clamp(0.0, 1.0))
            .with_transformation(pose.into_transformation())
    }
}

/// Which side a panel comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    Above,
    Below,
}

/// A light that goes over something while the Mac is asked, for as long as that takes.
pub fn sweep(palette: &Palette, cx: &App) -> AnyElement {
    let light = palette.accent_soft;
    let band = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(0.24))
        .bg(linear_gradient(
            90.0,
            linear_color_stop(light.opacity(0.0), 0.0),
            linear_color_stop(light, 1.0),
        ));
    if cx.reduce_motion() {
        return div().into_any_element();
    }
    let round = Animation::new(Duration::from_millis(2200)).repeat();
    band.with_animation("sweep", round, |band, part| {
        let along = (1.0 - (part * std::f32::consts::TAU).cos()) / 2.0;
        band.left(relative(0.76 * along))
    })
    .into_any_element()
}

/// What opens over a window, and leaves it again: every drop-down, notice and question
/// comes and goes like this. `T` is what is in it, which stays until it is gone.
pub fn opens<T, E: Styled + ParentElement + FluentBuilder>(
    stay: &Stay<T>,
    from: From,
    panel: E,
) -> E {
    let way = SLIDES * (1.0 - stay.part);
    let way = match from {
        From::Above => -way,
        From::Below => way,
    };
    panel
        .opacity(stay.part)
        .mt(px(way))
        .mb(px(-way))
        // On its way out, it takes no more clicks.
        .when(stay.leaves, |panel| panel.child(shield()))
}

/// One of several notices. The others make room for it, and close the gap again.
#[derive(IntoElement)]
pub struct Slot {
    id: ElementId,
    part: f32,
    gap: f32,
    child: AnyElement,
}

pub fn slot<T, E: Styled + ParentElement + FluentBuilder + IntoElement>(
    id: ElementId,
    stay: &Stay<T>,
    gap: f32,
    child: E,
) -> Slot {
    let (part, leaves) = (stay.part, stay.leaves);
    let child = child.when(leaves, |child| child.child(shield()));
    let child = child.into_any_element();
    Slot {
        id,
        part,
        gap,
        child,
    }
}

impl RenderOnce for Slot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let high = window.use_keyed_state(under(&self.id, "high"), cx, |_, _| 0.0_f32);
        let is = *high.read(cx);
        let pace = motion::OPEN.in_pixels().travels(self.part == 1.0);
        let tall = spring(under(&self.id, "tall"), is, pace, window, cx);
        let child = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(-SLIDES * (1.0 - self.part)))
            .opacity(self.part)
            .on_prepaint(move |bounds, window, cx| {
                let now = f32::from(bounds.size.height);
                let was = high.update(cx, |high, _| std::mem::replace(high, now));
                if was != now {
                    window.request_animation_frame();
                }
            })
            .child(self.child);
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px((tall + self.gap) * self.part))
            .child(child)
    }
}

/// A line among others that comes and goes. What is beneath makes room for it.
#[derive(IntoElement)]
pub struct Fold {
    id: ElementId,
    is_there: bool,
    child: AnyElement,
}

pub fn fold(id: impl Into<ElementId>, is_there: bool, child: impl IntoElement) -> Fold {
    Fold {
        id: id.into(),
        is_there,
        child: child.into_any_element(),
    }
}

impl RenderOnce for Fold {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let there = spring(
            under(&self.id, "there"),
            on(self.is_there),
            motion::OPEN,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let high = window.use_keyed_state(under(&self.id, "high"), cx, |_, _| 0.0_f32);
        let is = *high.read(cx);
        let child = div()
            .on_prepaint(move |bounds, window, cx| {
                let now = f32::from(bounds.size.height);
                let was = high.update(cx, |high, _| std::mem::replace(high, now));
                if there < 1.0 && was != now {
                    window.request_animation_frame();
                }
            })
            .child(self.child);
        // The fill of a line is wider than its words, and is not cut off.
        let line = div().relative().flex_none().mx(px(-OUT)).px(px(OUT));
        match there {
            0.0 => line,
            1.0 => line.child(child),
            _ => line
                .h(px(is * there))
                .overflow_hidden()
                .opacity(motion::ramp(there, 0.3, 1.0))
                .child(child)
                .when(!self.is_there, |line| line.child(shield())),
        }
    }
}

/// A question or a word that stands in the middle, over all else.
pub fn card(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    buttons: Vec<Press>,
    palette: &Palette,
) -> Div {
    let title = title.into();
    div()
        .occlude()
        .w(px(420.0))
        .max_w_full()
        .p(px(24.0))
        .rounded(theme::PANEL_RADIUS)
        .bg(palette.panel)
        .shadow(shadow(palette.shadow, 18.0, 44.0))
        .text_color(palette.ink)
        .child(
            div()
                .text_size(px(20.0))
                .line_height(px(28.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(div().mt(px(8.0)).text_color(palette.dim).child(text.into()))
        .when(!buttons.is_empty(), |card| {
            card.child(
                div()
                    .mt(px(22.0))
                    .flex()
                    // Buttons with long names go below each other in a narrow window.
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.0))
                    .children(buttons),
            )
        })
}

/// A button with words, as high as all are.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: &Palette,
) -> Press {
    let label = label.into();
    press(id, label.clone(), palette)
        .h(px(TALL))
        .px(px(16.0 - RING))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(label)
}

/// A button that is only an icon. What it is called is not to be seen.
pub fn icon_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    path: &'static str,
    palette: &Palette,
) -> Press {
    press(id, label, palette).size(px(TALL)).icon(path, 20.0)
}

/// A button with an icon before its words, which have to be added.
pub fn tool(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    path: &'static str,
    palette: &Palette,
) -> Press {
    press(id, label, palette)
        .h(px(TALL))
        .px(px(12.0))
        .gap(px(9.0))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .icon(path, 20.0)
}

/// How wide a text is that has one line.
pub fn text_width(
    text: &SharedString,
    size: f32,
    weight: FontWeight,
    window: &Window,
    cx: &App,
) -> f32 {
    let mut style = window.text_style();
    style.font_family = gpui_component::Theme::global(cx).font_family.clone();
    style.font_weight = weight;
    let run = style.to_run(text.len());
    let line = window
        .text_system()
        .shape_line(text.clone(), px(size), &[run], None);
    line.width().into()
}

/// All that is in a window, and how it writes.
pub fn root(palette: &Palette, cx: &App) -> Div {
    div()
        .size_full()
        .font_family(gpui_component::Theme::global(cx).font_family.clone())
        .text_size(px(15.0))
        .line_height(relative(1.4))
        .text_color(palette.ink)
}

/// Fills its parent, with what is in it in the middle.
pub fn centered() -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
}

/// Lies over its parent, and nothing in that gets the mouse.
pub fn shield() -> Div {
    div().absolute().inset_0().occlude()
}

/// What opens in a window for a while, with the colour of a panel.
pub fn surface(radius: Pixels, palette: &Palette) -> Div {
    div()
        .occlude()
        .rounded(radius)
        .border_1()
        .border_color(palette.line)
        .bg(palette.panel)
        .shadow(shadow(palette.shadow, 18.0, 44.0))
}

/// What stands over the window. Nothing under it gets the mouse.
pub fn floating(palette: &Palette) -> Div {
    div()
        .occlude()
        .border_1()
        .border_color(palette.line)
        .rounded(theme::BAR_RADIUS)
        .bg(palette.bg)
        .shadow(shadow(gpui::rgba(0x0a122080).into(), 14.0, 34.0))
}

/// The name of what is beneath, small.
pub fn label(text: impl IntoElement, palette: &Palette) -> Div {
    div()
        .text_size(px(13.0))
        .line_height(px(18.0))
        .text_color(palette.dim)
        .child(text)
}

pub fn shadow(color: Hsla, down: f32, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.0), px(down), color).blur_radius(px(blur))]
}

/// How much of something is done, as a thin line that fills up.
pub fn meter(part: f32, palette: &Palette) -> Div {
    div().h(px(4.0)).rounded_full().bg(palette.line).child(
        div()
            .h_full()
            .w(relative(part.clamp(0.0, 1.0)))
            .rounded_full()
            .bg(palette.accent),
    )
}

pub fn size_text((width, height): (u16, u16)) -> SharedString {
    format!("{width} × {height}").into()
}

pub fn toggled(yes: bool) -> Toggled {
    if yes { Toggled::True } else { Toggled::False }
}
