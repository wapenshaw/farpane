//! The window that shows one Mac's desktop and passes on what is done there.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::auto::{Pick, may_be_smooth};
use crate::frame;
use crate::hint;
use crate::link::{Access, Held, Link, NotHeld, Step};
use crate::macs::Mac;
use crate::motion::{self, on, spring};
use crate::overlay::{self, Overlay, Sizes};
use crate::parts::root;
use crate::theme::{self, Palette};
use crate::words::SYSTEM;
use async_channel::{Receiver, Sender};
use clap::ValueEnum;
use farpane_canvas::tiles::Tiles;
use farpane_canvas::video::Video;
use farpane_canvas::view::to_physical;
use farpane_session::input::{Button, Input, Modifiers};
use farpane_session::screen::{Picture, Screen};
use farpane_session::stats::Meter;
use farpane_session::{
    Cause, Event, Mode, Monitor, Session, Stage, VirtualDisplay, close_in_background,
};
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Decorations, DispatchPhase, ElementInputHandler,
    EntityInputHandler, FileDropEvent, FocusHandle, Hitbox, HitboxBehavior, KeyDownEvent,
    KeyUpEvent, Keystroke, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseExitEvent,
    MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollDelta, ScrollEvent,
    SharedString, Size, Subscription, Task, TitlebarOptions, TouchPhase, UTF16Selection,
    WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowOptions, black, canvas,
    div, prelude::*, px, size,
};

use lifecycle::{Leaves, Lifecycle, Next, Phase, Try, Way};

mod awake;
mod bar;
mod clipboard;
mod connection;
#[cfg_attr(windows, allow(unsafe_code))]
#[cfg_attr(not(windows), path = "desktop/no_cursor.rs")]
mod cursor;
mod files;
mod follow;
#[cfg(target_os = "linux")]
mod grab;
mod keys;
#[cfg_attr(not(windows), path = "desktop/no_layer.rs")]
mod layer;
mod lifecycle;
mod notices;
#[cfg_attr(windows, allow(unsafe_code))]
mod on_top;
mod panel;
mod remember;
mod shot;
mod sound;
mod statistics;
mod zoom;

pub use on_top::make_way;

/// How much of the display a new window may take.
const SHARE: f32 = 0.85;
/// The least it takes, even for a smaller picture.
const LEAST: (f32, f32) = (960.0, 600.0);

/// A session that works, and what it takes to change it.
pub struct Feed {
    pub link: Link,
    pub access: Access,
    /// How the user has it set.
    pub mac: Mac,
    /// Its screens, if someone has looked for them.
    pub known: Option<Vec<Monitor>>,
    pub drawing: Drawing,
    pub tell: Tell,
}

/// What outlives this window. `running.rs` takes it in, whether or not there is a start
/// window.
pub enum Told {
    /// This window is there, for a Mac that calls itself this.
    Opened {
        window: AnyWindowHandle,
        name: String,
        /// How the monitors were before a virtual screen, and how to ask again.
        before: Option<(Access, Vec<Monitor>)>,
    },
    Monitors(Vec<Monitor>),
    /// How the monitors were before a virtual screen, and how to ask again.
    Before(Access, Vec<Monitor>),
    /// The user zoomed.
    Zoom(crate::settings::view::Zoom),
    /// The user set whether Ctrl with the wheel zooms.
    CtrlWheel(bool),
    /// Its window is to stay above the others, or no longer.
    OnTop(bool),
    /// The user left, and this session has to be closed. The window goes at once.
    Left {
        session: Arc<Session>,
        /// What this window calls the Mac.
        name: SharedString,
        /// The Mac is to be locked.
        locks: bool,
    },
    Disconnected,
    /// Where the window is now, to open it there again.
    Place(crate::settings::place::Place),
}

pub type Tell = Rc<dyn Fn(Told, &mut App)>;

/// In full screen, the bar comes down where the pointer rests at the middle of
/// the upper edge. To its sides, the Mac's menus stay within reach.
const BAR_CALLS: Pixels = px(220.0);
/// How far the bar is from the edge, and how high it is.
const BAR_TOP: Pixels = px(14.0);
const BAR_HEIGHT: Pixels = px(58.0);
/// How long it shows at first, takes to come, and stays after the pointer left.
const BAR_AT_FIRST: Duration = Duration::from_secs(4);
const BAR_COMES: Duration = Duration::from_millis(200);
const BAR_STAYS: Duration = Duration::from_millis(600);
/// How long macOS may take to bring its monitors back after a virtual screen.
const MONITORS_AFTER: Duration = Duration::from_secs(5);
/// A window with less room than this shows no statistics.
const ROOM: (f32, f32) = (760.0, 420.0);
/// How often the statistics change.
const EVERY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Drawing {
    /// A layer of its own beneath the window's content
    Layer,
    /// Images, which take more processor time
    Tiles,
}

#[derive(Default)]
struct Bar {
    open: bool,
    /// The pointer is on it.
    over: bool,
    /// Opens or closes it soon.
    soon: Option<Task<()>>,
    /// What found room on it, how long what is beside the name is, and where it is,
    /// as it was last drawn.
    room: Option<bar::Room>,
    long: Rc<Cell<f32>>,
    across: Rc<Cell<Option<Bounds<Pixels>>>>,
}

struct Desktop {
    name: SharedString,
    /// Shared, so that a window can close its session on another thread.
    session: Arc<Session>,
    access: Access,
    /// How it is connected, with what was changed since.
    mac: Mac,
    /// What goes on with the session, and what may be done to the Mac.
    life: Lifecycle,
    known: Option<Vec<Monitor>>,
    /// How the monitors were before the first virtual screen.
    before: Option<Vec<Monitor>>,
    /// There was a virtual screen at some time.
    had_virtual: bool,
    tell: Tell,
    /// The thread that draws, for one session after the other. A window can have only
    /// one layer.
    drawing: mpsc::Sender<Work>,
    /// The next session shows a screen beside the last one: to the right, or to the left
    /// if this is negative.
    side: Option<f32>,
    /// Only the Mac's name is left of the bar.
    folded: bool,
    /// Where the picture is in the window, shared with the drawing thread.
    shown: Arc<Mutex<zoom::Shown>>,
    /// The window draws its own frame now, and the picture has the room in it that was
    /// last laid out. See `frame.rs`.
    framed: bool,
    area: Rc<Cell<Bounds<Pixels>>>,
    /// Whether the log was last told that it does, on Linux.
    noted: Option<bool>,
    /// The Mac's desktop at full size. The picture can be smaller.
    picture: (u16, u16),
    /// The picture, when it is not on a layer of its own.
    tiles: Option<Tiles>,
    failures: Sender<Event>,
    /// The network loses too much of the video. Until clicked away.
    struggling: bool,
    /// What Auto chose for this connection, if the Mac is set to Auto.
    pick: Option<Pick>,
    /// Why something does not work, until clicked away.
    silent: Option<notices::Told>,
    bar: Bar,
    /// The settings that the bar opens.
    panel: panel::State,
    keys: keys::State,
    zoom: zoom::State,
    awake: awake::Hold,
    shot: shot::State,
    files: files::State,
    sound: sound::State,
    virtual_screen: follow::State,
    clipboard: clipboard::State,
    cursor: cursor::State,
    /// Statistics, and what keeps them up to date.
    overlay: Option<(Overlay, Task<()>)>,
    focus: FocusHandle,
    /// Text an input method has not finished yet, in UTF-16 units.
    composing: Option<usize>,
    /// Where the pointer last was, for the input method's window.
    pointer: Point<Pixels>,
    /// Mouse buttons pressed on the picture, which then follow the pointer
    /// even beside it.
    pressed: usize,
    /// Follows the session, or changes it. Dropping it stops that.
    _events: Task<()>,
    /// The user typed or clicked before the Mac listened.
    early: bool,
    /// Until it does.
    _listens: Task<()>,
    _tiles: Task<()>,
    /// Opens the next session.
    _connecting: Task<()>,
    /// Tells where this window is, once it has stayed there.
    _remembers: Task<()>,
    /// The size to go back to after the full screen.
    #[cfg(not(windows))]
    windowed: frame::Windowed,
    /// Holds the Mac while no session of this window does. Dropping it stops that.
    holding: Option<Task<()>>,
    _watching: [Subscription; 4],
}

