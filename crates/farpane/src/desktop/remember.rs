//! Remembers where the window is for each Mac, and opens it there again.
//! `running.rs` keeps the file, as it owns every Mac.

use std::time::Duration;

use gpui::{App, Bounds, Context, DisplayId, Task, Window, WindowBounds};

use super::{Desktop, Told};
use crate::frame;
use crate::settings::place::Place;

/// How long the window must stay as it is before its place is told.
const SAVE_AFTER: Duration = Duration::from_millis(500);
/// The least a window is, in points, new or restored: the bar has to fit in it.
pub(super) const SMALLEST: (f32, f32) = (340.0, 200.0);

/// A rectangle in points, as a display or a window is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn contains(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

/// Where a window with this place opens, and the index of its display. The first
/// display is the primary one. Nothing opens off the displays: a window larger than
/// its display gets smaller, and one whose monitor is gone opens centered on the
/// primary display.
pub(super) fn open_at(place: Place, displays: &[Rect]) -> Option<(Rect, usize)> {
    let primary = *displays.first()?;
    let found = displays
        .iter()
        .position(|display| display.contains(place.monitor));
    let (index, display) = match found {
        Some(index) => (index, displays[index]),
        None => (0, primary),
    };
    let known = found.is_some();
    let w = place.size.0.max(SMALLEST.0).min(display.w);
    let h = place.size.1.max(SMALLEST.1).min(display.h);
    let (x, y) = if known {
        (
            place.origin.0.clamp(display.x, display.x + display.w - w),
            place.origin.1.clamp(display.y, display.y + display.h - h),
        )
    } else {
        (
            display.x + (display.w - w) / 2.0,
            display.y + (display.h - h) / 2.0,
        )
    };
    Some((Rect { x, y, w, h }, index))
}

/// The displays, the primary one first. On Wayland GPUI tells less than their size, down to
/// the half, so they count as twice that here: a saved window must not shrink with each
/// start. One that is too large is made smaller once it is shown.
pub(super) fn displays(cx: &App) -> Vec<(DisplayId, Rect)> {
    let at_most = if frame::on_wayland(cx) { 2.0 } else { 1.0 };
    let primary = cx.primary_display().map(|display| display.id());
    let mut all: Vec<(DisplayId, Rect)> = cx
        .displays()
        .iter()
        .map(|display| {
            let bounds = display.bounds();
            let rect = Rect {
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y),
                w: f32::from(bounds.size.width) * at_most,
                h: f32::from(bounds.size.height) * at_most,
            };
            (display.id(), rect)
        })
        .collect();
    all.sort_by_key(|(id, _)| Some(*id) != primary);
    all
}

/// Opens the window at a saved place, on the display it was on.
pub(super) fn bounds_for(place: Place, cx: &App) -> Option<(WindowBounds, DisplayId)> {
    let all = displays(cx);
    let rects: Vec<Rect> = all.iter().map(|(_, rect)| *rect).collect();
    let (rect, index) = open_at(place, &rects)?;
    let bounds = Bounds::new(
        gpui::point(gpui::px(rect.x), gpui::px(rect.y)),
        gpui::size(gpui::px(rect.w), gpui::px(rect.h)),
    );
    Some((WindowBounds::Windowed(bounds), all[index].0))
}

impl Desktop {
    /// Where the window is now.
    pub(super) fn place_now(window: &Window) -> Place {
        let restore = match window.window_bounds() {
            WindowBounds::Windowed(bounds)
            | WindowBounds::Maximized(bounds)
            | WindowBounds::Fullscreen(bounds) => bounds,
        };
        let middle = window.bounds().center();
        Place {
            origin: (f32::from(restore.origin.x), f32::from(restore.origin.y)),
            size: (
                f32::from(restore.size.width),
                f32::from(restore.size.height),
            ),
            monitor: (f32::from(middle.x), f32::from(middle.y)),
        }
    }

    /// Remembers the place once the window has stayed as it is for a moment, so
    /// that a resize is not written at every pixel.
    pub(super) fn remember_soon(&mut self, window: &Window, cx: &mut Context<Self>) {
        let place = Told::Place(Self::place_now(window));
        self._remembers = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| this.tell_later(place, cx));
        });
    }

    /// Remembers the place now, as the window is closing.
    pub(super) fn remember_at_close(&mut self, window: &Window, cx: &mut Context<Self>) {
        self._remembers = Task::ready(());
        self.tell_later(Told::Place(Self::place_now(window)), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1920.0,
        h: 1080.0,
    };
    const TWO: Rect = Rect {
        x: 1920.0,
        y: 0.0,
        w: 1280.0,
        h: 720.0,
    };

    fn place(origin: (f32, f32), size: (f32, f32), monitor: (f32, f32)) -> Place {
        Place {
            origin,
            size,
            monitor,
        }
    }

    #[test]
    fn a_window_comes_back_where_it_was() {
        let saved = place((100.0, 80.0), (1000.0, 700.0), (500.0, 400.0));
        let (rect, index) = open_at(saved, &[ONE, TWO]).unwrap();
        assert_eq!(index, 0);
        assert_eq!(
            rect,
            Rect {
                x: 100.0,
                y: 80.0,
                w: 1000.0,
                h: 700.0
            }
        );
    }

    #[test]
    fn a_window_from_a_removed_monitor_opens_centered_on_the_primary_one() {
        // The monitor was at x = 3000, which is no display now.
        let saved = place((3100.0, 80.0), (1000.0, 700.0), (3500.0, 400.0));
        let (rect, index) = open_at(saved, &[ONE]).unwrap();
        assert_eq!(index, 0);
        assert_eq!(rect.x, (1920.0 - 1000.0) / 2.0);
        assert_eq!(rect.y, (1080.0 - 700.0) / 2.0);
    }

    #[test]
    fn a_window_never_starts_off_its_display_or_larger_than_it() {
        // Saved on a larger monitor, now on the second one, which is smaller.
        let saved = place((2500.0, 900.0), (1900.0, 1000.0), (2000.0, 100.0));
        let (rect, index) = open_at(saved, &[ONE, TWO]).unwrap();
        assert_eq!(index, 1);
        assert_eq!((rect.w, rect.h), (1280.0, 720.0));
        assert_eq!((rect.x, rect.y), (1920.0, 0.0));
    }

    #[test]
    fn full_screen_opens_on_the_monitor_it_was_last_on() {
        let saved = place((2000.0, 50.0), (800.0, 600.0), (2100.0, 300.0));
        let (_, index) = open_at(saved, &[ONE, TWO]).unwrap();
        assert_eq!(index, 1);
    }

    #[test]
    fn no_display_means_no_place() {
        assert!(open_at(place((0.0, 0.0), (800.0, 600.0), (0.0, 0.0)), &[]).is_none());
    }
}
