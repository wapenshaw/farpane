//! The start window: the Macs this PC knows, and how to connect to each.

use std::collections::HashMap;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_channel::Receiver;
use clap::error::ErrorKind;
use clap::{CommandFactory as _, Parser};
use farpane_session::{Address, Cause, Chroma, Monitor, Plan, Stage};
use gpui::{
    App, AsyncApp, Bounds, Context, Entity, FocusHandle, ScrollHandle, SharedString, Subscription,
    Task, Window, WindowBounds, WindowHandle, WindowOptions, prelude::*, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Root, TitleBar};
use zeroize::Zeroizing;

use crate::connection_link::Proposal;
use crate::desktop::{self, Drawing};
use crate::drop_down::Openers;
use crate::frame;
use crate::instance::{self, Request};
use crate::launch::{self, Launch};
use crate::link::{Access, Seen, Step};
use crate::macs::{self, Decoder, Mac, Picture, Quality, Space, Store};
use crate::running::{self, News, Replaces, Running, Start};
use crate::update::Restart;
use crate::vault::{self, Kept, Vault};
use crate::{folders, theme, user_folders};

mod check;
mod farpane_settings;
mod find_macs;
mod panel;
mod picks;
mod share;
mod sheet;
mod stage;
mod update;
mod view;

/// How long to wait for a start window that is about to come.
const COMES_SOON: Duration = Duration::from_millis(20);

/// Control a Mac over Apple Screen Sharing.
#[derive(Parser)]
#[command(version)]
pub struct Given {
    /// Opens the saved Mac with this name or IP address, or fills it in for a new one.
    /// A port can follow, as in studio.local:5900 or [2001:db8::4]:5900
    #[arg(default_value = "")]
    computer: String,
    /// Fills in the user name
    #[arg(long, default_value = "")]
    user: String,
    /// Connects to the saved Mac with this ID at once. The list of the taskbar has it
    #[arg(long, value_name = "ID", conflicts_with = "computer")]
    connect: Option<String>,
    /// Chooses how the Mac sends its picture
    #[arg(long, value_enum)]
    picture: Option<Picture>,
    /// Has High Performance make a virtual screen of this size on the Mac
    #[arg(long, value_enum)]
    screen: Option<Space>,
    /// How to draw the Mac's picture. If Windows cannot make the layer, Farpane
    /// changes to tiles by itself, which cannot show the video of Smooth there
    #[arg(long, value_enum, default_value_t = Drawing::Layer)]
    drawing: Drawing,
    /// Have the Mac send its picture at full size, even when the window is
    /// smaller. Slower
    #[arg(long)]
    full_size: bool,
    /// Start with statistics over the picture, and log them to a file.
    /// Ctrl+Alt+I shows and hides them
    #[arg(long)]
    stats: bool,
    /// Keeps the saved Macs, the log and the statistics in this folder instead, and the
    /// passwords apart from the usual ones
    #[arg(long)]
    folder: Option<PathBuf>,
    /// Uses X11 also where the desktop offers Wayland, such as to get around a fault
    #[cfg(not(windows))]
    #[arg(long)]
    x11: bool,
    /// Windows has one list for each program, whichever folder it uses. So one that
    /// was named on the command line stays out of it.
    #[arg(skip)]
    listed: bool,
    /// Whose passwords go with a folder that was not named.
    #[arg(skip)]
    edition: Edition,
    /// Windows started it for this link, and nothing else was on the command line.
    #[arg(skip)]
    link: Option<Proposal>,
}

/// The copies of Farpane that keep their files, and so their passwords, apart from those of
/// an installed one. Farpane Test does too, by its folder alone.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Edition {
    #[default]
    Usual,
    /// Out of the portable zip.
    Portable,
    /// From the Microsoft Store.
    Store,
}

/// Where this Farpane keeps its Macs, and whether they are in the taskbar's list.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    folder: Option<PathBuf>,
    listed: bool,
}

impl Place {
    pub fn is_listed(&self) -> bool {
        self.listed
    }
}

/// The test installer puts this file beside the program. See `installer/farpane.iss`.
const TEST_EDITION: &str = "test-edition.txt";

/// The portable zip has this file beside the program. See `installer/build.ps1`.
const PORTABLE: &str = "portable.txt";

/// Lets a development build use the settings that the user has.
const REAL_SETTINGS: &str = "FARPANE_REAL_SETTINGS";

/// Has Farpane reach nothing beyond this PC. `tools/try-window.ps1` sets it.
pub const ONLY_HERE: &str = "FARPANE_ONLY_HERE";

/// Why this start is refused. A development build is mostly started to try something, often
/// by a script, and would sign in to the user's own Macs with their saved passwords. Those
/// are in one of the folders `real`.
fn no_folder(
    is_development: bool,
    folder: Option<&Path>,
    real: &[PathBuf],
    allowed: bool,
) -> Option<String> {
    let is_real =
        folder.is_none_or(|folder| real.iter().any(|real| folders::is_same(folder, real)));
    (is_development && is_real && !allowed).then(|| {
        format!(
            "This is a development build, and it would use your own Macs and their saved \
             passwords. Give it a folder of its own with --folder, or set {REAL_SETTINGS}=1."
        )
    })
}

/// The folder of a Farpane out of the portable zip, if this `program` is one. It goes
/// wherever the program goes, and no zip has one, so a newer zip leaves it as it is.
fn portable_folder(program: &Path) -> Option<PathBuf> {
    let beside = program.parent()?;
    let is_portable = beside.join(PORTABLE).exists();
    is_portable.then(|| beside.join("data"))
}

/// The folder of the Farpane in this `package`, which Windows removes with it. In the usual
/// one, Windows would show it the files of an installed Farpane and keep its changes apart.
fn store_folder(package: &str, local: PathBuf) -> PathBuf {
    let own = local.join("Packages").join(package);
    own.join("LocalState")
}

/// Whether the Microsoft Store has put this Farpane here, and updates it.
pub fn is_from_store() -> bool {
    user_folders::package().is_some()
}

/// The folder of a Farpane that only tries out the installer, if this `program` is
/// one. It never uses the usual one, whether a shortcut or anything else starts it.
fn test_folder(program: &Path, local: Option<PathBuf>) -> Option<PathBuf> {
    let beside = program.parent()?;
    beside.join(TEST_EDITION).exists().then(|| {
        let base = local.unwrap_or_else(|| beside.to_owned());
        base.join("Farpane Test")
    })
}

/// Whether this program is Farpane Test.
pub fn is_test_edition() -> bool {
    let program = std::env::current_exe();
    program.is_ok_and(|program| test_folder(&program, None).is_some())
}

impl Given {
    /// What another version of Farpane has to be started with, to go on as this one.
    pub fn restart(&self) -> Restart {
        // A folder that was not named, such as that of Farpane Test, it finds by itself.
        let folder = self.folder().filter(|_| !self.listed);
        Restart {
            folder: folder
                .map(|folder| std::path::absolute(folder).unwrap_or_else(|_| folder.to_owned())),
            #[cfg(windows)]
            x11: false,
            #[cfg(not(windows))]
            x11: self.x11,
        }
    }

    /// What the command line says, and the folder where this edition keeps everything.
    pub fn read() -> (Self, PathBuf) {
        let args = std::env::args_os().skip(1);
        let args: Vec<_> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
        let mut given = match launch::classify(&args) {
            Launch::Usual => Self::parse(),
            Launch::Link(link) => Self::of_link(link),
            Launch::Refused => {
                instance::refuse_link();
                std::process::exit(2);
            }
        };
        if let Err(error) = given.check() {
            error.exit();
        }
        given.listed = given.folder.is_none();
        if let Ok(program) = std::env::current_exe() {
            let local = user_folders::local_app_data().ok();
            given.find_folder(&program, user_folders::package().as_deref(), local);
        }
        let allowed = std::env::var_os(REAL_SETTINGS).is_some_and(|set| set == "1");
        let usual = folders::usual();
        // An earlier version may have left the user's Macs in another one.
        let real = folders::real();
        if let Some(why) = no_folder(cfg!(debug_assertions), given.folder(), &real, allowed) {
            eprintln!("{why}");
            std::process::exit(2);
        }
        let Some(root) = given.root(usual) else {
            instance::refuse_without_folder();
            std::process::exit(2);
        };
        (given, root)
    }

