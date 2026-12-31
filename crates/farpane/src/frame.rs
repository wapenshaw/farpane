//! The frame of a window where the desktop leaves it to the program, as GNOME on Wayland
//! does: the caption, which the start window and a Mac's window share, and the room that a
//! Mac's window then has for its picture. Where the desktop draws the frame, and on
//! Windows, which keeps its own title bar in the start window, nothing is added.

#[cfg(not(windows))]
use gpui::MouseButton;
use gpui::{
    AnyElement, App, Bounds, Decorations, Div, Global, Pixels, Point, Size, Window,
    WindowControlArea, point, prelude::*, px, rgb, size,
};

#[cfg(not(windows))]
use crate::parts::icon;
use crate::parts::{Press, press};
use crate::theme::Palette;

/// How high the title bar of a Mac's window is.
pub const BAR: f32 = 36.0;

/// The margin beside and below the picture. The edges that resize the window reach this
/// far inside it, where a press would reach the Mac as well.
const EDGE: f32 = 4.0;

/// Set by a test, whose windows always have a frame of the desktop's.
#[cfg_attr(not(test), allow(dead_code, reason = "only tests say otherwise"))]
pub struct Framed(pub bool);

impl Global for Framed {}

/// Whether a Mac's window draws its own frame now. A full screen has none.
pub fn is_ours(window: &Window, cx: &App) -> bool {
    let left_to_us = cx.try_global::<Framed>().map_or_else(
        || matches!(window.window_decorations(), Decorations::Client { .. }),
        |framed| framed.0,
    );
    left_to_us && !window.is_fullscreen()
}

/// Where in the window `window_border` puts what it holds: inside the shadow, and the
/// line of one pixel that it draws on each side that has one. Where things are measured
/// is in the window, and where they are drawn is in there. Nothing where the desktop
/// draws the frame.
pub fn origin(window: &Window) -> Point<Pixels> {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return Point::default();
    };
    let shadow = gpui_component::window_paddings(window);
    let line = |tiled: bool| px(if tiled { 0.0 } else { 1.0 });
    point(
        shadow.left + line(tiling.left),
        shadow.top + line(tiling.top),
    )
}

/// The room for the picture in a frame of our own, before it has been laid out once.
pub fn room_at_first(window: &Window) -> Bounds<Pixels> {
    let [left, right, bottom] = margins(window);
    let inside = self::origin(window);
    let origin = point(inside.x + left, inside.y + px(BAR));
    let view = window.viewport_size();
    // As much is kept on the far side as on the near one.
    let width = view.width - origin.x - right - inside.x;
    let height = view.height - origin.y - bottom - inside.y;
    Bounds::new(origin, size(width.max(px(0.0)), height.max(px(0.0))))
}

/// The margins left, right and below. A side that lies against the screen resizes nothing.
pub fn margins(window: &Window) -> [Pixels; 3] {
    let tiling = match window.window_decorations() {
        Decorations::Client { tiling } => tiling,
        Decorations::Server => Default::default(),
    };
    [tiling.left, tiling.right, tiling.bottom].map(|tiled| match tiled {
        true => px(0.0),
        false => px(EDGE),
    })
}

/// How much larger than its picture a window has to be at first, as `room_at_first` leaves
/// that much around the room for it. Nothing where the desktop draws the frame.
pub fn around(window: &Window, cx: &App) -> Size<Pixels> {
    if !is_ours(window, cx) {
        return Size::default();
    }
    let [left, right, bottom] = margins(window);
    let inside = self::origin(window);
    size(
        left + right + inside.x * 2.0,
        px(BAR) + bottom + inside.y * 2.0,
    )
}

/// By which a Linux desktop finds the name and the icon of a window: that of the desktop file,
/// which a Flatpak has to name after itself.
pub fn app_id() -> String {
    std::env::var("FLATPAK_ID").unwrap_or_else(|_| "farpane".into())
}

pub fn on_wayland(cx: &App) -> bool {
    cx.compositor_name() == "Wayland"
}

