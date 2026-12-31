//! What a session does about how the picture is shown: its zoom, panning and
//! Ctrl+wheel. The place of the picture is in `Shown`, which drawing and the
//! pointer both read, so a click lands on the pixel that is drawn there.

use std::time::{Duration, Instant};

use farpane_canvas::view::View;
use farpane_session::input::Input;
use gpui::{Context, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Task, Window};

use super::Desktop;
use crate::motion::{self, lerp};
use crate::parts::{Choice, Press, switch_row};
use crate::settings::view::{self as settings, Zoom};
use crate::theme::Palette;

/// How wide the zone at each edge is, in points, where the pointer pans.
const EDGE: f32 = 32.0;
/// How long the pointer must rest there before the picture moves.
const DWELL: Duration = Duration::from_millis(150);
/// The fastest pan, in points a second, and the time between two steps.
const FASTEST: f32 = 1200.0;
const STEP: Duration = Duration::from_millis(16);
/// A touchpad's scroll that counts as one step of Ctrl+wheel zoom.
const PIXELS_PER_STEP: f32 = 40.0;
/// How much one step of Ctrl+wheel zoom changes the size.
const STEP_BY: f32 = 1.1;

const ZOOMS: [(Zoom, &str); 9] = [
    (Zoom::Fit, "Fit"),
    (Zoom::Width, "Fit width"),
    (Zoom::Height, "Fit height"),
    (Zoom::Percent(50), "50%"),
    (Zoom::Percent(75), "75%"),
    (Zoom::Percent(100), "100%"),
    (Zoom::Percent(125), "125%"),
    (Zoom::Percent(150), "150%"),
    (Zoom::Percent(200), "200%"),
];

/// Which size the Mac is asked to send when the window is wider or taller than it
/// need be. Larger than any desktop.
const ANY: u32 = 32_768;

/// How long the old picture may stay at its own size, for one that never comes.
const AWAITED: Duration = Duration::from_secs(5);

/// The picture's place in the window. Drawing and the pointer both compute the
/// picture's View from this, so they cannot disagree.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Shown {
    /// The size in physical pixels of the room for the picture: the whole window, unless
    /// the window draws its own frame.
    pub window: (u32, u32),
    /// Where in the window that room begins, in physical pixels.
    pub at: (u32, u32),
    /// The picture as it was last drawn, which can be smaller than the desktop.
    pub picture: (u32, u32),
    /// The Mac's desktop, which its pointer moves on.
    pub desktop: (u16, u16),
    pub zoom: Zoom,
    /// How far the window's top left corner is into a picture that is larger than
    /// the window, in physical pixels.
    pub pan: (f32, f32),
    /// The picture size the Mac was asked for and when, while the window is
    /// followed and the new picture has not come yet.
    pub target: Option<((u32, u32), Instant)>,
    /// The picture is on its way to its place, since then.
    pub(super) glide: Option<(Glide, Instant)>,
    /// When the zoom was changed. The Mac may send a picture of another size for it.
    pub(super) zoomed: Option<Instant>,
}

/// Where the picture comes from.
#[derive(Debug, Clone, Copy)]
pub(super) enum Glide {
    /// It was there, and so wide, in physical pixels.
    From((f32, f32), f32),
    /// It is another screen, which comes in from the right, or from the left if this is
    /// negative.
    #[cfg_attr(not(windows), allow(dead_code, reason = "only the layer slides it in"))]
    Beside(f32),
}

/// Where the picture is at one moment.
pub(super) struct Place {
    pub view: View,
    /// How far another screen's picture still is to the right of its place, in whole
    /// pixels.
    #[cfg_attr(not(windows), allow(dead_code, reason = "only the layer slides it in"))]
    pub aside: f32,
    /// It is not there yet, so it has to be drawn again.
    pub moves: bool,
}

