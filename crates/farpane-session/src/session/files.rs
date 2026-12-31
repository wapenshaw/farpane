//! Files that are dragged between this PC and the Mac. The owner of the session
//! does what the user does with them on the Mac and sends all that has to go
//! there. Each copy has a thread of its own, which is the only one that waits for
//! a disk. No name and no path goes to the log.

use std::collections::VecDeque;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use farpane_protocol::files::{self, Said};
use farpane_protocol::messages::{Desktop, LEFT_BUTTON};

use super::{Event, Note, Owner, Text};
use crate::closing;
use crate::connect::Pace;
use crate::input::{Button, Input, Modifiers};

mod receive;
mod send;

/// How much of the Mac's files may wait for this PC's disk. The Mac waits above it.
pub const MOST_WAITING: usize = 8 << 20;
/// How much of this PC's files may wait to be sent. More would only make a key wait
/// longer behind it.
const MOST_UNSENT: usize = 2 * (files::MOST_DATA + 64);
/// How long the Mac may take to end a drag.
const ENDS: Duration = Duration::from_secs(1);
/// How many copies the Mac works on at once, both ways and of all jobs together. It
/// hung up when it had to send 143 files at a time.
const AT_ONCE: usize = 4;
/// How often the window hears how far a copy is.
const TELL: Duration = Duration::from_millis(100);
/// How often a copy that waits for the network looks whether it was stopped.
const LOOK: Duration = Duration::from_millis(100);

/// How copies between this PC and the Mac go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Files {
    /// This many are being dragged on the Mac, with the button held here, or 0 once
    /// that is over.
    Dragged(usize),
    /// More than one gesture could own the offer. Only copy these exact paths if
    /// the user reviews them and explicitly requests them with Session::get_files.
    Review { paths: Vec<Text>, folder: Place },
    Began {
        job: u32,
        to_mac: bool,
        /// Of the first of them.
        name: Text,
        items: usize,
    },
    /// So much of all is there, in bytes, or in files if many come from the Mac. The
    /// total is not known at first.
    Moved { job: u32, done: u64, total: u64 },
    /// The copy is over, and all of it is there unless `why` says otherwise. `place`
    /// is the first that came to this PC. Also after [`super::Session::stop_copy`], once
    /// nothing more can come. Cleanup failures are reported in `why`.
    Ended {
        job: u32,
        /// A normal stop, without a cleanup error.
        stopped: bool,
        place: Option<Place>,
        why: Option<String>,
    },
    /// Nothing was copied, for this reason.
    Refused(String),
}

/// Where a file came to. It prints without that.
#[derive(Clone, PartialEq, Eq)]
pub struct Place(pub PathBuf);

impl fmt::Debug for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a place")
    }
}

impl Files {
    /// For the log.
    pub(super) fn note(&self) {
        match self {
            Self::Dragged(items) => log::info!("{items} files are dragged on the Mac"),
            Self::Review { paths, .. } => log::info!("{} files need confirmation", paths.len()),
            Self::Began {
                job, to_mac, items, ..
            } => log::info!("copy {job} begins, to the Mac: {to_mac}, items: {items}"),
            Self::Moved { .. } => {}
            Self::Ended { job, why, .. } => {
                log::info!("copy {job} is over, whole: {}", why.is_none())
            }
            Self::Refused(why) => log::warn!("no copy: {why}"),
        }
    }
}

