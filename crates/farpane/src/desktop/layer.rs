//! Draws the picture on a Direct3D layer of its own, beneath the window's content.
//! Linux has no layer yet: see `no_layer.rs`.

use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use farpane_canvas::layer::{Layer, Rows};
use farpane_session::screen::Picture;
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;

use super::{Drawing, Drawn, Work, zoom};

/// How long a new session waits for a picture of the right screen before it shows what
/// there is.
const PATIENCE: Duration = Duration::from_millis(700);

impl Work {
    /// At first the Mac sends all its screens as one picture, until it knows which of
    /// them is to be shown.
    fn is_of_the_screen(&self, picture: (u32, u32)) -> bool {
        self.desktop.is_none_or(|(width, height)| {
            let part = picture.0 as f32 * f32::from(height);
            let whole = picture.1 as f32 * f32::from(width);
            (part - whole).abs() <= whole * 0.01
        })
    }
}

/// The window to make the layer in, if there is to be one.
pub(super) fn window(window: &Window, drawing: Drawing) -> Option<isize> {
    match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) if drawing == Drawing::Layer => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Keeps the window's lower layer showing the picture until the screen closes.
pub(super) fn draw(
    hwnd: isize,
    kept: &mut Option<Layer>,
    work: &Work,
    shown: &Mutex<zoom::Shown>,
) -> windows::core::Result<()> {
    let make = || {
        log::debug!("making the layer");
        let layer = Layer::new(HWND(hwnd as _))?;
        log::info!("drawing on a layer of its own");
        Ok::<_, windows::core::Error>(layer)
    };
    let mut side = work.side.filter(|_| kept.is_some());
    let mut layer = match kept.take() {
        Some(mut layer) => {
            layer.start_over();
            layer
        }
        None => make()?,
    };
    let (mut told, began) = (false, Instant::now());
    while work.screen.wait() {
        let early = !told && began.elapsed() < PATIENCE;
        let shows = match show(&mut layer, work, shown, &mut side, early, false) {
            Ok(shows) => shows,
            Err(error) => {
                log::warn!("drawing failed, so the layer starts over: {error}");
                // The graphics driver can restart. Start over with everything.
                drop(layer);
                layer = make()?;
                show(&mut layer, work, shown, &mut None, false, true)?
            }
        };
        if shows && !told {
            told = true;
            let _ = work.drawn.send_blocking(Drawn::Layer);
        }
    }
    *kept = Some(layer);
    Ok(())
}

/// Draws what is new. False if there is nothing to show yet. `early` waits for a picture
/// of the right screen.
fn show(
    layer: &mut Layer,
    work: &Work,
    shown: &Mutex<zoom::Shown>,
    side: &mut Option<f32>,
    early: bool,
    whole: bool,
) -> windows::core::Result<bool> {
    let (screen, meter) = (&work.screen, &work.meter);
    let (mut uploaded, began) = (Ok(()), Instant::now());
    screen.take(whole, |picture| {
        uploaded = match picture {
            Picture::Pixels(frame, rects) => layer.upload(frame.size(), frame.bgra(), rects),
            Picture::Video(video) => {
                let parts = video.strips(whole).map(|(top, count, frame)| Rows {
                    top,
                    count,
                    planes: frame.planes(),
                });
                layer.upload_video(video.size(), video.half_color(), parts)
            }
        };
    });
    uploaded?;
    let Some(picture) = layer.picture() else {
        return Ok(false);
    };
    if early && !work.is_of_the_screen(picture) {
        thread::sleep(Duration::from_millis(10));
        screen.nudge();
        return Ok(false);
    }
    // The view is worked out from what is drawn, and the pointer reads the same.
    let (window, place) = {
        let mut shown = shown.lock().expect("no holder panics");
        shown.draws(picture);
        if shown.window != (0, 0)
            && let Some(side) = side.take()
        {
            shown.comes_in(side);
        }
        (shown.window, shown.place())
    };
    let Some(place) = place else {
        return Ok(false);
    };
    layer.show(window, &place.view, place.aside)?;
    // A minimized window can have uploaded a picture before this redraw.
    meter.drew(began.elapsed());
    if place.moves {
        screen.nudge();
    }
    // During a slide the old screen can still cover the whole window.
    Ok(place.aside == 0.0)
}
