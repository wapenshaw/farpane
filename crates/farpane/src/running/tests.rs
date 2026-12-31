//! What the tests of `running.rs` and of the start window share, and what can be tested
//! without a start window.
//!
//! There are two saved Macs, `try-a` and `try-b`, that differ in how they are shown. Their
//! windows are empty, and the tests say what a real one would tell, in the order that they
//! need. The clock moves only when a test moves it.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::time::Instant;
use std::{fs, io, thread};

use gpui::{Empty, TestAppContext, WindowOptions};

use super::*;
use crate::folders::Trial;
use crate::macs::Files;
use crate::message_box::fake::Said;
use crate::settings::place::Place;
use crate::settings::view::{View, Zoom};
use crate::vault::fake::Memory;

pub const A: &str = "try-a";
pub const B: &str = "try-b";

/// What goes wrong with the file for the saved Macs.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Trouble {
    #[default]
    None,
    /// The disk is full before all of it is written.
    Write,
    /// The new file cannot take the place of the old one.
    Replace,
}

/// What was done to the file and to the passwords, in order, and whether anything more may be.
#[derive(Clone, Default)]
pub struct Steps {
    pub done: Rc<RefCell<Vec<&'static str>>>,
    /// Farpane is as good as ended after so many more.
    pub left: Rc<Cell<Option<usize>>>,
}

impl Steps {
    fn may(&self, what: &'static str) -> bool {
        let left = self.left.get();
        if left == Some(0) {
            return false;
        }
        self.left.set(left.map(|left| left - 1));
        self.done.borrow_mut().push(what);
        true
    }
}

/// The real files, unless there is trouble.
#[derive(Clone, Default)]
pub struct Disk {
    pub trouble: Rc<Cell<Trouble>>,
    /// How often something was to be written.
    pub writes: Rc<Cell<usize>>,
    pub steps: Steps,
}

impl Files for Disk {
    fn write(&self, file: &Path, text: &str) -> io::Result<()> {
        self.writes.set(self.writes.get() + 1);
        if self.trouble.get() == Trouble::Write {
            fs::write(file, &text[..text.len() / 2])?;
            return Err(io::ErrorKind::StorageFull.into());
        }
        fs::write(file, text)
    }

    fn replace(&self, new: &Path, old: &Path) -> io::Result<()> {
        if self.trouble.get() == Trouble::Replace || !self.steps.may("file") {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::rename(new, old)
    }
}

/// A Farpane with two saved Macs, and a folder of its own.
pub struct Farpane {
    pub running: Entity<Running>,
    pub folder: Rc<Trial>,
    pub disk: Disk,
    pub keeper: Rc<Memory>,
    /// The message boxes that there would be.
    pub messages: Rc<Said>,
    /// Everything the start window was told to do something about, in order.
    pub news: Rc<RefCell<Vec<News>>>,
}

/// Where the window of a Mac was, different for each `at`.
pub fn place(at: f32) -> Place {
    Place {
        origin: (at, at + 10.0),
        size: (900.0, 700.0),
        monitor: (400.0, 400.0),
    }
}

pub fn view(percent: u16) -> View {
    View {
        zoom: Zoom::Percent(percent),
        ..View::default()
    }
}

pub fn monitor(id: u32) -> Monitor {
    Monitor {
        id,
        main: id == 1,
        origin: (0, 0),
        points: (1920, 1080),
        pixels: (1920, 1080),
    }
}

impl Farpane {
    pub fn start(cx: &mut TestAppContext) -> Self {
        let folder = Rc::new(Trial::new());
        let mut store = Store::load(folder.0.clone()).0;
        store.macs = [(A, 2, 125, 5.0), (B, 1, 75, 6.0)]
            .map(|(id, last_connected, percent, at)| Mac {
                id: id.into(),
                name: id.into(),
                // Nothing listens there.
                address: format!("127.0.0.1:{last_connected}"),
                user: "alex".into(),
                last_connected: Some(last_connected),
                view: view(percent),
                place: Some(place(at)),
                ..Mac::default()
            })
            .into();
        store.save().unwrap();
        cx.update(gpui_component::init);
        // Nobody asks these windows for the frames that a motion takes.
        let none = gpui_base::ReduceMotionPreference::Reduce;
        cx.update(|cx| gpui_base::set_reduce_motion_preference(none, cx));
        let (disk, keeper) = (Disk::default(), Rc::new(Memory::default()));
        let steps = disk.steps.clone();
        *keeper.may.borrow_mut() = Some(Box::new(move |what| steps.may(what)));
        let messages = Rc::new(Said::default());
        let running = begin(&folder, &disk, &keeper, &messages, cx);
        let news = Rc::new(RefCell::new(Vec::new()));
        let heard = Rc::clone(&news);
        let hears = move |_, news: &News, _: &mut App| heard.borrow_mut().push(news.clone());
        cx.update(|cx| cx.subscribe(&running, hears).detach());
        Self {
            running,
            folder,
            disk,
            keeper,
            messages,
            news,
        }
    }

