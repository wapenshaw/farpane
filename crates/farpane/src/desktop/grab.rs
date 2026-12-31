//! The desktop's own shortcuts, such as Super and Alt+Tab, while the Mac's picture has the
//! keyboard. On Wayland the desktop can be asked to leave them to the window
//! (`zwp_keyboard_shortcuts_inhibit_manager_v1`). It may refuse, and may take them back at
//! any time. On X11 they stay with the desktop.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Context as _;
use farpane_session::input::{Chord, Input};
use gpui::{Context, Keystroke, Modifiers, Task, Window};
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{
    zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as Manager,
    zwp_keyboard_shortcuts_inhibitor_v1::{self, ZwpKeyboardShortcutsInhibitorV1 as Inhibitor},
};

use super::Desktop;
use crate::wayland::Borrowed;

/// How often to look for what the desktop has said. It arrives on the connection that
/// GPUI reads, and nothing tells us of it.
const LOOK: Duration = Duration::from_millis(100);

/// Why the settings cannot offer this, or `None` where they can. The same for the whole
/// run, so the desktop is asked once.
pub fn why_not(window: &Window) -> Option<&'static str> {
    static KNOWN: OnceLock<Option<&str>> = OnceLock::new();
    const X11: &str = "Only on Wayland";
    let Ok(display) = HasDisplayHandle::display_handle(window) else {
        return Some(X11);
    };
    *KNOWN.get_or_init(|| match display.as_raw() {
        RawDisplayHandle::Wayland(_) => match Shortcuts::of(window) {
            Ok(link) => {
                Box::new(link).close(window);
                None
            }
            Err(_) => Some("Not on this desktop"),
        },
        _ => Some(X11),
    })
}

/// The asking, as Wayland does it and as a test stands in for it.
pub(super) trait Asks {
    /// Ask the desktop for its shortcuts, or give them back.
    fn ask(&mut self, window: &Window, wanted: bool);
    /// Whether the desktop leaves them to the window now.
    fn has_them(&mut self) -> bool;
    /// Free what was made to ask, while the window is still open.
    fn close(self: Box<Self>, window: &Window);
}

/// What is kept for it while the window is open.
#[derive(Default)]
pub(super) struct State {
    /// Made when first wanted, and closed before the window closes. Where Farpane ends
    /// with the window open it is only dropped, which touches nothing.
    link: Option<Box<dyn Asks>>,
    /// This desktop cannot be asked, so it is not tried again.
    cannot: bool,
    asked: bool,
    /// The desktop left its shortcuts to the window when last looked.
    had: bool,
    /// Super was held when the shortcuts went back to the desktop, so the Mac has let go
    /// of it. It counts again once it is pressed anew.
    super_spent: bool,
    looking: Option<Task<()>>,
}

impl State {
    /// A stand-in for the desktop.
    #[cfg(test)]
    pub(super) fn stand_in(asks: impl Asks + 'static) -> Self {
        Self {
            link: Some(Box::new(asks)),
            ..Self::default()
        }
    }

    /// Before the window closes: give the desktop back what it gave.
    pub(super) fn close(self, window: &Window) {
        if let Some(link) = self.link {
            link.close(window);
        }
    }

    /// What this window's keys are, without a Super key that the Mac has let go of.
    pub(super) fn held(&self, mut keys: Modifiers) -> Modifiers {
        keys.platform &= !self.super_spent;
        keys
    }

    /// The keys that are held changed, or the window lost the keyboard.
    pub(super) fn keys_now(&mut self, super_down: bool) {
        self.super_spent &= super_down;
    }
}