/// What the owner of a session has to do about files.
pub enum Act {
    /// Files with these names are dragged over the picture.
    Enter {
        names: Vec<String>,
        at: (u16, u16),
    },
    /// They are no longer.
    Leave,
    /// They are let go there.
    Drop {
        paths: Vec<PathBuf>,
        at: (u16, u16),
    },
    /// What is dragged on the Mac is let go here, to be saved in this folder.
    Take {
        folder: PathBuf,
        at: (u16, u16),
    },
    /// Copy without a drag.
    Put {
        paths: Vec<PathBuf>,
        folder: String,
    },
    Get {
        paths: Vec<String>,
        folder: PathBuf,
    },
    Stop(u32),
    /// The Mac's folder for the drag with this handle.
    Dropped(u32, String),
    /// The Mac's paths of what is dragged there.
    Dragged(Vec<String>),
    /// About the copy with this id.
    Said(u32, Said, Space),
    /// A job is ready for this copy, and hears [`Heard::Go`] once there is room for it.
    Wants(u32, u32),
    /// It has this to send.
    Part(u32, Vec<u8>, Space),
    /// It wants no more of this one of its copies.
    Quits(u32, u32),
    Moved(u32, u64, u64),
    /// How a job went. `None` if it was stopped before all was there.
    Ended(u32, Option<Outcome>),
}

#[derive(Default)]
pub struct Outcome {
    place: Option<PathBuf>,
    why: Option<String>,
}

impl Outcome {
    fn failed(why: impl Into<String>) -> Self {
        Self {
            place: None,
            why: Some(why.into()),
        }
    }
}

/// A job was stopped, or its session is over.
#[derive(Debug)]
struct Gone;

/// What a job hears from the Mac.
enum Heard {
    Folder(String),
    /// This copy can begin.
    Go(u32),
    Said(u32, Said, Space),
}

pub struct State {
    /// What the Mac can do: take files, and give them.
    takes: bool,
    gives: bool,
    last_id: u32,
    /// The drag from this PC that is over the Mac's desktop, by its handle.
    over: Option<u32>,
    /// The drag that ended last, until the Mac has said so, and since when. One that
    /// begins before that would end with it.
    ending: Option<(u32, Instant)>,
    /// The names of what is dragged over the picture meanwhile.
    next: Option<Vec<String>>,
    remote: RemoteDrag,
    jobs: Vec<Job>,
    /// The copies that wait until the Mac works on fewer, each after its job.
    wanted: VecDeque<(u32, u32)>,
    /// Jobs that write here and were stopped, and why. Only they know whether the last
    /// file was already there.
    stopping: Vec<(u32, String)>,
    /// Those that write here. They tidy up at the end.
    writing: Vec<JoinHandle<()>>,
}

/// The Mac numbers all its drag announcements alike. A movement with the button
/// down can also select text, in which case no announcement or end ever comes.
/// Count unmatched gestures rather than guessing from the network delay.
#[derive(Default)]
struct RemoteDrag {
    moved: bool,
    unmatched: usize,
    paths: Vec<String>,
}

impl RemoteDrag {
    fn release(&mut self) {
        if self.moved {
            self.unmatched = self.unmatched.saturating_add(1);
        }
        self.moved = false;
        self.paths.clear();
    }

    fn ended(&mut self) {
        self.paths.clear();
        if self.unmatched > 0 {
            self.unmatched -= 1;
        } else {
            self.moved = false;
        }
    }
}

impl State {
    pub fn new(desktop: &Desktop) -> Self {
        let all = |kinds: &[u8]| kinds.iter().all(|&kind| desktop.accepts(kind));
        let takes = all(&[files::DROPPED, files::DRAG, files::COPY]);
        let gives = all(&[files::DRAG, files::COPY]);
        log::info!("the Mac takes files: {takes}, gives them: {gives}");
        Self {
            takes,
            gives,
            last_id: 0,
            over: None,
            ending: None,
            next: None,
            remote: RemoteDrag::default(),
            jobs: Vec::new(),
            wanted: VecDeque::new(),
            stopping: Vec::new(),
            writing: Vec::new(),
        }
    }

    fn id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    /// Whether a drag from this PC was over the Mac's desktop. It is not any more.
    pub fn leaves(&mut self) -> bool {
        self.next = None;
        self.remote.release();
        self.ends().is_some()
    }

    /// The button goes down or up, which ends what it dragged on the Mac.
    pub fn grips(&mut self) {
        self.remote.release();
    }

