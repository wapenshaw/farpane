//! GPUI cannot show a pointer of any shape on Linux, so the desktop's own arrow stays.
//! The Windows side is in `cursor.rs`.

use farpane_session::Cursor;
use gpui::Window;

#[derive(Default)]
pub(super) struct State(());

impl State {
    pub(super) fn install(&mut self, _: &Window) {}

    pub(super) fn set(&mut self, _: Option<Cursor>, _: f32) {}

    pub(super) fn over(&self, _: bool) {}

    pub(super) fn refresh(&mut self, _: f32) {}
}