pub fn open(feed: Feed, cx: &mut App) -> Task<anyhow::Result<AnyWindowHandle>> {
    let picture = feed.link.size;
    let name = match feed.mac.name.trim() {
        "" => feed.link.name.trim(),
        name => name,
    };
    let name = SharedString::from(if name.is_empty() { "Mac" } else { name }.to_owned());
    // Where it was last, if that is still on a display. Else the picture's size.
    let saved = feed
        .mac
        .place
        .and_then(|place| remember::bounds_for(place, cx));
    let placed = saved.is_some();
    let (bounds, display_id) = match saved {
        Some((bounds, display)) => (bounds, Some(display)),
        None => (
            WindowBounds::Windowed(Bounds::centered(
                None,
                first_size(picture, 1.0, Size::default(), cx),
                cx,
            )),
            None,
        ),
    };
    let options = WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{name} - Farpane").into()),
            ..Default::default()
        }),
        // The picture is beneath, so GPUI must leave it uncovered. Where it is not,
        // nothing may show through before the first picture.
        window_background: if cfg!(windows) {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        },
        app_id: Some(frame::app_id()),
        window_min_size: Some(size(px(remember::SMALLEST.0), px(remember::SMALLEST.1))),
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        // The display's scaling is known only now.
        if !placed {
            let around = frame::around(window, cx);
            window.resize(first_size(picture, window.scale_factor(), around, cx));
        }
        // Without the component library's root, which keeps Tab for itself.
        cx.new(|cx| Desktop::new(name, feed, window, cx))
    });
    cx.spawn(async move |_| opening.await.map(Into::into))
}

/// The picture at its actual size, or as large as fits comfortably, with room `around` it
/// for the window's own frame.
fn first_size(
    picture: (u16, u16),
    scale_factor: f32,
    around: Size<Pixels>,
    cx: &App,
) -> Size<Pixels> {
    let width = f32::from(picture.0) / scale_factor;
    let height = f32::from(picture.1) / scale_factor;
    let room = cx
        .primary_display()
        .map_or(size(px(1280.0), px(800.0)), |display| display.bounds().size);
    let scale = ((f32::from(room.width) * SHARE - f32::from(around.width)) / width)
        .min((f32::from(room.height) * SHARE - f32::from(around.height)) / height)
        .min(1.0);
    // What floats on it needs some room.
    let fitted = size(
        px((width * scale).max(LEAST.0)),
        px((height * scale).max(LEAST.1)),
    );
    fitted + around
}

/// Why the settings cannot offer the system's own keys, or `None` where they can.
pub fn why_not_system_keys(window: &Window) -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    return grab::why_not(window);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window;
        None
    }
}

impl Desktop {
    fn new(name: SharedString, feed: Feed, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hwnd = layer::window(window, feed.drawing);
        let watching = [
            cx.observe_window_activation(window, |this, window, cx| {
                let focused = window.is_window_active();
                if !focused {
                    this.let_go();
                    #[cfg(target_os = "linux")]
                    this.keys.grab.keys_now(false);
                }
                this.clipboard_focus(focused, cx);
                this.follow_system_keys(window, cx);
                // It may have stepped down for another window of Farpane.
                if focused && this.mac.on_top {
                    on_top::keep(window, true, cx);
                }
            }),
            cx.observe_window_visibility(window, |this, visibility, _, _| {
                log::debug!("the window can be seen: {}", visibility.is_visible());
                this.session.set_visible(visibility.is_visible());
                this.hold_awake(visibility.is_visible());
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                #[cfg(not(windows))]
                {
                    let (full, maximized) = (window.is_fullscreen(), window.is_maximized());
                    let back = this.windowed.seen(full, maximized, window.viewport_size());
                    if let Some(size) = back {
                        // Not now: GPUI still handles what the desktop sent, and then tells
                        // it the size of the full screen over the one that is set here.
                        window.on_next_frame(move |window, _| window.resize(size));
                    }
                }
                this.remember_soon(window, cx);
            }),
            // Elsewhere than on Windows, whether sound can play is known only a moment
            // after Farpane starts, which can be after this window opened.
            cx.observe_global::<crate::speaker::Speaker>(|this, cx| {
                this.follow_sound(cx);
                cx.notify();
            }),
        ];
        let desktop = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let leaves = desktop.update(cx, |this, cx| this.close_asked(window, cx));
            leaves.unwrap_or(true)
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let zoom = feed.mac.view.zoom;
        let asked = feed.mac.new_screen();
        let Link {
            session,
            events,
            failures,
            size,
            control,
            shared,
            pointer,
            before,
            pick,
            ..
        } = feed.link;
        let opened = Told::Opened {
            window: Window::window_handle(window),
            name: feed.link.name,
            before: before.clone().map(|before| (feed.access.clone(), before)),
        };
        (feed.tell)(opened, cx);
        let (full_screen, stats) = (feed.mac.full_screen, feed.mac.stats);
        let shown = Arc::new(Mutex::new(zoom::Shown {
            zoom,
            desktop: size,
            ..Default::default()
        }));
        let (drawing, works) = mpsc::channel();
        let places = Arc::clone(&shown);
        thread::Builder::new()
            .name("drawing".into())
            .spawn(move || keep_drawing(hwnd, &places, &works))
            .expect("Windows has room for a thread");
        let clipboard = clipboard::State::new(&feed.mac.clipboard);
        let mut this = Self {
            name,
            session: Arc::new(session),
            access: feed.access,
            had_virtual: feed.mac.new_screen().is_some(),
            mac: feed.mac,
            life: Lifecycle::first(control, Instant::now()),
            known: feed.known,
            before,
            tell: feed.tell,
            drawing,
            side: None,
            folded: false,
            shown,
            picture: size,
            tiles: None,
            failures,
            struggling: false,
            pick,
            silent: None,
            bar: Bar::default(),
            panel: panel::State::new(cx),
            keys: keys::State::default(),
            zoom: zoom::State::default(),
            clipboard,
            cursor: cursor::State::default(),
            awake: awake::Hold::default(),
            shot: shot::State::default(),
            files: files::State::default(),
            sound: sound::State::default(),
            virtual_screen: follow::State::opened_with(asked),
            overlay: None,
            focus,
            composing: None,
            pointer: Point::default(),
            framed: false,
            area: Rc::default(),
            noted: None,
            pressed: 0,
            _events: Task::ready(()),
            early: false,
            _listens: Task::ready(()),
            _tiles: Task::ready(()),
            _connecting: Task::ready(()),
            _remembers: Task::ready(()),
            #[cfg(not(windows))]
            windowed: frame::Windowed::new(window.viewport_size()),
            holding: None,
            _watching: watching,
        };
        this.keys.shared = shared;
        this.follow(events, window, cx);
        this.cursor.install(window);
        this.cursor.set(pointer, this.pointer_scale());
        this.clipboard_open(window, cx);
        if frame::on_wayland(cx) {
            let desktop = cx.weak_entity();
            frame::once_shown(window, move |window, cx| {
                if full_screen && !window.is_fullscreen() {
                    let _ = desktop.update(cx, |this, cx| this.toggle_full_screen(window, cx));
                } else {
                    frame::fit(window, 1.0, cx);
                }
            });
        } else if full_screen {
            this.toggle_full_screen(window, cx);
        }
        if stats {
            this.toggle_overlay(cx);
        }
        if this.mac.on_top {
            on_top::keep(window, true, cx);
        }
        this
    }