    pub fn moved_with_button(&mut self) {
        if self.gives && self.over.is_none() {
            self.remote.moved = true;
        }
    }

    /// The button goes up for the drag from this PC.
    fn ends(&mut self) -> Option<u32> {
        let handle = self.over.take()?;
        self.ending = Some((handle, Instant::now()));
        Some(handle)
    }

    /// Whether the Mac has yet to end the last drag.
    fn is_ending(&self) -> bool {
        self.ending.is_some_and(|(_, since)| since.elapsed() < ENDS)
    }

    fn job(&mut self, id: u32) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.jobs.clear();
        for writing in self.writing.drain(..) {
            closing::wait_at_the_end(writing);
        }
    }
}

/// One drop, which can have several files and folders. Each of those is one copy for
/// the Mac.
struct Job {
    id: u32,
    to_mac: bool,
    /// The Mac has to name its folder for this drag first.
    waits: Option<u32>,
    /// The copies that the Mac still works on.
    open: Vec<u32>,
    heard: Sender<Heard>,
    gone: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.gone.store(true, Ordering::Relaxed);
    }
}

/// The way from a job to the owner.
struct Out {
    job: u32,
    notes: Sender<Note>,
    room: Arc<Room>,
    pace: Pace,
    gone: Arc<AtomicBool>,
}

impl Out {
    fn tell(&self, act: Act) -> Result<(), Gone> {
        self.notes.send(Note::Files(act)).map_err(|_| Gone)
    }

    /// Have this sent, once the network has room for it.
    fn part(&self, message: Vec<u8>) -> Result<(), Gone> {
        let space = self.room.take(message.len());
        while !self.pace.has_room(LOOK) {
            self.goes_on()?;
        }
        self.goes_on()?;
        self.tell(Act::Part(self.job, message, space))
    }

    fn goes_on(&self) -> Result<(), Gone> {
        match self.gone.load(Ordering::Relaxed) {
            true => Err(Gone),
            false => Ok(()),
        }
    }
}

/// How far a job is. It tells that now and then.
struct Progress {
    done: u64,
    total: u64,
    told: Option<Instant>,
}

impl Progress {
    fn new(total: u64) -> Self {
        Self {
            done: 0,
            total,
            told: None,
        }
    }

    fn add(&mut self, bytes: u64, out: &Out) -> Result<(), Gone> {
        self.done += bytes;
        if self.told.is_some_and(|told| told.elapsed() < TELL) {
            return Ok(());
        }
        self.told = Some(Instant::now());
        let total = self.total.max(self.done);
        out.tell(Act::Moved(out.job, self.done, total))
    }
}

/// Memory for what is on its way between two threads.
pub struct Room {
    most: usize,
    used: Mutex<usize>,
    freed: Condvar,
}

impl Room {
    pub fn new(most: usize) -> Arc<Self> {
        Arc::new(Self {
            most,
            used: Mutex::new(0),
            freed: Condvar::new(),
        })
    }

    /// Wait until so much fits. If it is more than all, it waits until nothing else
    /// is there.
    pub fn take(self: &Arc<Self>, bytes: usize) -> Space {
        let mut used = self.used.lock().expect("no holder panics");
        while *used > 0 && *used + bytes > self.most {
            used = self.freed.wait(used).expect("no holder panics");
        }
        *used += bytes;
        Space {
            room: Arc::clone(self),
            bytes,
        }
    }
}

/// A part of a [`Room`], until it is dropped.
pub struct Space {
    room: Arc<Room>,
    bytes: usize,
}

impl Drop for Space {
    fn drop(&mut self) {
        *self.room.used.lock().expect("no holder panics") -= self.bytes;
        self.room.freed.notify_all();
    }
}

