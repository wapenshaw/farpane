//! What goes on for as long as Farpane runs, whichever windows are open: the saved Macs,
//! the Macs that are open, the sessions that still close, and what the user has to be told.
//!
//! There is one of it. The start window reads it and draws what is in it, and the windows of
//! the Macs report to it. Neither owns any of this, so closing one loses nothing. Controls,
//! focus and motion stay in the windows.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use farpane_session::{Monitor, Session, close_in_background};
use gpui::{
    AnyWindowHandle, App, AsyncApp, Context, Entity, EventEmitter, FutureExt as _, Global,
    SharedString, Subscription, Task, WeakEntity, WindowId, prelude::*,
};

use crate::desktop::{self, Told};
use crate::home::Home;
use crate::jump_list::JumpList;
use crate::link::{Access, Seen};
use crate::macs::{self, Mac, Store};
use crate::message_box::{Answer, Asks, Boxes, Messages};
use crate::vault::{self, Vault};

#[cfg(test)]
mod password_tests;
mod passwords;
#[cfg(test)]
mod update_tests;
mod updates;
mod warnings;

pub use passwords::Replaces;
use passwords::{NotForgotten, Promise};
#[cfg(test)]
use updates::Install;
pub use updates::{Last, Newer, Setup, Step, Updates};
use warnings::Warnings;

/// How long after the last change the file is written.
pub const SAVE_AFTER: Duration = Duration::from_millis(500);
/// How long macOS may take to bring its monitors back after a session.
const MONITORS_AFTER: Duration = Duration::from_secs(5);
/// How long Farpane waits for a session to say how it closed. It normally takes 3 s at most.
/// Without a limit, Farpane could go on without any window and take every later start.
const CLOSES_WITHIN: Duration = Duration::from_secs(10);
/// How long Farpane waits, from the end of a session, to hear how the monitors are. For the
/// same reason.
const COMPARED_WITHIN: Duration = Duration::from_secs(30);
/// How long Farpane waits, once nothing else is left, for passwords to be kept or deleted.
/// A locked keyring can have the user asked for 30 s, and each step around that has its own
/// end. After this, what is still to be done is noted in the file as far as it can be.
const KEPT_WITHIN: Duration = Duration::from_secs(45);
/// When nothing could ask the user about changes that could not be saved, how often and how
/// many times they are tried again before Farpane ends without them: a minute in all.
pub const TRY_EVERY: Duration = Duration::from_secs(3);
pub const TRIES: u32 = 20;
const ENDS_WITHOUT_CHANGES: &str =
    "Farpane ends without the last changes, as they could not be saved";

struct Here(Entity<Running>);

impl Global for Here {}

/// The one there is.
pub fn here(cx: &App) -> Entity<Running> {
    cx.global::<Here>().0.clone()
}

/// What the start window may have to do something about.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// The user has to be told something now, also if there is no start window.
    Warns,
    /// The user is done with a Mac and goes back to the start window, if there is one.
    Disconnected,
    /// A Mac has these monitors now, by its ID.
    Monitors(String, Vec<Monitor>),
    /// There is no window, and nothing left to do or to say.
    Done,
}

impl EventEmitter<News> for Running {}

/// The start window. There is one at most, and it can be closed while Macs are open.
#[derive(Default)]
pub enum Start {
    #[default]
    Closed,
    /// It is about to come.
    Opening,
    Open(WeakEntity<Home>, AnyWindowHandle),
}

/// A Mac that has a window.
struct Open {
    window: AnyWindowHandle,
    /// With a virtual screen, how the monitors were before, and how to ask again.
    before: Option<(Access, Vec<Monitor>)>,
}

/// A session that closes, and has not said yet whether the Mac got the keys that lock it.
struct Closing {
    id: String,
    /// What its window called the Mac.
    name: SharedString,
    /// It was to lock the Mac.
    locks: bool,
}

/// What Farpane does not end over.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Unfinished {
    /// The user has not been told something yet.
    Warning,
    /// The keeper has not answered about a password.
    Passwords,
    /// The file could not be written.
    Changes,
}