    /// Tell the session what the user chose, as far as it can change while it runs.
    fn tell_choices(&self) {
        self.session.set_view_only(self.mac.view_only);
        self.send_ctrl_through();
        self.session.set_limit(self.mac.data.most_bits());
    }

    /// Draw what the session shows, and take in what it reports.
    fn follow(&mut self, events: Receiver<Event>, window: &mut Window, cx: &mut Context<Self>) {
        // Adopt the link with the latest choice, including any change made
        // while switching. Until here, cancellation cannot lock the Mac.
        self.tell_choices();
        self.follow_system_keys(window, cx);
        self.remember_saved_password(cx);
        self.sound_starts_over(cx);
        // One picture waits at most, so drawing sets the pace.
        let (sender, pictures) = async_channel::bounded::<Drawn>(1);
        let work = Work {
            screen: Arc::clone(&self.session.screen),
            meter: Arc::clone(&self.session.meter),
            drawn: sender,
            failures: self.failures.clone(),
            side: self.side.take().filter(|_| !cx.reduce_motion()),
            desktop: match self.session.mode {
                Mode::HighPerformance(_) => None,
                Mode::Standard | Mode::FullQuality => Some(self.picture),
            },
        };
        let _ = self.drawing.send(work);
        self._tiles = cx.spawn_in(window, async move |this, cx| {
            while let Ok(new) = pictures.recv().await {
                let shown = this.update_in(cx, |this, window, cx| {
                    match new {
                        Drawn::Tiles(new) => {
                            this.life.tiles_ready();
                            this.tiles.get_or_insert_default().replace(new, window);
                        }
                        Drawn::Layer => {
                            this.presented(cx);
                            this.tiles = None;
                            // The tiles may have told their place once more.
                            this.session.screen.nudge();
                        }
                    }
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        });
        let ignored = self.session.ignored_for();
        self.early = false;
        self._listens = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ignored).await;
            let _ = this.update(cx, |this, cx| {
                this.early = false;
                cx.notify();
            });
        });
        self._events = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let handled = this.update_in(cx, |this, window, cx| {
                    match event {
                        // It was replaced, or its end is known.
                        Event::Ended { .. } if !this.life.has_session() => {}
                        Event::Ended {
                            why, again, by_mac, ..
                        } => {
                            log::info!("it ended, having seen {:?}", this.session.observed());
                            this.files_end();
                            if this.session.screen.is_closed() {
                                // Drawing failed, or the picture must not stay.
                                this.session.close();
                                this.tiles = None;
                            }
                            let now = Instant::now();
                            let then = this.life.ended(why, again, by_mac, &this.mac, now);
                            this.then(then, window, cx);
                        }
                        // Nothing comes after the end.
                        _ if matches!(this.life.phase(), Phase::Ended { .. }) => {}
                        Event::Asleep(asleep) => this.life.asleep = asleep,
                        // The session has let go of what was held.
                        Event::Resizing => {
                            this.life.resizing = true;
                            this.forget_held();
                        }
                        Event::Resized(size) => {
                            this.life.resizing = false;
                            this.picture = size;
                            this.shown.lock().expect("no holder panics").desktop = size;
                            this.ask_size();
                        }
                        Event::Struggling => this.struggling = true,
                        Event::Quiet(quiet) => {
                            this.life.quiet = quiet;
                            // Whatever was held is let go, so nothing stays down, and
                            // what is copied meanwhile stays here.
                            if quiet {
                                this.forget_held();
                            }
                            this.clipboard_start_over(cx);
                        }
                        Event::Silent(why) => this.sound_failed(&why),
                        Event::Audible => this.sound_is_back(),
                        Event::Monitors(monitors) => this.saw(monitors, cx),
                        // Windows draws the pointer, so the window stays as it is.
                        Event::Cursor(shape) => {
                            return this.cursor.set(shape, this.pointer_scale());
                        }
                        Event::Files(files) => this.files_event(files, cx),
                        Event::Clipboard { text, echo: false } => {
                            this.clipboard_from_mac(text, cx);
                        }
                        Event::ClipboardTooLarge => {
                            this.clipboard_leave_out(clipboard::TOO_LARGE, cx)
                        }
                        Event::ClipboardSecret => this.clipboard_leave_out(clipboard::SECRET, cx),
                        Event::ClipboardPicture(picture) => {
                            this.clipboard_picture_from_mac(picture, cx)
                        }
                        Event::ClipboardPictureTooLarge => {
                            this.clipboard_leave_out(clipboard::BAD_PICTURE, cx)
                        }
                        Event::ClipboardChanged => this.clipboard_changed(cx),
                        Event::Clipboard { echo: true, .. }
                        | Event::Formats(_)
                        | Event::Stage(_)
                        | Event::Opened { .. } => return,
                    }
                    cx.notify();
                });
                if handled.is_err() {
                    return;
                }
            }
        });
    }

    /// The Mac told which screens it has.
    fn saw(&mut self, monitors: Vec<Monitor>, cx: &mut Context<Self>) {
        if monitors.is_empty() {
            return;
        }
        self.known = Some(monitors.clone());
        self.tell_later(Told::Monitors(monitors), cx);
    }

    /// Tells `running.rs`, once whatever is being updated now is done.
    fn tell_later(&self, told: Told, cx: &mut Context<Self>) {
        let tell = Rc::clone(&self.tell);
        cx.defer(move |cx| tell(told, cx));
    }

    /// Connect again with other settings, in the same window. A session cannot
    /// change its quality or its screen. This one goes on until the next has
    /// opened: a Mac that was locked at first would lock itself in between.
    fn change(
        &mut self,
        to: &str,
        change: impl FnOnce(&mut Mac),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_between_sessions() {
            return;
        }
        self.let_go();
        self.clipboard_start_over(cx);
        let last = self.session.mode;
        let Some(next) = self.life.change(to, change, last, &mut self.mac) else {
            return;
        };
        self.had_virtual |= self.mac.new_screen().is_some();
        // Not `to`, which can be a name that the user gave a monitor.
        let mac = &self.mac;
        log::info!(
            "the next session: {:?}, auto {}, virtual screen {}, monitor {:?}, {next:?}",
            mac.picture,
            mac.auto,
            mac.virtual_screen,
            mac.monitor
        );
        self.connect(next, window, cx);
    }

    /// The end of a session that another one follows. Only the end of the last one
    /// is the end for the Mac, so this does not lock it.
    fn close_replaced(session: Arc<Session>) {
        session.keep_unlocked();
        // Drawing ends at once, and the last picture stays.
        session.screen.close();
        close_in_background(session, |_| {});
    }

    /// There is no next session, and this one still runs, as it was set before.
    fn go_back(&mut self, why: &str, cx: &mut Context<Self>) {
        log::info!("staying with the session there is: {why}");
        self.side = None;
        self.tell_choices();
        // So that a virtual screen follows what the window did meanwhile.
        self.shown.lock().expect("no holder panics").window = (0, 0);
        // What was copied meanwhile was not meant for this session either.
        self.clipboard_start_over(cx);
        self.follow_sound(cx);
        self.silent = Some(format!("Nothing was changed. {why}").into());
    }

    /// The session ends, so that the next can start. False if it has to stay, or there will
    /// be no next one.
    fn give_way(
        &mut self,
        number: u64,
        held: Result<Held, NotHeld>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (held, is_held) = match held {
            Ok(held) => (Some(held), Ok(())),
            Err(why) => (None, Err(why)),
        };
        let (agreed, now) = (self.keys.shared, Instant::now());
        let way = self
            .life
            .may_give_way(number, is_held, agreed, &mut self.mac, now);
        if let Way::Not(then) = way {
            self.then(then, window, cx);
            return false;
        }
        if let Some(held) = held {
            self.keep_holding(held, window, cx);
        }
        self.let_go();
        Self::close_replaced(Arc::clone(&self.session));
        true
    }

    /// Open a session as `mac` is set now. The last picture stays until the new one comes.
    fn connect(&mut self, tries: Try, window: &Window, cx: &mut Context<Self>) {
        let Try { number, next, ask } = tries;
        (self.silent, self.struggling) = (None, false);
        self.share_system_facts(window);
        if may_be_smooth(&self.mac) {
            self.sound.stop();
        }
        self.follow_decoder(cx);
        let (access, mut mac) = (self.access.clone(), self.mac.clone());
        // Retain permission to resume control if the old session had it.
        mac.view_only &= !self.life.control();
        let before = self.before.clone();
        self._connecting = cx.spawn_in(window, async move |this, cx| {
            if let Next::Between(pause) = next {
                let held = access.hold().await;
                let gives_way = this.update_in(cx, |this, window, cx| {
                    this.give_way(number, held, window, cx)
                });
                if !matches!(gives_way, Ok(true)) {
                    return;
                }
                if !pause.is_zero() {
                    cx.background_executor().timer(pause).await;
                }
            }
            let mut stepping = cx.clone();
            let on_step = |step| {
                let _ = this.update(&mut stepping, |this, cx| {
                    match step {
                        Step::Stage(Stage::WaitingForPerson) => this.life.waits_for_person(number),
                        Step::Stage(_) => {}
                        Step::Monitors(monitors) => this.saw(monitors, cx),
                    }
                    cx.notify();
                });
            };
            let link = access.connect_chosen(&mac, before, ask, on_step).await;
            let _ = this.update_in(cx, |this, window, cx| {
                cx.notify();
                let now = Instant::now();
                match link {
                    Ok(link) if this.life.opened(number, link.control, now) => {
                        this.adopt(link, mac.new_screen(), window, cx);
                    }
                    // Another one is on its way, or none is wanted any more.
                    Ok(link) => Self::close_replaced(Arc::new(link.session)),
                    Err(failure) => {
                        let then = this.life.not_opened(number, failure, &mut this.mac, now);
                        this.then(then, window, cx);
                    }
                }
            });
        });
        cx.notify();
    }

    /// Go on with this session, in place of the one there was. `asked` is the
    /// virtual screen it opened with.
    fn adopt(
        &mut self,
        link: Link,
        asked: Option<VirtualDisplay>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(before) = &link.before
            && self.before.is_none()
        {
            self.tell_later(Told::Before(self.access.clone(), before.clone()), cx);
        }
        self.before = link.before;
        self.pick = link.pick;
        self.let_go();
        self.files_end();
        let last = std::mem::replace(&mut self.session, Arc::new(link.session));
        // The next one may send no shapes.
        self.cursor.set(link.pointer, self.pointer_scale());
        self.picture = link.size;
        self.keys.shared = link.shared;
        self.failures = link.failures;
        self.session.set_visible(window.is_visible());
        self.clipboard_adopt(cx);
        // The new virtual screen, if any, has the size that was chosen.
        self.virtual_screen = follow::State::opened_with(asked);
        {
            let mut shown = self.shown.lock().expect("no holder panics");
            (shown.desktop, shown.target) = (link.size, None);
            // So that the new session is told the window's size.
            shown.window = (0, 0);
        }
        self.follow(link.events, window, cx);
        // Not before, as the drawing thread shows its last picture until the next one.
        Self::close_replaced(last);
        // The new session holds the Mac from here on.
        self.holding = None;
        if self.life.is_leaving() {
            self.disconnect(window, cx);
        }
    }

    /// End the session for good. False if the window has to stay for now.
    fn leave(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if let Leaves::Later(next) = self.life.leaves(&self.mac) {
            if let Some(next) = next {
                self.connect(next, window, cx);
            }
            cx.notify();
            return false;
        }
        self.sound.stop();
        // The desktop's shortcuts are let go before the window's surface is gone.
        #[cfg(target_os = "linux")]
        std::mem::take(&mut self.keys.grab).close(window);
        let left = Told::Left {
            session: Arc::clone(&self.session),
            name: self.name.clone(),
            locks: lifecycle::locks(&self.mac),
        };
        // At once, as Farpane ends with its last window unless a session still closes.
        (self.tell)(left, cx);
        true
    }

    /// Nothing is held on the Mac any more.
    fn forget_held(&mut self) {
        self.pressed = 0;
        self.clipboard_forget_paste();
        self.files_let_go();
        self.release_system_keys();
    }

    /// Release what is held on the Mac.
    fn let_go(&mut self) {
        self.forget_held();
        self.stop_typing();
        self.session.input(Input::ReleaseAll);
    }

    fn presented(&mut self, cx: &mut Context<Self>) {
        self.life.presented();
        // A Windows clipboard notification from the switch can arrive late.
        self.clipboard_start_over(cx);
    }

    /// Whether the user may change anything on the Mac. Whatever reaches the Mac asks this, or
    /// one of the next two, which `lifecycle.rs` explains.
    fn may_control(&self) -> bool {
        self.life.may_control(&self.mac)
    }

    /// Whether keys, clicks and text go to the Mac now.
    fn takes_input(&self) -> bool {
        self.life.takes_input(&self.mac) && !self.is_asking()
    }

    /// Whether the session still keeps input back, as the Mac would ignore it.
    fn keeps_input(&self) -> bool {
        !self.session.ignored_for().is_zero()
    }

    /// Whether the Mac takes anything of this PC now.
    fn listens(&self) -> bool {
        self.life.listens(&self.mac)
    }

    /// Whether there is no session, or another is about to replace it.
    fn is_between_sessions(&self) -> bool {
        self.life.is_between_sessions()
    }

    /// Pass on what the user does, if the Mac takes it. All of the user's input goes
    /// this way.
    fn send(&mut self, input: Input, cx: &mut Context<Self>) {
        if !self.takes_input() {
            return;
        }
        // It may move the focus on the Mac, so the rest would go elsewhere.
        if competes(&input) {
            self.halt_typing();
            self.early = self.keeps_input();
            cx.notify();
        }
        if let Some(input) = self.clipboard_keeps_back(input) {
            self.session.input(input);
        }
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asks_first(files::Cuts::Disconnect, window, cx) || !self.leave(window, cx) {
            return;
        }
        self.tell_later(Told::Disconnected, cx);
        log::info!("the user disconnects");
        window.remove_window();
    }

    fn toggle_on_top(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.mac.on_top = !self.mac.on_top;
        on_top::keep(window, self.mac.on_top, cx);
        self.tell_later(Told::OnTop(self.mac.on_top), cx);
    }

    fn toggle_full_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        log::debug!("full screen: {}", !window.is_fullscreen());
        (self.bar.over, self.bar.soon) = (false, None);
        self.panel.close();
        self.bar.open = true;
        if !window.is_fullscreen() {
            self.turn_bar(false, BAR_AT_FIRST, cx);
        }
        window.toggle_fullscreen();
        cx.notify();
    }

    /// Opens or closes the bar after a while, unless it is told otherwise by then.
    fn turn_bar(&mut self, open: bool, after: Duration, cx: &mut Context<Self>) {
        if self.bar.open == open {
            self.bar.soon = None;
        } else if self.bar.soon.is_none() {
            self.bar.soon = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(after).await;
                let _ = this.update(cx, |this, cx| {
                    this.bar.open = open;
                    this.bar.soon = None;
                    cx.notify();
                });
            }));
        }
    }

    fn toggle_overlay(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.overlay.take().is_some() {
            return;
        }
        // Start counting now.
        self.session.meter.take(Instant::now());
        self.sound.counted(Instant::now());
        let updating = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                let updated = this.update(cx, |this, cx| {
                    let sizes = Sizes {
                        picture: this.session.screen.size().unwrap_or_default(),
                        half_color: this.session.screen.half_color(),
                        desktop: this.picture,
                        window: this.shown.lock().expect("no holder panics").window,
                    };
                    let now = Instant::now();
                    let (stats, beside) = (this.session.meter.take(now), this.sound.counted(now));
                    if let Some((overlay, _)) = &mut this.overlay {
                        let round_trip = this.session.round_trip();
                        overlay.add(
                            &stats,
                            beside.as_ref(),
                            (round_trip, this.life.retries.connected(now)),
                            &sizes,
                            this.session.mode,
                        );
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        });
        self.overlay = Some((Overlay::new(&crate::folders::here().statistics()), updating));
    }

    /// Window pixels per pixel of the Mac's desktop, which its pointer shape
    /// is drawn at.
    fn pointer_scale(&self) -> f32 {
        self.shown.lock().expect("no holder panics").desktop_scale()
    }

    /// The window is to close. Whether it may now.
    fn close_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.asks_first(files::Cuts::Close, window, cx) {
            return false;
        }
        self.remember_at_close(window, cx);
        self.leave(window, cx)
    }

    /// The room for the picture, and for what floats on it: the whole window, unless it
    /// draws its own frame.
    fn room(&self, window: &Window) -> Bounds<Pixels> {
        if !self.framed {
            return Bounds::new(Point::default(), window.viewport_size());
        }
        let laid_out = self.area.get();
        match laid_out.size.width > px(0.0) {
            true => laid_out,
            false => frame::room_at_first(window),
        }
    }

    /// The title bar of a window that draws its own frame.
    fn title_bar(
        &self,
        palette: &Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(px(14.0))
            .flex()
            .items_center()
            .truncate()
            .text_size(px(13.0))
            .child(self.name.clone());
        let desktop = cx.weak_entity();
        let closes = move |window: &mut Window, cx: &mut App| {
            let may = desktop.update(cx, |this, cx| this.close_asked(window, cx));
            if may.unwrap_or(true) {
                window.remove_window();
            }
        };
        div()
            .id("window-title")
            .h(px(frame::BAR))
            .flex_none()
            .flex()
            .items_center()
            .bg(palette.bg)
            .child(frame::drags(title, true))
            .children(frame::buttons(window, frame::BAR, palette, closes))
    }

    /// Measures the room for the picture as it is laid out. A press beside it is for the
    /// frame, which moves or resizes the window. The keys that are held for that are not
    /// for the Mac to keep.
    fn measures(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let area = Rc::clone(&self.area);
        let (measured, pressed) = (cx.weak_entity(), cx.weak_entity());
        canvas(
            move |bounds, _, cx| {
                if area.replace(bounds) != bounds {
                    cx.defer(move |cx| {
                        let _ = measured.update(cx, |_, cx| cx.notify());
                    });
                }
                bounds
            },
            move |_, room, window, _| {
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && !room.contains(&event.position) {
                        let _ = pressed.update(cx, |this, _| this.let_go());
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    /// The Mac's pixel at a place in the window. Beside the picture there is
    /// none, unless `nearest` will do.
    fn place(&self, at: Point<Pixels>, nearest: bool, window: &Window) -> Option<(u16, u16)> {
        let scale = window.scale_factor();
        let at = (
            to_physical(f32::from(at.x), scale),
            to_physical(f32::from(at.y), scale),
        );
        let shown = *self.shown.lock().expect("no holder panics");
        zoom::pixel_at(&shown, at, nearest)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A click may move the focus on the Mac, so the rest would go elsewhere.
        self.stop_typing();
        self.focus.focus(window, cx);
        if self.takes_input()
            && let Some(button) = button(event.button)
            && let Some(at) = self.place(event.position, self.pressed > 0, window)
        {
            self.pressed += 1;
            let click = event.click_count.min(7) as u8;
            self.send(Input::Modifiers(self.held_keys(event.modifiers)), cx);
            self.send(Input::Press { button, click, at }, cx);
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, window: &Window, cx: &mut Context<Self>) {
        if let Some(button) = button(event.button)
            && self.pressed > 0
            && let Some(at) = self.place(event.position, true, window)
        {
            self.pressed -= 1;
            if button == Button::Left && self.files_take(event, window) {
                cx.notify();
                return;
            }
            self.send(Input::Release { button, at }, cx);
        }
    }

    fn mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        on_picture: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let at = event.position;
        self.pointer = at;
        self.edge_pan(at, window, cx);
        // A drag on the Mac goes on, wherever it leads.
        if window.is_fullscreen() && self.pressed == 0 {
            let beside = (at.x - window.viewport_size().width / 2.0).abs();
            let calls = at.y < px(2.0) && beside < BAR_CALLS;
            let (open, after) = match calls || self.bar.over || self.panel.is_open() {
                true => (true, BAR_COMES),
                false => (false, BAR_STAYS),
            };
            self.turn_bar(open, after, cx);
        }
        self.cursor.over(on_picture);
        if on_picture {
            self.cursor.refresh(self.pointer_scale());
        }
        if !on_picture {
            return;
        }
        if self.files_follow(at, window) {
            cx.notify();
        }
        if let Some((x, y)) = self.place(event.position, self.pressed > 0, window) {
            self.send(Input::Move(x, y), cx);
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        if self.wheel_zoom(event, cx) {
            return;
        }
        let ended = matches!(event.touch_phase, TouchPhase::Ended);
        let Some(at) = self.place(event.position, ended, window) else {
            return;
        };
        self.send(
            match event.delta {
                ScrollDelta::Lines(by) => {
                    let wheel = self.mac.keys.wheel;
                    Input::Wheel {
                        lines: (wheel.apply(by.x), wheel.apply(by.y)),
                        at,
                    }
                }
                ScrollDelta::Pixels(by) => {
                    let touchpad = self.mac.keys.touchpad;
                    Input::Glide {
                        points: (touchpad.apply(by.x.into()), touchpad.apply(by.y.into())),
                        ended,
                        at,
                    }
                }
            },
            cx,
        );
    }

    /// A trackpad pinch is the Mac's own zoom gesture. Ctrl with the wheel is
    /// not a pinch, and stays a scroll.
    fn pinch(&mut self, event: &PinchEvent, window: &Window, cx: &mut Context<Self>) {
        let ended = matches!(event.phase, TouchPhase::Ended);
        let Some(at) = self.place(event.position, ended, window) else {
            return;
        };
        self.send(
            Input::Pinch {
                by: f64::from(event.delta),
                ended,
                at,
            },
            cx,
        );
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let keys = keystroke.modifiers;
        #[cfg(target_os = "linux")]
        if self.focus.is_focused(window) && self.grabbed_key(keystroke, window, cx) {
            return cx.stop_propagation();
        }
        // Closes this window, like any other.
        if keystroke.key == "f4" && keys.alt {
            return;
        }
        // GPUI does not see a Windows key that goes to the Mac.
        let windows = keys.platform || self.keys.windows_key;
        let shortcut = (keys.control || keys.alt || windows) && !event.prefer_character_input;
        // A question holds the keyboard until it is answered.
        if self.is_asking() {
            return self.question_key(event, window, cx);
        }
        if shortcut && keys.control && keys.alt && matches!(&*keystroke.key, "i" | "home" | "enter")
        {
            if !event.is_held {
                match &*keystroke.key {
                    "i" => self.toggle_overlay(cx),
                    "home" => self.enter_bar(window, cx),
                    _ => self.toggle_full_screen(window, cx),
                }
            }
            cx.stop_propagation();
            return;
        }
        if keystroke.key == "escape" && self.close_panel(window, cx) {
            return cx.stop_propagation();
        }
        // The keyboard is on something of Farpane's own.
        if !self.focus.is_focused(window) {
            match &*keystroke.key {
                "tab" if keys.shift => window.focus_prev(cx),
                "tab" => window.focus_next(cx),
                "escape" => self.focus.focus(window, cx),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        // What types text comes back as finished text instead.
        if shortcut || !types_text(keystroke) {
            // Whether the Mac gets Command with Ctrl+V, or Cmd+V where the keys are sent as
            // they are.
            let command = windows || !keys.alt && !self.ctrl_through();
            match &*keystroke.key {
                "v" if keys.control || windows => {
                    if !self.clipboard_before_paste(command, event.is_held, cx) {
                        return cx.stop_propagation();
                    }
                }
                "c" | "x" if (keys.control || windows) && command => self.clipboard_copies_there(),
                _ => {}
            }
            let down = Input::KeyDown(keystroke.key.clone(), self.held_keys(keys));
            self.send(down, cx);
            cx.stop_propagation();
        }
    }

    fn key_up(&mut self, event: &KeyUpEvent, cx: &mut Context<Self>) {
        self.send(Input::KeyUp(event.keystroke.key.clone()), cx);
    }
}

/// Whether a key that is no shortcut types text. On Linux a letter with an accent typed
/// before it has a name, such as `eacute`, and so have some keys of the number pad.
fn types_text(keystroke: &Keystroke) -> bool {
    let text = keystroke.key_char.as_deref();
    match &*keystroke.key {
        // Space also finishes an accent typed before it.
        "space" => text != Some(" "),
        key if key.chars().count() == 1 => true,
        _ => text.is_some_and(|text| !text.is_empty() && !text.contains(char::is_control)),
    }
}

/// Whether this comes in the way of text that is being typed for the user.
fn competes(input: &Input) -> bool {
    match input {
        Input::KeyDown(..) | Input::Chord(_) | Input::Text(_) | Input::Press { .. } => true,
        Input::Modifiers(held) => *held != Modifiers::default(),
        _ => false,
    }
}

fn button(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Left),
        MouseButton::Right => Some(Button::Right),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::Navigate(_) => None,
    }
}

fn held(keys: gpui::Modifiers) -> Modifiers {
    Modifiers {
        shift: keys.shift,
        control: keys.control,
        alt: keys.alt,
        windows: keys.platform,
    }
}

/// Text from the keyboard, dead keys and input methods. The Mac has the text, so
/// this only ever adds to it.
impl EntityInputHandler for Desktop {
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = None;
        self.type_typed_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.composing = Some(text.encode_utf16().count()).filter(|&count| count > 0);
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composing.map(|count| 0..count)
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.composing = None;
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composing.unwrap_or(0);
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Where the Mac's own cursor is, only the Mac knows.
        Some(Bounds::new(self.pointer, size(px(1.0), px(20.0))))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// Follow the mouse across the picture, and anywhere while a button is down.
/// What floats on the picture keeps the mouse for itself.
fn follow_mouse(view: &WeakEntity<Desktop>, picture: Hitbox, window: &mut Window) {
    let (down, on) = (view.clone(), picture.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && on.is_hovered_at(event.position, window) {
            let _ = down.update(cx, |this, cx| this.mouse_down(event, window, cx));
        }
    });
    let (up, on) = (view.clone(), picture.clone());
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        let on_picture = on.is_hovered_at(event.position, window);
        let _ = up.update(cx, |this, cx| match phase {
            // A button or menu that was clicked keeps the keyboard otherwise, also
            // when it is gone, and no key would reach the Mac.
            DispatchPhase::Capture => this.focus.focus(window, cx),
            // GPUI tells of files from another program like this too.
            DispatchPhase::Bubble if cx.has_active_drag() => {
                this.files_drop(event.position, on_picture, window);
            }
            DispatchPhase::Bubble => this.mouse_up(event, window, cx),
        });
    });
    let (moved, on) = (view.clone(), picture.clone());
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && !cx.has_active_drag() {
            let on_picture = on.is_hovered_at(event.position, window);
            let _ = moved.update(cx, |this, cx| {
                this.mouse_move(event, on_picture || this.pressed > 0, window, cx);
            });
        }
    });
    let away = view.clone();
    window.on_mouse_event(move |event: &FileDropEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && matches!(event, FileDropEvent::Exited) {
            let _ = away.update(cx, |this, _| this.files_leave());
        }
    });
    let left = view.clone();
    window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            let _ = left.update(cx, |this, cx| {
                this.stop_panning();
                this.turn_bar(false, BAR_STAYS, cx)
            });
        }
    });
    let scrolled = view.clone();
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        // The end of a glide counts anywhere, as the Mac waits for it.
        let ended = matches!(event.touch_phase, TouchPhase::Ended);
        let on_picture = picture.is_hovered_at(event.position, window);
        if phase == DispatchPhase::Bubble && (on_picture || ended) {
            let _ = scrolled.update(cx, |this, cx| this.scroll(event, window, cx));
        }
    });
}

