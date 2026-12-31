//! The threads of one connection. One reads the socket, one decodes, and one
//! owns the session and is the only one that sends.

use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use farpane_media::{Chroma, FFmpeg, Plan, Route};
use farpane_protocol::Error;
use farpane_protocol::cursor::Cursor;
use farpane_protocol::files::Said;
use farpane_protocol::frame::Rect;
use farpane_protocol::media::{Codec, MOST_BITS, Offer, Reply, Wish};
use farpane_protocol::messages::{self, Answer, Display, Layout, VirtualDisplay};
use farpane_protocol::pasteboard::{Archive, Picture};
use farpane_protocol::record::InputCipher;
use farpane_protocol::signin::{Dialect, Method};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::address::{self, Address};
use crate::check;
use crate::closing;
use crate::connect::{Clear, Config, Writer, describe};
use crate::ending::{self, Cause, ClosedInOrder, Decided, Fault, NoFFmpeg, mode_fault};
use crate::flow::{Drained, Flow};
use crate::hearing::{self, Hearing};
use crate::input::{Chord, Hands, Input};
use crate::limit::{Limit, Trouble};
use crate::observed::{Observed, SoundSeen, VideoSeen};
use crate::screen::Screen;
use crate::stats::Meter;
use crate::updates::{Sink, Updates, reason};
use crate::video::{self, Report, Streams, Wanted};
use clipboard::{Clip, Copied, Png};
use early::{Early, Kept};

mod clipboard;
mod early;
mod files;

pub use files::{Files, Place};

/// How long the Mac may stay silent. It sends something every 2 seconds.
const PATIENCE: Duration = Duration::from_secs(20);
/// The Mac sets no limit for the person there to answer.
const ANSWER: Duration = Duration::from_secs(24 * 60 * 60);
/// Undecoded data to hold before making the Mac wait.
const QUEUE: usize = 256 << 20;
/// Stop the pushes once updates have waited longer than `PAUSE_AT` for all of
/// `PAUSE_AFTER`, and start them again below `RESUME_AT`. What waits behind a
/// full picture does not count, because pausing asks for another one, over and
/// over.
const PAUSE_AT: Duration = Duration::from_millis(100);
const PAUSE_AFTER: Duration = Duration::from_millis(250);
const RESUME_AT: Duration = Duration::from_millis(30);
/// How long to wait for a layout with only the main display.
const SWITCH: Duration = Duration::from_secs(3);
/// How long a window keeps its size before the Mac is asked to fit it, and how
/// long the Mac then has to answer.
const SETTLED: Duration = Duration::from_millis(250);
const RESCALE: Duration = Duration::from_secs(10);
/// The virtual display's refreshes a second.
const REFRESH: u8 = 60;
/// How long the Mac may take to show its video.
const START: Duration = Duration::from_secs(20);
/// How long closing may wait for the Mac to read the last messages, which
/// release its keys. Cutting the connection at once can lose them.
const GOODBYE: Duration = Duration::from_millis(300);
/// How long it may wait if one of them locks the Mac. A Mac that is sending a
/// whole picture reads nothing until that is done.
const LOCKING: Duration = Duration::from_secs(3);
/// How long after signing in a Mac ignores keys and clicks. The real one took the first
/// 2.07 s after it in High Performance, 2.19 s in Standard and in Full Quality, whether
/// anything was sent before or not. What the user does meanwhile is kept for then.
pub const IGNORES_INPUT: Duration = Duration::from_millis(2500);
/// How long to leave a Mac alone after a session. Its Screen Sharing service quits
/// about 0.2 s after the last one. It cuts off whoever connects just then, and
/// after that everyone for about 8 s. Half a second was always enough.
const REST: Duration = Duration::from_secs(1);
/// How long to go on trying while a Mac hangs up before any password was sent.
const HANGS_UP: Duration = Duration::from_secs(12);
/// How often to look whether a session that waits was closed.
const LOOK: Duration = Duration::from_millis(50);

/// When the last session with each Mac ended, by address.
static ENDED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

/// A connection to this Mac was just closed.
pub(crate) fn left(mac: &str) {
    let mut all = ENDED.lock().expect("no holder panics");
    all.retain(|(other, _)| other != mac);
    all.push((mac.to_owned(), Instant::now()));
}

/// How long this Mac is still to be left alone.
pub(crate) fn rest_left(mac: &str) -> Duration {
    let all = ENDED.lock().expect("no holder panics");
    let ended = all.iter().find(|(other, _)| other == mac);
    ended.map_or(Duration::ZERO, |(_, at)| REST.saturating_sub(at.elapsed()))
}

/// How many sessions there have been, so that the log can tell them apart.
static SESSIONS: AtomicU32 = AtomicU32::new(0);

pub struct Login {
    pub username: String,
    pub password: Zeroizing<String>,
    /// Who the person at the Mac is told is asking.
    pub viewer: String,
}

/// How the Mac sends its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every pixel exactly as on the Mac.
    FullQuality,
    /// Coarse while something moves, then refined.
    Standard,
    /// Video, with the Mac's sound. With a virtual display the Mac's own monitors are
    /// off and its speakers silent meanwhile. `None` shows one of those monitors as it
    /// is instead, and the Mac goes on playing its sound too.
    HighPerformance(Option<VirtualDisplay>),
}

/// What the user chose for a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub mode: Mode,
    /// Which of the Mac's own monitors to show, or `None` for the main one,
    /// which also stands in for one that is gone.
    pub monitor: Option<u32>,
    /// Play the Mac's sound here, which only High Performance brings.
    pub sound: bool,
    /// Send this PC's pointer and keys, if the Mac allows it.
    pub control: bool,
    /// Begin by only watching, until [`Session::set_view_only`] says otherwise.
    pub watching: bool,
    /// Lock the Mac when the user disconnects. Needs `control`.
    pub lock_after: bool,
    /// For how long after signing in input is kept back, as the Mac would ignore it. A
    /// real one needs [`IGNORES_INPUT`].
    pub input_after: Duration,
    /// Ask whoever is using the Mac to share it. Otherwise the session ends
    /// there, and they notice nothing.
    pub ask: bool,
    /// The most that High Performance's video may take, in bits a second.
    pub most_bits: u32,
    /// What is to decode the video. Without a choice, or if that does not work here,
    /// it is the fastest that does.
    pub decoder: Option<Route>,
}

impl From<Mode> for Options {
    fn from(mode: Mode) -> Self {
        Self {
            mode,
            monitor: None,
            sound: true,
            control: true,
            watching: false,
            lock_after: false,
            input_after: Duration::ZERO,
            ask: true,
            most_bits: MOST_BITS,
            decoder: None,
        }
    }
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::FullQuality => "Full Quality",
            Self::Standard => "Standard",
            Self::HighPerformance(_) => "High Performance",
        }
    }
}

/// One of the Mac's own monitors, as it is set there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitor {
    pub id: u32,
    pub main: bool,
    /// Where it stands beside the others, in points.
    #[serde(default)]
    pub origin: (i16, i16),
    /// The size its windows and text go by.
    pub points: (u16, u16),
    pub pixels: (u16, u16),
}

impl Monitor {
    /// From the left to the right, as they stand beside each other.
    fn all(layout: &Layout) -> Vec<Self> {
        let monitor = |display: &Display| Self {
            id: display.id,
            main: display.main,
            origin: display.origin,
            points: display.points,
            pixels: display.pixels(),
        };
        let mut monitors: Vec<_> = layout.displays.iter().map(monitor).collect();
        monitors.sort_by_key(|monitor| monitor.origin);
        monitors
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Connecting,
    SigningIn,
    /// Someone else is using the Mac and has been asked to share it.
    WaitingForPerson,
    Securing,
}

/// Text from a clipboard. Its Debug output has the length only, so that it is
/// never written to the log.
#[derive(Clone, PartialEq, Eq)]
pub struct Text(pub String);

impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "text of {} bytes", self.0.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Stage(Stage),
    /// The Mac's own monitors, at first and whenever they change. Not with a
    /// virtual display.
    Monitors(Vec<Monitor>),
    /// The encrypted session works, and the picture follows.
    Opened {
        name: String,
        /// The desktop's full size, which input refers to. The picture can be
        /// smaller.
        size: (u16, u16),
        /// Whether the Mac lets this account control it.
        control: bool,
    },
    /// The desktop gets another size. Input is held back until [`Event::Resized`], as
    /// the old picture says nothing about the new one.
    Resizing,
    /// The desktop has this size now, and all of its picture is there.
    Resized((u16, u16)),
    /// The Mac's displays went to sleep or woke up.
    Asleep(bool),
    /// The Mac's pointer shape, or `None` for the arrow.
    Cursor(Option<Cursor>),
    /// The Mac said its clipboard changed.
    ClipboardChanged,
    /// Text from the Mac's clipboard, answering a request. `echo` is set when it
    /// is the text this PC sent last, which needs no copying back.
    Clipboard {
        text: Text,
        echo: bool,
    },
    /// Text from the Mac's clipboard was more than 1 MiB, and was not taken.
    ClipboardTooLarge,
    /// The Mac marks what was copied there as secret, so it was not taken.
    ClipboardSecret,
    /// A picture from the Mac's clipboard, which has no text. Only if pictures are
    /// allowed.
    ClipboardPicture(Picture),
    /// The picture from the Mac's clipboard, or one to send there, was too large.
    ClipboardPictureTooLarge,
    /// About the files that are copied, or that could be.
    Files(Files),
    /// The name and size of each flavor in the Mac's last archive, never the
    /// contents.
    Formats(Vec<(String, u64)>),
    /// High Performance loses too many packets on this network to be of use.
    Struggling,
    /// The Mac has sent nothing for a while, so input is held back. It comes
    /// back by itself once the Mac talks again.
    Quiet(bool),
    /// The Mac's sound does not play, for this reason.
    Silent(String),
    /// It plays again after that.
    Audible,
    /// Always the last event. It does not come after [`Session::close`]. `again`
    /// says whether a new connection may be tried, as the network may be back.
    /// `by_mac` is set when the Mac or someone at it decided so, by ending or
    /// refusing the session. `fault` is set when the video mode itself failed.
    Ended {
        why: String,
        again: bool,
        by_mac: bool,
        fault: Option<Fault>,
        /// How far it had come.
        cause: Cause,
    },
}