/// Ends the Mac's own drag, with nothing let go.
pub fn escape() -> [Input; 2] {
    let key = || String::from("escape");
    [
        Input::KeyDown(key(), Modifiers::default()),
        Input::KeyUp(key()),
    ]
}

impl Owner {
    pub(super) fn files(&mut self, act: Act, on_event: &dyn Fn(Event)) -> anyhow::Result<()> {
        let tell = |files| on_event(Event::Files(files));
        match act {
            Act::Enter { names, at } => {
                self.files.next = Some(names);
                self.drag_on(at)?;
            }
            Act::Leave => self.drag_away()?,
            Act::Drop { paths, at } => {
                // The Mac waits with a button that goes up too soon.
                self.drag_on(at)?;
                let Some(handle) = self.files.ends() else {
                    self.files.next = None;
                    let why = match (self.files.takes, self.commands()) {
                        (false, _) => "This Mac does not take files.",
                        (_, false) => "Files can be copied only while you control the Mac.",
                        _ => "The Mac did not take the files. Drag them there again.",
                    };
                    tell(Files::Refused(why.into()));
                    return Ok(());
                };
                self.send_files(paths, None, Some(handle), &tell)?;
                self.input(Input::Release {
                    button: Button::Left,
                    at,
                })?;
            }
            Act::Take { folder, at } => {
                if self.may_copy() && self.files.gives && self.hands.holds(LEFT_BUTTON) {
                    let paths = std::mem::take(&mut self.files.remote.paths);
                    // The Mac may not let go of them where the pointer is.
                    for input in escape() {
                        self.input(input)?;
                    }
                    match paths.is_empty() {
                        true => {
                            let why = "The Mac did not hand over the files. Drag them here again.";
                            tell(Files::Refused(why.into()));
                        }
                        false if self.files.remote.unmatched > 0 => tell(Files::Review {
                            paths: paths.into_iter().map(Text).collect(),
                            folder: Place(folder),
                        }),
                        false => self.save_files(paths, folder, &tell)?,
                    }
                }
                self.input(Input::Release {
                    button: Button::Left,
                    at,
                })?;
            }
            Act::Put { paths, folder } => {
                if self.may_copy() && self.files.takes {
                    self.send_files(paths, Some(folder), None, &tell)?;
                }
            }
            Act::Get { paths, folder } => {
                if self.may_copy() && self.files.gives {
                    self.save_files(paths, folder, &tell)?;
                }
            }
            Act::Stop(id) => {
                if let Some(at) = self.files.jobs.iter().position(|job| job.id == id) {
                    let job = self.files.jobs.remove(at);
                    self.stop_job(job, "It was stopped.", &tell)?;
                    self.begin_wanted();
                }
            }
            Act::Dropped(handle, folder) => {
                if self.files.over == Some(handle) {
                    // The Mac let go of them before the user did.
                    self.drag_away()?;
                }
                if self
                    .files
                    .ending
                    .is_some_and(|(ending, _)| ending == handle)
                {
                    self.files.ending = None;
                    if let Some(at) = self.hands.spot() {
                        self.drag_next(at)?;
                    }
                }
                let mut jobs = self.files.jobs.iter_mut();
                if let Some(job) = jobs.find(|job| job.waits == Some(handle)) {
                    job.waits = None;
                    let _ = job.heard.send(Heard::Folder(folder));
                }
            }
            Act::Dragged(paths) => {
                self.files.remote.paths.clear();
                if paths.is_empty() {
                    self.files.remote.ended();
                    tell(Files::Dragged(0));
                } else if self.files.over.is_some() {
                    // The button took hold of files of the Mac instead. They stay.
                    self.drag_away()?;
                } else if self.files.remote.moved
                    && self.may_copy()
                    && self.hands.holds(LEFT_BUTTON)
                {
                    tell(Files::Dragged(paths.len()));
                    self.files.remote.paths = paths;
                }
            }
            Act::Said(copy, said, space) => {
                let mut jobs = self.files.jobs.iter_mut();
                let Some(job) = jobs.find(|job| job.open.contains(&copy)) else {
                    return Ok(());
                };
                if matches!(said, Said::End(_) | Said::Completed(_)) {
                    job.open.retain(|&open| open != copy);
                }
                let _ = job.heard.send(Heard::Said(copy, said, space));
                self.begin_wanted();
            }
            Act::Wants(id, copy) => {
                self.files.wanted.push_back((id, copy));
                self.begin_wanted();
            }
            Act::Part(id, message, _space) => {
                if self.files.job(id).is_some() {
                    self.send(&message)?;
                }
            }
            Act::Quits(id, copy) => {
                let job = self.files.job(id);
                let was_open = job.is_some_and(|job| {
                    let before = job.open.len();
                    job.open.retain(|&open| open != copy);
                    job.open.len() < before
                });
                if was_open {
                    self.stop_copies(&[copy])?;
                    self.begin_wanted();
                }
            }
            Act::Moved(job, done, total) => {
                if self.files.job(job).is_some() {
                    tell(Files::Moved { job, done, total });
                }
            }
            Act::Ended(id, outcome) => {
                let mut stopping = self.files.stopping.iter();
                let why = match stopping.position(|(job, _)| *job == id) {
                    Some(at) => self.files.stopping.remove(at).1,
                    None => {
                        let Some(at) = self.files.jobs.iter().position(|job| job.id == id) else {
                            return Ok(());
                        };
                        let job = self.files.jobs.remove(at);
                        self.stop_copies(&job.open)?;
                        self.begin_wanted();
                        String::new()
                    }
                };
                // All of it can be there although it was to stop.
                let stopped = outcome.is_none();
                let Outcome { place, why } = outcome.unwrap_or(Outcome::failed(why));
                tell(Files::Ended {
                    job: id,
                    stopped,
                    place: place.map(Place),
                    why,
                });
            }
        }
        Ok(())
    }

