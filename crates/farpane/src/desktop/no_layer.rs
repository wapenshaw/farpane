//! Only Windows has a layer, so elsewhere all is drawn with tiles. `layer.rs` draws
//! Windows'.

use std::convert::Infallible;
use std::sync::Mutex;

use gpui::Window;

use super::{Drawing, Work, zoom};

/// The window to make the layer in: never one.
pub(super) fn window(_: &Window, _: Drawing) -> Option<isize> {
    None
}

pub(super) fn draw(
    _: isize,
    _: &mut Option<Infallible>,
    _: &Work,
    _: &Mutex<zoom::Shown>,
) -> Result<(), &'static str> {
    Err("this system has no layer")
}