impl Desktop {
    /// Ask for the desktop's shortcuts, or give them back, as the setting and what has
    /// the keyboard say now. Not by whether the window is active: the desktop sees to
    /// that itself, and GNOME's question about it takes the keyboard from the window.
    pub(super) fn follow_grab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.mac.keys.system.takes(window.is_fullscreen())
            && self.focus.is_focused(window)
            && self.takes_input();
        let grab = &mut self.keys.grab;
        if wanted && grab.link.is_none() && !grab.cannot {
            match Shortcuts::of(window) {
                Ok(link) => grab.link = Some(Box::new(link)),
                Err(error) => {
                    grab.cannot = true;
                    log::debug!("the desktop keeps its shortcuts: {error:#}");
                }
            }
        }
        if wanted != grab.asked
            && let Some(link) = &mut grab.link
        {
            grab.asked = wanted;
            link.ask(window, wanted);
            grab.looking = wanted.then(|| {
                cx.spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor().timer(LOOK).await;
                        let open = this.update_in(cx, |this, window, _| {
                            this.grabbed(window);
                        });
                        if open.is_err() {
                            return;
                        }
                    }
                })
            });
        }
        self.grabbed(window);
    }

    /// Whether the desktop's shortcuts come to this window now. When they no longer do,
    /// the Mac lets go of what is held, as the desktop may keep the keys' way up.
    pub(super) fn grabbed(&mut self, window: &Window) -> bool {
        let grab = &mut self.keys.grab;
        let asked = grab.asked;
        let has = grab.link.as_mut().is_some_and(|link| link.has_them()) && asked;
        let had = std::mem::replace(&mut grab.had, has);
        if had != has {
            let now = if has { "come to" } else { "left" };
            log::debug!("the desktop's shortcuts have {now} the window");
        }
        if had && !has {
            grab.super_spent = window.modifiers().platform;
            self.session.input(Input::ReleaseAll);
        }
        has
    }

    /// The keys that the desktop would have taken itself: Alt+Tab is the Mac's
    /// Command+Tab, as on Windows, and Alt+F4 still closes the window. True if this was
    /// one of them.
    pub(super) fn grabbed_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let alt = keystroke.modifiers.alt;
        if !alt || !matches!(&*keystroke.key, "tab" | "f4") || !self.grabbed(window) {
            return false;
        }
        if keystroke.key == "tab" {
            self.send(Input::Chord(Chord::CommandTab), cx);
        } else if self.close_asked(window, cx) {
            window.remove_window();
        }
        true
    }
}

/// What the desktop has said.
#[derive(Default)]
struct Said {
    active: bool,
}

/// The asking over GPUI's connection, for one window.
struct Shortcuts {
    queue: EventQueue<Said>,
    said: Said,
    manager: Manager,
    seat: WlSeat,
    /// There while the shortcuts are asked for.
    inhibitor: Option<Inhibitor>,
    wayland: Borrowed,
}

impl Shortcuts {
    /// Fails where the window is not on Wayland, or the desktop does not know the protocol.
    fn of(window: &Window) -> anyhow::Result<Self> {
        let wayland = Borrowed::of(window).context("not a Wayland window")?;
        let (globals, queue): (GlobalList, EventQueue<Said>) =
            registry_queue_init(wayland.connection())?;
        let handle = queue.handle();
        let manager = globals.bind(&handle, 1..=1, ())?;
        let seat = globals.bind(&handle, 1..=5, ())?;
        Ok(Self {
            queue,
            said: Said::default(),
            manager,
            seat,
            inhibitor: None,
            wayland,
        })
    }

    fn give_back(&mut self) {
        if let Some(inhibitor) = self.inhibitor.take() {
            inhibitor.destroy();
        }
        self.said.active = false;
    }

    fn send(&self) {
        // A connection that has ended is GPUI's to tell.
        let _ = self.wayland.connection().flush();
    }
}

impl Asks for Shortcuts {
    fn ask(&mut self, window: &Window, wanted: bool) {
        // Never two for one window: the desktop would end the whole connection for that.
        self.give_back();
        if wanted && let Some(surface) = self.wayland.surface(window) {
            let handle = self.queue.handle();
            let inhibitor = self
                .manager
                .inhibit_shortcuts(&surface, &self.seat, &handle, ());
            self.inhibitor = Some(inhibitor);
        }
        self.send();
    }

    fn has_them(&mut self) -> bool {
        if self.queue.dispatch_pending(&mut self.said).is_err() {
            self.said.active = false;
        }
        self.said.active && self.inhibitor.is_some()
    }

    fn close(mut self: Box<Self>, window: &Window) {
        self.give_back();
        self.manager.destroy();
        if self.seat.version() >= 5 {
            self.seat.release();
        }
        self.send();
        let Self { queue, wayland, .. } = *self;
        drop(queue);
        wayland.close(window);
    }
}

impl Dispatch<Inhibitor, ()> for Said {
    fn event(
        said: &mut Self,
        _: &Inhibitor,
        event: zwp_keyboard_shortcuts_inhibitor_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_keyboard_shortcuts_inhibitor_v1::Event;
        match event {
            Event::Active => said.active = true,
            Event::Inactive => said.active = false,
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Said {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Said: ignore WlSeat);
delegate_noop!(Said: Manager);