pub struct Running {
    /// The one place where a saved Mac is. Everyone else has a copy to read, and changes it
    /// here by its ID, only in what the user changed. So the last change to each setting
    /// stays, whichever window it came from.
    store: Store,
    /// Their passwords, which only `running/passwords.rs` changes.
    vault: Vault,
    /// The passwords that should be gone and are still there, as far as the user has not read
    /// that yet. One for each Mac at most.
    not_forgotten: Vec<NotForgotten>,
    /// Closes once what was last asked of the passwords is done.
    turn: Option<async_channel::Receiver<()>>,
    /// The changes of passwords that are not done yet, by a number of their own.
    promised: BTreeMap<u64, Promise>,
    promises: u64,
    /// The IDs of the deletions that wait for their turn.
    to_forget: Vec<String>,
    /// Farpane would have ended, but for a change of a password.
    ends_after_keeping: bool,
    /// The wait for that has a limit, which runs now.
    gives_up_later: bool,
    /// What the Macs were called that are deleted here, but not in the file yet.
    deleted: Vec<String>,
    pub start: Start,
    /// Why not all of the saved Macs are there, or none of them can be changed.
    load_problem: Option<String>,
    /// Counts every change to `store`.
    changes: u64,
    /// The last of them that is in the file. Only a write that worked moves it.
    saved: u64,
    /// Why the last save failed.
    save_problem: Option<SharedString>,
    /// The start window has to ask whether to end without the last changes.
    asks_to_end: bool,
    /// The user wants that. Nothing else sets it, as nothing is saved then.
    ends_unsaved: bool,
    /// Tries to save again, as nothing could ask about ending without the changes.
    trying: Option<Task<()>>,
    /// That was to no avail, so Farpane ends without them.
    gave_up_saving: bool,
    /// Absent where Farpane stays out of the taskbar's list.
    jump_list: Option<JumpList>,
    /// The Macs that have a window, by their IDs.
    open: HashMap<String, Open>,
    /// By a number of their own, as a Mac can be opened again while its last session closes.
    closing: HashMap<u64, Closing>,
    closes: u64,
    /// How many looks there will still be at what became of a Mac's monitors.
    comparing: usize,
    warnings: Warnings,
    /// Says what the start window should, if that cannot open.
    messages: Rc<dyn Messages>,
    /// It does so now, and the user has not answered yet.
    has_message: bool,
    /// Writes the file a little later.
    saving: Option<Task<()>>,
    /// Absent in a build that does not update itself.
    updates: Option<Updates>,
    /// Each sign-in to a Mac that goes on holds a copy.
    signing_in: Rc<()>,
    _watching: Vec<Subscription>,
}

/// Load the saved Macs from `folder`, once for as long as Farpane runs. Their passwords are
/// in `vault`. They are in the taskbar's list if this one is `listed` there.
pub fn start(folder: PathBuf, vault: Vault, listed: bool, cx: &mut App) {
    let (store, load_problem) = Store::load(folder);
    let messages = Rc::new(Boxes);
    let running = cx.new(|cx| Running::new(store, load_problem, vault, messages, listed, cx));
    cx.set_global(Here(running));
}

/// How a Mac's window says what it found out, or that it is done.
pub fn told(id: String, cx: &App) -> desktop::Tell {
    let running = here(cx);
    Rc::new(move |told, cx| running.update(cx, |this, cx| this.told(&id, told, cx)))
}