    /// The one that this `program` has instead of the usual one, if none was named. Without
    /// `local` there is no usual one either, and Farpane does not start.
    fn find_folder(&mut self, program: &Path, package: Option<&str>, local: Option<PathBuf>) {
        if self.folder.is_some() {
            return;
        }
        (self.folder, self.edition) = if let Some(package) = package {
            let folder = local.map(|local| store_folder(package, local));
            (folder, Edition::Store)
        } else if let Some(folder) = portable_folder(program) {
            (Some(folder), Edition::Portable)
        } else {
            (test_folder(program, local), Edition::Usual)
        };
    }

    /// The passwords that go with the folder.
    pub fn passwords(&self) -> Vault {
        match (self.edition, self.folder()) {
            (Edition::Portable, _) => Vault::portable(),
            (Edition::Store, _) => Vault::store(),
            (Edition::Usual, None) => Vault::usual(),
            (Edition::Usual, Some(folder)) => Vault::apart(folder),
        }
    }

    /// The folder for everything: the one that was named, or that of the portable zip or
    /// the test edition, before the `usual` one.
    fn root(&self, usual: Option<PathBuf>) -> Option<PathBuf> {
        self.folder.clone().or(usual)
    }

    #[cfg(not(windows))]
    pub fn x11(&self) -> bool {
        self.x11
    }

    /// Asks for nothing but the start window.
    fn nothing(home: &Place) -> Self {
        Self::parse_from(["farpane"]).within(home)
    }

    fn within(self, home: &Place) -> Self {
        let Place { folder, listed } = home.clone();
        Self {
            folder,
            listed,
            ..self
        }
    }

    /// Nothing but what a link says, which is only shown.
    fn of_link(link: Proposal) -> Self {
        Self {
            link: Some(link),
            ..Self::parse_from(["farpane"])
        }
    }

    /// Only Smooth makes a virtual screen.
    fn check(&self) -> Result<(), clap::Error> {
        let other = self
            .picture
            .filter(|picture| self.screen.is_some() && *picture != Picture::High);
        if other.is_none() {
            return Ok(());
        }
        let why = "--screen makes a virtual screen, which works only with --picture high";
        Err(Self::command().error(ErrorKind::ArgumentConflict, why))
    }

    /// The Mac that this is about, or a new one, with what the command line changes.
    fn mac(&self, macs: &[Mac]) -> Mac {
        // Showing a saved one could look for its screens, and the user has not agreed to
        // anything yet.
        if self.link.is_some() {
            return Mac::default();
        }
        let mut mac = self.find(macs).cloned().unwrap_or_else(|| Mac {
            address: self.computer.trim().into(),
            user: self.user.clone(),
            ..Mac::default()
        });
        self.apply(&mut mac);
        mac
    }

    /// The same, and a saved one is changed too.
    fn take_mac(&self, running: &mut Running, cx: &mut Context<Running>) -> Mac {
        let mac = self.mac(&running.store().macs);
        if self.link.is_none() {
            running.change(&mac.id, |saved| self.apply(saved), cx);
        }
        mac
    }

    /// Changes what the command line says something about, as the window would.
    fn apply(&self, mac: &mut Mac) {
        if let Some(picture) = self.picture {
            mac.use_picture(picture);
        }
        if let Some(screen) = self.screen {
            mac.use_virtual_screen();
            (mac.screen, mac.screen_size) = (screen, None);
        }
        mac.full_size |= self.full_size;
        mac.stats |= self.stats;
    }

    /// The saved Mac that this is about, if there is one.
    fn find<'a>(&self, macs: &'a [Mac]) -> Option<&'a Mac> {
        if let Some(id) = &self.connect {
            return macs.iter().find(|mac| mac.id == *id);
        }
        let address = self.computer.trim();
        let macs = macs.iter();
        macs.filter(|mac| address.is_empty() || mac.is_at(address))
            .filter(|mac| self.user.is_empty() || mac.user == self.user)
            .max_by_key(|mac| mac.last_connected)
    }

    /// Whether it says anything about a Mac, or only wants Farpane to be there.
    fn names_a_mac(&self) -> bool {
        self.connect.is_some() || !self.computer.trim().is_empty() || !self.user.is_empty()
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn place(&self) -> Place {
        Place {
            folder: self.folder.clone(),
            listed: self.listed,
        }
    }

    /// What a later Farpane was started with, which has checked it already. It came to
    /// this one as both have the same folder, but only this one may know its name.
    fn handed_over(args: Vec<String>, home: &Place) -> Result<Self, clap::Error> {
        let given = match launch::classify(&args) {
            Launch::Usual => {
                let line = std::iter::once("farpane".to_owned()).chain(args);
                Self::try_parse_from(line)?
            }
            Launch::Link(link) => Self::of_link(link),
            Launch::Refused => {
                return Err(Self::command().error(ErrorKind::InvalidValue, "a bad link"));
            }
        };
        Ok(given.within(home))
    }
}

pub struct Home {
    /// The saved Macs, those that are open, and what is to be told.
    running: Entity<Running>,
    /// The Mac that is shown.
    mac: Shown,
    fields: Fields,
    /// What the saved Macs are searched for.
    find: Entity<InputState>,
    /// The keeper has a password for it.
    has_password: bool,
    /// Asks the keeper about that. Dropping it ignores the answer.
    finding: Option<Task<()>>,
    /// Look for the screens once the keeper has said, as it then may be possible.
    look_when_found: bool,
    /// The attempt or the look waits for the saved password.
    awaits_password: bool,
    drawing: Drawing,
    /// Dropping it cancels the attempt.
    attempt: Option<Attempt>,
    /// Connect once the Mac has told which screens it has.
    connect_next: bool,
    /// The Mac as it was when the user went to one of its fields.
    before_edit: Option<Mac>,
    /// How far the way to the Mac is open.
    checking: check::Checking,
    /// The Macs that are found nearby.
    search: find_macs::Search,
    /// A link or a file with a Mac.
    shared: share::Shared,
    /// What each Mac has said about its screens since Farpane started, by ID.
    screens: HashMap<String, Screens>,
    /// Asks the Mac that is shown. Dropping it ignores the answer.
    look: Option<Task<()>>,
    /// The user types the sign-in of a Mac that is not saved.
    adding: bool,
    /// All settings of the Mac are open.
    all: bool,
    popover: Option<Popover>,
    decoders: Decoders,
    /// The generation of what `decoders` was found out with.
    decoders_seen: u64,
    /// What the last thing pressed does, until something else is to be said.
    hint: Option<SharedString>,
    problem: Option<Problem>,
    motion: stage::Motion,
    /// Where the buttons are that open a drop-down.
    openers: Openers,
    macs_scroll: ScrollHandle,
    /// The password that is being typed can be read.
    password_seen: bool,
    /// It was changed since the Mac was asked.
    password_typed: bool,
    screen_names: stage::ScreenNames,
    /// Adds the first Mac.
    add_button: FocusHandle,
    /// Opens all settings.
    all_button: FocusHandle,
    /// Closes them.
    done_button: FocusHandle,
    /// Whether the log was last told that the window draws its own frame, on Linux.
    noted: Option<bool>,
    /// Leaves everything as it is when the user is asked something.
    keep_button: FocusHandle,
    /// What is open over the window.
    inside: FocusHandle,
    /// What had the keyboard before that.
    before: Option<FocusHandle>,
    _watching: Vec<Subscription>,
}

/// The Mac that the start window shows. A saved one is only a copy of what `running.rs` has,
/// and a new one is only here. Nobody can write to it by accident: [`Home::change`] changes
/// the right one of the two.
struct Shown(Mac);

impl Deref for Shown {
    type Target = Mac;

    fn deref(&self) -> &Mac {
        &self.0
    }
}

/// One of the texts of a Mac that has a field.
type Typed = fn(&mut Mac) -> &mut String;

/// What went wrong.
struct Problem {
    text: SharedString,
    /// Another address, user or password may help.
    sign_in: bool,
}

impl Problem {
    fn of(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            sign_in: false,
        }
    }

    fn with_sign_in(text: impl Into<SharedString>) -> Self {
        Self {
            sign_in: true,
            ..Self::of(text)
        }
    }
}

const NO_SCREENS: &str = "This Mac has no screens on. You can use a virtual one.";

/// What is known of a Mac's screens. Nothing is, until it was asked.
#[derive(Debug, Clone, Default, PartialEq)]
enum Screens {
    #[default]
    NotChecked,
    /// With those found before, which stay in sight meanwhile.
    Looking(Vec<Monitor>),
    /// From left to right.
    Found(Vec<Monitor>),
    /// Someone else is using the Mac. It tells only once they agree to share.
    InUse,
    Failed {
        reached: bool,
        why: SharedString,
    },
}