impl Shown {
    /// Where the picture is now, or `None` before there is a window and a picture.
    pub fn place(&self) -> Option<Place> {
        let there = self.settled()?;
        let glides = self.glide.and_then(|(glide, since)| {
            let part = motion::picture(since.elapsed())?;
            Some((glide, part))
        });
        let Some((glide, part)) = glides else {
            return Some(Place {
                view: there,
                aside: 0.0,
                moves: false,
            });
        };
        let (origin, scale, aside) = match glide {
            Glide::From(origin, wide) => (
                (
                    lerp(origin.0, there.origin.0, part),
                    lerp(origin.1, there.origin.1, part),
                ),
                lerp(wide / self.picture.0 as f32, there.scale, part),
                0.0,
            ),
            Glide::Beside(side) => {
                let aside = (side.signum() * self.window.0 as f32 * (1.0 - part)).round();
                let origin = (there.origin.0 + aside, there.origin.1);
                (origin, there.scale, aside)
            }
        };
        Some(Place {
            view: View {
                origin,
                scale,
                ..there
            },
            aside,
            moves: true,
        })
    }

    pub fn view(&self) -> Option<View> {
        self.place().map(|place| place.view)
    }

    /// Another screen's picture comes in from this side. It has its first picture now.
    #[cfg_attr(not(windows), allow(dead_code, reason = "only the layer slides it in"))]
    pub fn comes_in(&mut self, side: f32) {
        self.glide = Some((Glide::Beside(side), Instant::now()));
    }

    /// Changes the zoom, and starts in the middle. The picture glides there, or is
    /// there `at_once`.
    fn zoom_to(&mut self, zoom: Zoom, at_once: bool) {
        let before = self.view();
        self.zoom = zoom;
        self.centered();
        self.glide_from(before.filter(|_| !at_once));
        self.zoomed = (!at_once).then(Instant::now);
    }

    fn glide_from(&mut self, before: Option<View>) {
        self.glide = before.map(|view| {
            let from = Glide::From(view.origin, view.scale * view.picture.0 as f32);
            (from, Instant::now())
        });
    }

    /// A picture of this size is drawn now. After a zoom, the Mac may send another size
    /// than before. Then the same spot of it stays in the middle of the window.
    pub fn draws(&mut self, picture: (u32, u32)) {
        if picture == self.picture {
            return;
        }
        let before = self.view().zip(self.settled());
        self.picture = picture;
        let zooms = self.zoomed.is_some_and(|since| since.elapsed() < AWAITED);
        let Some(((now, was), is)) = before.filter(|_| zooms).zip(self.settled()) else {
            return;
        };
        let axis = |window: u32, origin: f32, was: f32, is: f32| {
            let middle = window as f32 / 2.0;
            let spot = (middle - origin) / was;
            (spot * is - middle).clamp(0.0, beyond(is, window))
        };
        let size = |view: &View| {
            let long = |length: u32| length as f32 * view.scale;
            (long(view.picture.0), long(view.picture.1))
        };
        let (was_size, is_size) = (size(&was), size(&is));
        self.pan = (
            axis(self.window.0, was.origin.0, was_size.0, is_size.0).floor(),
            axis(self.window.1, was.origin.1, was_size.1, is_size.1).floor(),
        );
        self.glide_from(Some(now));
    }

    /// The picture's place once nothing moves.
    fn settled(&self) -> Option<View> {
        let (window, picture) = (self.window, self.picture);
        if window.0 == 0 || window.1 == 0 || picture.0 == 0 || picture.1 == 0 {
            return None;
        }
        // The old picture stays as it is, at its own size and centered, until the
        // new one comes. A stretch would be wrong for it.
        let awaited =
            |(target, since): (_, Instant)| target != picture && since.elapsed() < AWAITED;
        if self.target.is_some_and(awaited) {
            return Some(View::zoomed(window, picture, 1.0, self.pan));
        }
        let ratio = |window: u32, picture: u32| window as f32 / picture as f32;
        Some(match self.zoom {
            Zoom::Fit => View::fit(window, picture),
            Zoom::Width => View::zoomed(window, picture, ratio(window.0, picture.0), self.pan),
            Zoom::Height => View::zoomed(window, picture, ratio(window.1, picture.1), self.pan),
            Zoom::Percent(percent) => {
                let percent = percent.clamp(Zoom::LEAST, Zoom::MOST);
                View::zoomed(window, picture, f32::from(percent) / 100.0, self.pan)
            }
        })
    }