/// Do this once the window is on the screen, on Wayland. Before that KWin takes a wish for
/// the full screen but leaves the window as small as it is, and its scale is not known.
pub fn once_shown(window: &Window, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    // What is drawn for the first of these frames is what the desktop then shows.
    window.on_next_frame(|window, _| window.on_next_frame(then));
}

/// The size of a display on Wayland. GPUI tells it as if the scale were a whole number, the
/// next one up: a display of 1920 × 1200 pixels at 150% as 960 × 600, and not 1280 × 800.
fn true_size(told: Size<Pixels>, scale: f32) -> Size<Pixels> {
    told.map(|side| side * (scale.ceil() / scale))
}

/// Make a window on Wayland smaller that is larger than this share of its display, as KWin
/// leaves it reaching off the screen. Elsewhere it is seen to before a window opens.
pub fn fit(window: &mut Window, share: f32, cx: &App) {
    let Some(display) = window.display(cx) else {
        return;
    };
    if window.is_fullscreen() || window.is_maximized() {
        return;
    }
    let now = window.viewport_size();
    let most = true_size(display.bounds().size, window.scale_factor()).map(|side| side * share);
    let fits = size(now.width.min(most.width), now.height.min(most.height));
    if fits != now {
        window.resize(fits);
    }
}

/// The size that a window has to get back as it leaves the full screen. A Wayland desktop
/// may leave the choice to the program, as weston does, and GPUI 0.3.0 then keeps the size
/// of the full screen. Windows and X11 see to it themselves.
#[cfg(any(not(windows), test))]
#[derive(Debug, Default)]
pub struct Windowed {
    /// The last size that was neither full screen nor maximized.
    size: Option<Size<Pixels>>,
    /// The size of the full screen, while it is one.
    full: Option<Size<Pixels>>,
}

#[cfg(any(not(windows), test))]
impl Windowed {
    pub fn new(size: Size<Pixels>) -> Self {
        Self {
            size: Some(size),
            full: None,
        }
    }

    /// The window changed, and is `now` this large. Returns the size to give it, if it has
    /// left the full screen and stayed as large as that.
    pub fn seen(&mut self, full: bool, maximized: bool, now: Size<Pixels>) -> Option<Size<Pixels>> {
        if full {
            self.full = Some(now);
            return None;
        }
        let left = self.full.take();
        // A maximized window gets its size from the desktop.
        if maximized {
            return None;
        }
        if left == Some(now) && self.size.is_some_and(|size| size != now) {
            return self.size;
        }
        self.size = Some(now);
        None
    }
}