impl Screens {
    fn found(monitors: Vec<Monitor>) -> Self {
        if monitors.is_empty() {
            return Self::Failed {
                reached: true,
                why: NO_SCREENS.into(),
            };
        }
        Self::Found(monitors)
    }

    fn known(&self) -> &[Monitor] {
        match self {
            Self::Looking(monitors) | Self::Found(monitors) => monitors,
            Self::NotChecked | Self::InUse | Self::Failed { .. } => &[],
        }
    }

    /// What is left of it when nobody waits for the answer any more.
    fn stopped(self) -> Self {
        match self {
            Self::Looking(previous) if previous.is_empty() => Self::NotChecked,
            Self::Looking(previous) => Self::Found(previous),
            other => other,
        }
    }
}

/// What opens over the window. There is one at most.
#[derive(Debug, Clone, PartialEq)]
enum Popover {
    /// The choices of one setting.
    Pick(picks::Pick),
    /// What can be done with the Mac as a whole.
    More,
    /// What is set for this PC.
    Farpane,
    /// One of many saved Macs.
    Find,
    /// How far the way to the Mac that is shown is open.
    Check,
    /// The Macs nearby.
    Nearby,
    /// What a link says.
    Link,
    /// What others get of the Mac that is shown.
    Share,
    /// What a file says.
    Import,
    /// Whether to delete this Mac.
    Delete { id: String, title: SharedString },
    /// Whether to close the last window although something is not saved.
    Unsaved,
    /// The newer version of Farpane.
    Update,
}

/// What can decode the video of Smooth on this PC.
enum Decoders {
    Unknown,
    /// Trying them takes up to a second. Dropping it ignores the answer.
    Trying {
        _task: Task<()>,
    },
    /// The name of the best graphics card for it, if any can, and all that can.
    Known(Option<String>, Vec<Card>),
    Failed(SharedString),
}

/// A graphics card that decodes the video.
struct Card {
    decoder: Decoder,
    name: String,
    full_color: bool,
}

impl From<Plan> for Card {
    fn from(plan: Plan) -> Self {
        Self {
            decoder: plan.route.into(),
            name: macs::card_name(plan.route),
            full_color: plan.chroma == Chroma::Full,
        }
    }
}

struct Fields {
    name: Entity<InputState>,
    address: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    /// The name for a Mac that comes from a file.
    import: Entity<InputState>,
}

/// Only a password entered for this attempt can supersede a saved one.
struct SignIn {
    access: Access,
    /// The vault may become unreadable while the Mac answers.
    replaces: Replaces,
    /// The password is the saved one, and nothing was typed.
    from_vault: bool,
}

/// A sign-in as soon as its password is there. A typed one is there at once, and a saved one
/// once the keeper has said. Without one, why not, or `None` if there is none.
type Signing = Task<Result<SignIn, Option<vault::Error>>>;

struct Attempt {
    stage: Stage,
    _task: Task<()>,
}

/// Do what later Farpanes were started for, as only this one goes on.
pub fn take_requests(requests: Receiver<Request>, home: Place, cx: &App) {
    cx.spawn(async move |cx| {
        while let Ok(request) = requests.recv().await {
            match Given::handed_over(request.args, &home) {
                Ok(given) => take_request(given, cx).await,
                Err(error) => log::warn!("another Farpane was started wrongly: {}", error.kind()),
            }
            let _ = request.taken.send(());
        }
    })
    .detach();
}

async fn take_request(given: Given, cx: &mut AsyncApp) {
    log::info!(
        "another Farpane was started, connect: {}",
        given.connect.is_some()
    );
    let is_opening = |cx: &mut App| matches!(running::here(cx).read(cx).start, Start::Opening);
    while cx.update(is_opening) {
        cx.background_executor().timer(COMES_SOON).await;
    }
    cx.update(|cx| take_now(given, cx));
}

fn take_now(given: Given, cx: &mut App) {
    let running = running::here(cx);
    let start = match &running.read(cx).start {
        Start::Open(home, window) => Some((home.clone(), *window)),
        Start::Closed | Start::Opening => None,
    };
    let mut given = Some(given);
    if let Some((home, window)) = start {
        let _ = window.update(cx, |_, window, cx| {
            window.activate_window();
            home.update(cx, |this, cx| {
                if let Some(given) = given.take() {
                    this.asked_for(&given, window, cx);
                }
            })
        });
    }
    let Some(given) = given else {
        return;
    };
    // The start window was closed, and only Macs are open.
    let wanted = given.connect.as_ref();
    let wanted = wanted.and_then(|id| running.read(cx).window_of(id));
    let shown = wanted.is_some_and(|window| {
        let front = window.update(cx, |_, window, _| window.activate_window());
        front.is_ok()
    });
    if !shown {
        open(given, cx);
    }
}

/// Have a start window say what `running.rs` has for the user, also if it was closed, and
/// end Farpane when there is nothing left. `home` is where this Farpane keeps its Macs.
pub fn follow_news(home: Place, cx: &mut App) {
    follow_news_with(home, new_window, cx);
}

/// The same, with what makes the start window.
fn follow_news_with(home: Place, new_window: impl NewWindow, cx: &mut App) {
    let running = running::here(cx);
    cx.subscribe(&running, move |running, news, cx| {
        if *news == News::Done {
            return cx.quit();
        }
        let start = match &running.read(cx).start {
            Start::Open(_, window) => Some(*window),
            // It reads what there is as it comes.
            Start::Opening => return,
            Start::Closed => None,
        };
        match (news, start) {
            (News::Warns | News::Disconnected, Some(window)) => cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.activate_window());
            }),
            (News::Warns, None) => open_with(&new_window, Given::nothing(&home), cx),
            (News::Disconnected, None) | (News::Monitors(..) | News::Done, _) => {}
        }
    })
    .detach();
}

/// Open the start window. There must be none yet.
pub fn open(given: Given, cx: &mut App) {
    open_with(&new_window, given, cx);
}

fn open_with(new_window: &impl NewWindow, given: Given, cx: &mut App) {
    let running = running::here(cx);
    running.update(cx, |running, _| running.start_opens());
    let opening = new_window(given, cx);
    cx.spawn(async move |cx| {
        if let Err(error) = opening.await {
            log::error!("the start window did not open: {error:#}");
            cx.update(|cx| running.update(cx, Running::start_failed));
        }
    })
    .detach();
}

/// Makes a start window. The tests have one that fails when they want it to.
trait NewWindow: Fn(Given, &mut App) -> Opening + 'static {}
impl<F: Fn(Given, &mut App) -> Opening + 'static> NewWindow for F {}
type Opening = Task<anyhow::Result<WindowHandle<Root>>>;

fn new_window(given: Given, cx: &mut App) -> Opening {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1240.0), px(860.0)),
            cx,
        ))),
        window_min_size: Some(size(px(stage::SMALLEST.0), px(stage::SMALLEST.1))),
        // Home draws its own title bar, so the desktop must not add one.
        #[cfg(not(windows))]
        window_decorations: Some(gpui::WindowDecorations::Client),
        app_id: Some(frame::app_id()),
        ..TitleBar::window_options()
    };
    cx.open_window(options, move |window, cx| {
        window.set_window_title("Farpane");
        if frame::on_wayland(cx) {
            // The rest is for the desktop's panel and the title bar.
            frame::once_shown(window, |window, cx| frame::fit(window, 0.9, cx));
        }
        let home = cx.new(|cx| Home::new(given, window, cx));
        cx.new(|cx| Root::new(home, window, cx))
    })
}