    /// Whether a picture of this size is shown so small that every second row and column
    /// of it would do.
    pub fn halves(&self, picture: (u16, u16)) -> bool {
        let picture = (picture.0.into(), picture.1.into());
        // The window may not have drawn one of this size yet.
        let shown = Self { picture, ..*self };
        shown.settled().is_some_and(|view| view.scale <= 0.5)
    }

    /// How many window pixels one pixel of the Mac's desktop takes.
    pub fn desktop_scale(&self) -> f32 {
        let desktop = f32::from(self.desktop.0.max(1));
        self.settled()
            .map_or(1.0, |view| view.scale * self.picture.0 as f32 / desktop)
    }

    /// Moves the picture by this many physical pixels, stopping at its edges.
    /// True if it moved.
    pub fn pan_by(&mut self, by: (f32, f32)) -> bool {
        let Some(view) = self.settled() else {
            return false;
        };
        if matches!(self.zoom, Zoom::Fit) {
            return false;
        }
        let axis = |pan: f32, by: f32, window: u32, length: u32| {
            let most = beyond(length as f32 * view.scale, window);
            (pan + by).clamp(0.0, most)
        };
        let before = self.pan;
        self.pan = (
            axis(self.pan.0, by.0, self.window.0, self.picture.0),
            axis(self.pan.1, by.1, self.window.1, self.picture.1),
        );
        before != self.pan
    }

    /// Centers the picture on the window, where it is larger than the window.
    fn centered(&mut self) {
        self.pan = (0.0, 0.0);
        let Some(view) = self.settled() else {
            return;
        };
        let middle =
            |window: u32, length: u32| (beyond(length as f32 * view.scale, window) / 2.0).floor();
        self.pan = (
            middle(self.window.0, self.picture.0),
            middle(self.window.1, self.picture.1),
        );
    }
}

/// How far a picture of this length reaches past the window, which is how far it pans.
fn beyond(length: f32, window: u32) -> f32 {
    (length - window as f32).max(0.0)
}

/// The pixel of the Mac's desktop at a place in physical pixels. Beside the
/// picture there is none, unless `nearest` will do.
pub(super) fn pixel_at(shown: &Shown, at: (i32, i32), nearest: bool) -> Option<(u16, u16)> {
    let view = shown.view()?;
    let at = (at.0 - shown.at.0 as i32, at.1 - shown.at.1 as i32);
    let (x, y) = if nearest {
        view.nearest_pixel(at)
    } else {
        view.picture_pixel((at.0.try_into().ok()?, at.1.try_into().ok()?))?
    };
    // The Mac may send a smaller picture. The middle of its pixel is meant.
    let on_desktop = |at: u32, picture: u32, desktop: u16| {
        ((u64::from(at) * 2 + 1) * u64::from(desktop) / (u64::from(picture) * 2)) as u16
    };
    Some((
        on_desktop(x, shown.picture.0, shown.desktop.0),
        on_desktop(y, shown.picture.1, shown.desktop.1),
    ))
}