impl Running {
    fn new(
        store: Store,
        load_problem: Option<String>,
        mut vault: Vault,
        messages: Rc<dyn Messages>,
        listed: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(closed) = store.closed() {
            vault.leave_alone(closed.why());
        }
        let running = cx.weak_entity();
        let watching = vec![
            cx.on_window_closed(move |cx, window| {
                let _ = running.update(cx, |this, cx| this.window_closed(window, cx));
            }),
            // Also when Windows shuts down, or the display server of Linux ends. Neither closes
            // a window first, and nobody can be asked any more.
            cx.on_app_quit(|this, _| {
                this.give_up_keeping();
                this.save_now();
                if this.is_unsaved() && !this.ends_unsaved && !this.gave_up_saving {
                    log::error!("{ENDS_WITHOUT_CHANGES}");
                }
                async {}
            }),
        ];
        let jump_list = listed.then(|| {
            let (list, removals) = JumpList::new();
            cx.spawn(async move |this, cx| {
                while let Ok(id) = removals.recv().await {
                    let unlisted = this.update(cx, |this, cx| {
                        this.change(&id, |mac| mac.unlisted = true, cx);
                    });
                    if unlisted.is_err() {
                        return;
                    }
                }
            })
            .detach();
            list
        });
        let mut this = Self {
            store,
            vault,
            not_forgotten: Vec::new(),
            turn: None,
            promised: BTreeMap::new(),
            promises: 0,
            to_forget: Vec::new(),
            ends_after_keeping: false,
            gives_up_later: false,
            deleted: Vec::new(),
            start: Start::Closed,
            load_problem,
            changes: 0,
            saved: 0,
            save_problem: None,
            asks_to_end: false,
            ends_unsaved: false,
            trying: None,
            gave_up_saving: false,
            jump_list,
            open: HashMap::new(),
            closing: HashMap::new(),
            closes: 0,
            comparing: 0,
            warnings: Warnings::default(),
            messages,
            has_message: false,
            saving: None,
            updates: None,
            signing_in: Rc::new(()),
            _watching: watching,
        };
        this.list_macs();
        this.forget_again(cx);
        this
    }

    /// Why not everything could be read, for the user. Only a list that must stay as it is
    /// needs saying again in the next start window.
    pub fn load_problem(&mut self) -> Option<String> {
        match self.store.closed() {
            Some(_) => self.load_problem.clone(),
            None => self.load_problem.take(),
        }
    }

    /// What is saved, to be read.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// A saved Mac as it is now.
    pub fn mac(&self, id: &str) -> Option<&Mac> {
        self.store.macs.iter().find(|mac| mac.id == id)
    }

    /// Change a saved Mac as it is now, and nothing else of it than the user changed. If it
    /// was deleted, nothing happens.
    pub fn change(&mut self, id: &str, change: impl FnOnce(&mut Mac), cx: &mut Context<Self>) {
        if let Some(mac) = self.store.find(id) {
            let before = mac.clone();
            change(mac);
            if *mac != before {
                self.save_soon(cx);
            }
        }
    }

    /// Save a new Mac.
    pub fn add(&mut self, mac: Mac, cx: &mut Context<Self>) {
        if self.mac(&mac.id).is_none() {
            self.store.macs.push(mac);
            self.save_soon(cx);
        }
    }

    /// Change what is set for this PC and not for one Mac.
    pub fn set(&mut self, set: impl FnOnce(&mut Store), cx: &mut Context<Self>) {
        set(&mut self.store);
        self.save_soon(cx);
    }

