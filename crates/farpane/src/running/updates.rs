//! Farpane's own updates, for as long as it runs: when the feed is asked, what it said,
//! and the download and installation that the user asked for. `update.rs` does the work,
//! on threads of its own. One thing goes on at a time.
//!
//! Nothing is installed while a Mac is open, is signed in to, or is still being closed,
//! or while something else is unfinished, as Farpane ends for it. That can change during
//! each wait on the way there, so it is looked at again after each (`keeps_update_back`).

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use gpui::{AppContext as _, Context, Task};

use super::{Running, Unfinished};
use crate::clock::{self, Time};
use crate::macs::Closed;
use crate::update::{self, Checked, Found, Offer, Place, Problem, Restart, Source, Started};

/// How long after the start the feed is first asked, so that it does not slow the start.
pub const FIRST_CHECK: Duration = Duration::from_secs(10);
pub const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Puts a file that was checked in place, or gives what starts it.
pub type Install = Rc<dyn Fn(Checked, &Place, &Restart) -> io::Result<Option<Started>>>;

/// What this copy of Farpane can do about updates.
pub struct Setup {
    pub source: Source,
    /// The folder of the settings.
    pub settings: PathBuf,
    pub restart: Restart,
    /// Where the file would go, if this copy can be updated at all.
    pub place: fn(&Path) -> Option<Place>,
    pub install: Install,
    /// Ask by itself, which a development build does not.
    pub automatic: bool,
}

/// How the last check went, while there is no newer version.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Last {
    NeverAsked,
    UpToDate(Time),
    /// There is a newer version, and nothing of it for this system.
    Nothing,
    Failed(Problem),
}

/// A newer version, and how far the user has taken it.
#[derive(Debug, Clone, PartialEq)]
pub struct Newer {
    pub offer: Offer,
    /// `None` if this copy cannot update itself.
    pub place: Option<Place>,
    pub step: Step,
    /// Why the last step did not work.
    pub problem: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Offered,
    Downloading {
        arrived: u64,
    },
    /// The file is there, and it is the one that the feed named.
    Ready,
    /// It is checked once more, and then run.
    Installing,
}

pub struct Updates {
    setup: Setup,
    checking: bool,
    last: Last,
    newer: Option<Newer>,
    /// Gives up the download that goes on.
    cancel: Arc<AtomicBool>,
    /// The file that is ready, where it stays open from its download to its installation.
    held: Option<File>,
    _schedule: Option<Task<()>>,
}

impl Updates {
    pub fn is_checking(&self) -> bool {
        self.checking
    }

    pub fn last(&self) -> Last {
        self.last
    }

    pub fn newer(&self) -> Option<&Newer> {
        self.newer.as_ref()
    }

    /// Whether something is under way, so that nothing else starts.
    fn is_busy(&self) -> bool {
        self.checking
            || self
                .newer
                .as_ref()
                .is_some_and(|newer| newer.step != Step::Offered)
    }
}

/// Why Farpane does not end for an update yet.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Back {
    /// A Mac is open, or on its way in or out.
    Session,
    Unfinished(Unfinished),
}

impl Back {
    /// The sheet says by itself that a Mac is open.
    fn says(self) -> Option<&'static str> {
        match self {
            Self::Session => None,
            Self::Unfinished(Unfinished::Warning) => {
                Some("Farpane has to tell you something first.")
            }
            Self::Unfinished(Unfinished::Passwords) => {
                Some("A password is still being saved. Try again in a moment.")
            }
            Self::Unfinished(Unfinished::Changes) => Some("Your changes have to be saved first."),
        }
    }
}

/// What a download says while it goes on.
enum Says {
    Arrived(u64),
    Done(Result<Option<File>, Problem>),
}

impl Running {
    /// From now on Farpane can update itself. What an earlier update left behind goes.
    pub fn set_up_updates(&mut self, setup: Setup, cx: &mut Context<Self>) {
        let (place, settings) = (setup.place, setup.settings.clone());
        let automatic = setup.automatic;
        // Waits for no window and no user, so it can take its time.
        cx.background_spawn(async move {
            if let Some(place) = place(&settings) {
                update::remove_unused(&place.part);
                update::remove_unused(&place.ready);
            }
        })
        .detach();
        let schedule = automatic.then(|| {
            cx.spawn(async move |this, cx| {
                let mut wait = FIRST_CHECK;
                loop {
                    cx.background_executor().timer(wait).await;
                    wait = CHECK_EVERY;
                    let asked = this.update(cx, |this, cx| {
                        // A file that cannot be read may say that the user turned it off.
                        let store = this.store();
                        if store.checks_updates && store.closed() != Some(Closed::Unread) {
                            this.check_for_updates(cx);
                        }
                    });
                    if asked.is_err() {
                        return;
                    }
                }
            })
        });
        self.updates = Some(Updates {
            setup,
            checking: false,
            last: Last::NeverAsked,
            newer: None,
            cancel: Arc::default(),
            held: None,
            _schedule: schedule,
        });
        cx.notify();
    }