/// What the drawing thread tells the window.
enum Drawn {
    /// The picture is on the layer, so tiles from before would hide it.
    #[cfg_attr(not(windows), allow(dead_code, reason = "only Windows has a layer"))]
    Layer,
    Tiles(Tiles),
}

/// The session cannot go on, as its picture is not to be seen.
fn not_drawn(why: String) -> Event {
    Event::Ended {
        why,
        again: false,
        by_mac: false,
        fault: None,
        cause: Cause::Other,
    }
}

/// Hands the window its picture as images until the screen or window closes.
///
/// Video is drawn this way only where there is no layer at all. Windows has one, and
/// comes here when it fails, so there video ends the session with a word on that.
fn cut_tiles(work: &Work, shown: &Mutex<zoom::Shown>) {
    let Work {
        screen,
        meter,
        drawn: pictures,
        failures,
        ..
    } = work;
    let (mut tiles, mut whole) = (Tiles::default(), true);
    let (mut video, mut told) = (Video::default(), None);
    // A layer that failed has already taken the changes so far.
    screen.nudge();
    while screen.wait() {
        let (mut changed, mut refused, began) = (false, false, Instant::now());
        screen.take(whole, |picture| match picture {
            Picture::Pixels(frame, rects) => {
                tiles.update(frame.size(), false, frame.bgra(), rects);
                changed = true;
            }
            Picture::Video(_) if cfg!(windows) => refused = true,
            // Only copied here, as the decoder waits for the picture meanwhile.
            Picture::Video(shown) => {
                for (top, rows, frame) in shown.strips(whole) {
                    let planes = [0, 1, 2].map(|plane| frame.rows(plane));
                    let (size, half) = (shown.size(), shown.half_color());
                    if !video.take(size, half, top, rows, planes) {
                        log::warn!("a part of the video does not fit its picture");
                    }
                }
            }
        });
        if refused {
            // The window has to cover what is not drawn.
            screen.close();
            let why =
                format!("{SYSTEM} could not draw the Mac's video. Connect again with Standard.");
            let _ = failures.send_blocking(not_drawn(why));
            return;
        }
        let (size, half) = (video.size(), video.half_color());
        // A change of the window or the zoom wakes this too, and then all is drawn again
        // if it needs more of the picture than before, or less.
        let halved = shown.lock().expect("no holder panics").halves(size);
        if let Some((rects, bgra)) = video.draw(halved) {
            let format = (size, half, halved);
            if told.replace(format) != Some(format) {
                let (width, height) = size;
                let color = overlay::color(half);
                log::info!(
                    "video decoded in {color} at {width} x {height}, drawn as 8-bit sRGB images \
                     with the color of {color}, made on the processor{}",
                    if halved { " at half the size" } else { "" }
                );
            }
            tiles.update(size, halved, bgra, &rects);
            changed = true;
        }
        whole &= !changed;
        if changed {
            meter.drew(began.elapsed());
            if pictures.send_blocking(Drawn::Tiles(tiles.clone())).is_err() {
                return;
            }
        }
    }
}

