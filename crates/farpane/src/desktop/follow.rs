//! The virtual screen follows the window's size. The Mac is asked for a size once
//! the window has stayed as it is for a moment, and never twice for the same one.

use std::time::{Duration, Instant};

use farpane_session::VirtualDisplay;
use gpui::{Context, Pixels, Size, px};

use super::Desktop;
use crate::macs::{screen_size, virtual_display};

/// How long the window's size must stay as it is before the Mac is asked.
const SETTLE: Duration = Duration::from_millis(250);

/// What is kept for it while the window is open.
#[derive(Default)]
pub(super) struct State {
    /// The display the window asks for, not asked for yet.
    pending: Option<VirtualDisplay>,
    /// The display last asked for, which is never asked for again.
    asked: Option<VirtualDisplay>,
    /// Asks for the pending display once the size has settled.
    soon: Option<gpui::Task<()>>,
}

impl State {
    /// Starts with the display the session opened with.
    pub(super) fn opened_with(display: Option<VirtualDisplay>) -> Self {
        Self {
            asked: display,
            ..Self::default()
        }
    }
}

impl Desktop {
    /// The window's size changed. A virtual screen that follows it asks for the
    /// size of the window, once that has stayed so for a moment.
    pub(super) fn follow_window(&mut self, size: Size<Pixels>, cx: &mut Context<Self>) {
        if !self.mac.follow_window || self.mac.new_screen().is_none() {
            return;
        }
        // A minimized window has no size.
        if size.width <= px(0.0) || size.height <= px(0.0) {
            return;
        }
        let points = screen_size(f32::from(size.width), f32::from(size.height));
        self.virtual_screen.pending = Some(virtual_display(points));
        self.virtual_screen.soon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, _| this.ask_display());
        }));
    }

    /// Asks the Mac for the pending display, unless it was asked for already. The
    /// picture stays as it is until the new one comes.
    fn ask_display(&mut self) {
        // The next session, or this one if it stays, is told the size anew.
        if self.is_changing() {
            return;
        }
        let Some(display) = self.virtual_screen.pending.take() else {
            return;
        };
        if self.virtual_screen.asked == Some(display) {
            return;
        }
        self.virtual_screen.asked = Some(display);
        self.session.set_virtual_display(display);
        // Without control it is only remembered, and no such picture comes.
        if !self.may_control() {
            return;
        }
        let (width, height) = display.pixels;
        self.shown.lock().expect("no holder panics").target =
            Some(((u32::from(width), u32::from(height)), Instant::now()));
    }
}