    /// Farpane starts again, with what is in its file and the same place for passwords. What
    /// was not saved is gone, as if it had been ended.
    pub fn again(&mut self, cx: &mut TestAppContext) {
        self.disk.steps.left.set(None);
        self.running = begin(&self.folder, &self.disk, &self.keeper, &self.messages, cx);
    }

    /// This Mac as the next start of Farpane would read it.
    pub fn saved(&self, id: &str) -> Option<Mac> {
        let mut store = Store::load(self.folder.0.clone()).0;
        store.find(id).cloned()
    }

    /// This Mac as it is known now.
    pub fn known(&self, id: &str, cx: &TestAppContext) -> Option<Mac> {
        self.running
            .read_with(cx, |running, _| running.mac(id).cloned())
    }

    pub fn rename(&self, id: &str, name: &str, cx: &mut TestAppContext) {
        self.running.update(cx, |running, cx| {
            running.change(id, |mac| name.clone_into(&mut mac.name), cx);
        });
    }

    pub fn is_unsaved(&self, cx: &TestAppContext) -> bool {
        self.running.read_with(cx, |this, _| this.is_unsaved())
    }

    /// Say something as the window of this Mac does.
    pub fn tell(&self, id: &str, what: Told, cx: &mut TestAppContext) {
        cx.update(|cx| told(id.into(), cx)(what, cx));
        cx.run_until_parked();
    }

    /// Open a window for this Mac, with the `before` of a virtual screen.
    pub fn open(
        &self,
        id: &str,
        before: Option<(Access, Vec<Monitor>)>,
        cx: &mut TestAppContext,
    ) -> AnyWindowHandle {
        let there = cx.windows();
        let options = WindowOptions::default();
        let opening = cx.update(|cx| cx.open_window(options, |_, cx| cx.new(|_| Empty)));
        cx.run_until_parked();
        drop(opening);
        let mut windows = cx.windows().into_iter();
        let window = windows.find(|window| !there.contains(window));
        let window = window.expect("the window opened");
        let name = "Mac".into();
        let opened = Told::Opened {
            window,
            name,
            before,
        };
        self.tell(id, opened, cx);
        window
    }

    /// The user leaves this Mac, and its window goes. What becomes of the session is not
    /// known yet. Returns its number.
    pub fn leave(&self, id: &str, locks: bool, cx: &mut TestAppContext) -> u64 {
        let window = self.running.read_with(cx, |this, _| this.window_of(id));
        let close = self
            .running
            .update(cx, |this, _| this.closes(id, id.to_owned().into(), locks));
        close_window(window.expect("the Mac is open"), cx);
        close
    }

    /// Now it is known, or nobody will ever say.
    pub fn verdict(&self, close: u64, locked: Option<bool>, cx: &mut TestAppContext) {
        self.running
            .update(cx, |this, cx| this.closed(close, locked, cx));
        cx.run_until_parked();
    }

    pub fn delete(&self, id: &str, cx: &mut TestAppContext) {
        self.running.update(cx, |this, cx| this.delete(id, cx));
        cx.run_until_parked();
    }

    pub fn warning(&self, cx: &TestAppContext) -> Option<String> {
        let warning = self.running.read_with(cx, |this, _| this.warning());
        warning.map(Into::into)
    }

    /// Farpane has ended.
    pub fn is_done(&self) -> bool {
        self.ends() > 0
    }

    /// How often it was told to end, which must never be more than once.
    pub fn ends(&self) -> usize {
        let news = self.news.borrow();
        news.iter().filter(|news| **news == News::Done).count()
    }