    fn may_copy(&self) -> bool {
        self.commands() && !self.is_quiet() && !self.resizing.load(Ordering::Relaxed)
    }

    /// Begin a drag on the Mac for the files that are over the picture, with its button
    /// held until they are let go.
    fn drag_next(&mut self, at: (u16, u16)) -> anyhow::Result<()> {
        let Some(names) = self.files.next.take() else {
            return Ok(());
        };
        if !self.may_copy() || !self.files.takes || self.files.over.is_some() {
            return Ok(());
        }
        let handle = self.files.id();
        let Some(drag) = files::drag_in(handle, &names) else {
            return Ok(());
        };
        self.input(Input::ReleaseAll)?;
        self.input(Input::Move(at.0, at.1))?;
        self.send(&drag)?;
        self.input(Input::Press {
            button: Button::Left,
            click: 1,
            at,
        })?;
        self.files.over = Some(handle);
        Ok(())
    }

    /// The pointer moves, with files that wait for the last drag to end.
    pub(super) fn drag_on(&mut self, at: (u16, u16)) -> anyhow::Result<()> {
        match self.files.next.is_some() && !self.files.is_ending() {
            true => self.drag_next(at),
            false => Ok(()),
        }
    }

    /// End a drag that began here, with nothing let go on the Mac.
    pub(super) fn drag_away(&mut self) -> anyhow::Result<()> {
        if !self.files.leaves() {
            return Ok(());
        }
        // The button may only go up once the Mac's drag is over.
        for input in escape() {
            self.input(input)?;
        }
        self.input(Input::ReleaseAll)
    }

    /// The session ends. What is unfinished here goes away meanwhile.
    pub(super) fn stop_all_copies(&mut self) -> anyhow::Result<()> {
        for job in std::mem::take(&mut self.files.jobs) {
            self.stop_copies(&job.open)?;
        }
        Ok(())
    }