/// How fast the picture pans, in physical pixels a second, for a pointer at `at`.
/// Nothing pans where the picture ends at that edge, nor for a pointer outside the
/// window unless `dragging`.
fn pan_speed(shown: &Shown, at: (f32, f32), scale: f32, dragging: bool) -> (f32, f32) {
    let Some(view) = shown.settled() else {
        return (0.0, 0.0);
    };
    if matches!(shown.zoom, Zoom::Fit) {
        return (0.0, 0.0);
    }
    let zone = EDGE * scale;
    let axis = |at: f32, window: u32, length: u32, pan: f32| {
        let most = beyond(length as f32 * view.scale, window);
        if most <= 0.0 {
            return 0.0;
        }
        // How deep into the zone at each edge, from none to all of it. Where the
        // picture's own edge is already in view, the pointer there pans nothing.
        let start = ((zone - at) / zone).clamp(0.0, 1.0);
        let end = ((at - (window as f32 - zone)) / zone).clamp(0.0, 1.0);
        let towards_start = if pan > 0.0 { start * start } else { 0.0 };
        let towards_end = if pan < most { end * end } else { 0.0 };
        FASTEST * scale * (towards_end - towards_start)
    };
    let outside = |at: (f32, f32)| {
        at.0 < 0.0 || at.1 < 0.0 || at.0 >= shown.window.0 as f32 || at.1 >= shown.window.1 as f32
    };
    if outside(at) && !dragging {
        return (0.0, 0.0);
    }
    (
        axis(at.0, shown.window.0, shown.picture.0, shown.pan.0),
        axis(at.1, shown.window.1, shown.picture.1, shown.pan.1),
    )
}

/// What is kept for it while the window is open.
#[derive(Default)]
pub(super) struct State {
    /// The pointer in physical pixels, and the scale it was seen at.
    at: (f32, f32),
    scale: f32,
    /// Pans while the pointer rests in an edge zone.
    panning: Option<Task<()>>,
    /// Scroll that is not yet a step of Ctrl+wheel zoom.
    wheel: f32,
}

/// The zooms to choose from, and which one it is now. The wheel leaves others too, which
/// are none of them.
pub(super) fn zooms(now: Zoom) -> (Vec<Choice>, Option<usize>) {
    (
        ZOOMS.map(|(_, name)| Choice::new(name)).into(),
        ZOOMS.iter().position(|(zoom, _)| *zoom == now),
    )
}

pub(super) fn zoom_name(now: Zoom) -> SharedString {
    let known = ZOOMS.iter().find(|(zoom, _)| *zoom == now);
    match (known, now) {
        (Some((_, name)), _) => (*name).into(),
        (None, Zoom::Percent(percent)) => format!("{percent}%").into(),
        (None, _) => SharedString::default(),
    }
}

impl Desktop {
    pub(super) fn choose_zoom(&mut self, index: usize, cx: &mut Context<Self>) {
        self.set_zoom(ZOOMS[index].0, cx);
    }

    /// The line of the panel for Ctrl with the wheel.
    pub(super) fn wheel_row(&self, palette: &Palette, cx: &mut Context<Self>) -> Press {
        let ctrl = self.mac.view.ctrl_wheel;
        switch_row("ctrl-wheel", settings::View::CTRL_WHEEL, "", ctrl, palette).on_click(
            Self::pressed(cx, move |this, _, cx| {
                this.mac.view.ctrl_wheel = !ctrl;
                this.tell_later(super::Told::CtrlWheel(!ctrl), cx);
                cx.notify();
            }),
        )
    }