    /// `None` if this build does not update itself.
    pub fn updates(&self) -> Option<&Updates> {
        self.updates.as_ref()
    }

    /// A Mac has a window, is being signed in to, or is still being closed or looked at.
    pub fn in_session(&self) -> bool {
        !self.open.is_empty()
            || !self.closing.is_empty()
            || self.comparing > 0
            || Rc::strong_count(&self.signing_in) > 1
    }

    /// Whoever signs in to a Mac holds this until that is over.
    pub fn signing_in(&self) -> Rc<()> {
        Rc::clone(&self.signing_in)
    }

    /// Ask the feed, unless something else about updates goes on.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let Some(updates) = &mut self.updates else {
            return;
        };
        if updates.is_busy() {
            return;
        }
        updates.checking = true;
        cx.notify();
        let source = updates.setup.source.clone();
        let (place, settings) = (updates.setup.place, updates.setup.settings.clone());
        let found = on_thread(move || {
            let found = update::check(&source)?;
            let newer = matches!(found, Found::Newer(_));
            Ok((found, newer.then(|| place(&settings)).flatten()))
        });
        cx.spawn(async move |this, cx| {
            let found = found.recv().await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update(cx, |this, cx| this.checked_updates(found, cx));
        })
        .detach();
    }

    fn checked_updates(
        &mut self,
        found: Result<(Found, Option<Place>), Problem>,
        cx: &mut Context<Self>,
    ) {
        let Some(updates) = &mut self.updates else {
            return;
        };
        updates.checking = false;
        match found {
            Ok((Found::Newer(offer), place)) => {
                log::info!("version {} of Farpane is there", offer.version);
                updates.newer = Some(Newer {
                    offer,
                    place,
                    step: Step::Offered,
                    problem: None,
                });
            }
            Ok((Found::UpToDate, _)) => {
                (updates.newer, updates.last) = (None, Last::UpToDate(clock::local()));
            }
            Ok((Found::Nothing, _)) => (updates.newer, updates.last) = (None, Last::Nothing),
            // What was found before is still there.
            Err(problem) => {
                log::info!("the check for updates failed: {problem:?}");
                updates.last = Last::Failed(problem);
            }
        }
        cx.notify();
    }

    /// The user asked for the file of the newer version.
    pub fn download_update(&mut self, cx: &mut Context<Self>) {
        let Some(updates) = &mut self.updates else {
            return;
        };
        if updates.is_busy() {
            return;
        }
        let Some(newer) = &mut updates.newer else {
            return;
        };
        let Some(place) = newer.place.clone() else {
            return;
        };
        (newer.step, newer.problem) = (Step::Downloading { arrived: 0 }, None);
        updates.cancel = Arc::default();
        let (source, offer) = (updates.setup.source.clone(), newer.offer.clone());
        let cancel = Arc::clone(&updates.cancel);
        let (says, heard) = async_channel::unbounded();
        let progress = says.clone();
        let work = move || {
            let mut told = 0;
            let mut arrived = |size: u64| {
                // A hundred steps are as many as anyone sees.
                if (size - told) * 100 >= offer.size || size == offer.size {
                    told = size;
                    let _ = progress.try_send(Says::Arrived(size));
                }
            };
            let done = update::download(&source, &offer, &place.part, &cancel, &mut arrived);
            let done = done.and_then(|file| {
                update::finish(file, &place.part, &place.ready).map_err(|_| Problem::Disk)
            });
            let _ = says.try_send(Says::Done(done));
        };
        start(work);
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                let says = heard.recv().await;
                let says = says.unwrap_or(Says::Done(Err(Problem::Disk)));
                let is_done = matches!(says, Says::Done(_));
                let heard = this.update(cx, |this, cx| this.downloads(says, cx));
                if is_done || heard.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn downloads(&mut self, says: Says, cx: &mut Context<Self>) {
        let Some(updates) = &mut self.updates else {
            return;
        };
        let cancelled = updates.cancel.load(Ordering::Relaxed);
        let Some(newer) = &mut updates.newer else {
            return;
        };
        match says {
            Says::Arrived(arrived) => newer.step = Step::Downloading { arrived },
            Says::Done(Ok(held)) if !cancelled => {
                newer.step = Step::Ready;
                updates.held = held;
            }
            // It was all there before the user gave it up.
            Says::Done(Ok(held)) => {
                newer.step = Step::Offered;
                drop(held);
                if let Some(place) = &newer.place {
                    update::remove_unused(&place.ready);
                }
            }
            Says::Done(Err(problem)) => {
                newer.step = Step::Offered;
                if problem != Problem::Cancelled {
                    log::warn!("the update was not downloaded: {problem:?}");
                    newer.problem = Some(problem.says_of_download());
                }
            }
        }
        cx.notify();
    }

    pub fn cancel_download(&mut self) {
        if let Some(updates) = &self.updates {
            updates.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The user asked to install what was downloaded. It does not while a Mac is open,
    /// and Farpane ends for it only once everything is saved.
    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let back = self.keeps_update_back();
        let Some(updates) = &mut self.updates else {
            return;
        };
        let Some(newer) = &mut updates.newer else {
            return;
        };
        let Some(place) = newer.place.clone() else {
            return;
        };
        if newer.step != Step::Ready {
            return;
        }
        if let Some(back) = back {
            newer.problem = back.says();
            cx.notify();
            return;
        }
        (newer.step, newer.problem) = (Step::Installing, None);
        let (source, offer) = (updates.setup.source.clone(), newer.offer.clone());
        let held = updates.held.take();
        let checked = on_thread(move || update::check_again(&source, &offer, place.ready, held));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let checked = checked.recv().await.unwrap_or(Err(Problem::Disk));
            let _ = this.update(cx, |this, cx| this.install_checked(checked, cx));
        })
        .detach();
    }

    /// Why Farpane must not end for an update now.
    fn keeps_update_back(&mut self) -> Option<Back> {
        if self.in_session() {
            return Some(Back::Session);
        }
        self.unfinished().map(Back::Unfinished)
    }

    fn install_checked(&mut self, checked: Result<Checked, Problem>, cx: &mut Context<Self>) {
        // Before the installation, and not only before the end: on Linux it is what puts the
        // new file in place.
        let back = self.keeps_update_back();
        let Some(updates) = &mut self.updates else {
            return;
        };
        let Some(newer) = &mut updates.newer else {
            return;
        };
        cx.notify();
        let checked = match checked {
            Ok(checked) => checked,
            Err(problem) => {
                log::warn!("the update was not installed: {problem:?}");
                (newer.step, newer.problem) = (Step::Offered, Some(problem.says_of_download()));
                return;
            }
        };
        // It waits, also if nothing says where to put it.
        let Some(place) = newer.place.as_ref().filter(|_| back.is_none()) else {
            (newer.step, newer.problem) = (Step::Ready, back.and_then(Back::says));
            updates.held = Some(checked.held);
            return;
        };
        match (updates.setup.install)(checked, place, &updates.setup.restart) {
            // It is in place.
            Ok(None) => self.installed(Ok(()), cx),
            Ok(Some(started)) => {
                let started = on_thread(started);
                cx.spawn(async move |this, cx| {
                    let gone = || Err(io::Error::other("its thread did not start"));
                    let started = started.recv().await.unwrap_or_else(|_| gone());
                    let _ = this.update(cx, |this, cx| this.installed(started, cx));
                })
                .detach();
            }
            Err(error) => self.installed(Err(error), cx),
        }
    }

    /// What was to install it says that it does, or why not.
    fn installed(&mut self, started: io::Result<()>, cx: &mut Context<Self>) {
        // A Mac may have been opened while Setup started, or something changed that cannot
        // be saved. Then Farpane stays, and Setup asks the user to close it.
        let back = self.keeps_update_back();
        let Some(newer) = self
            .updates
            .as_mut()
            .and_then(|updates| updates.newer.as_mut())
        else {
            return;
        };
        cx.notify();
        match started {
            Ok(()) => match back {
                Some(back) => (newer.step, newer.problem) = (Step::Ready, back.says()),
                None => {
                    log::info!("Farpane ends to install version {}", newer.offer.version);
                    Self::end(cx);
                }
            },
            Err(error) => {
                log::error!("the update could not be started: {error}");
                (newer.step, newer.problem) = (Step::Ready, Some(Problem::Start.says()));
            }
        }
    }
}

/// Run `work` on a thread of its own. Without one, it is done with and says nothing.
fn start(work: impl FnOnce() + Send + 'static) {
    let started = thread::Builder::new()
        .name("farpane-update".into())
        .spawn(work);
    if started.is_err() {
        log::error!("the thread for an update did not start");
    }
}

/// The same, with its answer.
fn on_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> async_channel::Receiver<T> {
    let (done, answer) = async_channel::bounded(1);
    start(move || {
        let _ = done.try_send(work());
    });
    answer
}