    /// The user only watches from now on, so no copy goes on either.
    pub(super) fn watch_stops_copies(&mut self, on_event: &dyn Fn(Event)) -> anyhow::Result<()> {
        let tell = |files| on_event(Event::Files(files));
        for job in std::mem::take(&mut self.files.jobs) {
            self.stop_job(job, "View only was turned on.", &tell)?;
        }
        Ok(())
    }

    /// Nothing more goes to the Mac for this job from here on. One that writes here says
    /// itself when it has stopped, as it may be about to put a file into its place.
    fn stop_job(&mut self, job: Job, why: &str, tell: &dyn Fn(Files)) -> anyhow::Result<()> {
        self.stop_copies(&job.open)?;
        match job.to_mac {
            true => tell(Files::Ended {
                job: job.id,
                stopped: true,
                place: None,
                why: Some(why.into()),
            }),
            false => self.files.stopping.push((job.id, why.into())),
        }
        Ok(())
    }

    /// Let the copies begin that waited longest, as far as there is room for them.
    fn begin_wanted(&mut self) {
        let State { jobs, wanted, .. } = &mut self.files;
        let mut open: usize = jobs.iter().map(|job| job.open.len()).sum();
        while open < AT_ONCE
            && let Some((id, copy)) = wanted.pop_front()
        {
            // Those of a job that is gone are passed over.
            if let Some(job) = jobs.iter_mut().find(|job| job.id == id) {
                job.open.push(copy);
                open += 1;
                let _ = job.heard.send(Heard::Go(copy));
            }
        }
    }

    fn stop_copies(&mut self, copies: &[u32]) -> anyhow::Result<()> {
        copies
            .iter()
            .try_for_each(|&copy| self.send(&files::stop(copy)))
    }

    fn send_files(
        &mut self,
        paths: Vec<PathBuf>,
        folder: Option<String>,
        waits: Option<u32>,
        tell: &dyn Fn(Files),
    ) -> anyhow::Result<()> {
        let copies: Vec<_> = paths
            .into_iter()
            .map(|path| (self.files.id(), path))
            .collect();
        let first = copies.first().and_then(|(_, path)| path.file_name());
        let name = first.unwrap_or_default().to_string_lossy().into_owned();
        let items = copies.len();
        let (out, heard) = self.job(true, waits)?;
        let job = out.job;
        thread::spawn(move || send::run(copies, folder, &out, &heard));
        tell(Files::Began {
            job,
            to_mac: true,
            name: Text(name),
            items,
        });
        Ok(())
    }

    fn save_files(
        &mut self,
        paths: Vec<String>,
        folder: PathBuf,
        tell: &dyn Fn(Files),
    ) -> anyhow::Result<()> {
        let copies: Vec<_> = paths
            .into_iter()
            .map(|path| (self.files.id(), path))
            .collect();
        let name = copies
            .first()
            .map_or("", |(_, path)| receive::name_of(path));
        let (name, items) = (Text(name.into()), copies.len());
        let (out, heard) = self.job(false, None)?;
        let job = out.job;
        self.files.writing.retain(|writing| !writing.is_finished());
        let writing = thread::spawn(move || receive::run(copies, &folder, &out, &heard));
        self.files.writing.push(writing);
        tell(Files::Began {
            job,
            to_mac: false,
            name,
            items,
        });
        Ok(())
    }

    fn job(&mut self, to_mac: bool, waits: Option<u32>) -> anyhow::Result<(Out, Receiver<Heard>)> {
        let (id, gone) = (self.files.id(), Arc::new(AtomicBool::new(false)));
        let (tell, heard) = mpsc::channel();
        let out = Out {
            job: id,
            notes: self.notes.clone(),
            room: Room::new(MOST_UNSENT),
            pace: self.writer.pace()?,
            gone: Arc::clone(&gone),
        };
        self.files.jobs.push(Job {
            id,
            to_mac,
            waits,
            open: Vec::new(),
            heard: tell,
            gone,
        });
        Ok((out, heard))
    }
}