impl Home {
    fn new(given: Given, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let running = running::here(cx);
        let start = Start::Open(cx.weak_entity(), window.window_handle());
        let (mac, problem) = running.update(cx, |running, cx| {
            running.start = start;
            (given.take_mac(running, cx), running.load_problem())
        });
        let mut field = |hint: &'static str, masked: bool| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(masked))
        };
        let fields = Fields {
            name: field("Optional", false),
            address: field("studio.local or 192.0.2.10:5900", false),
            user: field("", false),
            password: field("", true),
            import: field("Name", false),
        };
        let find = field("Name or address", false);
        let mut watching = Vec::new();
        watching.push(
            cx.subscribe_in(&find, window, |this, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let is_open = this.popover == Some(Popover::Find);
                    let mut found = this.found(cx).into_iter().filter(|_| is_open);
                    if let Some(mac) = found.next() {
                        this.go_to(&mac.id, window, cx);
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            }),
        );
        let parts: [(_, Option<Typed>); 4] = [
            (&fields.name, Some(|mac| &mut mac.name)),
            (&fields.address, Some(|mac| &mut mac.address)),
            (&fields.user, Some(|mac| &mut mac.user)),
            (&fields.password, None),
        ];
        for (field, part) in parts {
            watching.push(
                cx.subscribe_in(
                    field,
                    window,
                    move |this, field, event, window, cx| match event {
                        InputEvent::Change => {
                            let text = field.read(cx).value().to_string();
                            if let Some(part) = part {
                                this.typed(part, text, window, cx);
                            }
                        }
                        InputEvent::PressEnter { .. } => this.signed_in(window, cx),
                        InputEvent::Focus => this.before_edit = Some(this.mac.clone()),
                        InputEvent::Blur => {}
                    },
                ),
            );
        }
        watching.push(
            cx.subscribe_in(
                &fields.import,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.save_import(window, cx),
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
        );
        watching.push(cx.subscribe(&fields.password, |this, field, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.password_typed = !field.read(cx).value().is_empty();
                // The user would rather type it than wait for the saved one.
                if this.password_typed && std::mem::take(&mut this.awaits_password) {
                    this.attempt = None;
                    this.stop_looking();
                    cx.notify();
                }
            }
        }));
        watching.push(cx.observe_window_activation(window, |this, window, cx| {
            desktop::make_way(window, cx);
            // The Mac may have woken up since.
            let unreached = matches!(this.seen(), Screens::Failed { reached: false, .. });
            if window.is_window_active() && unreached && this.popover.is_none() && !this.all {
                this.look_unasked(window, cx);
            }
        }));
        watching.push(cx.observe_window_appearance(window, |_, window, _| window.refresh()));
        let home = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let may = home.update(cx, |this, cx| this.may_close(window, cx));
            may.unwrap_or(true)
        });
        watching.push(cx.observe_in(&running, window, |this, _, window, cx| {
            this.follow_saved(window, cx);
            cx.notify();
        }));
        watching.push(cx.subscribe(&running, |this, _, news, cx| {
            if let News::Monitors(id, monitors) = news {
                this.told_monitors(id, monitors.clone(), cx);
            }
        }));
        theme::start(running.read(cx).store().look, window, cx);
        let mut this = Self {
            running,
            mac: Shown(mac.clone()),
            fields,
            find,
            has_password: false,
            finding: None,
            look_when_found: false,
            awaits_password: false,
            drawing: given.drawing,
            attempt: None,
            connect_next: false,
            before_edit: None,
            checking: check::Checking::default(),
            search: find_macs::Search::default(),
            shared: share::Shared::default(),
            screens: HashMap::new(),
            look: None,
            adding: false,
            all: false,
            popover: None,
            decoders: Decoders::Unknown,
            decoders_seen: 0,
            hint: None,
            problem: problem.map(Problem::of),
            motion: stage::Motion::default(),
            openers: Openers::default(),
            macs_scroll: ScrollHandle::new(),
            password_seen: false,
            password_typed: false,
            screen_names: HashMap::new(),
            // A button with a handle of its own is not reached by Tab otherwise.
            add_button: cx.focus_handle().tab_stop(true),
            all_button: cx.focus_handle().tab_stop(true),
            done_button: cx.focus_handle().tab_stop(true),
            noted: None,
            keep_button: cx.focus_handle().tab_stop(true),
            inside: cx.focus_handle(),
            before: None,
            _watching: watching,
        };
        let problem = this.problem.take();
        this.show(mac, window, cx);
        this.problem = problem.or(this.problem.take());
        if this.adds(cx) {
            this.focus_missing(window, cx);
        }
        this.connect_if_asked(&given, window, cx);
        if let Some(link) = given.link {
            this.propose(link, window, cx);
        }
        if this.running.update(cx, |running, _| running.asks_to_end()) {
            this.open_popover(Popover::Unsaved, window, cx);
        }
        this
    }

    /// Whether the window can close now. As the last one, it stays while something is not
    /// saved, and asks what to do. Farpane goes on without it otherwise, and still has it.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.save(cx);
        let is_last = cx.windows().len() <= 1;
        if !is_last || !self.running.read(cx).is_unsaved() {
            return true;
        }
        if self.popover != Some(Popover::Unsaved) {
            self.open_popover(Popover::Unsaved, window, cx);
        }
        false
    }

    /// Write what is not in the file yet.
    fn save(&mut self, cx: &mut Context<Self>) {
        self.running.update(cx, |running, cx| {
            running.save_now();
            cx.notify();
        });
    }

    /// The user wanted to close the window, and tries once more to save first.
    fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(cx);
        if !self.running.read(cx).is_unsaved() {
            window.remove_window();
        }
    }

    fn close_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // If a Mac has opened since it was asked, Farpane goes on and still has the changes.
        if cx.windows().len() <= 1 {
            self.running.update(cx, |running, _| running.end_unsaved());
        }
        window.remove_window();
    }

    /// A later Farpane was started for this, while this one runs.
    fn asked_for(&mut self, given: &Given, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(link) = &given.link {
            return self.propose(link.clone(), window, cx);
        }
        if !given.names_a_mac() {
            return;
        }
        // It is on its way already.
        if self.attempt.is_some() && given.connect.as_ref() == Some(&self.mac.id) {
            return;
        }
        // The user wants this one now, and not what is still on its way.
        self.attempt = None;
        let mac = |running: &mut Running, cx: &mut Context<Running>| given.take_mac(running, cx);
        let mac = self.running.update(cx, mac);
        // What is open is about the Mac that was shown.
        (self.popover, self.all) = (None, false);
        self.show(mac, window, cx);
        self.connect_if_asked(given, window, cx);
    }

    fn connect_if_asked(&mut self, given: &Given, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = &given.connect else {
            return;
        };
        if self.mac.id != *id {
            self.problem = Some(Problem::of("That Mac is no longer saved here."));
            return;
        }
        // What the window says about the sound has to be read before any plays. Until
        // then only the user's own press connects.
        let running = self.running.read(cx);
        if running.store().unmuted {
            return;
        }
        if running.is_open(id) || self.is_ready() {
            return self.connect(window, cx);
        }
        // This leads the user to the sign-in if something is missing there.
        self.look_for_screens(window, cx);
        self.connect_next = self.is_looking();
    }

    /// The saved Macs.
    fn macs<'a>(&self, cx: &'a App) -> &'a [Mac] {
        &self.running.read(cx).store().macs
    }

    fn is_saved(&self, cx: &App) -> bool {
        self.running.read(cx).mac(&self.mac.id).is_some()
    }

    /// No Mac is saved, and the user adds none now. The stage is there all the same.
    fn is_empty(&self, cx: &App) -> bool {
        !self.adding && self.macs(cx).is_empty()
    }

    /// The sign-in of a new Mac is there.
    fn adds(&self, cx: &App) -> bool {
        !self.is_saved(cx) && !self.is_empty(cx)
    }

    /// The Mac that is shown has a window.
    fn is_open(&self, cx: &App) -> bool {
        self.running.read(cx).is_open(&self.mac.id)
    }

    fn seen(&self) -> &Screens {
        const UNKNOWN: &Screens = &Screens::NotChecked;
        self.screens.get(&self.mac.id).unwrap_or(UNKNOWN)
    }

    fn is_looking(&self) -> bool {
        matches!(self.seen(), Screens::Looking(_))
    }

    /// Whether there is a screen to connect to.
    fn is_ready(&self) -> bool {
        match self.seen() {
            // They were found before, so there is no need to wait.
            Screens::Looking(_) => !self.mac.monitors.is_empty(),
            Screens::Found(_) | Screens::InUse => true,
            Screens::NotChecked | Screens::Failed { .. } => self.mac.new_screen().is_some(),
        }
    }

    /// Do not wait for the Mac's answer any more.
    fn stop_looking(&mut self) {
        self.connect_next = false;
        if self.look.take().is_some()
            && let Some(screens) = self.screens.get_mut(&self.mac.id)
        {
            *screens = std::mem::take(screens).stopped();
        }
    }

    fn open_popover(&mut self, popover: Popover, window: &mut Window, cx: &mut Context<Self>) {
        self.before = window.focused(cx);
        match popover {
            Popover::Delete { .. } | Popover::Unsaved => self.keep_button.focus(window, cx),
            Popover::Find => self.find.update(cx, |find, cx| {
                find.set_value("", window, cx);
                find.focus(window, cx);
            }),
            _ => self.inside.focus(window, cx),
        }
        if popover == Popover::Farpane {
            self.try_decoders(cx);
        }
        self.popover = Some(popover);
        cx.notify();
    }

    /// Find out what can decode video here, unless that is known and no session has
    /// seen a decoder fail since.
    fn try_decoders(&mut self, cx: &mut Context<Self>) {
        let current = farpane_session::decoders_generation();
        let known = matches!(self.decoders, Decoders::Known(..)) && self.decoders_seen == current;
        if known || matches!(self.decoders, Decoders::Trying { .. }) {
            return;
        }
        let found = cx.background_spawn(async {
            let (best, cards) = farpane_session::decoders()?;
            let best = best.route.is_card().then(|| Card::from(best).name);
            let cards = cards.into_iter().map(Card::from).collect();
            anyhow::Ok(Decoders::Known(best, cards))
        });
        let _task = cx.spawn(async move |this, cx| {
            let decoders = found.await;
            let decoders =
                decoders.unwrap_or_else(|error| Decoders::Failed(format!("{error:#}").into()));
            let _ = this.update(cx, |this, cx| {
                this.decoders = decoders;
                this.decoders_seen = current;
                cx.notify();
            });
        });
        self.decoders = Decoders::Trying { _task };
    }

    fn close_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popover.take().is_some() {
            match self.before.take() {
                Some(before) => before.focus(window, cx),
                None => window.blur(cx),
            }
            cx.notify();
        }
    }

    /// Look for one of the saved Macs, if there are several.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let free = self.popover.is_none() && !self.all && self.attempt.is_none();
        if free && self.macs(cx).len() > 1 {
            self.open_popover(Popover::Find, window, cx);
        }
    }

    /// The saved Macs that fit what is typed.
    fn found(&self, cx: &App) -> Vec<Mac> {
        let text = self.find.read(cx).value();
        let macs = self.macs(cx).iter();
        macs.filter(|mac| mac.is_found_by(&text)).cloned().collect()
    }

    /// Show another saved Mac, as it is now.
    fn go_to(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popover(window, cx);
        let mac = self.running.read(cx).mac(id).cloned();
        if let Some(mac) = mac.filter(|mac| mac.id != self.mac.id) {
            self.show(mac, window, cx);
        }
    }

    /// Show all settings of the Mac.
    fn open_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saved(cx) && self.attempt.is_none() {
            self.all = true;
            (self.popover, self.hint) = (None, None);
            self.done_button.focus(window, cx);
            cx.notify();
        }
    }

    /// Lead the user to what may be wrong, or is missing, of the sign-in.
    fn open_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_all(window, cx);
        self.focus_missing(window, cx);
    }

    /// Lets the user type the first part of the sign-in that is missing, or else the
    /// password.
    fn focus_missing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.missing_field(cx).unwrap_or(&self.fields.password);
        field.update(cx, |field, cx| field.focus(window, cx));
    }

    /// The first part of the sign-in that is empty. The password can be a saved one.
    fn missing_field(&self, cx: &App) -> Option<&Entity<InputState>> {
        [&self.fields.address, &self.fields.user]
            .into_iter()
            .find(|field| field.read(cx).value().trim().is_empty())
    }

    /// Done with all settings, or with the sign-in of a new Mac.
    fn signed_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_password(false, window, cx);
        if !self.is_saved(cx) {
            return self.look_for_screens(window, cx);
        }
        if std::mem::take(&mut self.all) {
            self.all_button.focus(window, cx);
            cx.notify();
        }
        // Keep the saved password until the Mac accepts the replacement. It may let us
        // in with this one now.
        if self.password_typed {
            self.stop_looking();
            self.screens.remove(&self.mac.id);
        }
        self.look_when_found = self.finding.is_some();
        self.look_unasked(window, cx);
    }

    /// Look for the screens of a Mac that has all it takes, without a word if
    /// not. A Mac that answered is not asked again: it said which screens it has,
    /// or did not let us in, which may count against the account.
    fn look_unasked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unknown = matches!(
            self.seen(),
            Screens::NotChecked | Screens::InUse | Screens::Failed { reached: false, .. }
        );
        let typed = !self.fields.password.read(cx).value().is_empty();
        if unknown
            && self.is_saved(cx)
            && !self.is_open(cx)
            && !self.mac.address.trim().is_empty()
            && !self.mac.user.trim().is_empty()
            && (self.has_password || typed)
        {
            self.look_for_screens(window, cx);
        }
    }

    /// Have the user type the sign-in of another Mac.
    fn add_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.attempt.is_none() {
            // The first one has what the command line said.
            if !self.is_empty(cx) {
                self.show(Mac::default(), window, cx);
            }
            self.adding = true;
            self.focus_missing(window, cx);
            cx.notify();
        }
    }

    /// Whether the first Mac is being added. Without another one to go to, there has to be a
    /// way back.
    fn adds_first(&self, cx: &App) -> bool {
        self.adding && self.macs(cx).is_empty()
    }

    fn stop_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.adds_first(cx) {
            self.show(Mac::default(), window, cx);
            self.add_button.focus(window, cx);
        }
    }

    /// The same settings for another Mac, which has a sign-in of its own.
    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(self.mac.copy(), window, cx);
        self.add(cx);
    }

    fn scroll_to_shown(&self, cx: &App) {
        let macs = self.macs(cx);
        let place = macs.iter().position(|mac| mac.id == self.mac.id);
        // A new one is the last.
        let place = place.unwrap_or(macs.len());
        self.macs_scroll.scroll_to_item(place);
    }

    /// The eye and the input mask always describe the same login.
    fn show_password(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.password_seen != visible {
            self.password_seen = visible;
            self.fields.password.update(cx, |field, cx| {
                field.set_masked(!visible, window, cx);
            });
            cx.notify();
        }
    }

    /// Show this Mac.
    fn show(&mut self, mac: Mac, window: &mut Window, cx: &mut Context<Self>) {
        self.show_password(false, window, cx);
        self.stop_looking();
        (self.problem, self.hint) = (None, None);
        let texts = [
            (&self.fields.name, mac.name.as_str()),
            (&self.fields.address, &mac.address),
            (&self.fields.user, &mac.user),
            (&self.fields.password, ""),
        ];
        for (field, text) in texts {
            let text = SharedString::from(text.to_owned());
            field.update(cx, |field, cx| field.set_value(text, window, cx));
        }
        self.adding = !mac.address.trim().is_empty();
        self.mac = Shown(mac);
        self.before_edit = Some(self.mac.clone());
        self.password_typed = false;
        self.screen_names.clear();
        self.scroll_to_shown(cx);
        self.unknown_password(window, cx);
        self.look_when_found = true;
        self.find_password(true, window, cx);
        self.look_unasked(window, cx);
        cx.notify();
    }

    /// Ask whether the keeper has a password for this Mac. The answer comes later. If there is
    /// one, but not for this address and user, `explain` says so to the user.
    fn find_password(&mut self, explain: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mac = self.mac.clone();
        let read = self
            .running
            .update(cx, |running, cx| running.password(&mac, cx));
        self.finding = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(kept) = read.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.found_password(&mac, kept, explain, window, cx);
            });
        }));
    }

    fn found_password(
        &mut self,
        asked: &Mac,
        kept: vault::Result<Kept>,
        explain: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finding = None;
        // The user has moved on. Whatever did that has asked again.
        if !same_login(&self.mac, asked) {
            return;
        }
        let kept = kept.unwrap_or_else(|error| {
            self.problem.get_or_insert_with(|| not_read(&error));
            Kept::Nothing
        });
        self.has_password = matches!(kept, Kept::Password(_));
        self.hint_at_password(window, cx);
        if explain && kept == Kept::Unbound {
            let why =
                "Enter the password once more. Farpane now keeps it for one address and user.";
            self.hint.get_or_insert_with(|| why.into());
        }
        // A password that is being typed must not go to the Mac just because the keeper has
        // answered.
        let typing = !self.fields.password.read(cx).value().is_empty();
        if std::mem::take(&mut self.look_when_found) && !typing {
            self.look_unasked(window, cx);
        }
        cx.notify();
    }

    /// No saved password counts, until the keeper says otherwise.
    fn unknown_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.has_password = false;
        self.hint_at_password(window, cx);
    }

    fn hint_at_password(&self, window: &mut Window, cx: &mut Context<Self>) {
        let hint = if self.has_password {
            "Password saved"
        } else {
            ""
        };
        self.fields
            .password
            .update(cx, |field, cx| field.set_placeholder(hint, window, cx));
    }

    /// Take in what was typed for one part of the Mac.
    fn typed(&mut self, part: Typed, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let mut mac = self.mac.clone();
        part(&mut mac).clone_from(&text);
        if mac == *self.mac {
            return;
        }
        if self.is_saved(cx) && mac.address != self.mac.address && text.contains("://") {
            return self.link_pasted(&text, window, cx);
        }
        let another = !vault::is_same_login(&mac, &self.mac);
        if another {
            // Never carry a typed password into a different login.
            self.show_password(false, window, cx);
            if !self.fields.password.read(cx).value().is_empty() {
                self.fields
                    .password
                    .update(cx, |field, cx| field.set_value("", window, cx));
            }
            self.look = None;
            self.screens.remove(&self.mac.id);
            (self.problem, self.hint) = (None, None);
        }
        self.change(cx, |mac| *part(mac) = text);
        if another {
            // Nor a saved one, but this may be the one it belongs to again.
            self.look_when_found = false;
            self.unknown_password(window, cx);
            self.find_password(false, window, cx);
        }
    }

    /// Change the Mac that is shown. `change` gets it as it is now, and must touch only what
    /// the user changed.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Mac)) {
        if self.is_saved(cx) {
            let id = self.mac.id.clone();
            self.running
                .update(cx, |running, cx| running.change(&id, change, cx));
            self.mac = Shown(self.latest(&self.mac, cx));
        } else {
            change(&mut self.mac.0);
        }
        cx.notify();
    }

    /// This Mac as it is saved now, or as it is if it is not saved.
    fn latest(&self, mac: &Mac, cx: &App) -> Mac {
        self.running.read(cx).mac(&mac.id).unwrap_or(mac).clone()
    }

    /// Take in what its own window changed of the Mac that is shown.
    fn follow_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mac = self.latest(&self.mac, cx);
        if mac.name != self.mac.name {
            // It had none, and has told what it calls itself.
            let name = SharedString::from(mac.name.clone());
            self.fields
                .name
                .update(cx, |field, cx| field.set_value(name, window, cx));
        }
        self.mac = Shown(mac);
        // It was saved after all.
        if self.popover == Some(Popover::Unsaved) && !self.running.read(cx).is_unsaved() {
            self.close_popover(window, cx);
        }
    }

    /// Change what is set for this PC and not for one Mac.
    fn set(&mut self, cx: &mut Context<Self>, set: impl FnOnce(&mut Store)) {
        self.running.update(cx, |running, cx| running.set(set, cx));
    }

    /// Add the Mac that is shown to the list, unless it is there.
    fn add(&mut self, cx: &mut Context<Self>) {
        let mac = self.mac.clone();
        self.running.update(cx, |running, cx| running.add(mac, cx));
        cx.notify();
    }

    /// The Mac let us in with this password. Have the keeper keep it, if the user
    /// wants that. Unless it is kept or the desktop is `open`, what was typed stays,
    /// as it is still needed to connect.
    fn accepted(
        &mut self,
        mac: &Mac,
        sign_in: &SignIn,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = self.fields.password.read(cx).value();
        let password = sign_in.access.password.as_str();
        if !matches_login(&self.mac, mac, typed.as_ref(), password) {
            let replaces = sign_in.replaces.clone();
            let dropped = self.running.update(cx, |running, cx| {
                running.drop_password(mac, password, replaces, cx)
            });
            let id = mac.id.clone();
            cx.spawn_in(window, async move |this, cx| {
                if !matches!(dropped.recv().await, Ok(true)) {
                    return;
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    // The entry is gone or blocked. Do not read it again.
                    if this.mac.id == id {
                        this.unknown_password(window, cx);
                    }
                });
            })
            .detach();
            return;
        }
        // A Mac that is not in the list would leave its password behind.
        if self.mac.remember && (open || self.is_saved(cx)) {
            let is_new = !sign_in.from_vault;
            let done = self.running.update(cx, |running, cx| {
                running.keep_password(mac, password, is_new, cx)
            });
            let (mac, password) = (mac.clone(), Zeroizing::new(password.to_owned()));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(done) = done.recv().await else {
                    return;
                };
                let _ = this.update_in(cx, |this, window, cx| {
                    this.was_kept(&mac, &password, done, window, cx);
                });
            })
            .detach();
        }
        if open {
            self.clear_password(window, cx);
        }
    }

    /// The keeper has answered about the password of a sign-in, which can be much later.
    fn was_kept(
        &mut self,
        mac: &Mac,
        password: &str,
        done: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Another Mac or login is shown, and what is typed is for that one.
        if !same_login(&self.mac, mac) {
            return;
        }
        let kept = done.is_ok();
        if let Err(why) = done {
            self.problem = Some(Problem::of(why));
        }
        // One from before may be gone then.
        self.find_password(false, window, cx);
        if kept && self.fields.password.read(cx).value().as_str() == password {
            self.clear_password(window, cx);
        }
        cx.notify();
    }

    fn clear_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_password(false, window, cx);
        self.fields
            .password
            .update(cx, |field, cx| field.set_value("", window, cx));
    }

    fn set_remember(&mut self, remember: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Only a saved Mac can have one.
        if self.is_saved(cx) {
            let id = self.mac.id.clone();
            self.running
                .update(cx, |running, cx| running.set_remember(&id, remember, cx));
            self.mac = Shown(self.latest(&self.mac, cx));
        } else {
            self.mac.0.remember = remember;
        }
        if !remember {
            self.unknown_password(window, cx);
        }
        self.find_password(false, window, cx);
        cx.notify();
    }

    /// Delete the Mac that the user was asked about, whichever is shown by now.
    fn delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.running
            .update(cx, |running, cx| running.delete(id, cx));
        if self.mac.id == id {
            let next = self.macs(cx).first().cloned().unwrap_or_default();
            self.all = false;
            self.show(next, window, cx);
        }
    }

    fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = SharedString::from(self.mac.title().to_owned());
        let id = self.mac.id.clone();
        self.open_popover(Popover::Delete { id, title }, window, cx);
    }

    fn set_quality(&mut self, quality: Quality, cx: &mut Context<Self>) {
        let was = (self.mac.new_screen().is_some(), self.mac.monitor);
        self.change(cx, |mac| mac.use_quality(quality));
        let is = (self.mac.new_screen().is_some(), self.mac.monitor);
        self.hint = match (was.0 && !is.0, was.1 != is.1) {
            (true, _) => Some("A virtual screen needs Smooth, so it is no longer chosen.".into()),
            (_, true) => Some("Smooth shows only the main monitor, so that is chosen now.".into()),
            _ => None,
        };
        cx.notify();
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.attempt.is_some() {
            return;
        }
        if let Some(window) = self.running.read(cx).window_of(&self.mac.id) {
            let _ = window.update(cx, |_, window, _| window.activate_window());
            return;
        }
        if !self.is_ready() {
            return;
        }
        let Some(signing) = self.access(window, cx) else {
            return;
        };
        self.stop_looking();
        self.knows_of_sound(cx);
        // What the window shows was read, and what the attempt says takes its place.
        self.running.update(cx, Running::close_warning);
        (self.all, self.hint) = (false, None);
        self.attempt = Some(self.start(signing, window, cx));
        cx.notify();
    }

    /// The user has seen that the sound was turned on, or has set it.
    fn knows_of_sound(&mut self, cx: &mut Context<Self>) {
        if self.running.read(cx).store().unmuted {
            self.set(cx, |store| store.unmuted = false);
        }
    }

    /// Have the Mac list its screens, without opening it.
    fn look_for_screens(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.attempt.is_some() || self.is_looking() || self.link_typed(window, cx) {
            return;
        }
        let Some(signing) = self.access(window, cx) else {
            return;
        };
        self.add(cx);
        (self.hint, self.password_typed) = (None, false);
        let mac = self.mac.clone();
        let id = mac.id.clone();
        let previous = self.seen().known().to_vec();
        self.screens.insert(id.clone(), Screens::Looking(previous));
        let signing_in = self.running.read(cx).signing_in();
        // Showing another Mac or changing the address drops the task.
        self.look = Some(cx.spawn_in(window, async move |this, cx| {
            let _signing_in = signing_in;
            let sign_in = match signing.await {
                Ok(sign_in) => sign_in,
                Err(why) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.stop_looking();
                        this.no_password(why, window, cx);
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, _| this.awaits_password = false);
            let seen = sign_in.access.monitors().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.look = None;
                if seen.is_ok() {
                    this.accepted(&mac, &sign_in, false, window, cx);
                }
                let screens = match seen {
                    Ok(Seen::Monitors(monitors)) => Screens::found(monitors),
                    Ok(Seen::InUse) => Screens::InUse,
                    Err(unseen) => Screens::Failed {
                        reached: unseen.reached,
                        why: match unseen.reached || unseen.cause == Cause::Name {
                            true => sentence(&unseen.why).into(),
                            false => format!(
                                "Could not reach {}. Check that the Mac is awake and on this \
                                 network.",
                                this.mac.address.trim()
                            )
                            .into(),
                        },
                    },
                };
                this.saw(&id, screens, cx);
                if std::mem::take(&mut this.connect_next) {
                    this.connect(window, cx);
                }
            });
        }));
        cx.notify();
    }

    /// Take in what a Mac says about its screens.
    fn saw(&mut self, id: &str, screens: Screens, cx: &mut Context<Self>) {
        let known = screens.known().to_vec();
        if !known.is_empty() && self.mac.id == id {
            if self.seen().known().is_empty() {
                self.motion.arrive();
            }
            self.change(cx, |mac| mac.monitors = known);
        } else if !known.is_empty() {
            self.running.update(cx, |running, cx| {
                running.change(id, |mac| mac.monitors = known, cx);
            });
        }
        self.screens.insert(id.to_owned(), screens);
        cx.notify();
    }

    /// A Mac's window, or a look after it was closed, found these monitors.
    fn told_monitors(&mut self, id: &str, monitors: Vec<Monitor>, cx: &mut Context<Self>) {
        // It is being asked right now, which tells more.
        if !matches!(self.screens.get(id), Some(Screens::Looking(_))) {
            self.saw(id, Screens::found(monitors), cx);
        }
    }

    /// What it takes to sign in. If something is missing, the user is led to it. A saved
    /// password may still have to be read.
    fn access(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Signing> {
        if self.missing_field(cx).is_some() {
            self.open_sign_in(window, cx);
            return None;
        }
        self.problem = None;
        cx.notify();
        let address = match self.mac.address.trim().parse::<Address>() {
            Ok(address) => address,
            Err(error) => {
                let why = format!("Check the computer's address: {error}.");
                self.problem = Some(Problem::with_sign_in(why));
                return None;
            }
        };
        let typed = Zeroizing::new(self.fields.password.read(cx).value().to_string());
        // The keeper may not have said yet.
        let may_have = self.has_password || self.finding.is_some();
        self.awaits_password = false;
        let user = self.mac.user.trim().to_owned();
        let decoder = self.running.read(cx).store().decoder.route();
        let access = move |password| Access {
            address,
            user,
            password,
            decoder,
        };
        // A typed password can still be tried if the keeper cannot read the saved one.
        if !typed.is_empty() {
            let mac = self.mac.clone();
            let replaces = match may_have {
                true => self
                    .running
                    .update(cx, |running, cx| running.replaces(&mac, typed.clone(), cx)),
                false => false.into(),
            };
            return Some(Task::ready(Ok(SignIn {
                replaces,
                from_vault: false,
                access: access(typed),
            })));
        }
        if !may_have {
            self.no_password(None, window, cx);
            return None;
        }
        let mac = self.mac.clone();
        let read = self
            .running
            .update(cx, |running, cx| running.password(&mac, cx));
        self.awaits_password = true;
        Some(cx.spawn(async move |_, _| match read.recv().await {
            Ok(Ok(Kept::Password(password))) => Ok(SignIn {
                replaces: false.into(),
                from_vault: true,
                access: access(password),
            }),
            Ok(Err(error)) => Err(Some(error)),
            _ => Err(None),
        }))
    }

    /// There is no password to sign in with.
    fn no_password(
        &mut self,
        why: Option<vault::Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.awaits_password = false;
        match why {
            Some(error) => self.problem = Some(not_read(&error)),
            None => {
                self.unknown_password(window, cx);
                self.open_sign_in(window, cx);
            }
        }
        cx.notify();
    }

    fn start(&self, signing: Signing, window: &mut Window, cx: &mut Context<Self>) -> Attempt {
        log::info!("the user connects");
        let (drawing, mac) = (self.drawing, self.mac.clone());
        let is_new = !self.is_saved(cx);
        let signing_in = self.running.read(cx).signing_in();
        let task = cx.spawn_in(window, async move |this, cx| {
            let _signing_in = signing_in;
            let fail = |why: String, cx: &mut gpui::AsyncWindowContext| {
                let _ = this.update(cx, |this, cx| {
                    log::error!("could not open the Mac: {why}");
                    // What was typed stays, to be corrected.
                    this.attempt = None;
                    this.problem = Some(Problem::with_sign_in(why));
                    cx.notify();
                });
            };
            let sign_in = match signing.await {
                Ok(sign_in) => sign_in,
                Err(why) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.attempt = None;
                        this.no_password(why, window, cx);
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, _| this.awaits_password = false);
            let mut stepping = cx.clone();
            let on_step = |step| {
                let _ = this.update(&mut stepping, |this, cx| {
                    match step {
                        Step::Stage(stage) => {
                            if let Some(attempt) = &mut this.attempt {
                                attempt.stage = stage;
                            }
                        }
                        Step::Monitors(monitors) => {
                            let id = this.mac.id.clone();
                            this.saw(&id, Screens::found(monitors), cx);
                        }
                    }
                    cx.notify();
                });
            };
            let link = match sign_in
                .access
                .connect_chosen(&mac, None, true, on_step)
                .await
            {
                Ok(link) => link,
                Err(failure) => return fail(failure.why, cx),
            };
            let opened = this.update(cx, |this, cx| {
                // One that was in the list and is not any more was deleted meanwhile.
                if is_new && this.mac.id == mac.id {
                    this.add(cx);
                }
                let known = match this.seen() {
                    Screens::Found(monitors) => Some(monitors.clone()),
                    _ => None,
                };
                let now = this.latest(&mac, cx);
                let feed = desktop::Feed {
                    link,
                    access: sign_in.access.clone(),
                    mac: mac.clone().opened(&now),
                    known,
                    drawing,
                    tell: running::told(mac.id.clone(), cx),
                };
                desktop::open(feed, cx)
            });
            let opened = match opened {
                Ok(opening) => opening.await,
                Err(error) => Err(error),
            };
            if let Err(error) = opened {
                return fail(error.to_string(), cx);
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.attempt = None;
                this.accepted(&mac, &sign_in, true, window, cx);
                cx.notify();
            });
        });
        Attempt {
            stage: Stage::Connecting,
            _task: task,
        }
    }
}