    /// macOS did not bring back the monitors of this Mac.
    pub fn lost_monitors(&self, id: &str, cx: &mut TestAppContext) {
        self.running.update(cx, |this, cx| {
            this.compare(id, &[monitor(1), monitor(2)], vec![monitor(1)], cx);
        });
        cx.run_until_parked();
    }
}

/// Keeps the folder until the app of the test is gone. A session can still close after the
/// test has returned, and `Running` then saves, which would make a removed folder again.
struct Held(#[allow(dead_code, reason = "removes the folder when dropped")] Rc<Trial>);

impl gpui::Global for Held {}

/// What reads and changes the saved Macs in this folder from now on.
fn begin(
    folder: &Rc<Trial>,
    disk: &Disk,
    keeper: &Rc<Memory>,
    messages: &Rc<Said>,
    cx: &mut TestAppContext,
) -> Entity<Running> {
    let (mut store, problem) = Store::load(folder.0.clone());
    store.write_with(disk.clone());
    let vault = Vault::with(keeper.clone(), "test".into());
    let messages = messages.clone();
    let running = cx.new(|cx| Running::new(store, problem, vault, messages, false, cx));
    cx.update(|cx| cx.set_global(Here(running.clone())));
    let held = Held(folder.clone());
    cx.update(|cx| cx.set_global(held));
    // What it could not delete last time is tried again as it starts.
    cx.run_until_parked();
    running
}

pub fn close_window(window: AnyWindowHandle, cx: &mut TestAppContext) {
    window
        .update(cx, |_, window, _| window.remove_window())
        .expect("the window is there");
    cx.run_until_parked();
}

pub fn wait(time: Duration, cx: &mut TestAppContext) {
    cx.executor().advance_clock(time);
    cx.run_until_parked();
}

/// How long a scripted Mac may take. It needs a small part of that.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// Let the scripted Mac answer until this holds. Only its threads need real time.
#[track_caller]
pub fn wait_for(cx: &mut TestAppContext, holds: impl Fn(&mut TestAppContext) -> bool) {
    let late = Instant::now() + PATIENCE;
    while !holds(cx) {
        assert!(Instant::now() < late, "the scripted Mac did not answer");
        thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn what_a_window_tells_is_about_its_own_mac_only(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    let (a, b) = (farpane.saved(A).unwrap(), farpane.saved(B).unwrap());
    farpane.tell(A, Told::Zoom(Zoom::Percent(150)), cx);
    farpane.tell(A, Told::Place(place(40.0)), cx);
    farpane.tell(A, Told::Monitors(vec![monitor(2), monitor(1)]), cx);
    wait(SAVE_AFTER * 2, cx);
    let now = farpane.saved(A).unwrap();
    assert_eq!((now.view, now.place), (view(150), Some(place(40.0))));
    assert_eq!(now.monitors.len(), 2);
    assert_eq!(now.name, a.name);
    assert_eq!(farpane.saved(B).unwrap(), b);
}

/// A Mac was deleted while its window is still open.
#[gpui::test]
fn a_deleted_mac_does_not_come_back(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    let b = farpane.saved(B).unwrap();
    farpane.open(A, None, cx);
    farpane.delete(A, cx);
    farpane.tell(A, Told::Zoom(Zoom::Percent(150)), cx);
    farpane.tell(A, Told::Place(place(40.0)), cx);
    farpane.tell(A, Told::Monitors(vec![monitor(1)]), cx);
    wait(SAVE_AFTER * 2, cx);
    assert_eq!(farpane.saved(A), None);
    assert_eq!(farpane.saved(B).unwrap(), b);
}

/// What was not written yet is written when Farpane ends, or Windows ends it.
#[gpui::test]
fn the_last_change_is_saved_at_the_end(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    farpane.tell(A, Told::Place(place(40.0)), cx);
    assert_ne!(farpane.saved(A).unwrap().place, Some(place(40.0)));
    cx.update(|cx| cx.shutdown());
    assert_eq!(farpane.saved(A).unwrap().place, Some(place(40.0)));
}

/// A session can stop without a word. That is not a locked Mac, and Farpane must not wait
/// for it for ever.
#[gpui::test]
fn a_session_that_never_says_how_it_closed_counts_as_not_locked(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    farpane.open(A, None, cx);
    farpane.leave(A, true, cx);
    assert!(!farpane.is_done(), "the session still closes");
    let close = farpane.running.read_with(cx, |this, _| this.closes);
    farpane.verdict(close, None, cx);
    assert!(farpane.warning(cx).unwrap().contains(A));
    assert!(!farpane.is_done(), "nobody has seen the warning");
    // The answer comes after all, and was given already.
    farpane.verdict(close, Some(true), cx);
    farpane.verdict(close, Some(false), cx);
    let warns = farpane.news.borrow();
    let warns = warns.iter().filter(|news| **news == News::Warns).count();
    assert_eq!(warns, 2, "once for the Mac and once as no window is left");
}

/// Nothing was to be locked, so there is nothing to say, whatever came of it.
#[gpui::test]
fn a_session_that_does_not_lock_ends_quietly(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    farpane.open(A, None, cx);
    let close = farpane.leave(A, false, cx);
    farpane.verdict(close, None, cx);
    assert_eq!(farpane.warning(cx), None);
    assert!(farpane.is_done());
}

/// Every change counts, also one that comes right after a write or before the next.
#[gpui::test]
fn the_latest_change_is_what_is_saved(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    let zoom = |percent: u16, cx: &mut TestAppContext| {
        farpane.tell(A, Told::Zoom(Zoom::Percent(percent)), cx);
    };
    let saved = || farpane.saved(A).unwrap().view;
    zoom(150, cx);
    wait(SAVE_AFTER / 2, cx);
    zoom(175, cx);
    wait(SAVE_AFTER / 2, cx);
    assert_eq!(farpane.disk.writes.get(), 0, "more may follow");
    wait(SAVE_AFTER, cx);
    assert_eq!((saved(), farpane.disk.writes.get()), (view(175), 1));
    assert!(!farpane.is_unsaved(cx));

    // It has just been written, and that says nothing about the next change.
    farpane.running.update(cx, |this, cx| {
        this.change(A, |mac| mac.view = view(100), cx);
        this.save_now();
        this.change(A, |mac| mac.view = view(50), cx);
        assert!(this.is_unsaved());
    });
    assert_eq!(saved(), view(100));
    wait(SAVE_AFTER * 2, cx);
    assert_eq!((saved(), farpane.is_unsaved(cx)), (view(50), false));

    // Nothing changed, so nothing is written.
    let writes = farpane.disk.writes.get();
    zoom(50, cx);
    wait(SAVE_AFTER * 2, cx);
    assert_eq!(farpane.disk.writes.get(), writes);
}