impl Event {
    /// For the log, without the names of people or computers.
    fn note(&self) {
        match self {
            Self::Stage(stage) => log::info!("stage: {stage:?}"),
            Self::Monitors(monitors) => log::info!("the Mac's monitors: {monitors:?}"),
            Self::Opened { size, control, .. } => {
                log::info!("opened at {size:?}, control {control}");
            }
            Self::Resizing => log::info!("the desktop gets another size"),
            Self::Resized(size) => log::info!("the desktop is {size:?} now"),
            Self::Asleep(asleep) => log::info!("the Mac's displays sleep: {asleep}"),
            Self::Cursor(_) => {}
            Self::ClipboardChanged => log::info!("the Mac's clipboard changed"),
            Self::Clipboard { .. } => log::info!("the Mac's clipboard text came"),
            Self::ClipboardTooLarge => log::info!("the Mac's clipboard text was too large"),
            Self::ClipboardSecret => log::info!("the Mac's clipboard is secret, and was left out"),
            Self::ClipboardPicture(_) => log::info!("the Mac's clipboard picture came"),
            Self::ClipboardPictureTooLarge => log::info!("a clipboard picture was too large"),
            Self::Files(files) => files.note(),
            Self::Formats(formats) => {
                log::info!("the Mac's clipboard holds {} kinds of data", formats.len());
            }
            Self::Struggling => log::warn!("the network keeps losing the video"),
            Self::Quiet(quiet) => log::warn!("the Mac sends nothing: quiet {quiet}"),
            Self::Silent(why) => log::warn!("no sound: {why}"),
            Self::Audible => log::info!("the sound plays again"),
            // With more detail where it happened.
            Self::Ended { .. } => {}
        }
    }
}

/// Dropping this disconnects.
pub struct Session {
    number: u32,
    pub mode: Mode,
    pub screen: Arc<Screen>,
    pub meter: Arc<Meter>,
    sound: Arc<Wanted>,
    line: Arc<Line>,
    /// Whether closing it is to lock the Mac, as far as the user wants that.
    locks: AtomicBool,
    /// The user only watches, which never locks the Mac.
    watching: AtomicBool,
    notes: Sender<Note>,
    /// Inputs sent and not yet taken by the owner. Typing waits for these.
    queued: Arc<AtomicUsize>,
    /// Hangs up once the session's thread has finished. In a mutex, so that a
    /// session can be shared with the thread that closes it.
    finished: Mutex<Receiver<Never>>,
}

/// The connection, once there is one, so that another thread can cut it.
struct Line {
    /// The Mac's address, as [`ENDED`] has it.
    mac: String,
    state: Mutex<LineState>,
    /// The Mac has been silent for a while. Input is not sent meanwhile.
    quiet: Arc<AtomicBool>,
    /// Video of another size is on its way. Input is not sent meanwhile.
    resizing: Arc<AtomicBool>,
    /// From when the Mac no longer ignores input. Known once it has taken the password.
    listens_at: OnceLock<Instant>,
    /// Pictures on the clipboard are allowed. Where not, the Mac's are not even
    /// kept in memory.
    pictures: Arc<AtomicBool>,
}

#[derive(Default)]
struct LineState {
    stream: Option<TcpStream>,
    /// What came from the Mac and is not decoded yet, for as long as the session runs.
    flow: Weak<Flow>,
    /// The session's owner is listening, and may have keys to release.
    owned: bool,
    closed: bool,
    /// The keys that lock the Mac were sent, with nothing after them.
    lock_sent: bool,
    /// It was to be locked, and may not be.
    unlocked: bool,
    /// The Mac closed the connection in order, so the keys it read count.
    ended_in_order: bool,
    /// The password proof went out, and the session opened, if it did.
    proof_sent: bool,
    opened: bool,
}

impl Line {
    fn new(address: &Address) -> Self {
        Self {
            mac: address.to_string(),
            state: Mutex::default(),
            quiet: Arc::default(),
            resizing: Arc::default(),
            listens_at: OnceLock::new(),
            pictures: Arc::default(),
        }
    }

    /// Wait until the Mac has recovered from the last session.
    fn rest(&self) -> anyhow::Result<()> {
        // A close or a check still running has not stamped its end yet.
        while closing::closing(&self.mac) || check::holds(&self.mac) {
            anyhow::ensure!(!self.closed(), "closed while connecting");
            thread::sleep(LOOK);
        }
        let until = Instant::now() + rest_left(&self.mac);
        loop {
            anyhow::ensure!(!self.closed(), "closed while connecting");
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(LOOK));
        }
    }

    fn hold(&self, stream: &TcpStream) -> anyhow::Result<()> {
        let mut state = self.lock();
        anyhow::ensure!(!state.closed, "closed while connecting");
        state.stream = Some(stream.try_clone()?);
        Ok(())
    }

    fn cut(&self) {
        let stream = self.lock().stream.take();
        if let Some(stream) = stream {
            let _ = stream.shutdown(Shutdown::Both);
            left(&self.mac);
        }
    }

    /// Stop the events. True if the owner should be given time to finish.
    fn close(&self) -> bool {
        let mut state = self.lock();
        !std::mem::replace(&mut state.closed, true) && state.owned
    }

    fn set_owned(&self, owned: bool) {
        self.lock().owned = owned;
    }

    fn closed(&self) -> bool {
        self.lock().closed
    }

    /// How much longer the Mac ignores input.
    fn ignored_for(&self) -> Duration {
        let at = self.listens_at.get();
        at.map_or(Duration::ZERO, |at| {
            at.saturating_duration_since(Instant::now())
        })
    }

    fn lock(&self) -> MutexGuard<'_, LineState> {
        self.state.lock().expect("no holder panics")
    }
}