/// A session's picture, for the drawing thread.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "some of it only the layer reads")
)]
struct Work {
    screen: Arc<Screen>,
    meter: Arc<Meter>,
    drawn: Sender<Drawn>,
    /// For endings that the session does not know of.
    failures: Sender<Event>,
    /// Its first picture comes in from there, beside the last one.
    side: Option<f32>,
    /// The size of the screen that the picture is of, unless it is video.
    desktop: Option<(u16, u16)>,
}

/// Draws one session after the other. Between two that follow at once the layer stays,
/// with the last picture. Otherwise that must not be seen any more.
fn keep_drawing(hwnd: Option<isize>, shown: &Mutex<zoom::Shown>, works: &mpsc::Receiver<Work>) {
    let mut kept = None;
    loop {
        let next = works.try_recv().or_else(|_| {
            kept = None;
            works.recv()
        });
        let Ok(work) = next else {
            return;
        };
        let drawn = hwnd.is_some_and(|hwnd| {
            layer::draw(hwnd, &mut kept, &work, shown)
                .inspect_err(|error| log::error!("the layer failed, so tiles it is: {error}"))
                .is_ok()
        });
        if !drawn {
            kept = None;
            log::info!("drawing with image tiles");
            cut_tiles(&work, shown);
        }
        log::debug!("drawing ends");
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.share_system_facts(window);
        #[cfg(target_os = "linux")]
        self.follow_grab(window, cx);
        self.hold_awake(window.is_visible());
        frame::note(window, cx, &mut self.noted);
        self.framed = frame::is_ours(window, cx);
        let scale = window.scale_factor();
        let physical = |length: Pixels| (f32::from(length) * scale).round() as u32;
        let room = self.room(window);
        let viewport = room.size;
        let now = (physical(viewport.width), physical(viewport.height));
        let before = {
            let mut shown = self.shown.lock().expect("no holder panics");
            shown.at = (physical(room.origin.x), physical(room.origin.y));
            std::mem::replace(&mut shown.window, now)
        };
        if before != now {
            self.session.screen.nudge();
            self.ask_size();
            self.follow_window(viewport, cx);
        }

        theme::follow(window, cx);
        let palette = Palette::of(cx);
        let ended = matches!(
            self.life.phase(),
            Phase::Ended { .. } | Phase::Retrying { .. }
        );
        let away = self.life.is_away();
        let shown = on(!away && (self.bar.open || !window.is_fullscreen()));
        let shown = spring("bar-shows".into(), shown, motion::OPEN, window, cx);
        if away {
            self.panel.close();
        }
        let has_room = viewport.width >= px(ROOM.0) && viewport.height >= px(ROOM.1);
        self.drop_question(window, cx);
        // First the bar, as the keyboard goes through all of it in this order.
        let card = self.stop_card(&palette, window, cx);
        let settings = self.settings(&palette, window, cx);
        let bar = (shown > 0.0).then(|| self.bar(shown, &palette, window, cx));
        let behind = self.behind_panel(cx);
        // Before the notices, one of which has it in the end.
        let shot = self.shot_flies(window, cx);
        let notices = self.notices(&palette, window, cx);
        let statistics = self.statistics(has_room && !away, &palette, window, cx);
        let target = self.files_target(&palette, window, cx);
        let question = self.question(&palette, window, cx);
        let (view, focus) = (cx.entity(), self.focus.clone());
        let input = (!ended).then(|| {
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, picture, window, cx| {
                    let text = ElementInputHandler::new(bounds, view.clone());
                    window.handle_input(&focus, text, cx);
                    follow_mouse(&view.downgrade(), picture, window);
                },
            )
            .absolute()
            .size_full()
        });
        let tiles = self.tiles.clone().map(|tiles| {
            let failures = self.failures.clone();
            let screen = Arc::clone(&self.session.screen);
            let shown = Arc::clone(&self.shown);
            let incoming = self.life.waits_for_tiles().then(|| cx.weak_entity());
            canvas(
                |_, _, _| (),
                move |_, (), window, cx| {
                    let (place, at) = {
                        let mut shown = shown.lock().expect("no holder panics");
                        shown.draws(tiles.picture());
                        (shown.place(), shown.at)
                    };
                    let Some(mut place) = place else {
                        return;
                    };
                    // The tiles are placed in the window, not in the room for them.
                    place.view.origin.0 += at.0 as f32;
                    place.view.origin.1 += at.1 as f32;
                    if place.moves {
                        window.request_animation_frame();
                    }
                    if let Err(error) = tiles.paint(&place.view, window) {
                        // The window has to cover what is no longer drawn.
                        screen.close();
                        let why = format!("{SYSTEM} could not draw the Mac's picture: {error}.");
                        let _ = failures.try_send(not_drawn(why));
                    } else if let Some(incoming) = incoming {
                        cx.defer(move |cx| {
                            let _ = incoming.update(cx, |this, cx| {
                                if Arc::ptr_eq(&screen, &this.session.screen)
                                    && this.life.waits_for_tiles()
                                {
                                    this.presented(cx);
                                    cx.notify();
                                }
                            });
                        });
                    }
                },
            )
            .absolute()
            .size_full()
        });
        let desktop = root(&palette, cx)
            .track_focus(&self.focus)
            .when(!ended, |this| {
                this.on_key_down(cx.listener(Self::key_down))
                    .on_drag_move(cx.listener(|this, event, window, cx| {
                        this.files_move(event, window, cx);
                    }))
                    .on_pinch(cx.listener(|this, event: &PinchEvent, window, cx| {
                        this.pinch(event, window, cx);
                    }))
                    .on_key_up(cx.listener(|this, event, window, cx| {
                        if this.focus.is_focused(window) {
                            this.key_up(event, cx);
                        }
                    }))
                    .on_modifiers_changed(cx.listener(
                        |this, event: &ModifiersChangedEvent, _, cx| {
                            #[cfg(target_os = "linux")]
                            this.keys.grab.keys_now(event.modifiers.platform);
                            let held = this.held_keys(event.modifiers);
                            this.send(Input::Modifiers(held), cx);
                        },
                    ))
            })
            // Without a layer beneath, the desktop would show through.
            .when(
                self.tiles.is_some() || self.session.screen.is_closed(),
                |this| this.bg(black()),
            )
            .children(tiles)
            .children(input)
            .child(card)
            .children(behind)
            .children(bar)
            .child(notices)
            .children(statistics)
            .children(shot)
            .children(settings)
            .children(target)
            .children(question)
            .child(hint::Layer);
        if !self.framed {
            // A full screen has no frame. The window stays see-through where the desktop
            // leaves the frame to us, so it needs something behind the picture. The inset
            // for the shadow stays as it was: the window would come back another size.
            if matches!(window.window_decorations(), Decorations::Client { .. }) {
                return div()
                    .id("window-backdrop")
                    .size_full()
                    .child(desktop)
                    .into_any_element();
            }
            return desktop.into_any_element();
        }
        let [left, right, bottom] = frame::margins(window);
        let room = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(self.measures(cx))
            .child(desktop);
        let framed = root(&palette, cx)
            .flex()
            .flex_col()
            .bg(palette.bg)
            .child(self.title_bar(&palette, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .pl(left)
                    .pr(right)
                    .pb(bottom)
                    .child(room),
            );
        gpui_component::window_border()
            .child(framed)
            .into_any_element()
    }
}