/// Minimize, maximize and close. Windows does what they are for by itself, so `close`
/// is for elsewhere, where it must ask what the window's own closing asks.
pub fn buttons(
    window: &Window,
    height: f32,
    palette: &Palette,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> [AnyElement; 3] {
    let control = |id: &'static str, area, glyph: &'static str| {
        let control = press(id, id, palette)
            .w(px(46.0))
            .h(px(height))
            .rounded_none()
            .cursor_default()
            .tab_stop(false)
            .font_family("Segoe MDL2 Assets")
            .text_size(px(10.0))
            .window_control_area(area)
            // The letters of that font are Windows' own.
            .children(cfg!(windows).then_some(glyph));
        match id {
            "Close" => control
                .lit(rgb(0xc42b1c).into())
                .hover(|style| style.text_color(gpui::white())),
            _ => control,
        }
    };
    let (max, glyph) = match window.is_maximized() {
        true => ("Restore", "\u{e923}"),
        false => ("Maximize", "\u{e922}"),
    };
    let minimize = control("Minimize", WindowControlArea::Min, "\u{e921}");
    let maximize = control(max, WindowControlArea::Max, glyph);
    let closes = control("Close", WindowControlArea::Close, "\u{e8bb}");
    [
        does(
            minimize,
            "icons/window-minimize.svg",
            palette,
            |window, _| window.minimize_window(),
        ),
        does(
            maximize,
            "icons/window-maximize.svg",
            palette,
            |window, _| {
                window.zoom_window();
            },
        ),
        does(closes, "icons/window-close.svg", palette, close),
    ]
}

/// Windows itself does what a button over such an area is for.
#[cfg(windows)]
fn does(
    button: Press,
    _: &'static str,
    _: &Palette,
    _: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    button.into_any_element()
}

#[cfg(not(windows))]
fn does(
    button: Press,
    picture: &'static str,
    palette: &Palette,
    act: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    button
        .child(icon(picture, 14.0, palette.ink))
        .on_click(move |_, window, cx| act(window, cx))
        .into_any_element()
}

/// Moves the window with a press on the bar, and fills the screen with two. Windows
/// does so itself.
#[cfg(windows)]
pub fn drags(area: Div, _: bool) -> Div {
    area
}

#[cfg(not(windows))]
pub fn drags(area: Div, ours: bool) -> Div {
    area.when(ours, |area| {
        area.on_mouse_down(MouseButton::Left, |event, window, _| {
            match event.click_count {
                2 => window.zoom_window(),
                _ => window.start_window_move(),
            }
        })
    })
}

/// Say once, for who reads the log of a Linux PC, how a window came out. `seen` is what
/// was last said of it: whether it draws its own frame.
#[cfg(not(windows))]
pub fn note(window: &Window, cx: &App, seen: &mut Option<bool>) {
    let ours = matches!(window.window_decorations(), Decorations::Client { .. });
    if seen.replace(ours) == Some(ours) {
        return;
    }
    let (view, scale) = (window.viewport_size(), window.scale_factor());
    let (wide, high) = (f32::from(view.width), f32::from(view.height));
    let adapter = window.gpu_specs().map(|specs| specs.device_name);
    log::info!(
        "window: {}, scale {scale}, {wide:.0}x{high:.0} logical, {:.0}x{:.0} physical, \
         graphics {}",
        cx.compositor_name(),
        wide * scale,
        high * scale,
        adapter.as_deref().unwrap_or("unknown"),
    );
    if ours {
        log::info!("the window draws its own frame");
    }
}

#[cfg(windows)]
pub fn note(_: &Window, _: &App, _: &mut Option<bool>) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(width: f32, height: f32) -> Size<Pixels> {
        size(px(width), px(height))
    }

    /// The desktop leaves the size to the program, so the window stays as large as the
    /// screen until it gets its own size back.
    #[test]
    fn a_window_that_stays_as_large_as_the_screen_gets_its_size_back() {
        let mut windowed = Windowed::new(of(800.0, 600.0));
        assert_eq!(windowed.seen(false, false, of(900.0, 700.0)), None);
        assert_eq!(windowed.seen(true, false, of(1920.0, 1080.0)), None);
        let back = windowed.seen(false, false, of(1920.0, 1080.0));
        assert_eq!(back, Some(of(900.0, 700.0)));
        assert_eq!(windowed.seen(false, false, of(900.0, 700.0)), None);
    }

    #[test]
    fn a_display_between_two_whole_scales_is_larger_than_it_is_told() {
        for (told, scale, really) in [
            (of(1920.0, 1200.0), 1.0, of(1920.0, 1200.0)),
            (of(960.0, 600.0), 1.5, of(1280.0, 800.0)),
            (of(960.0, 540.0), 1.25, of(1536.0, 864.0)),
            (of(1920.0, 1080.0), 2.0, of(1920.0, 1080.0)),
        ] {
            assert_eq!(true_size(told, scale), really, "{scale}");
        }
    }

    #[test]
    fn a_size_that_the_desktop_chooses_stays() {
        let mut windowed = Windowed::new(of(800.0, 600.0));
        windowed.seen(true, false, of(1920.0, 1080.0));
        assert_eq!(windowed.seen(false, false, of(800.0, 600.0)), None);
        windowed.seen(true, false, of(1920.0, 1080.0));
        assert_eq!(windowed.seen(false, true, of(1920.0, 1040.0)), None);
        assert_eq!(windowed.seen(false, false, of(640.0, 480.0)), None);
    }
}