/// The same saved Mac, to be signed in to at the same address as the same user.
fn same_login(one: &Mac, other: &Mac) -> bool {
    one.id == other.id && vault::is_same_login(one, other)
}

/// A late answer must never save or clear what was typed in the meantime.
fn matches_login(current: &Mac, opened: &Mac, typed: &str, accepted: &str) -> bool {
    !typed.is_empty() && typed == accepted && same_login(current, opened)
}

/// With a capital at the start and a stop at the end.
fn sentence(why: &str) -> String {
    let mut letters = why.trim_end_matches('.').chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

/// Said after an update that brought the sound to every mode, until the user knows.
const UNMUTED: &str = "The sound of your Macs now plays on this PC. To mute a Mac, turn off Sound.";

fn not_read(error: &vault::Error) -> Problem {
    let keeper = vault::KEEPER_NAME;
    Problem::of(format!(
        "The password could not be read in {keeper}: {error}"
    ))
}

#[cfg(test)]
mod window_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auto, macs};

    #[test]
    fn a_late_login_only_accepts_the_unchanged_password_for_that_account() {
        let opened = Mac::default();
        let mut current = opened.clone();
        assert!(matches_login(&current, &opened, "ok", "ok"));
        assert!(!matches_login(&current, &opened, "edited", "ok"));
        assert!(!matches_login(&current, &opened, "", "ok"));
        // A space at the end is not another login, as the kept password counts for both.
        current.address.push(' ');
        current.user.push(' ');
        assert!(matches_login(&current, &opened, "ok", "ok"));
        current.user.push('x');
        assert!(!matches_login(&current, &opened, "ok", "ok"));
        current = opened.clone();
        current.address.push('x');
        assert!(!matches_login(&current, &opened, "ok", "ok"));
    }

    /// What the command line makes of a Mac, or none if it makes no sense.
    fn given(mac: &Mac, line: &[&str]) -> Option<Mac> {
        let line = [&["farpane"], line].concat();
        let given = Given::try_parse_from(line).unwrap();
        given.check().ok()?;
        let mut mac = mac.clone();
        given.apply(&mut mac);
        Some(mac)
    }

    #[test]
    fn a_picture_on_the_command_line_is_used_instead_of_auto() {
        let new = Mac::default();
        let mut on_virtual = new.clone();
        on_virtual.use_virtual_screen();
        let on_other = Mac {
            monitor: Some(1),
            ..new.clone()
        };
        for mac in [&new, &on_virtual, &on_other] {
            assert_eq!(given(mac, &[]).as_ref(), Some(mac), "nothing was asked for");
            for (name, picture) in [
                ("standard", Picture::Standard),
                ("full", Picture::Full),
                ("high", Picture::High),
            ] {
                let mac = given(mac, &["--picture", name]).unwrap();
                assert_eq!(mac.quality(), macs::Quality::Only(picture));
                assert_eq!(auto::may_be_smooth(&mac), picture == Picture::High);
            }
        }
    }

    #[test]
    fn what_a_later_farpane_asks_for_stays_in_the_folder_of_the_first() {
        for (folder, listed) in [
            (None, true),
            (Some("test".into()), true),
            (Some("a".into()), false),
        ] {
            let home = Place { folder, listed };
            for line in [
                &["--connect", "id"][..],
                &["--folder", "other way", "--connect", "id"],
            ] {
                let args = line.iter().map(|arg| (*arg).to_owned()).collect();
                let given = Given::handed_over(args, &home).unwrap();
                assert_eq!(
                    (given.place(), given.connect.as_deref()),
                    (home.clone(), Some("id"))
                );
            }
        }
    }

    #[test]
    fn the_saved_mac_is_found_by_its_id_or_its_address() {
        let mac = |id: &str, address: &str, last_connected| Mac {
            id: id.into(),
            address: address.into(),
            last_connected,
            ..Mac::default()
        };
        let (mut store, _) = Store::load(PathBuf::from("not there"));
        store.macs = vec![
            mac("a", "one", Some(1)),
            mac("b", "two", Some(2)),
            mac("c", "one", None),
        ];
        for (line, id) in [
            (&["--connect", "a"][..], Some("a")),
            (&["--connect", "gone"], None),
            (&["one"], Some("a")),
            (&["ONE:5900"], Some("a")),
            (&["one:5901"], None),
            (&[], Some("b")),
            (&["three"], None),
        ] {
            let given = Given::try_parse_from([&["farpane"], line].concat()).unwrap();
            assert_eq!(
                given.find(&store.macs).map(|mac| mac.id.as_str()),
                id,
                "{line:?}"
            );
        }
    }

    #[test]
    fn a_virtual_screen_on_the_command_line_goes_with_smooth_only() {
        let auto = Mac::default();
        let mut exact = auto.clone();
        exact.use_picture(Picture::Full);
        for (mac, quality) in [
            (&auto, macs::Quality::Auto),
            (&exact, macs::Quality::Only(Picture::High)),
        ] {
            let made = given(mac, &["--screen", "1440p"]).unwrap();
            assert!(made.new_screen().is_some());
            assert_eq!((made.quality(), made.screen), (quality, Space::Medium));
            assert!(given(mac, &["--screen", "1440p", "--picture", "high"]).is_some());
            for other in ["standard", "full"] {
                assert_eq!(given(mac, &["--screen", "1440p", "--picture", other]), None);
            }
        }
    }

    fn monitor(id: u32, x: i16) -> Monitor {
        Monitor {
            id,
            main: x == 0,
            origin: (x, 0),
            points: (1920, 1080),
            pixels: (1920, 1080),
        }
    }

    #[test]
    fn screens_are_known_only_once_the_mac_has_told() {
        assert!(Screens::default().known().is_empty());
        assert!(matches!(
            Screens::found(Vec::new()),
            Screens::Failed { reached: true, .. }
        ));
        let found = Screens::found(vec![monitor(1, 0), monitor(2, -1920)]);
        assert_eq!(
            found.known().iter().map(|m| m.id).collect::<Vec<_>>(),
            [1, 2]
        );
    }

    #[test]
    fn a_development_build_needs_a_folder_of_its_own() {
        let trial = folders::Trial::new();
        let base = trial.0.join("base");
        let real = base.join("Farpane");
        let former = base.join("Roaming");
        let all = [real.clone(), former.clone()];
        // Also if it is written in another way, and whether it is there or not.
        // Only Windows takes another case for the same folder.
        let name = if cfg!(windows) { "FARPANE" } else { "Farpane" };
        let again = base.join("try").join("..").join(name);
        for is_there in [false, true] {
            if is_there {
                std::fs::create_dir_all(&real).unwrap();
                std::fs::create_dir_all(base.join("try")).unwrap();
            }
            for folder in [None, Some(&*real), Some(&*again), Some(&*former)] {
                assert!(no_folder(true, folder, &all, false).is_some(), "{folder:?}");
                assert_eq!(no_folder(true, folder, &all, true), None);
                assert_eq!(no_folder(false, folder, &all, false), None);
            }
            let own = base.join("try");
            assert_eq!(no_folder(true, Some(&own), &all, false), None);
        }
    }

    #[test]
    fn a_folder_on_the_command_line_holds_everything_instead_of_the_usual_one() {
        let usual = || Some(PathBuf::from("usual"));
        let given = |line: &[&str]| Given::try_parse_from([&["farpane"], line].concat()).unwrap();
        let named = given(&["--folder", "mine"]);
        for usual in [usual(), None] {
            let folders = folders::Folders::below(named.root(usual).unwrap());
            assert_eq!(folders.settings(), Path::new("mine"));
            assert!(folders.logs().starts_with("mine"));
            assert!(folders.statistics().starts_with("mine"));
        }
        assert_eq!(given(&[]).root(usual()), usual());
        // Then Farpane does not start, and never takes the folder that it is started in.
        assert_eq!(given(&[]).root(None), None);
    }

    #[test]
    fn the_test_edition_never_uses_the_usual_folder() {
        let trial = folders::Trial::new();
        let beside = trial.0.clone();
        let program = beside.join("farpane.exe");
        let local = || Some(PathBuf::from("local"));
        assert_eq!(test_folder(&program, local()), None);
        std::fs::write(beside.join(TEST_EDITION), "").unwrap();
        let folder = test_folder(&program, local());
        let without = test_folder(&program, None);
        assert_eq!(folder, Some(Path::new("local").join("Farpane Test")));
        assert_eq!(without, Some(beside.join("Farpane Test")));
    }

    /// The Test zip has the files of both.
    #[test]
    fn a_portable_farpane_keeps_everything_beside_itself() {
        let trial = folders::Trial::new();
        let program = trial.0.join("farpane.exe");
        let read = |line: &[&str]| {
            let mut given = Given::try_parse_from([&["farpane"], line].concat()).unwrap();
            given.find_folder(&program, None, Some("local".into()));
            given
        };
        let usual = || Some(PathBuf::from("usual"));
        assert_eq!(read(&[]).root(usual()), usual());
        std::fs::write(trial.0.join(TEST_EDITION), "").unwrap();
        std::fs::write(trial.0.join(PORTABLE), "").unwrap();
        let portable = read(&[]);
        assert_eq!(portable.root(usual()), Some(trial.0.join("data")));
        assert_eq!(portable.passwords().app(), "Farpane portable");
        let named = read(&["--folder", "mine"]);
        assert_eq!(named.root(usual()), Some("mine".into()));
        assert_eq!(named.edition, Edition::Usual, "and with its own passwords");
    }

    /// The names of the passwords must never change once the Store has given Farpane out.
    #[test]
    fn a_farpane_from_the_store_never_uses_the_usual_folder() {
        let trial = folders::Trial::new();
        let program = trial.0.join("farpane.exe");
        let read = |line: &[&str], local: Option<&str>| {
            let mut given = Given::try_parse_from([&["farpane"], line].concat()).unwrap();
            given.find_folder(
                &program,
                Some("Maker.Farpane_1a2b"),
                local.map(PathBuf::from),
            );
            given
        };
        let own = Path::new("local/Packages/Maker.Farpane_1a2b/LocalState");
        let store = read(&[], Some("local"));
        assert_eq!(store.root(Some("local/Farpane".into())), Some(own.into()));
        assert_eq!(store.passwords().app(), "Farpane from the Store");
        // The usual folder is below the same one, so there is none either.
        assert_eq!(read(&[], None).root(None), None);
        let named = read(&["--folder", "mine"], Some("local"));
        assert_eq!(named.root(None), Some("mine".into()));
        assert_eq!(named.edition, Edition::Usual, "and with its own passwords");
    }

    #[test]
    fn a_look_that_was_given_up_leaves_what_was_known() {
        assert_eq!(Screens::Looking(Vec::new()).stopped(), Screens::NotChecked);
        let known = vec![monitor(1, 0)];
        let looking = Screens::Looking(known.clone());
        assert_eq!(looking.stopped(), Screens::Found(known));
    }
}