/// How the window of a Mac has it set.
#[cfg(test)]
pub fn mac_in(window: AnyWindowHandle, cx: &mut gpui::TestAppContext) -> Mac {
    let window = window.downcast::<Desktop>().expect("a Mac's window");
    window.read_with(cx, |this, _| this.mac.clone()).unwrap()
}

/// Zoom in the window of a Mac, as its menu does.
#[cfg(test)]
pub fn zoom_in(
    window: AnyWindowHandle,
    zoom: crate::settings::view::Zoom,
    cx: &mut gpui::TestAppContext,
) {
    let window = window.downcast::<Desktop>().expect("a Mac's window");
    let zooms = |this: &mut Desktop, _: &mut Window, cx: &mut Context<Desktop>| {
        this.set_zoom(zoom, cx);
    };
    window.update(cx, zooms).unwrap();
    cx.run_until_parked();
}

#[cfg(test)]
mod window_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_clicks_and_text_come_in_the_way_of_typing_and_the_pointer_does_not() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        for input in [
            Input::KeyDown("tab".into(), Modifiers::default()),
            Input::KeyDown("enter".into(), Modifiers::default()),
            Input::Chord(farpane_session::input::Chord::CommandTab),
            Input::Text("a".into()),
            Input::Modifiers(shift),
            Input::Press {
                button: Button::Left,
                click: 1,
                at: (1, 1),
            },
        ] {
            assert!(competes(&input), "{input:?}");
        }
        for input in [
            Input::KeyUp("tab".into()),
            Input::Modifiers(Modifiers::default()),
            Input::Move(1, 1),
        ] {
            assert!(!competes(&input), "{input:?}");
        }
    }
}