impl Session {
    /// `on_event` runs on the session's own thread.
    pub fn start(
        address: Address,
        login: Login,
        options: Options,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Self {
        let (screen, line) = (Arc::new(Screen::default()), Arc::new(Line::new(&address)));
        let meter = screen.meter();
        let sound = Arc::new(Wanted::new(options.sound));
        let (notes, incoming) = mpsc::channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let (finishing, finished) = mpsc::channel();
        let number = SESSIONS.fetch_add(1, Ordering::Relaxed) + 1;
        log::info!("session {number} starts with {options:?}");
        let session = Self {
            number,
            mode: options.mode,
            screen: Arc::clone(&screen),
            meter: Arc::clone(&meter),
            sound: Arc::clone(&sound),
            line: Arc::clone(&line),
            locks: AtomicBool::new(options.control && options.lock_after),
            watching: AtomicBool::new(options.watching),
            notes: notes.clone(),
            queued: Arc::clone(&queued),
            finished: Mutex::new(finished),
        };
        let work = move || {
            let _finishing = finishing;
            let on_event = |event: Event| {
                event.note();
                if matches!(event, Event::Opened { .. }) {
                    line.lock().opened = true;
                }
                if !line.closed() {
                    on_event(event);
                }
            };
            let channel = (notes, incoming, queued);
            let shared = (&screen, &meter, &sound);
            let Err(error) = run(&address, login, options, shared, &line, channel, &on_event);
            line.lock().ended_in_order = error.is::<ClosedInOrder>();
            // Ends the reading thread too.
            line.cut();
            line.set_owned(false);
            if line.closed() {
                log::info!("ended after it was closed: {error:#}");
            } else {
                log::error!("ended: {error:#}");
            }
            let again = {
                let state = line.lock();
                // A video that stopped after it had worked may come back, as may
                // the network. A sign-in that may have been refused is never tried.
                let lost = state.opened && ending::fault(&error) == Some(Fault::NoAnswer);
                (ending::transient(&error) || lost) && !(state.proof_sent && !state.opened)
            };
            on_event(Event::Ended {
                why: explain(&error, &address),
                again,
                by_mac: ending::by_mac(&error),
                fault: ending::fault(&error),
                cause: ending::cause(&error),
            });
        };
        thread::Builder::new()
            .name(format!("session {number}"))
            .spawn(work)
            .expect("the system has room for a thread");
        session
    }

    /// Do this on the Mac, if it allows control.
    pub fn input(&self, input: Input) {
        // Nothing typed while the Mac is silent is sent once it talks again.
        if !self.takes_input() && !input.is_setting() {
            return;
        }
        self.queued.fetch_add(1, Ordering::Relaxed);
        self.tell(Note::Input(input));
    }

    /// Whether input is sent on. It is dropped while the Mac is silent, and while its
    /// desktop gets another size.
    pub fn takes_input(&self) -> bool {
        !self.line.quiet.load(Ordering::Relaxed) && !self.line.resizing.load(Ordering::Relaxed)
    }

    /// How much longer the Mac ignores input, as it has only just taken the password. What
    /// is sent meanwhile goes out after that.
    pub fn ignored_for(&self) -> Duration {
        self.line.ignored_for()
    }

    /// How many inputs were sent and not yet taken by the session. Sending
    /// more while this is high only queues them up.
    pub fn queued_inputs(&self) -> usize {
        self.queued.load(Ordering::Relaxed)
    }

    /// How many bytes from the Mac are not decoded yet, and how long the oldest of them has
    /// waited. For measuring.
    #[doc(hidden)]
    pub fn undecoded(&self) -> Option<(usize, Duration)> {
        let flow = self.line.lock().flow.upgrade()?;
        Some((flow.depth(), flow.lag()))
    }

    /// How many bytes have come from the Mac over TCP. For measuring.
    #[doc(hidden)]
    pub fn received(&self) -> u64 {
        let flow = self.line.lock().flow.upgrade();
        flow.map_or(0, |flow| flow.received())
    }

    /// Have High Performance watch the whole screen or one pixel, this many
    /// microseconds apart, rather than one pixel once a second. It is for finding
    /// out on a real Mac what brings the pointer's shape. With pushes off, it also
    /// asks for that area once. A session with a virtual display does not follow,
    /// as that one must have one pixel when its size changes.
    #[doc(hidden)]
    pub fn watch_screen(&self, whole: bool, interval: u32) {
        self.tell(Note::Watch(whole, interval));
    }

    /// Suspend control locally. This can never grant control that the session
    /// did not have when it opened. In view only the Mac keeps its display, and
    /// the size last asked for is shown again once control is back.
    pub fn set_view_only(&self, watching: bool) {
        self.watching.store(watching, Ordering::Relaxed);
        self.tell(Note::ViewOnly(watching));
    }

    /// Show the picture in this many pixels. The Mac sends no more than that.
    pub fn set_window(&self, size: (u32, u32)) {
        self.tell(Note::Window(size));
    }

    /// Show the Mac's virtual display at this size from now on. Only a session
    /// with a virtual display follows. The Mac changes it once the last change is
    /// shown, so a newer size waits until then. Not in view only, see
    /// [`Session::set_view_only`].
    pub fn set_virtual_display(&self, display: VirtualDisplay) {
        self.tell(Note::Display(display));
    }

    /// Whether anyone can see the picture. The Mac sends none meanwhile.
    pub fn set_visible(&self, visible: bool) {
        self.tell(Note::Visible(visible));
    }

    /// Whether this PC may send its clipboard text to the Mac, and take the
    /// Mac's text. Both are off until allowed here.
    pub fn share_clipboard(&self, to_mac: bool, from_mac: bool) {
        self.tell(Note::Clip(Clip::Share { to_mac, from_mac }));
    }

    /// Whether pictures on the clipboard may go the ways that text does. Off until
    /// allowed here.
    pub fn share_pictures(&self, pictures: bool) {
        // At once, for the thread that reads what the Mac sends.
        self.line.pictures.store(pictures, Ordering::Relaxed);
        self.tell(Note::Clip(Clip::Pictures(pictures)));
    }

    /// Whether the window has the focus. The clipboard moves only while it does.
    pub fn set_focused(&self, focused: bool) {
        self.tell(Note::Clip(Clip::Focus(focused)));
    }

    /// Ask for the Mac's text although nothing changed there. Only the check on
    /// a real Mac needs it.
    #[doc(hidden)]
    pub fn ask_for_clipboard(&self) {
        self.tell(Note::Clip(Clip::Ask));
    }

    /// Send this PC's clipboard text to the Mac, if the session allows it. It keeps its
    /// place among what goes to [`Session::input`].
    pub fn send_clipboard(&self, text: String) {
        self.tell(Note::Clip(Clip::Send(Copied::Text(Text(text)))));
    }

    /// Send this PC's clipboard picture to the Mac as `png`, if the session allows it.
    pub fn send_picture(&self, png: Vec<u8>) {
        self.tell(Note::Clip(Clip::Send(Copied::Picture(Png(png)))));
    }

    /// Files are dragged over the picture. Until they leave or are let go, the Mac
    /// drags as many with these names, and [`Input::Move`] moves them.
    pub fn drag_files(&self, names: Vec<String>, at: (u16, u16)) {
        self.act(files::Act::Enter { names, at });
    }

    /// They are not over the picture any more.
    pub fn drag_files_away(&self) {
        self.act(files::Act::Leave);
    }

    /// They are let go there. The Mac says into which folder that is, and they are
    /// copied there.
    pub fn drop_files(&self, paths: Vec<PathBuf>, at: (u16, u16)) {
        self.act(files::Act::Drop { paths, at });
    }

    /// What is dragged on the Mac, see [`Files::Dragged`], is let go here instead. It is
    /// copied into this folder.
    pub fn take_files(&self, folder: PathBuf, at: (u16, u16)) {
        self.act(files::Act::Take { folder, at });
    }

    /// Stop a copy. What is there by then stays.
    pub fn stop_copy(&self, job: u32) {
        self.act(files::Act::Stop(job));
    }

    /// Copy into this folder of the Mac without a drag.
    #[doc(hidden)]
    pub fn put_files(&self, paths: Vec<PathBuf>, folder: String) {
        self.act(files::Act::Put { paths, folder });
    }

    /// Copy explicitly chosen paths, including an offer the user confirmed.
    pub fn get_files(&self, paths: Vec<String>, folder: PathBuf) {
        self.act(files::Act::Get { paths, folder });
    }

    fn act(&self, act: files::Act) {
        self.tell(Note::Files(act));
    }

    /// Nobody listens any more once the session has ended.
    fn tell(&self, note: Note) {
        let _ = self.notes.send(note);
    }

    /// Play the Mac's sound from now on, or not. Only High Performance has any.
    pub fn set_sound(&self, on: bool) {
        self.sound.set(on);
    }

    /// Try to play the sound once more after [`Event::Silent`]. The video goes on.
    pub fn try_sound_again(&self) {
        self.sound.try_again();
    }

    /// Let High Performance's video take this many bits a second at most. The
    /// Mac starts its video anew for that, which shows as a short pause.
    pub fn set_limit(&self, most_bits: u32) {
        self.tell(Note::Limit(most_bits));
    }

    /// Do not lock the Mac at the end, as another session follows this one.
    pub fn keep_unlocked(&self) {
        self.locks.store(false, Ordering::Relaxed);
        self.tell(Note::KeepUnlocked);
    }

    /// How long the network takes to the Mac and back, as the system measures it on
    /// the connection, where Farpane can ask for that. The time to encode and decode is not in it.
    pub fn round_trip(&self) -> Option<Duration> {
        let state = self.line.lock();
        round_trip(state.stream.as_ref()?)
    }

    /// What this session has seen of its video and sound over UDP. It costs next to
    /// nothing, and can be asked for also after the session has ended.
    pub fn observed(&self) -> Observed {
        if !matches!(self.mode, Mode::HighPerformance(_)) {
            return Observed {
                video: VideoSeen::NotRequested,
                sound: SoundSeen::NotRequested,
            };
        }
        let video = self.meter.video.get();
        let asked = video != VideoSeen::NotTested;
        Observed {
            video,
            sound: self.sound.seen(asked),
        }
    }

    /// The Mac's address, as [`closing`] has it.
    pub(crate) fn mac(&self) -> &str {
        &self.line.mac
    }

    /// Let go of the Mac's keys, disconnect and forget the picture. Works at any
    /// stage. False if the Mac was to be locked and may not be.
    pub fn close(&self) -> bool {
        let number = self.number;
        let locks = self.locks.load(Ordering::Relaxed) && !self.watching.load(Ordering::Relaxed);
        if self.line.closed() {
            log::debug!("session {number} is closed already");
        } else if self.line.close() {
            let began = Instant::now();
            self.tell(Note::Close);
            let patience = match locks {
                true => self.ignored_for() + LOCKING,
                false => GOODBYE,
            };
            let finished: Result<Never, _> = self
                .finished
                .lock()
                .expect("no holder panics")
                .recv_timeout(patience);
            let in_time = matches!(finished, Err(RecvTimeoutError::Disconnected));
            log::info!(
                "session {number} closed, by itself: {in_time}, after {} ms",
                began.elapsed().as_millis()
            );
            let mut state = self.line.lock();
            // Only a connection the Mac closed in order shows that it read them.
            state.unlocked = locks && !(in_time && state.lock_sent && state.ended_in_order);
        } else {
            log::info!("session {number} closed before it opened, or after it ended");
            self.line.lock().unlocked = locks;
        }
        self.line.cut();
        self.screen.close();
        !self.line.lock().unlocked
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn round_trip(stream: &TcpStream) -> Option<Duration> {
    use std::os::windows::io::AsRawSocket as _;
    use windows::Win32::Networking::WinSock::{SIO_TCP_INFO, SOCKET, TCP_INFO_v0, WSAIoctl};

    let socket = SOCKET(stream.as_raw_socket() as usize);
    let (version, mut info, mut written) = (0u32, TCP_INFO_v0::default(), 0u32);
    // SAFETY: The socket is open while `stream` is borrowed, and both buffers
    // are locals with their own sizes.
    let failed = unsafe {
        WSAIoctl(
            socket,
            SIO_TCP_INFO,
            Some((&raw const version).cast()),
            size_of_val(&version) as u32,
            Some((&raw mut info).cast()),
            size_of_val(&info) as u32,
            &raw mut written,
            None,
            None,
        )
    };
    (failed == 0).then(|| Duration::from_micros(info.RttUs.into()))
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn round_trip(stream: &TcpStream) -> Option<Duration> {
    use std::mem::offset_of;
    use std::os::fd::AsRawFd as _;

    // SAFETY: The struct holds only integers, for which all zeros is a value.
    let mut info: libc::tcp_info = unsafe { std::mem::zeroed() };
    let mut length = size_of_val(&info) as libc::socklen_t;
    // SAFETY: The socket is open while `stream` is borrowed. Both buffers are
    // locals, and the system writes at most `length` bytes, which is the first's size.
    let failed = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            (&raw mut info).cast(),
            &raw mut length,
        )
    };
    // An older kernel fills in less of the struct, and says how much.
    let end = offset_of!(libc::tcp_info, tcpi_rtt) + size_of_val(&info.tcpi_rtt);
    let told = failed == 0 && length as usize >= end;
    // In microseconds. Zero is nothing measured yet, not a network without delay.
    (told && info.tcpi_rtt > 0).then(|| Duration::from_micros(info.tcpi_rtt.into()))
}

/// A session only ever ends with a reason.
enum Never {}

fn run(
    address: &Address,
    login: Login,
    options: Options,
    (screen, meter, sound): (&Arc<Screen>, &Arc<Meter>, &Arc<Wanted>),
    line: &Line,
    (notes, incoming, queued): (Sender<Note>, Receiver<Note>, Arc<AtomicUsize>),
    on_event: &dyn Fn(Event),
) -> anyhow::Result<Never> {
    // Kept out of the log, which may hold errors that name them.
    address::hide("Mac", &address.host);
    address::hide("user", &login.username);
    address::hide("PC", &login.viewer);
    let mode = options.mode;
    // First, as nothing on the Mac should change if it is missing.
    let video = match mode {
        Mode::HighPerformance(display) => {
            let ffmpeg = FFmpeg::load().context(NoFFmpeg)?;
            // It is known by the time the Mac has let us in.
            let ahead = ffmpeg.clone();
            thread::spawn(move || video::plan(&ahead, options.decoder));
            Some((ffmpeg, display))
        }
        _ => None,
    };
    on_event(Event::Stage(Stage::Connecting));
    let config = Config {
        method: Method::Srp,
        dialect: Dialect::MacNotes,
        name_in_proof: false,
        username: login.username,
        password: login.password,
        patience: PATIENCE,
    };
    let note = &mut |text| log::debug!("{text}");
    let began = Instant::now();
    let (mut clear, key, ends) = loop {
        line.rest()?;
        let stream = address.connect()?;
        let ends = (stream.local_addr()?, stream.peer_addr()?);
        log::info!(
            "connected, from port {} to port {}",
            ends.0.port(),
            ends.1.port()
        );
        line.hold(&stream)?;
        let mut clear = Clear::new(stream, PATIENCE)?;
        on_event(Event::Stage(Stage::SigningIn));
        let error = match clear.sign_in(&config, note) {
            Ok(key) => break (clear, key, ends),
            Err(error) => error,
        };
        log::error!("no sign-in, proof sent: {}: {error:#}", clear.proof_sent);
        line.lock().proof_sent = clear.proof_sent;
        // Without the proof, this cannot count as a wrong password.
        if clear.proof_sent || !hung_up(&error) || began.elapsed() > HANGS_UP {
            return Err(error);
        }
        line.cut();
    };
    drop(config);
    line.lock().proof_sent = clear.proof_sent;
    log::info!("signed in");

    let opened = clear.open_with_choice(note)?;
    anyhow::ensure!(
        !opened.desktop.capture_blocked(),
        "the Mac does not allow its screen to be shown"
    );
    let accepts = |message| opened.desktop.accepts(message);
    anyhow::ensure!(
        accepts(messages::PROTECTED_INPUT) && accepts(messages::GESTURE),
        "this Mac does not accept clicks and scrolling the way Farpane sends them"
    );
    if let Some(offer) = opened.offer {
        address::hide("user", &offer.console_user);
        anyhow::ensure!(
            offer.can_ask(),
            "{} is using this Mac, and it does not offer to ask them",
            offer.console_user
        );
        on_event(Event::Stage(Stage::WaitingForPerson));
        anyhow::ensure!(options.ask, "someone else is using this Mac");
        if clear.ask_to_share(&login.viewer, ANSWER)? == Answer::Declined {
            let why = format!("{} did not agree to share the screen", offer.console_user);
            return Err(Decided(why).into());
        }
    }
    let listens_at = Instant::now() + options.input_after;
    let _ = line.listens_at.set(listens_at);
    on_event(Event::Stage(Stage::Securing));
    let encrypted = clear.start_encryption(&key, opened.size, PATIENCE)?;
    drop(key);

    let (flow, drained) = Flow::start(encrypted.reader, QUEUE);
    line.lock().flow = Arc::downgrade(&flow);
    let hearing = flow.hearing();
    let watched = Arc::clone(&flow);
    let (quiet, watching) = (Arc::clone(&line.quiet), notes.clone());
    thread::spawn(move || {
        hearing::watch(&watched, |silent| {
            quiet.store(silent, Ordering::Relaxed);
            watching.send(Note::Quiet(silent)).is_ok()
        });
    });
    let painter = Painter {
        screen: Arc::clone(screen),
        size: opened.size,
        starts_update: true,
        backlog: Backlog::new(opened.size),
        pixels: video.is_none(),
        meter: Arc::clone(meter),
        notes: notes.clone(),
        room: files::Room::new(files::MOST_WAITING),
        pictures: Arc::clone(&line.pictures),
    };
    let deciding = notes.clone();
    thread::spawn(move || {
        let error = decode(Updates::new(drained, painter.size, painter), &deciding);
        log::debug!("the decoder of a session ends: {error:#}");
        // The owner may already have finished.
        let _ = deciding.send(Note::Ended(error));
    });

    let mut owner = Owner {
        flow,
        writer: encrypted.writer,
        incoming,
        next: None,
        size: opened.size,
        cipher: encrypted.input,
        hands: Hands::default(),
        queued,
        control: options.control && !opened.desktop.observe_only(),
        watching: options.watching,
        quiet: Arc::clone(&line.quiet),
        resizing: Arc::clone(&line.resizing),
        lock_after: options.lock_after,
        monitor: options.monitor,
        monitors: Vec::new(),
        visible: true,
        behind: false,
        layout: None,
        switch_by: None,
        window: None,
        fit_at: None,
        scale: 1.0,
        scale_by: None,
        clip: clipboard::State::new(&opened.desktop),
        files: files::State::new(&opened.desktop),
        notes: notes.clone(),
        early: Early::new(listens_at),
    };
    line.set_owned(true);
    if let Some((ffmpeg, wanted)) = video {
        let media = Media {
            ends,
            screen: Arc::clone(screen),
            meter: Arc::clone(meter),
            hearing,
            notes,
            offers: 0,
            ports: None,
            streams: None,
            is_virtual: wanted.is_some(),
            opening: wanted,
            asked: None,
            sound: Arc::clone(sound),
            display: VirtualDisplay::OPENING,
            size: VirtualDisplay::OPENING.pixels,
            running: false,
            outstanding: false,
            limit: Limit::new(options.most_bits),
            offered_bits: 0,
            plan: video::plan(&ffmpeg, options.decoder),
            ffmpeg,
            trouble: Trouble::default(),
            on_display: false,
            answered: false,
            silent_told: None,
        };
        return high_performance(owner, media, opened.desktop.name, line, on_event);
    }
    owner.send(&messages::set_pixel_format())?;
    owner.send(&match mode {
        Mode::Standard => messages::set_adaptive_encodings(),
        _ => messages::set_encodings(),
    })?;
    owner.send(&messages::request_update(owner.size, false))?;
    let (mut name, mut desktop) = (Some(opened.desktop.name), None);
    loop {
        let note = owner.next()?;
        if let Note::Layout(layout) = &note {
            owner.report_monitors(layout, on_event);
        }
        let settled = match &note {
            Note::Layout(layout) => owner.settles(layout)?,
            Note::Late => owner
                .switch_by
                .take_if(|by| *by <= Instant::now())
                .is_some(),
            _ => false,
        };
        if let Some(layout) = owner.layout.as_ref().filter(|_| settled) {
            let (size, control) = (layout.desktop(), owner.control);
            // The Mac pushes nothing after a layout until asked again.
            owner.ask()?;
            owner.fit_at.get_or_insert_with(Instant::now);
            if let Some(name) = name.take() {
                on_event(Event::Opened {
                    name,
                    size,
                    control,
                });
            } else if desktop != Some(size) {
                on_event(Event::Resized(size));
            }
            desktop = Some(size);
        }
        match note {
            Note::Layout(_) => {}
            Note::Late => owner.fit()?,
            Note::Window(window) => {
                owner.window = Some(window);
                owner.fit_at = Some(Instant::now() + SETTLED);
            }
            Note::Behind(behind) => {
                owner.behind = behind;
                owner.ask()?;
            }
            Note::Visible(visible) => {
                if std::mem::replace(&mut owner.visible, visible) != visible {
                    owner.ask()?;
                }
            }
            Note::Input(input) => owner.typed(input)?,
            Note::ViewOnly(watching) => owner.watch(watching, on_event)?,
            Note::KeepUnlocked => owner.lock_after = false,
            Note::Close => return owner.say_goodbye(line),
            Note::Asleep(asleep) => on_event(Event::Asleep(asleep)),
            Note::Listens => owner.listens(on_event)?,
            Note::Quiet(silent) => owner.hush(silent, on_event),
            Note::Cursor(cursor) => on_event(Event::Cursor(cursor)),
            Note::Clip(clip) => owner.clip(clip, on_event)?,
            Note::Files(act) => owner.files(act, on_event)?,
            Note::Media(_)
            | Note::Report(..)
            | Note::Limit(_)
            | Note::Display(_)
            | Note::Watch(..) => {}
            Note::Ended(error) => return Err(error),
        }
    }
}

/// The virtual display and its streams.
struct Media {
    ffmpeg: FFmpeg,
    /// This side and the Mac.
    ends: (SocketAddr, SocketAddr),
    screen: Arc<Screen>,
    meter: Arc<Meter>,
    hearing: Arc<Hearing>,
    notes: Sender<Note>,
    /// How many times this side has offered to receive the streams.
    offers: u32,
    /// Where the Mac says its sound and video come from.
    ports: Option<(u16, u16)>,
    streams: Option<Streams>,
    /// The Mac makes a virtual display for this session.
    is_virtual: bool,
    /// The size chosen for it at the start, until it is asked for. Every session
    /// asks for it, also one that only watches.
    opening: Option<VirtualDisplay>,
    /// The size the window last asked for, which takes control.
    asked: Option<VirtualDisplay>,
    display: VirtualDisplay,
    /// The size of the video to come.
    size: (u16, u16),
    /// The video of the last offer arrives.
    running: bool,
    /// An offer is out, and the Mac has not taken it yet. Nothing else is sent
    /// meanwhile, as two offers at once can break the Mac's capture.
    outstanding: bool,
    /// The most the video may take, and what the last offer said about it.
    limit: Limit,
    offered_bits: u32,
    plan: Plan,
    trouble: Trouble,
    sound: Arc<Wanted>,
    /// The Mac shows `display`, or the monitor to be shown.
    on_display: bool,
    /// The Mac has taken the last change of display, or offer. Until then no
    /// display change is asked for.
    answered: bool,
    /// The try to play the sound whose trouble was told, as the picture goes on.
    silent_told: Option<u32>,
}

impl Media {
    /// Whether the Mac shows the display last asked for. It repeats the old
    /// layout when it changes nothing, and that can have as many pixels.
    fn is_shown(&self, layout: &Layout) -> bool {
        let opening = VirtualDisplay::OPENING;
        let unchanged = self.display != opening
            && layout.size == opening.pixels
            && layout
                .shown()
                .is_some_and(|shown| shown.points == opening.points);
        layout.virtual_display && layout.size == self.display.pixels && !unchanged
    }

    /// The message that asks for the display the user chose. The Mac answers
    /// with its layout and with ports for a new offer.
    fn resize(&mut self, wanted: VirtualDisplay) -> Vec<u8> {
        self.streams = None;
        self.meter.video.set(VideoSeen::Negotiating);
        self.ports = None;
        self.on_display = false;
        self.answered = false;
        self.running = false;
        self.display = wanted;
        self.size = wanted.pixels;
        // What the old streams still say no longer counts.
        self.offers += 1;
        messages::set_virtual_display(self.display, REFRESH)
    }

    /// Offer to receive the streams once the Mac is ready for that. A second
    /// offer before its answer can break its capture, so a port announcement that
    /// comes meanwhile waits for the answer, as [`Media::accepted`] offers then.
    fn offer(&mut self, owner: &mut Owner) -> anyhow::Result<()> {
        let Some(ports) = self
            .ports
            .filter(|_| self.on_display && self.streams.is_none() && !self.outstanding)
        else {
            return Ok(());
        };
        self.offers += 1;
        (self.outstanding, self.answered) = (true, false);
        let (notes, number) = (self.notes.clone(), self.offers);
        let shared = video::Shared {
            size: self.size,
            sound: Arc::clone(&self.sound),
            screen: Arc::clone(&self.screen),
            meter: Arc::clone(&self.meter),
            hearing: Arc::clone(&self.hearing),
            tell: Arc::new(move |report| {
                let _ = notes.send(Note::Report(number, report));
            }),
        };
        let offer = Arc::new(Offer::new());
        let size = self.size;
        log::info!("offer {number}: to take video of {size:?} from ports {ports:?}");
        let streams = Streams::start(
            (&self.ffmpeg, self.plan.route),
            self.ends,
            ports,
            &offer,
            &shared,
        )?;
        self.streams = Some(streams);
        self.offered_bits = self.limit.now();
        self.meter.limited(self.offered_bits);
        let wish = Wish {
            codec: Codec::Hevc,
            most_bits: self.offered_bits,
            full_color: self.plan.chroma == Chroma::Full,
        };
        owner.send(&offer.message(self.size, wish))
    }

    /// Offer anew if the last offer had another limit. The Mac takes that at any
    /// time, on the same ports. Until its video arrives and the Mac has taken the
    /// last offer, a change has to wait.
    fn limit(&mut self, owner: &mut Owner) -> anyhow::Result<()> {
        if self.running && self.answered && self.limit.now() != self.offered_bits {
            log::info!("the video may take {} bits a second now", self.limit.now());
            self.streams = None;
            self.running = false;
            owner.switch_by = Some(Instant::now() + START);
            self.offer(owner)?;
        }
        Ok(())
    }

    /// The Mac has taken the offer. What came meanwhile is asked for now, one
    /// change or offer at a time.
    fn accepted(&mut self, owner: &mut Owner) -> anyhow::Result<()> {
        (self.outstanding, self.answered) = (false, true);
        self.arrived(owner);
        self.change_display(owner)?;
        self.offer(owner)?;
        self.limit(owner)
    }

    /// Nothing is waited for once the Mac has taken the offer and its video has
    /// come. Until both, the deadline stays, so that an answer that never comes
    /// ends the session.
    fn arrived(&self, owner: &mut Owner) {
        if self.running && self.answered {
            owner.switch_by = None;
        }
    }

    /// Asks for the display to show, if it is not shown: the size of the window
    /// while this side has control, and the one chosen at the start otherwise.
    /// Only once the last change is shown and its offer is taken: until then
    /// nothing else is asked, as two changes or a change and an offer at once can
    /// break the Mac's capture.
    fn change_display(&mut self, owner: &mut Owner) -> anyhow::Result<()> {
        if !self.is_virtual || !self.on_display || !self.answered {
            return Ok(());
        }
        let asked = self.asked.filter(|_| owner.commands());
        let Some(wanted) = asked.or(self.opening) else {
            return Ok(());
        };
        self.opening = None;
        if wanted == self.display {
            return Ok(());
        }
        owner.hold_back()?;
        owner.send(&self.resize(wanted))?;
        owner.switch_by = Some(Instant::now() + START);
        Ok(())
    }

    /// Take in a layout of the Mac's own monitors.
    fn follow(&mut self, layout: &Layout, owner: &mut Owner) -> anyhow::Result<()> {
        if !owner.settles(layout)? {
            self.on_display = false;
            return Ok(());
        }
        let size = layout.desktop();
        if std::mem::replace(&mut self.size, size) != size {
            // The Mac says where the new video comes from.
            self.streams = None;
            self.running = false;
            // What the old streams still say no longer counts.
            self.offers += 1;
            owner.hold_back()?;
        }
        self.on_display = true;
        // An answer that is still to come keeps its deadline.
        owner.switch_by = (!(self.running && self.answered)).then(|| Instant::now() + START);
        Ok(())
    }
}

/// How often the one pixel is asked for that such a session needs, in microseconds.
#[doc(hidden)]
pub const HOLD_INTERVAL: u32 = 1_000_000;

/// Run a session whose picture and sound come as media over UDP.
fn high_performance(
    mut owner: Owner,
    mut media: Media,
    name: String,
    line: &Line,
    on_event: &dyn Fn(Event),
) -> anyhow::Result<Never> {
    let (mut name, mut silent) = (Some(name), None);
    let (mut told_resizing, mut told_shapes) = (false, false);
    // The picture does not come this way, so ask for next to nothing.
    let hold = messages::push_updates((1, 1), HOLD_INTERVAL);
    // What a measurement asked for instead, see [`Session::watch_screen`].
    let mut watched = None;
    if media.is_virtual {
        owner.send(&messages::set_virtual_display(media.display, REFRESH))?;
    }
    media.meter.video.set(VideoSeen::Negotiating);
    owner.send(&messages::set_media_encodings())?;
    owner.send(&hold)?;
    owner.switch_by = Some(Instant::now() + START);
    loop {
        // Before the desktop opens there is nothing to change.
        let resizing = owner.resizing.load(Ordering::Relaxed) && name.is_none();
        if resizing && !std::mem::replace(&mut told_resizing, resizing) {
            on_event(Event::Resizing);
        }
        match owner.next()? {
            Note::Layout(layout) if !media.is_virtual => {
                owner.report_monitors(&layout, on_event);
                media.follow(&layout, &mut owner)?;
                owner.send(&messages::set_pixel_format())?;
                owner.hold_or_watch(&hold, watched)?;
                media.offer(&mut owner)?;
            }
            Note::Layout(layout) => {
                let ours = media.is_shown(&layout);
                anyhow::ensure!(
                    ours || !media.on_display,
                    "the Mac went back to its own screen"
                );
                media.on_display = ours;
                owner.send(&messages::set_pixel_format())?;
                owner.send(&hold)?;
                // Another size is asked for once the Mac takes this offer.
                media.offer(&mut owner)?;
            }
            Note::Media(body) => match Reply::parse(&body).inspect(|reply| {
                log::info!("the Mac about its video: {reply:?}");
            })? {
                // Repeated when the Mac has stopped the streams.
                Reply::Ports { sound, video } => {
                    media.streams = None;
                    media.meter.video.set(VideoSeen::Negotiating);
                    media.running = false;
                    media.ports = Some((sound, video));
                    owner
                        .switch_by
                        .get_or_insert_with(|| Instant::now() + START);
                    media.offer(&mut owner)?;
                }
                // As Apple's viewer does after every answer.
                Reply::Accepted => {
                    owner.send(&messages::set_media_encodings())?;
                    media.accepted(&mut owner)?;
                }
                Reply::Refused { kind: 1, code: 1 } => {
                    media.meter.video.set(VideoSeen::Held);
                    return Err(mode_fault(
                        Fault::Held,
                        "someone else is connected with High Performance, which the Mac allows \
                         only once. Standard works meanwhile",
                    ));
                }
                Reply::Refused { kind, code } => {
                    media.meter.video.set(VideoSeen::Refused);
                    return Err(mode_fault(
                        Fault::Unsupported,
                        format!(
                            "the Mac refused to send video (error {kind}, {code}). Try Standard"
                        ),
                    ));
                }
                Reply::Unknown(_) => {}
            },
            // About streams that have been replaced.
            Note::Report(offer, _) if offer != media.offers => {}
            Note::Report(_, Report::Started) => {
                log::info!("the video of offer {} arrives", media.offers);
                media.running = true;
                media.arrived(&mut owner);
                // The real Mac sent the shapes of its pointer after it was asked again
                // while the video ran.
                owner.send(&messages::set_pixel_format())?;
                owner.hold_or_watch(&hold, watched)?;
                // All of the picture is there, in the new size if that changed.
                owner.resizing.store(false, Ordering::Relaxed);
                if std::mem::take(&mut told_resizing) {
                    on_event(Event::Resized(media.size));
                }
                if let Some(name) = name.take() {
                    on_event(Event::Opened {
                        name,
                        size: media.size,
                        control: owner.control,
                    });
                }
                silent
                    .take()
                    .map(Event::Silent)
                    .into_iter()
                    .for_each(on_event);
                media.limit(&mut owner)?;
            }
            Note::Report(_, Report::Heard(heard)) => {
                if media.running && media.limit.hear(&heard) {
                    log::info!("the network does not fit the limit: {heard:?}");
                    media.limit(&mut owner)?;
                }
                if media.running && media.trouble.hear(&heard) {
                    on_event(Event::Struggling);
                }
            }
            // Told once for each try, as each stream of an offer would tell it again.
            Note::Report(_, Report::Silent(tried, error)) if media.silent_told != Some(tried) => {
                media.silent_told = Some(tried);
                let why = format!("{error:#}");
                // Nobody would see it before the window opens.
                match name {
                    Some(_) => silent = Some(why),
                    None => on_event(Event::Silent(why)),
                }
            }
            Note::Report(_, Report::Silent(..)) => {}
            Note::Report(_, Report::Audible) => {
                // Only after it was told that there is none.
                if media.silent_told.take().is_some() && silent.take().is_none() {
                    on_event(Event::Audible);
                }
            }
            Note::Report(_, Report::Failed(error)) => return Err(error),
            Note::Limit(most_bits) => {
                media.limit.choose(most_bits);
                media.trouble = Trouble::default();
                media.limit(&mut owner)?;
            }
            Note::Late if !media.on_display && media.display != VirtualDisplay::OPENING => {
                anyhow::bail!(
                    "the Mac did not change its virtual display to {} x {}. Choose 1920 x 1080",
                    media.display.points.0,
                    media.display.points.1
                )
            }
            Note::Late if !media.on_display && !media.is_virtual => anyhow::bail!(
                "the Mac did not switch to that monitor. Try another, a virtual screen or Standard"
            ),
            Note::Late if media.running && !media.answered => {
                return Err(mode_fault(
                    Fault::NoAnswer,
                    "the Mac sent its video, but never confirmed it. Try Standard if this \
                     happens again",
                ));
            }
            Note::Late => {
                // It listened all this time.
                if media.streams.is_some() && media.meter.video.get() == VideoSeen::Negotiating {
                    media.meter.video.set(VideoSeen::NothingArrived);
                }
                return Err(match (media.on_display, media.ports, media.streams) {
                    (false, ..) => mode_fault(
                        Fault::Unsupported,
                        "the Mac did not make a virtual display. Try Standard",
                    ),
                    (true, None, _) | (true, _, None) => {
                        mode_fault(Fault::Unsupported, "the Mac offered no video. Try Standard")
                    }
                    _ => mode_fault(
                        Fault::NoAnswer,
                        "no video arrived. A firewall here or on the way may block UDP ports 5900 \
                         to 5902. Standard does not need them",
                    ),
                });
            }
            Note::Input(input) => owner.typed(input)?,
            Note::ViewOnly(watching) => {
                owner.watch(watching, on_event)?;
                media.change_display(&mut owner)?;
            }
            Note::KeepUnlocked => owner.lock_after = false,
            Note::Close => {
                // The sound stops when the user closes, not when the Mac has answered.
                media.streams = None;
                return owner.say_goodbye(line);
            }
            Note::Asleep(asleep) => on_event(Event::Asleep(asleep)),
            Note::Listens => owner.listens(on_event)?,
            Note::Quiet(silent) => owner.hush(silent, on_event),
            Note::Cursor(cursor) => {
                if !std::mem::replace(&mut told_shapes, true) {
                    log::info!("the Mac sends the shapes of its pointer beside the video");
                }
                on_event(Event::Cursor(cursor));
            }
            Note::Clip(clip) => owner.clip(clip, on_event)?,
            Note::Files(act) => owner.files(act, on_event)?,
            Note::Ended(error) => return Err(error),
            Note::Watch(whole, interval) if !media.is_virtual => {
                watched = Some((whole, interval));
                // It may be asked for before the first layout.
                owner.send(&messages::set_pixel_format())?;
                owner.watch_screen((whole, interval))?;
            }
            Note::Watch(..) => {}
            Note::Display(display) => {
                media.asked = Some(display);
                media.change_display(&mut owner)?;
            }
            Note::Behind(_) | Note::Visible(_) | Note::Window(_) => {}
        }
    }
}

/// What the decoder and the user tell the session's owner.
enum Note {
    Layout(Layout),
    /// What the Mac says about its media streams.
    Media(Vec<u8>),
    /// About the streams of the offer with this number.
    Report(u32, Report),
    /// Updates arrive faster than they are decoded, or no longer do.
    Behind(bool),
    Asleep(bool),
    Cursor(Option<Cursor>),
    Clip(Clip),
    Files(files::Act),
    Ended(anyhow::Error),
    Input(Input),
    ViewOnly(bool),
    Visible(bool),
    Window((u32, u32)),
    /// The virtual display to show, which the window's size asks for.
    Display(VirtualDisplay),
    Limit(u32),
    /// See [`Session::watch_screen`].
    Watch(bool, u32),
    KeepUnlocked,
    Close,
    /// The Mac has gone silent, or talks again.
    Quiet(bool),
    /// Something the owner waited for is due.
    Late,
    /// The Mac no longer ignores input.
    Listens,
}

struct Owner {
    flow: Arc<Flow>,
    writer: Writer,
    incoming: Receiver<Note>,
    /// Already taken from `incoming`.
    next: Option<Note>,
    size: (u16, u16),
    cipher: InputCipher,
    hands: Hands,
    queued: Arc<AtomicUsize>,
    control: bool,
    watching: bool,
    /// The Mac has been silent. Typed input is dropped meanwhile.
    quiet: Arc<AtomicBool>,
    /// See [`Line::resizing`].
    resizing: Arc<AtomicBool>,
    /// Lock the Mac when the user disconnects.
    lock_after: bool,
    /// The monitor the user chose.
    monitor: Option<u32>,
    /// Those last reported.
    monitors: Vec<Monitor>,
    visible: bool,
    behind: bool,
    layout: Option<Layout>,
    /// Until when the Mac may take to send only the display it should.
    switch_by: Option<Instant>,
    /// The window in pixels, and when to have the Mac fit it.
    window: Option<(u32, u32)>,
    fit_at: Option<Instant>,
    /// The scale last asked for, and until when its layout may take.
    scale: f64,
    scale_by: Option<Instant>,
    clip: clipboard::State,
    files: files::State,
    /// For the threads that copy files.
    notes: Sender<Note>,
    early: Early,
}

impl Owner {
    fn report_monitors(&mut self, layout: &Layout, on_event: &dyn Fn(Event)) {
        let monitors = Monitor::all(layout);
        if !layout.virtual_display && monitors != self.monitors {
            self.monitors.clone_from(&monitors);
            on_event(Event::Monitors(monitors));
        }
    }

    /// Take in a layout. True unless the display to be shown is still to come.
    /// With several, the Mac starts with all of them side by side.
    fn settles(&mut self, layout: &Layout) -> anyhow::Result<bool> {
        log::debug!(
            "layout: {:?} pixels, showing {:?} of {:?}, wanted {:?}",
            layout.size,
            layout.current,
            layout.displays.iter().map(|one| one.id).collect::<Vec<_>>(),
            self.monitor
        );
        self.size = layout.size;
        let chosen = self.monitor;
        let wanted = |layout: &Layout| {
            let find = |fits: &dyn Fn(&Display) -> bool| layout.displays.iter().find(|&d| fits(d));
            find(&|display| Some(display.id) == chosen)
                .or_else(|| find(&|display| display.main))
                .map(|display| display.id)
        };
        let tried = self
            .layout
            .replace(layout.clone())
            .is_some_and(|old| (old.current, wanted(&old)) == (layout.current, wanted(layout)));
        // An answer, or else a scale the Mac chose itself.
        if self.scale_by.take().is_none()
            && let Some(shown) = layout.shown()
        {
            self.scale = shown.scale;
        }
        let shown = layout.shown().map(|shown| shown.id);
        let Some(wanted) = wanted(layout).filter(|&wanted| shown != Some(wanted)) else {
            self.switch_by = None;
            return Ok(true);
        };
        if tried {
            // It may still come. If it does not, this is what there is.
            return Ok(self.switch_by.is_none());
        }
        log::info!("asking for display {wanted}");
        self.send(&messages::show_display(wanted))?;
        self.switch_by = Some(Instant::now() + SWITCH);
        Ok(false)
    }

    /// Have the Mac shrink its picture to the window, which is less to send.
    fn fit(&mut self) -> anyhow::Result<()> {
        let now = Instant::now();
        if self.fit_at.is_none_or(|at| at > now) {
            return Ok(());
        }
        if let Some(by) = self.scale_by.filter(|&by| by > now) {
            self.fit_at = Some(by);
            return Ok(());
        }
        self.fit_at = None;
        let (Some(window), Some(layout)) = (self.window, &self.layout) else {
            return Ok(());
        };
        // Displays side by side can have different densities.
        if layout.shown().is_none() {
            return Ok(());
        }
        let wanted = scale_to(window, layout.desktop());
        if wanted == self.scale {
            return Ok(());
        }
        self.scale = wanted;
        self.scale_by = Some(now + RESCALE);
        self.send(&messages::scale_picture(wanted))
    }

    /// The next thing to do. Pointer moves that are already out of date by then
    /// are skipped, so that clicks and keys never wait behind them.
    fn next(&mut self) -> anyhow::Result<Note> {
        loop {
            // Until the Mac has chosen a display there is nothing to fit.
            let late = self.switch_by.or(self.fit_at);
            // While the desktop gets another size, what was kept would be dropped.
            let resizing = self.resizing.load(Ordering::Relaxed);
            let listens = self.early.until().filter(|_| !resizing);
            let left = [late, listens].into_iter().flatten().min();
            let left = left.map(|at| at.saturating_duration_since(Instant::now()));
            if left == Some(Duration::ZERO) {
                return Ok(match listens.is_some_and(|at| at <= Instant::now()) {
                    true => Note::Listens,
                    false => Note::Late,
                });
            }
            let note = match (self.next.take(), left) {
                (Some(note), _) => note,
                (None, None) => self.incoming.recv().context("the decoder stopped")?,
                (None, Some(left)) => match self.incoming.recv_timeout(left) {
                    Ok(note) => note,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(error) => return Err(error).context("the decoder stopped"),
                },
            };
            if matches!(note, Note::Input(_)) {
                // Here, as some moves go no further.
                self.queued.fetch_sub(1, Ordering::Relaxed);
            }
            self.next = self.incoming.try_recv().ok();
            let moves = |note: Option<&Note>| matches!(note, Some(Note::Input(Input::Move(..))));
            if !(moves(Some(&note)) && moves(self.next.as_ref())) {
                return Ok(note);
            }
        }
    }

    /// Have the Mac send its picture, or not while nobody could use it.
    fn ask(&mut self) -> anyhow::Result<()> {
        if self.behind || !self.visible {
            return self.send(&messages::push_updates(self.size, messages::PUSH_OFF));
        }
        self.send(&messages::push_updates(self.size, messages::PUSH_AT_ONCE))?;
        // The pushes leave out what changed while they were off.
        self.send(&messages::request_update(self.size, false))
    }

    /// Typed input, unless the Mac is silent. What the owner takes in then is
    /// dropped, so that nothing typed meanwhile is sent later.
    fn typed(&mut self, input: Input) -> anyhow::Result<()> {
        let waits = self.is_quiet() || self.resizing.load(Ordering::Relaxed);
        if waits && !input.is_setting() {
            return Ok(());
        }
        if self.early.waits() {
            self.early.keep(Kept::Input(input));
            return Ok(());
        }
        self.input(input)
    }

    /// The Mac no longer ignores input.
    fn listens(&mut self, on_event: &dyn Fn(Event)) -> anyhow::Result<()> {
        for kept in self.early.listens() {
            match kept {
                Kept::Input(input) => self.typed(input)?,
                Kept::Copied(copied) => self.send_copied(copied, on_event)?,
            }
        }
        Ok(())
    }

    fn is_quiet(&self) -> bool {
        self.quiet.load(Ordering::Relaxed)
    }

    /// The desktop gets another size. Let go of what is held in the old one, and send
    /// nothing more until all of the new picture is there.
    fn hold_back(&mut self) -> anyhow::Result<()> {
        self.early.resizes();
        if !self.resizing.swap(true, Ordering::Relaxed) {
            self.input(Input::ReleaseAll)?;
        }
        Ok(())
    }

    /// The Mac has gone silent, or talks again. Keys held here are let go once.
    fn hush(&mut self, silent: bool, on_event: &dyn Fn(Event)) {
        if silent {
            self.early.forget();
            let mut inputs = vec![Input::ReleaseAll];
            if self.files.leaves() {
                inputs.splice(..0, files::escape());
            }
            for input in inputs {
                for message in self.hands.handle(input, &self.cipher).iter() {
                    // The Mac may not read it, which is no reason to end.
                    let _ = self.writer.send(message);
                }
            }
        }
        on_event(Event::Quiet(silent));
    }

    /// Whether the user may change anything on the Mac: the Mac gave control, and
    /// the user does not only watch.
    fn commands(&self) -> bool {
        self.control && !self.watching
    }

    fn watch(&mut self, watching: bool, on_event: &dyn Fn(Event)) -> anyhow::Result<()> {
        if watching {
            self.early.forget();
            self.input(Input::ReleaseAll)?;
            self.watch_stops_copies(on_event)?;
        }
        self.watching = watching;
        self.tell_updates()
    }

    fn input(&mut self, input: Input) -> anyhow::Result<()> {
        // A setting sends nothing, and must hold for when control comes back.
        if input.is_setting() {
            self.hands.handle(input, &self.cipher);
            return Ok(());
        }
        if !self.commands() {
            return Ok(());
        }
        match input {
            Input::ReleaseAll => self.drag_away()?,
            Input::Move(x, y) => {
                self.drag_on((x, y))?;
                if self.hands.holds(farpane_protocol::messages::LEFT_BUTTON) {
                    self.files.moved_with_button();
                }
            }
            Input::Press { button, .. } | Input::Release { button, .. }
                if button == crate::input::Button::Left =>
            {
                self.files.grips();
            }
            _ => {}
        }
        let wire = self.hands.handle(input, &self.cipher);
        wire.iter().try_for_each(|message| self.send(message))
    }

    /// Ask beside the video for next to nothing, or for what a measurement `watched`.
    fn hold_or_watch(&mut self, hold: &[u8], watched: Option<(bool, u32)>) -> anyhow::Result<()> {
        match watched {
            Some(watched) => self.watch_screen(watched),
            None => self.send(hold),
        }
    }

    /// See [`Session::watch_screen`].
    fn watch_screen(&mut self, (whole, interval): (bool, u32)) -> anyhow::Result<()> {
        let area = if whole { self.size } else { (1, 1) };
        self.send(&messages::push_updates(area, interval))?;
        if interval == messages::PUSH_OFF {
            self.send(&messages::request_update(area, false))?;
        }
        Ok(())
    }

    /// Release what is held on the Mac, and wait until it has read that. If it
    /// takes too long, `Session::close` cuts the connection.
    fn say_goodbye(&mut self, line: &Line) -> anyhow::Result<Never> {
        // Nothing is waited for any more. A deadline that has passed would make
        // `next` return `Late` again and again, and only `Ended` is read here.
        self.switch_by = None;
        self.fit_at = None;
        // The user is gone, so what the Mac has not heard yet is not for it any more.
        self.early.listens();
        self.input(Input::ReleaseAll)?;
        self.stop_all_copies()?;
        if self.lock_after {
            // It would ignore these keys too, and stay unlocked.
            if self.commands() {
                thread::sleep(line.ignored_for());
            }
            self.input(Input::Chord(Chord::LockScreen))?;
        }
        self.writer.finish()?;
        line.lock().lock_sent = self.lock_after && self.commands();
        // What the Mac had sent by then can take long to decode.
        self.flow.end();
        loop {
            if let Note::Ended(error) = self.next()? {
                // The end of a message was missing if it was thrown away above.
                return Err(match self.flow.closed_in_order() {
                    true => ClosedInOrder.into(),
                    false => error,
                });
            }
        }
    }

    /// Send, preferring the Mac's own reason if it has already ended things.
    fn send(&mut self, message: &[u8]) -> anyhow::Result<()> {
        let Err(error) = self.writer.send(message) else {
            return Ok(());
        };
        let mut next = self.next.take();
        loop {
            if let Some(Note::Ended(why)) = next {
                return Err(why);
            }
            match self.incoming.recv_timeout(Duration::from_millis(200)) {
                Ok(note) => next = Some(note),
                Err(_) => return Err(error.into()),
            }
        }
    }
}

/// The factor that fits a desktop into a window, or 1 if it fits already.
fn scale_to(window: (u32, u32), desktop: (u16, u16)) -> f64 {
    // Half a pixel less, so that rounding never makes it too large.
    let ratio = |window: u32, desktop: u16| {
        if window >= desktop.into() {
            1.0
        } else {
            (f64::from(window) - 0.5).max(1.0) / f64::from(desktop)
        }
    };
    ratio(window.0, desktop.0).min(ratio(window.1, desktop.1))
}

/// Decode until something ends it.
fn decode(mut updates: Updates<Drained, Painter>, notes: &Sender<Note>) -> anyhow::Error {
    loop {
        updates.reader.wait();
        if updates.reader.at_clean_end() {
            return anyhow::Error::new(ClosedInOrder);
        }
        let (began, blocked) = (Instant::now(), updates.reader.blocked);
        updates.sink.screen.reading(true);
        let message = updates.message();
        updates.sink.screen.reading(false);
        if let Err(error) = message {
            return error;
        }
        let receiving = updates.reader.blocked - blocked;
        let decoding = began.elapsed().saturating_sub(receiving);
        updates.sink.meter.decoded(receiving, decoding);
        // Between messages, so a large one that is still arriving does not count.
        let waiting = updates.reader.waiting();
        if let Some(behind) = updates.sink.backlog.changes(waiting, Instant::now()) {
            if behind {
                updates.sink.meter.paused();
            }
            let _ = notes.send(Note::Behind(behind));
        }
    }
}

/// Tells whether decoding keeps up with the Mac.
struct Backlog {
    behind: bool,
    /// When updates began to wait too long.
    since: Option<Instant>,
    /// The pixels of a full picture, and how many of the last one asked for are
    /// still to come. It can take several updates.
    full: u32,
    left: u32,
}

impl Backlog {
    /// For a desktop whose full picture has been asked for.
    fn new(size: (u16, u16)) -> Self {
        let full = u32::from(size.0) * u32::from(size.1);
        Self {
            behind: false,
            since: None,
            full,
            left: full,
        }
    }

    fn painted(&mut self, rect: Rect) {
        let pixels = u32::from(rect.width) * u32::from(rect.height);
        self.left = self.left.saturating_sub(pixels);
    }

    /// Whether decoding is behind, when that changes. `waiting` is the age of
    /// the oldest update not yet begun.
    fn changes(&mut self, waiting: Duration, now: Instant) -> Option<bool> {
        let behind = if self.behind {
            waiting > RESUME_AT
        } else if waiting > PAUSE_AT && self.left == 0 {
            now - *self.since.get_or_insert(now) >= PAUSE_AFTER
        } else {
            self.since = None;
            false
        };
        if behind == self.behind {
            return None;
        }
        (self.behind, self.since) = (behind, None);
        if !behind {
            self.left = self.full;
        }
        Some(behind)
    }
}

struct Painter {
    screen: Arc<Screen>,
    size: (u16, u16),
    starts_update: bool,
    backlog: Backlog,
    /// Whether the picture comes this way, rather than as video.
    pixels: bool,
    meter: Arc<Meter>,
    notes: Sender<Note>,
    /// For the files that this PC's disk has not taken yet.
    room: Arc<files::Room>,
    /// See [`Line::pictures`].
    pictures: Arc<AtomicBool>,
}

impl Painter {
    /// Nobody listens any more once the session has ended.
    fn tell(&self, note: Note) {
        let _ = self.notes.send(note);
    }
}

impl Sink for Painter {
    fn takes_pictures(&self) -> bool {
        self.pictures.load(Ordering::Relaxed)
    }

    fn layout(&mut self, layout: Layout) -> anyhow::Result<()> {
        self.size = layout.size;
        // The owner asks for a full picture now. If the pushes are off, they
        // stay off until the backlog is gone.
        self.backlog = Backlog {
            behind: self.backlog.behind,
            ..Backlog::new(layout.size)
        };
        self.tell(Note::Layout(layout));
        Ok(())
    }

    fn picture(&mut self, rect: Rect, bgrx: &[u8], pitch: usize, _: Instant) -> anyhow::Result<()> {
        if !self.pixels {
            return Ok(());
        }
        self.backlog.painted(rect);
        let starts_update = std::mem::take(&mut self.starts_update);
        self.screen
            .paint(self.size, rect, (bgrx, pitch), starts_update)?;
        Ok(())
    }

    fn updated(&mut self, pixels: usize, bytes: usize) {
        if self.pixels {
            self.meter.updated(pixels, bytes, Instant::now());
        }
        self.starts_update = true;
    }

    fn media(&mut self, body: Vec<u8>) {
        self.tell(Note::Media(body));
    }

    fn cursor(&mut self, shape: Option<Cursor>) {
        self.tell(Note::Cursor(shape));
    }

    fn clipboard(&mut self, id: u32, archive: Archive) {
        self.tell(Note::Clip(Clip::Archive(id, archive)));
    }

    fn dropped(&mut self, handle: u32, folder: String) {
        self.tell(Note::Files(files::Act::Dropped(handle, folder)));
    }

    fn dragged(&mut self, paths: Vec<String>) {
        self.tell(Note::Files(files::Act::Dragged(paths)));
    }

    fn copied(&mut self, copy: u32, said: Said) {
        let space = self.room.take(said.weight());
        self.tell(Note::Files(files::Act::Said(copy, said, space)));
    }

    fn status(&mut self, code: u16) -> anyhow::Result<()> {
        match code {
            1 => return Err(Decided("someone at the Mac ended the session".into()).into()),
            5 | 6 => {
                self.tell(Note::Asleep(code == 5));
            }
            2 => {
                self.tell(Note::Clip(Clip::Changed));
            }
            17 => {
                // Whoever is there now did not agree to be watched.
                self.screen.close();
                return Err(Decided("another user took over the Mac's screen".into()).into());
            }
            _ => {}
        }
        Ok(())
    }
}

/// Whether the other side ended the connection.
fn hung_up(error: &anyhow::Error) -> bool {
    use std::io::ErrorKind;
    let kind = error.root_cause().downcast_ref().map(std::io::Error::kind);
    matches!(
        kind,
        Some(ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted)
    )
}

/// Say what went wrong, and what to do about it where that is known.
fn explain(error: &anyhow::Error, address: &Address) -> String {
    if ending::cause(error) == Cause::Name {
        let host = &address.host;
        let name = host.strip_suffix('.').unwrap_or(host);
        let is_local = name.to_ascii_lowercase().ends_with(".local");
        // The Mac may well be on.
        let check = match is_local {
            true => "Check the spelling, and that this PC is on the Mac's own network.",
            false => "Check the spelling, and this PC's network or VPN.",
        };
        return format!("No computer called {host} was found. {check}");
    }
    let why = match error.downcast_ref::<Error>() {
        Some(Error::SrpNotOffered { .. }) => {
            return "This Mac does not offer the protected sign-in that Farpane needs. Your \
                    password was not used. Check that macOS is up to date. If a company manages \
                    the Mac, its directory settings may be the reason."
                .into();
        }
        Some(Error::SignInRefused { .. }) => {
            return "The Mac refused the sign-in. It does not say why. Check the user name and \
                    password, and that this account is allowed in System Settings > General > \
                    Sharing > Screen Sharing on the Mac."
                .into();
        }
        _ if error.chain().count() > 1 => {
            let cause = error.root_cause();
            let cause = cause
                .downcast_ref()
                .map_or_else(|| cause.to_string(), describe);
            format!("{cause}, while {error}")
        }
        _ => reason(error),
    };
    let mut letters = why.chars();
    let first = letters.next().map(|letter| letter.to_uppercase());
    let mut text: String = first.into_iter().flatten().chain(letters).collect();
    text.push('.');
    if ending::cause(error) == Cause::Unreachable {
        text.push_str(&format!(
            " Check that {} is right, that the Mac is awake, and that Screen Sharing is on.",
            address.host
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn a_connection_tells_how_long_the_network_takes_and_never_zero() {
        use std::io::{Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let wait = Some(Duration::from_secs(5));
        peer.set_read_timeout(wait).unwrap();
        stream.set_read_timeout(wait).unwrap();
        for _ in 0..3 {
            stream.write_all(&[1]).unwrap();
            peer.read_exact(&mut [0]).unwrap();
            peer.write_all(&[2]).unwrap();
            stream.read_exact(&mut [0]).unwrap();
        }
        let took = super::round_trip(&stream).expect("a measured round trip");
        assert!(
            took > Duration::ZERO && took < Duration::from_secs(1),
            "{took:?}"
        );
    }

    use super::*;

    #[test]
    fn monitors_are_told_from_the_left_to_the_right() {
        let display = |id: u32, left: i16| {
            let edges = [0, left, 1080, left + 1920];
            let edges: Vec<u8> = edges.into_iter().flat_map(i16::to_be_bytes).collect();
            let scale = 1.0_f64.to_be_bytes();
            [&scale[..], &scale, &id.to_be_bytes(), &edges, &[0; 28]].concat()
        };
        let mut layout = vec![0; 6];
        layout.extend([1920_u16, 1080].into_iter().flat_map(u16::to_be_bytes));
        layout.extend([u32::MAX, 0].into_iter().flat_map(u32::to_be_bytes));
        layout.extend(2_u16.to_be_bytes());
        layout.extend([display(1, 0), display(2, -1920)].concat());
        let monitors = Monitor::all(&Layout::parse(&layout).unwrap());
        assert_eq!(monitors.iter().map(|m| m.id).collect::<Vec<_>>(), [2, 1]);
    }

    /// What a decoder of a desktop of 100 rows tells the Mac's side, given the
    /// rows of each update, how long it took to decode, and how long the next
    /// one had waited by then, in milliseconds.
    fn told(updates: &[(u16, u64, u64)]) -> Vec<Option<bool>> {
        let (mut backlog, mut now) = (Backlog::new((8, 100)), Instant::now());
        let mut decoded = |&(height, took, waiting)| {
            now += Duration::from_millis(took);
            backlog.painted(Rect {
                x: 0,
                y: 0,
                width: 8,
                height,
            });
            backlog.changes(Duration::from_millis(waiting), now)
        };
        updates.iter().map(&mut decoded).collect()
    }

    /// Falling behind, and catching up.
    const SLOW: [(u16, u64, u64); 5] = [
        (10, 150, 120),
        (10, 150, 200),
        (10, 150, 300),
        (10, 150, 90),
        (10, 150, 20),
    ];
    const PAUSED: [Option<bool>; 5] = [None, None, Some(true), None, Some(false)];
    /// A full picture in parts, and the small changes that came meanwhile.
    const PARTS: [(u16, u64, u64); 7] = [
        (25, 225, 200),
        (25, 225, 400),
        (25, 225, 600),
        (25, 225, 800),
        (1, 1, 500),
        (1, 1, 200),
        (1, 1, 0),
    ];

    #[test]
    fn a_slow_full_picture_does_not_pause_the_mac_again() {
        let whole = [(100, 900, 880), (1, 1, 600), (1, 1, 300), (1, 1, 0)];
        assert_eq!(told(&whole), [None; 4]);
        assert_eq!(told(&PARTS), [None; 7]);
        let resumed = told(&[&whole[..], &SLOW, &PARTS].concat());
        assert_eq!(resumed, [&[None; 4][..], &PAUSED, &[None; 7]].concat());
    }

    #[test]
    fn every_lasting_backlog_pauses_the_mac_until_it_is_gone() {
        let updates = [&PARTS[..], &SLOW, &PARTS, &SLOW].concat();
        let expected = [&[None; 7][..], &PAUSED, &[None; 7], &PAUSED].concat();
        assert_eq!(told(&updates), expected);
    }
}