    /// Shows the picture at this zoom, centered, and remembers it for this Mac.
    pub(super) fn set_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        self.mac.view.zoom = zoom;
        let at_once = cx.reduce_motion();
        let mut shown = self.shown.lock().expect("no holder panics");
        shown.zoom_to(zoom, at_once);
        drop(shown);
        self.ask_size();
        self.session.screen.nudge();
        self.tell_later(super::Told::Zoom(zoom), cx);
    }

    /// Asks the Mac for the size its picture needs: the whole window, or the
    /// whole desktop where the zoom or a choice of the user needs all of it.
    pub(super) fn ask_size(&self) {
        let shown = *self.shown.lock().expect("no holder panics");
        if shown.window.0 == 0 || shown.window.1 == 0 {
            return;
        }
        let desktop = (u32::from(self.picture.0), u32::from(self.picture.1));
        let wanted = match self.mac.view.zoom {
            Zoom::Fit if self.mac.full_size => return,
            Zoom::Fit => shown.window,
            Zoom::Width => (shown.window.0, ANY),
            Zoom::Height => (ANY, shown.window.1),
            Zoom::Percent(_) => desktop,
        };
        self.session.set_window(wanted);
    }

    /// Zooms with the wheel, if that is set to zoom. True if it did.
    pub(super) fn wheel_zoom(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) -> bool {
        if !(self.mac.view.ctrl_wheel && event.modifiers.control) {
            return false;
        }
        let steps = match event.delta {
            ScrollDelta::Lines(by) => by.y,
            ScrollDelta::Pixels(by) => f32::from(by.y) / PIXELS_PER_STEP,
        };
        self.zoom.wheel += steps;
        let whole = self.zoom.wheel.trunc();
        self.zoom.wheel -= whole;
        if whole == 0.0 {
            return true;
        }
        let shown = *self.shown.lock().expect("no holder panics");
        let Some(view) = shown.settled() else {
            return true;
        };
        let now = match self.mac.view.zoom {
            Zoom::Percent(percent) => f32::from(percent),
            _ => view.scale * 100.0,
        };
        let percent = (now * STEP_BY.powf(whole)).round() as u16;
        let zoom = Zoom::percent(percent);
        if zoom != self.mac.view.zoom {
            self.set_zoom(zoom, cx);
        }
        true
    }

    /// The pointer moved to `at`, in points. Pans the picture while the pointer
    /// stays in an edge zone where the picture goes on, or while a button is held.
    pub(super) fn edge_pan(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let scale = window.scale_factor();
        let shown = *self.shown.lock().expect("no holder panics");
        self.zoom.at = (
            f32::from(at.x) * scale - shown.at.0 as f32,
            f32::from(at.y) * scale - shown.at.1 as f32,
        );
        self.zoom.scale = scale;
        let speed = pan_speed(&shown, self.zoom.at, scale, self.pressed > 0);
        if speed == (0.0, 0.0) {
            self.zoom.panning = None;
            return;
        }
        if self.zoom.panning.is_some() {
            return;
        }
        let since = Instant::now();
        self.zoom.panning = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STEP).await;
                let going = this.update(cx, |this, cx| this.pan_step(since, cx));
                if !matches!(going, Ok(true)) {
                    return;
                }
            }
        }));
    }

    /// Stops panning, as the pointer has left the window.
    pub(super) fn stop_panning(&mut self) {
        if self.pressed == 0 {
            self.zoom.panning = None;
        }
    }

    /// One step of panning. False when it stops.
    fn pan_step(&mut self, since: Instant, cx: &mut Context<Self>) -> bool {
        let shown = *self.shown.lock().expect("no holder panics");
        let (at, scale) = (self.zoom.at, self.zoom.scale);
        let speed = pan_speed(&shown, at, scale, self.pressed > 0);
        if speed == (0.0, 0.0) {
            self.zoom.panning = None;
            return false;
        }
        if since.elapsed() < DWELL {
            return true;
        }
        let step = STEP.as_secs_f32();
        let moved = self
            .shown
            .lock()
            .expect("no holder panics")
            .pan_by((speed.0 * step, speed.1 * step));
        if moved {
            self.session.screen.nudge();
            // The Mac's pointer stays on the same picture pixel as before the move.
            let at = (at.0.round() as i32, at.1.round() as i32);
            let moved = *self.shown.lock().expect("no holder panics");
            if let Some((x, y)) = pixel_at(&moved, at, self.pressed > 0) {
                self.send(Input::Move(x, y), cx);
            }
            cx.notify();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use farpane_canvas::view::to_physical;

    use super::*;

    #[test]
    fn three_and_five_quarters_of_the_size_are_among_the_choices() {
        for (percent, name) in [(75, "75%"), (125, "125%")] {
            let (choices, chosen) = zooms(Zoom::Percent(percent));
            assert_eq!(chosen.map(|at| &*choices[at].label), Some(name));
        }
    }

    #[test]
    fn every_zoom_has_a_name_and_one_of_the_wheel_is_none_of_the_choices() {
        for (index, (zoom, name)) in ZOOMS.into_iter().enumerate() {
            assert_eq!((zooms(zoom).1, &*zoom_name(zoom)), (Some(index), name));
        }
        let wheel = Zoom::percent(137);
        assert_eq!((zooms(wheel).1, &*zoom_name(wheel)), (None, "137%"));
    }

    fn shown(scale_factor: f32, zoom: Zoom, pan: (f32, f32)) -> Shown {
        // A window of 1000 x 700 points, and the Mac's desktop larger than it.
        Shown {
            window: (
                (1000.0 * scale_factor).round() as u32,
                (700.0 * scale_factor).round() as u32,
            ),
            picture: (3840, 2160),
            desktop: (3840, 2160),
            zoom,
            pan,
            ..Shown::default()
        }
    }

    /// Only a picture that loses nothing by it is drawn at half its size.
    #[test]
    fn a_picture_is_halved_only_where_the_window_shows_no_more_of_it() {
        let sized = |window, zoom| Shown {
            window,
            // Another picture may still be shown.
            picture: (1280, 720),
            ..shown(1.0, zoom, (0.0, 0.0))
        };
        let large = (3840, 2160);
        assert!(sized((1920, 1080), Zoom::Fit).halves(large));
        assert!(sized((1000, 700), Zoom::Fit).halves(large));
        assert!(!sized((1921, 1200), Zoom::Fit).halves(large));
        assert!(!sized((1920, 1080), Zoom::Fit).halves((2560, 1440)));
        assert!(sized((1920, 1080), Zoom::Percent(50)).halves(large));
        assert!(!sized((1920, 1080), Zoom::Percent(51)).halves(large));
        assert!(!sized((1000, 700), Zoom::Percent(100)).halves(large));
        assert!(!sized((0, 0), Zoom::Fit).halves(large), "no window yet");
    }

    /// A glide that began this long ago.
    fn since(ms: u64) -> Instant {
        Instant::now() - Duration::from_millis(ms)
    }

    #[test]
    fn a_zoom_starts_where_the_picture_is_and_ends_in_its_place() {
        let mut view = shown(1.0, Zoom::Fit, (0.0, 0.0));
        let fits = view.view().unwrap();
        view.zoom_to(Zoom::Percent(100), false);
        let starts = view.view().unwrap();
        assert!((starts.scale - fits.scale).abs() < 0.02 && view.place().unwrap().moves);
        view.glide = view.glide.map(|(glide, _)| (glide, since(10_000)));
        assert_eq!(view.view(), view.settled());
        assert_eq!(view.view().unwrap().scale, 1.0);
        view.zoom_to(Zoom::Fit, true);
        assert_eq!(
            view.view(),
            Some(fits),
            "without motion it is there at once"
        );
    }

    /// The pointer and the drawing read the same place, also on the way there.
    #[test]
    fn what_is_under_the_pointer_does_not_change_much_in_the_middle_of_a_zoom() {
        let mut view = shown(1.0, Zoom::Percent(50), (460.0, 190.0));
        let middle = pixel_at(&view, (500, 350), false).unwrap();
        view.zoom_to(Zoom::Percent(200), false);
        for ms in [0, 60, 150, 300, 10_000] {
            view.glide = view.glide.map(|(glide, _)| (glide, since(ms)));
            let now = pixel_at(&view, (500, 350), false).unwrap();
            let far = (now.0.abs_diff(middle.0), now.1.abs_diff(middle.1));
            assert!(far.0 <= 2 && far.1 <= 2, "{ms}: {middle:?} {now:?}");
        }
    }

    /// In a small window the Mac first sends a picture of the window's size, and all of
    /// its pixels only after the zoom.
    #[test]
    fn a_larger_picture_after_a_zoom_grows_from_where_the_last_one_was() {
        let mut view = shown(1.0, Zoom::Fit, (0.0, 0.0));
        view.draws((1000, 563));
        assert!(!view.place().unwrap().moves, "nothing was zoomed");
        view.zoom_to(Zoom::Percent(100), false);
        view.draws((3840, 2160));
        let starts = view.view().unwrap();
        let wide = starts.scale * 3840.0;
        assert!((999.0..1100.0).contains(&wide), "{wide}");
        // The middle of the desktop is still in the middle of the window, up to the
        // half pixel by which a picture of an odd height is off.
        assert!(view.pan.0 == 1420.0 && (view.pan.1 - 730.0).abs() < 3.0);
    }

    #[test]
    fn another_screen_comes_in_from_its_side() {
        let mut view = shown(1.0, Zoom::Fit, (0.0, 0.0));
        for side in [1.0, -1.0] {
            view.glide = Some((Glide::Beside(side), Instant::now()));
            let place = view.place().unwrap();
            assert!((side * place.aside - 1000.0).abs() < 30.0);
            let there = view.settled().unwrap();
            assert_eq!(place.view.origin.0, there.origin.0 + place.aside);
            view.glide = Some((Glide::Beside(side), since(10_000)));
            let place = view.place().unwrap();
            assert_eq!((place.view, place.aside), (there, 0.0));
        }
    }

    /// A click at a point is the pixel that is drawn there, at each Windows scale,
    /// at 150% and panned. The point is what GPUI gives for physical pixel (125, 100).
    #[test]
    fn a_click_at_150_percent_hits_the_drawn_pixel_at_every_windows_scale() {
        for scale_factor in [1.0_f32, 1.25, 1.5, 2.0] {
            let view = shown(scale_factor, Zoom::Percent(150), (300.0, 200.0));
            let point = (125.0 / scale_factor, 100.0 / scale_factor);
            let at = (
                to_physical(point.0, scale_factor),
                to_physical(point.1, scale_factor),
            );
            assert_eq!(at, (125, 100), "scale {scale_factor}");
            // Drawn at 150%, from 300 and 200 pixels in: (125.5 + 300) / 1.5 and
            // (100.5 + 200) / 1.5.
            assert_eq!(
                pixel_at(&view, at, false),
                Some((283, 200)),
                "scale {scale_factor}"
            );
        }
    }

    #[test]
    fn a_click_at_1_to_1_and_at_200_percent_is_exact_too() {
        let actual = shown(1.25, Zoom::Percent(100), (100.0, 50.0));
        assert_eq!(pixel_at(&actual, (500, 400), false), Some((600, 450)));
        let twice = shown(2.0, Zoom::Percent(200), (0.0, 0.0));
        assert_eq!(pixel_at(&twice, (0, 0), false), Some((0, 0)));
        assert_eq!(pixel_at(&twice, (1, 1), false), Some((0, 0)));
        assert_eq!(pixel_at(&twice, (2, 2), false), Some((1, 1)));
    }

    /// For a small window the Mac sends a small picture, but its pointer still
    /// moves on the whole desktop.
    #[test]
    fn a_click_on_a_smaller_picture_lands_on_the_whole_desktop() {
        let mut half = shown(1.0, Zoom::Percent(100), (0.0, 0.0));
        half.picture = (1920, 1080);
        assert_eq!(pixel_at(&half, (0, 0), false), Some((1, 1)));
        assert_eq!(pixel_at(&half, (500, 400), false), Some((1001, 801)));
        assert_eq!(half.desktop_scale(), 0.5);
        half.pan = (920.0, 380.0);
        assert_eq!(pixel_at(&half, (999, 699), false), Some((3839, 2159)));
    }

    #[test]
    fn a_pan_stops_at_the_picture_edges() {
        let mut view = shown(1.0, Zoom::Percent(100), (0.0, 0.0));
        assert!(!view.pan_by((-50.0, -50.0)));
        assert!(view.pan_by((5000.0, 5000.0)));
        // The picture is 3840 x 2160, the window 1000 x 700.
        assert_eq!(view.pan, (2840.0, 1460.0));
        assert!(!view.pan_by((10.0, 10.0)));
    }

    #[test]
    fn fit_never_pans() {
        let mut view = shown(1.0, Zoom::Fit, (0.0, 0.0));
        assert!(!view.pan_by((100.0, 100.0)));
        assert_eq!(view.pan, (0.0, 0.0));
    }

    #[test]
    fn the_pointer_at_an_edge_pans_that_way_only_where_the_picture_goes_on() {
        let view = shown(1.0, Zoom::Percent(100), (1000.0, 500.0));
        // Still in the middle: nothing.
        assert_eq!(pan_speed(&view, (500.0, 350.0), 1.0, false), (0.0, 0.0));
        // Deep in the left edge zone: pans to the left, fastest at the very edge.
        let (x, y) = pan_speed(&view, (0.0, 350.0), 1.0, false);
        assert_eq!((x, y), (-FASTEST, 0.0));
        // Outside the window is no pan unless a button is held.
        assert_eq!(pan_speed(&view, (-10.0, 350.0), 1.0, false), (0.0, 0.0));
        assert_eq!(pan_speed(&view, (-10.0, 350.0), 1.0, true), (-FASTEST, 0.0));
        // At the picture's own left edge nothing more goes that way.
        let edge = shown(1.0, Zoom::Percent(100), (0.0, 0.0));
        assert_eq!(pan_speed(&edge, (500.0, 0.0), 1.0, false).1, 0.0);
        assert_eq!(pan_speed(&edge, (0.0, 350.0), 1.0, false).0, 0.0);
        // The right zone pans right, but not once the picture's right edge is in view.
        assert!(pan_speed(&view, (999.0, 350.0), 1.0, false).0 > 0.0);
        let far = shown(1.0, Zoom::Percent(100), (2840.0, 1460.0));
        assert_eq!(pan_speed(&far, (999.0, 699.0), 1.0, false), (0.0, 0.0));
    }

    #[test]
    fn a_zoom_that_is_larger_than_the_window_starts_in_the_middle() {
        let mut view = shown(1.0, Zoom::Percent(50), (300.0, 300.0));
        view.centered();
        // 1920 x 1080 in 1000 x 700: the picture is larger on both axes.
        assert_eq!(view.pan, (460.0, 190.0));
    }

    #[test]
    fn fit_width_and_height_fill_that_side() {
        // The desktop is 3840 x 2160, the window 1000 x 700.
        let width = shown(1.0, Zoom::Width, (0.0, 0.0)).view().unwrap();
        assert!((width.scale - 1000.0 / 3840.0).abs() < 1e-6);
        assert_eq!(width.origin.0, 0.0);
        let height = shown(1.0, Zoom::Height, (0.0, 0.0)).view().unwrap();
        assert!((height.scale - 700.0 / 2160.0).abs() < 1e-6);
        assert_eq!(height.origin.1, 0.0);
    }

    #[test]
    fn a_percentage_is_kept_between_50_and_200() {
        assert_eq!(Zoom::percent(300), Zoom::Percent(200));
        assert_eq!(Zoom::percent(10), Zoom::Percent(50));
        assert_eq!(Zoom::percent(125), Zoom::Percent(125));
    }

    /// While the Mac is asked for another size, the old picture is kept at its own
    /// size and centered, and fits again once the new one has come.
    #[test]
    fn an_old_picture_is_not_stretched_while_its_new_size_is_awaited() {
        let mut view = shown(1.0, Zoom::Fit, (0.0, 0.0));
        view.picture = (800, 600);
        view.target = Some(((1280, 720), Instant::now()));
        let waiting = view.view().unwrap();
        assert_eq!(waiting.scale, 1.0);
        assert_eq!(waiting.origin, (100.0, 50.0));
        view.picture = (1280, 720);
        // 1280 pixels in 1000: it fits again, which is smaller.
        assert!(view.view().unwrap().scale < 1.0);
    }
}
