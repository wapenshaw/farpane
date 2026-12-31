//! GPUI's own Wayland connection, borrowed for what GPUI does not offer.
//!
//! GPUI owns the connection and every window's surface. What is made of it here never
//! closes it and never dispatches GPUI's events: the answers to our requests wait in a
//! queue of our own, and GPUI's events stay in GPUI's. A round trip reads the socket,
//! which libwayland shares between the queues.
//!
//! GPUI can close the connection while a window's view still lives: when the display
//! server ends, the views are dropped after it. So dropping anything made here calls
//! nothing in libwayland. Freeing it takes a window, which shows that the connection is
//! still open.

use std::mem::ManuallyDrop;

use gpui::Window;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};

/// The connection that a window of GPUI is on. Only `close` frees what was made through
/// it. Dropping it leaves all of that where it is, as the connection may be gone by then.
pub struct Borrowed(ManuallyDrop<Connection>);

impl Borrowed {
    /// `None` where the window is not on Wayland.
    pub fn of(window: &Window) -> Option<Self> {
        let RawDisplayHandle::Wayland(handle) =
            HasDisplayHandle::display_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        // SAFETY: The pointer is GPUI's live `wl_display`, as the window that it was asked
        // of is borrowed. A foreign display is never disconnected by this backend, and the
        // backend is only dropped by `close`, while a window shows the display is open.
        let backend = unsafe { Backend::from_foreign_display(handle.display.as_ptr().cast()) };
        Some(Self(ManuallyDrop::new(Connection::from_backend(backend))))
    }

    /// Free what was made through it, and leave the connection open. Every queue and
    /// object of it has to be dropped first. The window is one of GPUI's that is open.
    pub fn close(self, _: &Window) {
        drop(ManuallyDrop::into_inner(self.0));
    }

    pub fn connection(&self) -> &Connection {
        &self.0
    }

    /// The surface of a window on this connection, to name in a request. It is good only
    /// while the window is open, so it is not kept.
    pub fn surface(&self, window: &Window) -> Option<WlSurface> {
        let RawWindowHandle::Wayland(handle) =
            HasWindowHandle::window_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        // SAFETY: The pointer is the live `wl_surface` of a window that is borrowed, and
        // its interface is checked. GPUI made it with the same copy of `wayland-backend`
        // as this, so what it keeps with the surface is what this one expects there.
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), handle.surface.as_ptr().cast()) };
        WlSurface::from_id(&self.0, id.ok()?).ok()
    }
}