    /// Something was changed. The file is written a little later, as more often follows.
    fn save_soon(&mut self, cx: &mut Context<Self>) {
        self.changes += 1;
        (self.ends_unsaved, self.gave_up_saving) = (false, false);
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                this.save_now();
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Write the file if something changed since it was last written. If that fails, what
    /// changed stays here for the next time: with the next change, when the user tries again
    /// or as a window closes. Nothing tries again by itself, except as Farpane ends and nothing
    /// can ask the user: see `try_for_a_while`.
    pub fn save_now(&mut self) {
        self.saving = None;
        self.list_macs();
        if self.changes == self.saved || self.ends_unsaved {
            return;
        }
        let failed_before = self.save_problem.is_some();
        self.save_problem = match self.store.save() {
            Ok(()) => {
                self.saved = self.changes;
                self.deleted.clear();
                None
            }
            Err(error) => {
                log::error!("the saved Macs could not be written: {}", error.kind());
                let still = if failed_before { "still " } else { "" };
                let why = error.to_string();
                // Without the system's number for it, which says nothing to a user.
                let why = why.split(" (os error").next().unwrap_or(&why);
                let why = why.trim_end_matches('.');
                let until = match self.deleted.as_slice() {
                    [] => "",
                    [one] => &format!(" Until they are, {one} is not deleted."),
                    _ => " Until they are, the Macs that you deleted are not deleted.",
                };
                Some(format!("Your changes {still}could not be saved: {why}.{until}").into())
            }
        };
    }

    /// Why the last save failed, and whether another try could help.
    pub fn save_problem(&self) -> Option<(&SharedString, bool)> {
        let why = self.save_problem.as_ref()?;
        Some((why, self.is_unsaved()))
    }

    /// The user has read it, and nothing can be done about it.
    pub fn close_save_problem(&mut self) {
        self.save_problem = None;
    }

    /// Something could be lost. A list that has to stay as it is loses nothing more: the user
    /// was told that no change to it is saved.
    pub fn is_unsaved(&self) -> bool {
        self.changes != self.saved && self.store.closed().is_none()
    }

    /// Whether the start window has to ask about that as it opens.
    pub fn asks_to_end(&mut self) -> bool {
        std::mem::take(&mut self.asks_to_end)
    }

    /// The user gives up what could not be saved. Only as Farpane ends, as nothing is saved
    /// from then on.
    pub fn end_unsaved(&mut self) {
        log::warn!("the user ends Farpane without the last changes");
        self.ends_unsaved = true;
    }

    /// Have the taskbar's list show the saved Macs.
    fn list_macs(&mut self) {
        if let Some(list) = &mut self.jump_list {
            list.show(&self.store.macs);
        }
    }

    /// The window of this Mac, if it is open.
    pub fn window_of(&self, id: &str) -> Option<AnyWindowHandle> {
        Some(self.open.get(id)?.window)
    }

    pub fn is_open(&self, id: &str) -> bool {
        self.open.contains_key(id)
    }

    fn told(&mut self, id: &str, told: Told, cx: &mut Context<Self>) {
        match told {
            Told::Opened {
                window,
                name,
                before,
            } => self.opened(id, Open { window, before }, &name, cx),
            Told::Monitors(monitors) => self.saw(id, monitors, cx),
            Told::Before(access, before) => {
                if let Some(open) = self.open.get_mut(id) {
                    open.before.get_or_insert((access, before));
                }
            }
            Told::Zoom(zoom) => self.change(id, |mac| mac.view.zoom = zoom, cx),
            Told::CtrlWheel(zooms) => self.change(id, |mac| mac.view.ctrl_wheel = zooms, cx),
            Told::OnTop(on_top) => self.change(id, |mac| mac.on_top = on_top, cx),
            Told::Place(place) => self.change(id, |mac| mac.place = Some(place), cx),
            Told::Left {
                session,
                name,
                locks,
            } => self.leave(id, name, session, locks, cx),
            Told::Disconnected => cx.emit(News::Disconnected),
        }
    }

    /// Remember a Mac that let us in, and by which name it goes.
    fn opened(&mut self, id: &str, open: Open, name: &str, cx: &mut Context<Self>) {
        self.open.insert(id.to_owned(), open);
        // Whatever was to be said about it is over.
        self.warnings.forget(id);
        self.change(
            id,
            |mac| {
                (mac.last_connected, mac.unlisted) = (Some(macs::now()), false);
                if mac.name.trim().is_empty() {
                    name.clone_into(&mut mac.name);
                }
            },
            cx,
        );
        if let Some(list) = &mut self.jump_list {
            list.connected(id, &self.store.macs);
        }
        cx.notify();
    }

    /// Take in which monitors a Mac has.
    pub fn saw(&mut self, id: &str, monitors: Vec<Monitor>, cx: &mut Context<Self>) {
        if !monitors.is_empty() {
            self.change(id, |mac| mac.monitors.clone_from(&monitors), cx);
        }
        cx.emit(News::Monitors(id.to_owned(), monitors));
    }

    /// The user left this Mac, and its window goes at once. What comes of the session is
    /// told here, as it may be the last window.
    fn leave(
        &mut self,
        id: &str,
        name: SharedString,
        session: Arc<Session>,
        locks: bool,
        cx: &mut Context<Self>,
    ) {
        let close = self.closes(id, name, locks);
        let (verdict, locked) = async_channel::bounded(1);
        close_in_background(session, move |locked| {
            let _ = verdict.try_send(locked);
        });
        cx.spawn(async move |this, cx| {
            let locked = locked.recv().await.ok();
            let _ = this.update(cx, |this, cx| this.closed(close, locked, cx));
        })
        .detach();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSES_WITHIN).await;
            let _ = this.update(cx, |this, cx| this.closed(close, None, cx));
        })
        .detach();
    }

    /// A session closes from now on. Returns its number.
    pub fn closes(&mut self, id: &str, name: SharedString, locks: bool) -> u64 {
        self.closes += 1;
        let id = id.to_owned();
        self.closing
            .insert(self.closes, Closing { id, name, locks });
        self.closes
    }

    /// The session with this number has closed, and says whether all went well with the
    /// lock. `None` is no answer. Only the first word about each session counts.
    pub fn closed(&mut self, close: u64, locked: Option<bool>, cx: &mut Context<Self>) {
        let Some(Closing { id, name, locks }) = self.closing.remove(&close) else {
            return;
        };
        if !locked.unwrap_or(!locks) {
            log::warn!("the Mac may not be locked");
            let name = self.mac(&id).map_or(name.as_ref(), Mac::title).to_owned();
            self.warnings.not_locked(id, name);
            cx.emit(News::Warns);
        }
        // Also what may be done while no Mac is open.
        cx.notify();
        self.end_if_done(cx);
    }

    #[cfg(test)]
    pub fn is_unheard(&self) -> bool {
        self.warnings.is_unheard()
    }

    #[cfg(test)]
    pub fn is_closing(&self) -> bool {
        !self.closing.is_empty()
    }

    #[cfg(test)]
    pub fn is_comparing(&self) -> bool {
        self.comparing > 0
    }

    /// What the user has to be told, until they close it.
    pub fn warning(&self) -> Option<SharedString> {
        self.warnings.says()
    }

    /// The start window shows what [`Self::warning`] says.
    pub fn heard(&mut self) {
        self.warnings.heard();
    }

    /// The user has closed what [`Self::warning`] says.
    pub fn close_warning(&mut self, cx: &mut Context<Self>) {
        self.warnings.close();
        cx.notify();
    }

    fn window_closed(&mut self, window: WindowId, cx: &mut Context<Self>) {
        if matches!(&self.start, Start::Open(_, start) if start.window_id() == window) {
            self.start = Start::Closed;
            self.warnings.start_closed();
        }
        let closed = self
            .open
            .extract_if(|_, open| open.window.window_id() == window);
        for (id, open) in closed.collect::<Vec<_>>() {
            if let Some((access, before)) = open.before {
                self.compare_later(id, access, before, cx);
            }
        }
        cx.notify();
        // What the window told while it closed is still on its way.
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = this.update(cx, |this, cx| this.end_if_done(cx));
        });
    }

    /// There is a window, or one is just opening.
    fn has_window(&self, cx: &App) -> bool {
        !cx.windows().is_empty() || matches!(self.start, Start::Opening)
    }

    /// There is no window, and nothing goes on that could still have something to say.
    fn is_idle(&self, cx: &App) -> bool {
        let waits = !self.closing.is_empty()
            || self.comparing > 0
            || self.has_message
            || self.trying.is_some();
        !self.has_window(cx) && !waits
    }

    /// End Farpane once its last window is gone, but not before everything was said. Each
    /// wait has a limit or is for the user, so it always comes to that.
    fn end_if_done(&mut self, cx: &mut Context<Self>) {
        if !self.is_idle(cx) {
            return;
        }
        match self.unfinished() {
            Some(Unfinished::Warning) => cx.emit(News::Warns),
            Some(Unfinished::Passwords) => self.wait_for_passwords(cx),
            Some(Unfinished::Changes) => {
                self.asks_to_end = true;
                cx.emit(News::Warns);
            }
            None => {
                log::info!("the last window is closed");
                Self::end(cx);
            }
        }
    }

    /// What would be lost if Farpane ended now, after one more try to save. Whatever ends
    /// Farpane by itself asks this right before, and also after each wait since it last did.
    fn unfinished(&mut self) -> Option<Unfinished> {
        if self.warnings.is_unheard() || self.has_message {
            return Some(Unfinished::Warning);
        }
        if !self.promised.is_empty() {
            return Some(Unfinished::Passwords);
        }
        self.save_now();
        let given_up = self.ends_unsaved || self.gave_up_saving;
        (self.is_unsaved() && !given_up).then_some(Unfinished::Changes)
    }

    /// Nothing could ask the user whether to end without what is not saved. So try to save
    /// it for a while longer, as what is in the way may pass.
    fn try_for_a_while(&mut self, cx: &mut Context<Self>) {
        self.trying = Some(cx.spawn(async move |this, cx| {
            for left in (0..TRIES).rev() {
                cx.background_executor().timer(TRY_EVERY).await;
                let goes_on = this.update(cx, |this, cx| this.try_again(left, cx));
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    /// One of those tries, with this many after it. False once there are no more.
    fn try_again(&mut self, left: u32, cx: &mut Context<Self>) -> bool {
        // A window that is open by now goes on, and Farpane asks again as the last one goes.
        if !self.has_window(cx) {
            self.save_now();
            cx.notify();
            if self.is_unsaved() {
                if left > 0 {
                    return true;
                }
                log::error!("{ENDS_WITHOUT_CHANGES}");
                self.gave_up_saving = true;
            }
        }
        self.trying = None;
        self.end_if_done(cx);
        false
    }

    /// Go on without a window until the passwords are dealt with, but not without end.
    fn wait_for_passwords(&mut self, cx: &mut Context<Self>) {
        self.ends_after_keeping = true;
        if std::mem::replace(&mut self.gives_up_later, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(KEPT_WITHIN).await;
            let _ = this.update(cx, |this, cx| {
                this.gives_up_later = false;
                // Otherwise a window is open again, or all is done.
                if this.is_idle(cx) && !this.promised.is_empty() {
                    this.give_up_keeping();
                    this.end_if_done(cx);
                }
            });
        })
        .detach();
    }

    /// Nothing is [`Self::unfinished`], or nothing more can be done about it.
    fn end(cx: &mut Context<Self>) {
        cx.emit(News::Done);
    }

    /// A start window is about to open, so Farpane goes on, and saves again.
    pub fn start_opens(&mut self) {
        (self.start, self.ends_unsaved) = (Start::Opening, false);
        (self.trying, self.gave_up_saving) = (None, false);
    }

    /// It did not. That loses nothing: Farpane goes on with the windows that there are, and
    /// what the start window was to say is in a message box instead.
    pub fn start_failed(&mut self, cx: &mut Context<Self>) {
        self.start = Start::Closed;
        self.say_without_start(cx);
    }

    /// Have a message box say what no start window could. For all that is new, one start
    /// window is tried and then one message box, and neither is tried again by itself. So
    /// this comes to an end, also if Windows shows nothing at all.
    fn say_without_start(&mut self, cx: &mut Context<Self>) {
        // What is new follows once the user has closed that one.
        if self.has_message {
            return;
        }
        let asks = std::mem::take(&mut self.asks_to_end) && self.is_idle(cx);
        let unsaved = self.save_problem.as_ref().filter(|_| asks);
        let question = unsaved.map(|why| {
            format!(
                "{why}\n\nDo you want to try again? Otherwise Farpane closes without your last \
                 changes."
            )
        });
        let ends = question.is_some();
        let (mut texts, warnings) = self.warnings.unshown();
        texts.extend(question);
        if texts.is_empty() {
            return self.end_if_done(cx);
        }
        self.has_message = true;
        let asks = if ends { Asks::YesOrNo } else { Asks::Nothing };
        let answer = self.messages.show(texts.join("\n\n"), asks);
        cx.spawn(async move |this, cx| {
            let answer = answer.recv().await.ok();
            let _ = this.update(cx, |this, cx| this.answered(&warnings, ends, answer, cx));
        })
        .detach();
    }

    /// The user has read the message box with these `warnings`, which also asked whether
    /// Farpane `ends` without the last changes. `None` if it could not be shown.
    fn answered(
        &mut self,
        warnings: &[u64],
        ends: bool,
        answer: Option<Answer>,
        cx: &mut Context<Self>,
    ) {
        self.has_message = false;
        match answer {
            Some(_) => self.warnings.read(warnings),
            None => {
                log::error!("nothing could show what the user has to know");
                self.warnings.could_not_show(warnings);
            }
        }
        cx.notify();
        // Otherwise a later start has opened a window meanwhile, and nothing ends yet.
        let ends = ends && self.is_idle(cx);
        match answer {
            Some(Answer::No) if ends => self.end_unsaved(),
            // Nobody gave them up, so they are not dropped at once.
            None if ends => return self.try_for_a_while(cx),
            Some(Answer::Yes) if !ends => self.save_now(),
            _ => {}
        }
        // It came while the message box was open, and its start window did not open either.
        if self.warnings.is_unlocked_unheard() && matches!(self.start, Start::Closed) {
            return self.say_without_start(cx);
        }
        self.end_if_done(cx);
    }

    /// Tell the user if macOS did not bring the monitors back as they were.
    fn compare_later(
        &mut self,
        id: String,
        access: Access,
        before: Vec<Monitor>,
        cx: &mut Context<Self>,
    ) {
        self.comparing += 1;
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let looks = Self::look_again(&this, &id, access, &before, cx);
            if looks
                .with_timeout(COMPARED_WITHIN, &executor)
                .await
                .is_err()
            {
                log::warn!("it took too long to see what became of the monitors");
            }
            let _ = this.update(cx, |this, cx| {
                this.comparing -= 1;
                this.end_if_done(cx);
            });
        })
        .detach();
    }

    async fn look_again(
        this: &WeakEntity<Self>,
        id: &str,
        access: Access,
        before: &[Monitor],
        cx: &mut AsyncApp,
    ) {
        cx.background_executor().timer(MONITORS_AFTER).await;
        // Another session makes its own comparison, and the user may have changed the Mac.
        let may =
            |this: &Self| !this.is_open(id) && this.mac(id).is_some_and(|mac| access.is_for(mac));
        if !this.read_with(cx, |this, _| may(this)).unwrap_or(false) {
            return;
        }
        let Ok(Seen::Monitors(after)) = access.monitors().await else {
            return;
        };
        let _ = this.update(cx, |this, cx| {
            if may(this) {
                this.compare(id, before, after, cx);
            }
        });
    }

    fn compare(
        &mut self,
        id: &str,
        before: &[Monitor],
        after: Vec<Monitor>,
        cx: &mut Context<Self>,
    ) {
        let Some(mac) = self.mac(id) else {
            return;
        };
        if let Some(changes) = macs::changes(before, &after) {
            let title = mac.title();
            let text = format!(
                "macOS did not bring {title}'s monitors back as they were. {changes} You can \
                 change this there in System Settings, under Displays."
            );
            // A window shows it once there is one again. None has to come for this alone,
            // while the user works on another Mac.
            self.warnings.monitors(id.to_owned(), text);
        }
        self.saw(id, after, cx);
    }
}

#[cfg(test)]
pub mod tests;
