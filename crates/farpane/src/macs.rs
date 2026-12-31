//! The Macs this PC knows, in a file. Passwords are never in it.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::monitor_names::MonitorName;
use crate::settings::{awake::Awake, clipboard::Clipboard, keys::Keys, place::Place, view::View};
use clap::ValueEnum;
use farpane_session::{Address, Mode, Monitor, Options, Route, VirtualDisplay};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Where the saved Macs are, in the folder for them.
pub const FILE: &str = "macs.json";
/// A copy of that, from before a part of it that could not be read was left out.
pub const DAMAGED: &str = "macs.damaged.json";
/// Changes when older versions could no longer read the file.
const VERSION: u32 = 1;
/// The IDs of the Macs whose password is still to be deleted. An earlier version leaves this
/// out when it writes the file.
const TO_FORGET: &str = "toForget";
/// Says in the file that the sound of its Macs was turned on once, and whether the user
/// knows.
const SOUND_ON: &str = "soundOn";
/// Missing in a file of an earlier version, which means that it does.
const CHECK_UPDATES: &str = "checkForUpdates";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Picture {
    /// Smooth video
    High,
    /// The Mac's own screen, sending less while something moves
    Standard,
    /// The Mac's own screen, with every pixel exact
    Full,
}

impl Picture {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "Smooth",
            Self::Standard => "Standard",
            Self::Full => "Exact",
        }
    }
}

/// What the user can choose: Auto, or one picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Auto,
    Only(Picture),
}

impl Quality {
    /// What the setting is called.
    pub const NAME: &str = "Quality";
    pub const ALL: [Self; 4] = [
        Self::Auto,
        Self::Only(Picture::High),
        Self::Only(Picture::Standard),
        Self::Only(Picture::Full),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Only(picture) => picture.label(),
        }
    }

    /// What it is for. `docs/SPEC.md`, section 4, has the reasons.
    pub fn tip(self) -> &'static str {
        match self {
            Self::Auto => "Smooth wherever it works, and Standard elsewhere",
            Self::Only(Picture::High) => "Fluid video, for everyday work",
            Self::Only(Picture::Standard) => {
                "For networks that block Smooth, and for the Mac's other monitors"
            }
            Self::Only(Picture::Full) => "Every pixel as on the Mac. Needs a fast network",
        }
    }
}

impl From<Mode> for Picture {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::HighPerformance(_) => Self::High,
            Mode::Standard => Self::Standard,
            Mode::FullQuality => Self::Full,
        }
    }
}

/// How much of the network Smooth may take. Farpane goes lower by itself where
/// the network carries less.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Data {
    /// As much as the picture needs on a good network.
    #[default]
    Auto,
    Balanced,
    Economy,
}

impl Data {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Balanced, Self::Economy];
    /// What the setting is called, and what it is for.
    pub const NAME: &str = "Network limit";
    pub const TIP: &str = "The most that Smooth takes of the network";

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "60 Mbit/s",
            Self::Balanced => "30 Mbit/s",
            Self::Economy => "10 Mbit/s",
        }
    }

    /// Bits a second.
    pub fn most_bits(self) -> u32 {
        match self {
            Self::Auto => 60_000_000,
            Self::Balanced => 30_000_000,
            Self::Economy => 10_000_000,
        }
    }
}

/// Whether to be light or dark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Look {
    /// As Windows is.
    #[default]
    System,
    Light,
    Dark,
}

/// What is to decode the video of Smooth on this PC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decoder {
    /// The fastest that works.
    #[default]
    Auto,
    Nvidia,
    Intel,
    /// Direct3D 11, which is for AMD's cards and any other.
    Windows,
    /// VA-API, on Linux, for Intel's and AMD's cards.
    Vaapi,
    Software,
}

impl Decoder {
    pub fn route(self) -> Option<Route> {
        match self {
            Self::Auto => None,
            Self::Nvidia => Some(Route::Nvidia),
            Self::Intel => Some(Route::Intel),
            Self::Windows => Some(Route::D3D11),
            Self::Vaapi => Some(Route::Vaapi),
            Self::Software => Some(Route::Software),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Nvidia => "NVIDIA",
            Self::Intel => "Intel",
            Self::Windows => "Direct3D 11",
            Self::Vaapi => "VA-API",
            Self::Software => "Software",
        }
    }
}

impl From<Route> for Decoder {
    fn from(route: Route) -> Self {
        match route {
            Route::Nvidia => Self::Nvidia,
            Route::Intel => Self::Intel,
            Route::D3D11 => Self::Windows,
            Route::Vaapi => Self::Vaapi,
            Route::Software => Self::Software,
        }
    }
}

/// The graphics card that this decodes with, or the decoder if its name is not known.
pub fn card_name(route: Route) -> String {
    let name = route.card();
    let name = name.unwrap_or_else(|| Decoder::from(route).label().into());
    name.replace("(R)", "").replace("(TM)", "")
}

/// How much fits on a virtual screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
pub enum Space {
    #[value(name = "1080p")]
    #[serde(rename = "1080p")]
    Large,
    #[value(name = "1440p")]
    #[serde(rename = "1440p")]
    Medium,
    #[value(name = "2160p")]
    #[serde(rename = "2160p")]
    Small,
}

impl Space {
    pub fn points(self) -> (u16, u16) {
        match self {
            Self::Large => VirtualDisplay::OPENING.points,
            Self::Medium => (2560, 1440),
            Self::Small => (3840, 2160),
        }
    }
}

/// The smallest and largest virtual screens to offer, in points, and the steps
/// between them.
pub const SMALLEST: (u16, u16) = (1280, 720);
pub const LARGEST: (u16, u16) = (3840, 2160);
pub const STEP: u16 = 40;

/// The nearest size that a virtual screen can have.
pub fn screen_size(width: f32, height: f32) -> (u16, u16) {
    let step = f32::from(STEP);
    let side = |length: f32, least: u16, most: u16| {
        let steps = (length.clamp(least.into(), most.into()) / step).round();
        (steps * step) as u16
    };
    (
        side(width, SMALLEST.0, LARGEST.0),
        side(height, SMALLEST.1, LARGEST.1),
    )
}

/// The virtual screen for a size in points. Macs make them with one or two
/// pixels to a point. Two are sharp, up to the largest that a real Mac was seen to
/// send well.
pub fn virtual_display((width, height): (u16, u16)) -> VirtualDisplay {
    let most = (5120, 2880);
    let density = if width * 2 <= most.0 && height * 2 <= most.1 {
        2
    } else {
        1
    };
    VirtualDisplay {
        pixels: (width * density, height * density),
        points: (width, height),
    }
}

/// Only the tests can print one, as it has names and an address.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(default, rename_all = "camelCase")]
pub struct Mac {
    /// Stable vault entry name. The entry also checks the address and user.
    pub id: String,
    pub name: String,
    pub address: String,
    pub user: String,
    /// Keep the password, in what the system has for passwords.
    pub remember: bool,
    /// The picture to use without Auto. Kept concrete, so that older versions,
    /// which do not know `auto`, still read the Mac.
    pub picture: Picture,
    /// Choose the picture for each connection, as `auto.rs` says. Off for
    /// Macs saved before this existed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    pub data: Data,
    /// Its monitors when they were last seen, and the ID of the one to show.
    /// Without a choice that is the main one.
    pub monitors: Vec<Monitor>,
    pub monitor: Option<u32>,
    /// What the user called the monitors. Kept while they are off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub monitor_names: Vec<MonitorName>,
    /// For High Performance, make a virtual screen of this size instead.
    pub virtual_screen: bool,
    /// The virtual screen takes the size of the window, as it changes.
    pub follow_window: bool,
    pub screen: Space,
    /// A size of the user's own in points, which counts instead of `screen`.
    /// Older versions do not know it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_size: Option<(u16, u16)>,
    pub sound: bool,
    pub view_only: bool,
    pub full_screen: bool,
    /// Its window stays above the others. Older versions do not know it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub on_top: bool,
    pub lock_after: bool,
    /// Have the Mac send every pixel, even when the window is smaller.
    pub full_size: bool,
    pub stats: bool,
    pub keys: Keys,
    pub view: View,
    pub clipboard: Clipboard,
    pub awake: Awake,
    /// Where the window was, if it was ever saved.
    pub place: Option<Place>,
    /// In seconds since 1970.
    pub last_connected: Option<u64>,
    /// The user removed it from the taskbar's list. It comes back once it is
    /// connected again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unlisted: bool,
}

impl Default for Mac {
    fn default() -> Self {
        Self {
            id: format!("{:016x}", rand::random::<u64>()),
            name: String::new(),
            address: String::new(),
            user: String::new(),
            remember: false,
            picture: Picture::High,
            auto: true,
            data: Data::Auto,
            monitors: Vec::new(),
            monitor: None,
            monitor_names: Vec::new(),
            virtual_screen: false,
            follow_window: false,
            screen: Space::Large,
            screen_size: None,
            sound: true,
            view_only: false,
            full_screen: false,
            on_top: false,
            lock_after: false,
            full_size: false,
            stats: false,
            keys: Keys::default(),
            view: View::default(),
            clipboard: Clipboard::default(),
            awake: Awake::default(),
            place: None,
            last_connected: None,
            unlisted: false,
        }
    }
}

impl Mac {
    /// What the user calls it, if anything.
    pub fn given_name(&self) -> Option<&str> {
        Some(self.name.trim()).filter(|name| !name.is_empty())
    }

    /// What to call it.
    pub fn title(&self) -> &str {
        let address = Some(self.address.trim()).filter(|address| !address.is_empty());
        self.given_name().or(address).unwrap_or("New Mac")
    }

    /// Whether this is where the user says, however either is written. No name is looked
    /// up for it, and it decides nothing about a password.
    pub fn is_at(&self, address: &str) -> bool {
        let [ours, theirs] = [&self.address, address].map(str::trim);
        ours == theirs
            || ours
                .parse::<Address>()
                .is_ok_and(|ours| ours.is_written(theirs))
    }

    /// Whether each word of `text` is in its name or its address.
    pub fn is_found_by(&self, text: &str) -> bool {
        let known = format!("{}\n{}", self.name, self.address).to_lowercase();
        let mut words = text.split_whitespace();
        self.is_at(text) || words.all(|word| known.contains(&word.to_lowercase()))
    }

    pub fn mode(&self) -> Mode {
        match self.picture {
            Picture::High => Mode::HighPerformance(self.new_screen()),
            Picture::Standard => Mode::Standard,
            Picture::Full => Mode::FullQuality,
        }
    }

    /// The same Mac, connecting with `picture` instead of Auto. Never saved.
    pub fn resolved(&self, picture: Picture) -> Self {
        Self {
            picture,
            auto: false,
            ..self.clone()
        }
    }

    /// Show this one of its own monitors. Smooth shows only the main one, so for
    /// another it gives way to Standard. True if it did.
    pub fn show_monitor(&mut self, monitor: &Monitor) -> bool {
        self.virtual_screen = false;
        self.monitor = (!monitor.main).then_some(monitor.id);
        let gives_way = !monitor.main && !self.auto && self.picture == Picture::High;
        if gives_way {
            self.picture = Picture::Standard;
        }
        gives_way
    }

    pub fn quality(&self) -> Quality {
        match self.auto {
            true => Quality::Auto,
            false => Quality::Only(self.picture),
        }
    }

    pub fn use_quality(&mut self, quality: Quality) {
        match quality {
            Quality::Auto => self.auto = true,
            Quality::Only(picture) => self.use_picture(picture),
        }
    }

    /// Use this picture instead of Auto. Smooth comes with the main monitor, unless
    /// there is a virtual screen, which only it can show.
    pub fn use_picture(&mut self, picture: Picture) {
        (self.picture, self.auto) = (picture, false);
        if picture == Picture::High {
            self.full_size = false;
            self.monitor = self.monitor.filter(|_| self.virtual_screen);
        } else {
            self.virtual_screen = false;
        }
    }

    /// Show a virtual screen, which only Smooth makes. Auto stays, and takes Smooth.
    pub fn use_virtual_screen(&mut self) {
        (self.picture, self.virtual_screen, self.full_size) = (Picture::High, true, false);
    }

    /// This Mac, which a session was opened for, with what the user has changed since then
    /// and only the window does. The rest counts from the next connection.
    pub fn opened(self, now: &Self) -> Self {
        Self {
            name: now.name.clone(),
            keys: now.keys.clone(),
            view: now.view.clone(),
            awake: now.awake.clone(),
            full_screen: now.full_screen,
            on_top: now.on_top,
            stats: now.stats,
            place: now.place,
            // The session can give up control, but not get it.
            view_only: self.view_only || now.view_only,
            ..self
        }
    }

    /// Whether the Mac's main monitor is chosen. An earlier version could save its ID.
    pub fn shows_main(&self) -> bool {
        self.monitor.is_none_or(|id| {
            let mut monitors = self.monitors.iter();
            monitors.any(|monitor| monitor.id == id && monitor.main)
        })
    }

    /// The virtual screen to make, if that is what the user chose.
    pub fn new_screen(&self) -> Option<VirtualDisplay> {
        (self.picture == Picture::High && self.virtual_screen)
            .then(|| virtual_display(self.screen_points()))
    }

    /// The size of its virtual screen, whether or not that is chosen.
    pub fn screen_points(&self) -> (u16, u16) {
        match self.screen_size {
            Some((width, height)) => screen_size(width.into(), height.into()),
            None => self.screen.points(),
        }
    }

    pub fn options(&self) -> Options {
        Options {
            mode: self.mode(),
            // Smooth without a virtual screen shows the main monitor, whichever one
            // is asked for: the others would each be a video of their own.
            monitor: self.monitor.filter(|_| self.picture != Picture::High),
            // Nothing is heard either until a window adopts the session. The user
            // may have changed that by then.
            sound: false,
            control: !self.view_only,
            // A pending link can be cancelled before a window adopts it.
            // Even a controlling session must not send lock keys until then.
            watching: true,
            lock_after: self.lock_after,
            input_after: input_after(),
            ask: true,
            most_bits: self.data.most_bits(),
            // That is up to the PC, not the Mac.
            decoder: None,
        }
    }

    /// The same settings for another Mac, which has a password of its own. Without a name
    /// it gets none either: made from the address, it would show that in the taskbar and in
    /// a shared file, even once the copy has another one.
    pub fn copy(&self) -> Self {
        let new = Self::default();
        let name = self.given_name().map(|name| format!("{name} copy"));
        Self {
            id: new.id,
            name: name.unwrap_or_default(),
            remember: false,
            last_connected: None,
            ..self.clone()
        }
    }
}

/// Counts a monitor among the others, from 1. The main one is 0.
pub fn beside_main(monitors: &[Monitor], index: usize) -> usize {
    let main = monitors.iter().position(|monitor| monitor.main);
    match main {
        Some(main) if index > main => index,
        Some(main) if index == main => 0,
        _ => index + 1,
    }
}

/// What macOS did not put back as it was, for the user.
pub fn changes(before: &[Monitor], after: &[Monitor]) -> Option<String> {
    let size = |monitor: &Monitor| format!("{} × {}", monitor.points.0, monitor.points.1);
    let mut changes = Vec::new();
    for old in before {
        let same = after.iter().find(|new| new.id == old.id);
        let which = if old.main { "main" } else { "other" };
        match same {
            None => changes.push(format!("The {which} monitor ({}) is off now.", size(old))),
            Some(new) if (new.points, new.pixels) != (old.points, old.pixels) => {
                changes.push(format!(
                    "The {which} monitor is set to {} now, and was {}.",
                    size(new),
                    size(old)
                ));
            }
            Some(_) => {}
        }
    }
    for new in after {
        if !before.iter().any(|old| old.id == new.id) {
            changes.push(format!(
                "A monitor that was off is on now ({}). It can be the screen of a closed laptop.",
                size(new)
            ));
        }
    }
    (!changes.is_empty()).then(|| changes.join(" "))
}

pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

/// Why nothing is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// A later version wrote the settings. This one shows what it can read of them, and
    /// would lose the rest.
    Newer,
    /// They are there and could not be read or copied, so writing would replace them unseen.
    Unread,
}

impl Closed {
    pub fn why(self) -> &'static str {
        match self {
            Self::Newer => "a newer Farpane saved your Macs",
            Self::Unread => "not all of your settings could be read",
        }
    }
}

/// How a file gets into its folder. The tests have one that fails when they want it to.
pub trait Files {
    fn write(&self, file: &Path, text: &str) -> io::Result<()>;
    /// Put a file in the place of another in one step.
    fn replace(&self, new: &Path, old: &Path) -> io::Result<()>;
}

struct Disk;

/// Returns only once the bytes are on the drive. A file system may do a later rename
/// first otherwise, and a power cut would then leave an empty file under the new name.
fn write_through(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(file)?;
    file.write_all(bytes)?;
    file.sync_all()
}

impl Files for Disk {
    fn write(&self, file: &Path, text: &str) -> io::Result<()> {
        write_through(file, text.as_bytes())
    }

    fn replace(&self, new: &Path, old: &Path) -> io::Result<()> {
        fs::rename(new, old)
    }
}

pub struct Store {
    folder: PathBuf,
    files: Box<dyn Files>,
    pub macs: Vec<Mac>,
    pub look: Look,
    pub decoder: Decoder,
    /// Farpane asks by itself whether there is a newer one of it.
    pub checks_updates: bool,
    /// The sound of a Mac was turned on for the user, who does not know yet. The file
    /// says so too, so that the next start tells it if this one could not.
    pub unmuted: bool,
    /// The IDs of Macs whose password is still to be deleted. Those Macs may be gone.
    noted: Vec<String>,
    closed: Option<Closed>,
}

impl Store {
    /// The problem, if there is one, is that not everything could be read. A
    /// copy of the file is kept then, as the next save leaves that out.
    pub fn load(folder: PathBuf) -> (Self, Option<String>) {
        let path = folder.join(FILE);
        let mut store = Self {
            folder,
            files: Box::new(Disk),
            macs: Vec::new(),
            look: Look::System,
            decoder: Decoder::Auto,
            checks_updates: true,
            unmuted: false,
            noted: Vec::new(),
            closed: None,
        };
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return (store, None),
            Err(error) => {
                store.closed = Some(Closed::Unread);
                let why = format!("Your saved Macs could not be read: {error}. {CLOSED}");
                return (store, Some(why));
            }
        };
        let whole = serde_json::from_slice::<Value>(&text).unwrap_or_default();
        let entries = whole["macs"].as_array();
        store.look = Look::deserialize(&whole["look"]).unwrap_or_default();
        store.decoder = Decoder::deserialize(&whole["decoder"]).unwrap_or_default();
        store.checks_updates = whole[CHECK_UPDATES] != false;
        store.noted = Vec::deserialize(&whole[TO_FORGET]).unwrap_or_default();
        let had_sound = whole[SOUND_ON].is_boolean();
        store.unmuted = whole[SOUND_ON] == false;
        for entry in entries.into_iter().flatten() {
            if let Ok(mut mac) = Mac::deserialize(entry)
                && !store.macs.iter().any(|other| other.id == mac.id)
            {
                // Earlier versions turned it off by themselves, or had none in
                // Standard, so what they saved does not say what the user wants.
                if !had_sound && !mac.sound {
                    (mac.sound, store.unmuted) = (true, true);
                }
                // Only Smooth has one.
                mac.virtual_screen &= mac.picture == Picture::High;
                store.macs.push(mac);
            }
        }
        let by = whole["version"].as_u64();
        if by.is_some_and(|by| by > VERSION.into()) {
            store.closed = Some(Closed::Newer);
            let why = "A newer Farpane saved your Macs. This one leaves them as they are, so \
                       changes are not saved. Update Farpane to change them.";
            return (store, Some(why.into()));
        }
        if entries.is_some_and(|entries| entries.len() == store.macs.len()) {
            return (store, None);
        }
        let kept = path.with_file_name(DAMAGED);
        let kept = match write_through(&kept, &text) {
            Ok(()) => format!("A copy is in {}.", kept.display()),
            Err(error) => {
                store.closed = Some(Closed::Unread);
                format!("Copying the file failed too: {error}. {CLOSED}")
            }
        };
        let why = format!("Some of your saved Macs could not be read. {kept}");
        (store, Some(why))
    }

    /// Why nothing is written, if so. Passwords must stay as they are too then.
    pub fn closed(&self) -> Option<Closed> {
        self.closed
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(closed) = self.closed {
            return Err(io::Error::other(closed.why()));
        }
        fs::create_dir_all(&self.folder)?;
        let text = serde_json::to_string_pretty(&json!({
            "version": VERSION,
            SOUND_ON: !self.unmuted,
            "look": self.look,
            "decoder": self.decoder,
            CHECK_UPDATES: self.checks_updates,
            TO_FORGET: self.noted,
            "macs": self.macs,
        }))?;
        // Replaced in one step, so that a crash or a power cut leaves the old file or the new.
        let new = self.folder.join("macs.new.json");
        self.files.write(&new, &text)?;
        self.files.replace(&new, &self.folder.join(FILE))
    }

    #[cfg(test)]
    pub fn write_with(&mut self, files: impl Files + 'static) {
        self.files = Box::new(files);
    }

    /// Take this Mac out of the list.
    pub fn remove(&mut self, id: &str) -> Option<Mac> {
        let place = self.macs.iter().position(|mac| mac.id == id)?;
        Some(self.macs.remove(place))
    }

    /// Note that the password of the Mac with this ID is to be deleted.
    pub fn note(&mut self, id: &str) {
        if !self.is_noted(id) {
            self.noted.push(id.to_owned());
        }
    }

    /// That password is gone. True if it was noted.
    pub fn has_gone(&mut self, id: &str) -> bool {
        let count = self.noted.len();
        self.noted.retain(|noted| noted != id);
        self.noted.len() < count
    }

    pub fn is_noted(&self, id: &str) -> bool {
        self.noted.iter().any(|noted| noted == id)
    }

    /// Whose passwords are still to be deleted.
    pub fn noted(&self) -> &[String] {
        &self.noted
    }

    pub fn find(&mut self, id: &str) -> Option<&mut Mac> {
        self.macs.iter_mut().find(|mac| mac.id == id)
    }
}

/// Said when a file that is there would be lost by writing it.
const CLOSED: &str = "So that nothing is lost, changes are not saved until Farpane is started \
                      again.";

/// How long a Mac ignores input after signing in. The scripted Macs of the tests do not.
fn input_after() -> Duration {
    #[cfg(test)]
    return INPUT_AFTER.get();
    #[cfg(not(test))]
    farpane_session::IGNORES_INPUT
}

#[cfg(test)]
thread_local! {
    /// For the test on this thread.
    pub static INPUT_AFTER: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::Trial;

    /// A place for a test's folder, which is not there yet, and goes with the first of
    /// the two.
    fn empty_folder() -> (Trial, PathBuf) {
        let trial = Trial::new();
        let folder = trial.0.join("settings");
        (trial, folder)
    }

    fn monitor(id: u32, points: (u16, u16), density: u16) -> Monitor {
        Monitor {
            id,
            main: id == 3,
            origin: (0, 0),
            points,
            pixels: (points.0 * density, points.1 * density),
        }
    }

    /// The text is what a Farpane with the switch for "faster" writes.
    #[test]
    fn faster_of_an_earlier_settings_file_is_twice_as_fast() {
        let (_trial, folder) = empty_folder();
        std::fs::create_dir_all(&folder).unwrap();
        let old = r#"{"version":1,"soundOn":true,"macs":[{"id":"try-a","name":"try-a",
            "address":"mac.test","keys":{"preset":"windows",
            "wheel":{"faster":true,"reverse":false},
            "touchpad":{"faster":false,"reverse":true},"system":"fullScreen"}}]}"#;
        std::fs::write(folder.join("macs.json"), old).unwrap();
        let (store, problem) = Store::load(folder);
        assert_eq!(problem, None);
        let keys = &store.macs[0].keys;
        assert_eq!(
            (keys.wheel.apply(1.0), keys.touchpad.apply(1.0)),
            (2.0, -1.0)
        );
    }

    /// The text is what a Farpane that cannot keep a window on top writes.
    #[test]
    fn a_window_is_not_on_top_unless_it_was_said() {
        let (_trial, folder) = empty_folder();
        std::fs::create_dir_all(&folder).unwrap();
        let old = r#"{"version":1,"soundOn":true,"macs":[{"id":"try-a","name":"try-a",
            "address":"mac.test","fullScreen":true}]}"#;
        std::fs::write(folder.join("macs.json"), old).unwrap();
        let (mut store, problem) = Store::load(folder.clone());
        assert_eq!(problem, None);
        assert!(!store.macs[0].on_top && store.macs[0].full_screen);
        store.macs[0].on_top = true;
        store.save().unwrap();
        assert!(Store::load(folder).0.macs[0].on_top);
    }

    /// Only Smooth has a virtual screen, whatever an earlier version saved.
    #[test]
    fn a_virtual_screen_without_smooth_is_not_loaded() {
        let (_trial, folder) = empty_folder();
        let mut store = Store::load(folder.clone()).0;
        store.macs = [Picture::High, Picture::Standard, Picture::Full]
            .map(|picture| Mac {
                picture,
                virtual_screen: true,
                ..Mac::default()
            })
            .into();
        store.save().unwrap();
        let loaded = Store::load(folder.clone()).0.macs;
        let has = |mac: &Mac| mac.virtual_screen;
        assert_eq!(
            loaded.iter().map(has).collect::<Vec<_>>(),
            [true, false, false]
        );
    }

    #[test]
    fn pending_links_wait_for_the_window_even_with_control() {
        for view_only in [false, true] {
            let options = Mac {
                view_only,
                lock_after: true,
                ..Mac::default()
            }
            .options();
            assert!(options.watching && !options.sound);
            assert_eq!(options.control, !view_only);
        }
    }

    /// What macOS 27.3 did to a laptop with a closed lid and one monitor.
    #[test]
    fn a_monitor_that_came_back_differently_is_noticed() {
        let before = [monitor(3, (3008, 1692), 2)];
        let after = [monitor(1, (1728, 1117), 2), monitor(3, (2560, 1440), 2)];
        let told = changes(&before, &after).unwrap();
        assert!(told.contains("main monitor is set to 2560 × 1440 now, and was 3008 × 1692"));
        assert!(told.contains("off is on now (1728 × 1117)"));
        assert!(changes(&after, &before).unwrap().contains("is off now"));
        assert_eq!(changes(&after, &after), None);
    }

    #[test]
    fn macs_come_back_as_they_were_saved() {
        let (_trial, folder) = empty_folder();
        let (mut store, problem) = Store::load(folder.clone());
        assert!(store.macs.is_empty() && problem.is_none());
        store.macs = vec![
            Mac {
                name: "Büro".into(),
                address: "studio.local:5901".into(),
                remember: true,
                picture: Picture::Full,
                monitors: vec![monitor(3, (3008, 1692), 2)],
                monitor: Some(3),
                screen: Space::Medium,
                screen_size: Some((3440, 1440)),
                sound: false,
                last_connected: Some(7),
                ..Mac::default()
            },
            Mac::default(),
        ];
        store.look = Look::Dark;
        store.decoder = Decoder::Intel;
        store.save().unwrap();
        store.save().unwrap();
        let (again, problem) = Store::load(folder.clone());
        assert_eq!(
            (again.macs, again.look, again.decoder, problem),
            (store.macs, Look::Dark, Decoder::Intel, None)
        );
    }

    #[test]
    fn one_damaged_entry_costs_no_other() {
        let (_trial, folder) = empty_folder();
        fs::create_dir_all(&folder).unwrap();
        // The first lacks what later versions add, and the last repeats it.
        let text = r#"{ "version": 1, "macs": [
            { "id": "a", "address": "one" },
            { "id": "b", "picture": "hologram" },
            { "id": "a", "address": "two" }
        ] }"#;
        fs::write(folder.join(FILE), text).unwrap();
        let (store, problem) = Store::load(folder.clone());
        let read: Vec<_> = store.macs.iter().map(|mac| mac.address.as_str()).collect();
        assert_eq!(read, ["one"]);
        assert!(store.macs[0].sound, "what is missing gets its usual value");
        assert_eq!(store.decoder, Decoder::Auto);
        assert!(problem.is_some());
        let kept = fs::read_to_string(folder.join("macs.damaged.json")).unwrap();
        assert_eq!(kept, text);
        fs::write(folder.join(FILE), "{ not json").unwrap();
        let (store, problem) = Store::load(folder.clone());
        assert!(store.macs.is_empty() && problem.is_some());
    }

    #[test]
    fn virtual_screens_stay_within_what_the_mac_can_send() {
        assert_eq!(screen_size(2_573.0, 10.0), (2560, 720));
        assert_eq!(screen_size(9_999.0, 9_999.0), LARGEST);
        let mut mac = Mac {
            virtual_screen: true,
            ..Mac::default()
        };
        assert_eq!(mac.new_screen(), Some(VirtualDisplay::OPENING));
        for (points, pixels) in [
            ((1920, 1080), (3840, 2160)),
            ((1280, 720), (2560, 1440)),
            ((1960, 1080), (3920, 2160)),
            ((2560, 1440), (5120, 2880)),
            ((2600, 1440), (2600, 1440)),
            ((3440, 1440), (3440, 1440)),
        ] {
            mac.screen_size = Some(points);
            assert_eq!(mac.new_screen(), Some(VirtualDisplay { pixels, points }));
        }
        mac.picture = Picture::Standard;
        assert_eq!(mac.new_screen(), None);
    }

    #[test]
    fn monitors_are_counted_beside_the_main_one() {
        let monitors = [1, 3, 5].map(|id| monitor(id, (1920, 1080), 1));
        assert_eq!(
            crate::monitor_names::names(&monitors, &[]),
            ["Second", "Main", "Third"]
        );
        assert_eq!([0, 1, 2].map(|at| beside_main(&monitors, at)), [1, 0, 2]);
    }

    /// A Mac saved before Auto existed loads as it was, and saves without the
    /// new key.
    #[test]
    fn a_mac_saved_before_auto_loads_unchanged() {
        let (_trial, folder) = empty_folder();
        fs::create_dir_all(&folder).unwrap();
        let text = r#"{ "version": 1, "macs": [
            { "id": "a", "address": "studio.local", "picture": "standard" }
        ] }"#;
        fs::write(folder.join(FILE), text).unwrap();
        let (store, problem) = Store::load(folder.clone());
        assert!(problem.is_none());
        assert_eq!(store.macs[0].picture, Picture::Standard);
        assert!(!store.macs[0].auto);
        store.save().unwrap();
        let saved = fs::read_to_string(folder.join(FILE)).unwrap();
        assert!(!saved.contains("\"auto\":"), "{saved}");
    }

    /// An Auto Mac keeps a concrete picture, which a version that does not know
    /// `auto` reads instead.
    #[test]
    fn an_auto_mac_is_read_by_an_older_version_as_its_picture() {
        let (_trial, folder) = empty_folder();
        let mac = Mac {
            auto: true,
            picture: Picture::Standard,
            address: "studio.local".into(),
            ..Mac::default()
        };
        let (mut store, _) = Store::load(folder.clone());
        store.macs = vec![mac.clone()];
        store.save().unwrap();
        let (again, problem) = Store::load(folder.clone());
        assert_eq!((&again.macs, problem), (&vec![mac], None));
        let mut whole: Value =
            serde_json::from_str(&fs::read_to_string(folder.join(FILE)).unwrap()).unwrap();
        whole["macs"][0].as_object_mut().unwrap().remove("auto");
        let older = Mac::deserialize(&whole["macs"][0]).unwrap();
        assert_eq!((older.picture, older.auto), (Picture::Standard, false));
    }

    #[test]
    fn a_mac_saved_before_pictures_shares_them_only_once_switched_on() {
        let (_trial, folder) = empty_folder();
        fs::create_dir_all(&folder).unwrap();
        let text = r#"{ "version": 1, "macs": [
            { "id": "a", "address": "studio.local",
              "clipboard": { "toMac": true, "fromMac": true } }
        ] }"#;
        fs::write(folder.join(FILE), text).unwrap();
        let (mut store, problem) = Store::load(folder.clone());
        assert!(problem.is_none());
        assert_eq!(store.macs[0].clipboard, Clipboard::shares(true, true));
        store.macs[0].clipboard.pictures = true;
        store.save().unwrap();
        let (again, _) = Store::load(folder);
        assert!(again.macs[0].clipboard.pictures && again.macs[0].clipboard.to_mac);
    }

    /// Asked for another monitor in Smooth, the test Mac sent the main one's picture.
    #[test]
    fn smooth_goes_with_the_main_monitor_only() {
        let monitor = |id, main| Monitor {
            id,
            main,
            origin: (0, 0),
            points: (1920, 1080),
            pixels: (1920, 1080),
        };
        let mut mac = Mac {
            auto: false,
            ..Mac::default()
        };
        assert!(!mac.show_monitor(&monitor(3, true)));
        assert_eq!((mac.picture, mac.monitor), (Picture::High, None));
        assert!(mac.show_monitor(&monitor(1, false)));
        assert_eq!((mac.picture, mac.monitor), (Picture::Standard, Some(1)));
        mac.use_picture(Picture::Full);
        assert_eq!((mac.monitor, mac.options().monitor), (Some(1), Some(1)));
        mac.use_picture(Picture::High);
        assert_eq!((mac.picture, mac.monitor), (Picture::High, None));
        // As an earlier version could save it.
        mac.monitor = Some(1);
        assert_eq!(mac.options().monitor, None);
    }

    /// The file of an earlier version, whose sound was turned off by a mistake.
    #[test]
    fn sound_is_turned_on_once_and_a_later_mute_stays() {
        let (_trial, folder) = empty_folder();
        fs::create_dir_all(&folder).unwrap();
        let text = r#"{ "version": 1, "macs": [
            { "id": "a", "picture": "standard", "sound": false },
            { "id": "b", "picture": "high", "sound": false },
            { "id": "c", "picture": "full", "sound": true, "viewOnly": true }
        ] }"#;
        fs::write(folder.join(FILE), text).unwrap();
        let (store, _) = Store::load(folder.clone());
        assert!(store.unmuted && store.macs.iter().all(|mac| mac.sound));
        let pictures = store.macs.iter().map(|mac| (mac.picture, mac.auto));
        let chosen = [Picture::Standard, Picture::High, Picture::Full];
        assert!(pictures.eq(chosen.map(|picture| (picture, false))));
        assert!(store.macs[2].view_only);

        // The user has not been told yet when Farpane ends.
        store.save().unwrap();
        let (mut store, _) = Store::load(folder.clone());
        assert!(store.unmuted && store.macs.iter().all(|mac| mac.sound));
        store.unmuted = false;
        store.macs[0].sound = false;
        store.save().unwrap();
        let (again, _) = Store::load(folder.clone());
        assert_eq!((again.macs, again.unmuted), (store.macs, false));
    }

    /// A file of an earlier version says nothing of it.
    #[test]
    fn it_looks_for_updates_unless_the_user_said_not_to() {
        let (_trial, folder) = empty_folder();
        fs::create_dir_all(&folder).unwrap();
        let text = r#"{ "version": 1, "soundOn": true, "macs": [] }"#;
        fs::write(folder.join(FILE), text).unwrap();
        let (mut store, _) = Store::load(folder.clone());
        assert!(store.checks_updates);
        store.checks_updates = false;
        store.save().unwrap();
        assert!(!Store::load(folder.clone()).0.checks_updates);
    }

    #[test]
    fn a_mac_is_deleted_by_its_id_and_no_other_is_touched() {
        let (_trial, folder) = empty_folder();
        let (mut store, _) = Store::load(folder);
        let mac = |id: &str| Mac {
            id: id.into(),
            name: "The same name".into(),
            ..Mac::default()
        };
        store.macs = vec![mac("a"), mac("b"), mac("c")];
        assert_eq!(store.remove("b").unwrap().id, "b");
        assert!(store.remove("b").is_none());
        let left: Vec<_> = store.macs.iter().map(|mac| mac.id.as_str()).collect();
        assert_eq!(left, ["a", "c"]);
    }

    /// Only the IDs, and once each. A file without them, or with something else in their
    /// place, is read all the same.
    #[test]
    fn whose_passwords_are_to_be_deleted_is_in_the_file() {
        let (_trial, folder) = empty_folder();
        let mut store = Store::load(folder.clone()).0;
        for id in ["a", "b", "a"] {
            store.note(id);
        }
        store.save().unwrap();
        let mut again = Store::load(folder.clone()).0;
        assert_eq!(again.noted(), ["a", "b"]);
        assert!(again.has_gone("a") && !again.has_gone("a"));
        again.save().unwrap();
        let file = folder.join(FILE);
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(Store::load(folder.clone()).0.noted(), ["b"]);
        for other in ["7", "[7]", "null"] {
            let text = text.replace("[\n    \"b\"\n  ]", other);
            assert!(!text.contains("\"b\""), "{text}");
            fs::write(&file, text).unwrap();
            let (store, problem) = Store::load(folder.clone());
            assert_eq!((store.noted(), problem), (&[][..], None));
        }
    }

    #[test]
    fn a_mac_is_found_by_its_name_or_its_address() {
        let mac = |name: &str, address: &str| Mac {
            name: name.into(),
            address: address.into(),
            ..Mac::default()
        };
        let studio = mac("Büro Mitte", "Studio.example.test:5901");
        for text in [
            "",
            "  ",
            "büro",
            "MITTE bür",
            "example.test",
            "mitte studio",
            "studio.example.test:5901",
        ] {
            assert!(studio.is_found_by(text), "{text:?}");
        }
        for text in ["home", "büro home", "studio.example.test:5900"] {
            assert!(!studio.is_found_by(text), "{text:?}");
        }
        let numbers = mac("", "[2001:db8::4]:5900");
        assert!(numbers.is_found_by("2001:0DB8:0:0::4") && numbers.is_at(" 2001:db8::4 "));
        // What an earlier version let the user type is still found by its text.
        let odd = mac("", "al@studio");
        assert!(odd.is_at("al@studio") && !odd.is_at("studio"));
        assert!(!mac("", "").is_at("studio"));
    }

    /// The user went back to this version after a later one.
    #[test]
    fn the_file_of_a_later_version_is_never_written() {
        let (_trial, folder) = empty_folder();
        fs::create_dir_all(&folder).unwrap();
        let text = r#"{ "version": 2, "soundOn": true, "macs": [
            { "id": "a", "address": "one", "later": { "than": "this" } }, 7
        ] }"#;
        fs::write(folder.join(FILE), text).unwrap();
        let (mut store, problem) = Store::load(folder.clone());
        assert!(problem.unwrap().contains("newer Farpane"));
        assert_eq!(store.closed(), Some(Closed::Newer));
        assert_eq!(store.macs[0].address, "one");
        store.macs.clear();
        assert!(store.save().is_err());
        assert_eq!(fs::read_to_string(folder.join(FILE)).unwrap(), text);
        assert!(!folder.join("macs.damaged.json").exists());
    }

    /// Another program has the file open, such as one that makes a copy of it.
    // The same on Unix, where permissions keep the file from being read.
    #[cfg(unix)]
    #[test]
    fn a_file_without_the_right_to_read_it_is_not_written_over() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_trial, folder) = empty_folder();
        let (mut store, _) = Store::load(folder.clone());
        store.macs = vec![Mac::default()];
        store.save().unwrap();
        let path = folder.join(FILE);
        let before = fs::read(&path).unwrap();
        let may = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        may(0o000);
        // Root reads it all the same, and then there is nothing to try.
        if fs::read(&path).is_err() {
            let (mut unread, problem) = Store::load(folder.clone());
            may(0o600);
            assert!(problem.unwrap().contains("not saved until"));
            assert_eq!(unread.closed(), Some(Closed::Unread));
            unread.macs.push(Mac::default());
            assert!(unread.save().is_err());
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }

    // Windows only: it holds the file so that nothing else may read it.
    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_read_now_is_not_written_over() {
        use std::os::windows::fs::OpenOptionsExt;

        let (_trial, folder) = empty_folder();
        let (mut store, _) = Store::load(folder.clone());
        store.macs = vec![Mac::default()];
        store.save().unwrap();
        let path = folder.join(FILE);
        let before = fs::read(&path).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let (mut unread, problem) = Store::load(folder.clone());
        drop(held);
        assert!(problem.unwrap().contains("not saved until"));
        assert_eq!(unread.closed(), Some(Closed::Unread));
        unread.macs.push(Mac::default());
        assert!(unread.save().is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        let (again, problem) = Store::load(folder.clone());
        assert_eq!((again.macs, problem), (store.macs, None));
    }

    #[test]
    fn review_new_damaged_main_when_backup_fails() {
        let (_trial, folder) = empty_folder();
        fs::create_dir_all(folder.join("macs.damaged.json")).unwrap();
        let path = folder.join(FILE);
        fs::write(&path, b"{").unwrap();
        let (store, warning) = Store::load(folder.clone());
        assert!(warning.is_some());
        let saved = store.save();
        let kept = fs::read(path).unwrap();
        assert!(
            saved.is_err() && kept == b"{",
            "original replaced despite failed backup"
        );
    }

    /// Whatever harm was done to it, there is a copy before the next save leaves that out.
    #[test]
    fn a_damaged_file_is_written_over_only_once_there_is_a_copy() {
        let harms: [&[u8]; 4] = [b"", b"{", &[0; 64], &[0xff; 64]];
        for harm in harms {
            let (_trial, folder) = empty_folder();
            fs::create_dir_all(&folder).unwrap();
            let (path, copy) = (folder.join(FILE), folder.join("macs.damaged.json"));
            fs::write(&path, harm).unwrap();
            // Something is in the way of the copy, and is gone at the next start.
            fs::create_dir(&copy).unwrap();
            let (store, problem) = Store::load(folder.clone());
            assert!(problem.unwrap().contains("not saved until"));
            assert_eq!(store.closed(), Some(Closed::Unread));
            assert!(store.save().is_err());
            assert_eq!(fs::read(&path).unwrap(), harm);
            fs::remove_dir(&copy).unwrap();
            let (store, problem) = Store::load(folder.clone());
            assert!(problem.is_some() && store.closed().is_none());
            store.save().unwrap();
            assert_eq!(fs::read(&copy).unwrap(), harm);
        }
    }

    /// Builds of 27 December 2026 that were never released could give a Mac more than one
    /// address, in the Mac itself or in a file beside this one. It goes on with the one that
    /// it used last.
    #[test]
    fn a_mac_that_had_several_addresses_keeps_the_one_in_use() {
        let ways = r#"{ "list": [
            { "id": "", "label": "", "address": "studio.local", "known": true },
            { "id": "1a2b3c4d", "label": "", "address": "office.test", "known": true }
        ], "now": "1a2b3c4d", "user": "al", "mark": "aa" }"#;
        let mac = r#""id": "try-1", "address": "office.test", "user": "al", "remember": true"#;
        let inline = format!(
            r#"{{ "version": 1, "soundOn": true, "macs": [{{ {mac}, "ways": {ways} }}] }}"#
        );
        let beside = format!(
            r#"{{ "version": 1, "soundOn": true, "macs": [{{ {mac} }}],
                 "addresses": {{ "save": 3, "of": ["try-1"] }} }}"#
        );
        for text in [inline, beside] {
            let (_trial, folder) = empty_folder();
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(FILE), text).unwrap();
            let other = format!(r#"{{ "version": 1, "save": 3, "macs": {{ "try-1": {ways} }} }}"#);
            fs::write(folder.join("addresses.json"), other).unwrap();
            let (store, problem) = Store::load(folder.clone());
            assert_eq!((problem, store.macs.len()), (None, 1));
            let mac = &store.macs[0];
            assert_eq!(
                (&*mac.id, &*mac.address, &*mac.user, mac.remember),
                ("try-1", "office.test", "al", true)
            );
            store.save().unwrap();
            let text = fs::read_to_string(folder.join(FILE)).unwrap();
            assert!(!text.contains("ways") && !text.contains("\"addresses\""));
            assert_eq!(Store::load(folder.clone()).0.macs, store.macs);
        }
    }

    #[test]
    fn a_copy_gets_no_password() {
        let mac = Mac {
            address: "one".into(),
            remember: true,
            last_connected: Some(1),
            ..Mac::default()
        };
        let copy = mac.copy();
        assert_ne!(copy.id, mac.id);
        // The address is no name: the user may be about to change it.
        assert_eq!((copy.name.as_str(), copy.address.as_str()), ("", "one"));
        assert!(!copy.remember && copy.last_connected.is_none());
        let named = Mac {
            name: " Studio ".into(),
            ..mac
        };
        assert_eq!(named.copy().name, "Studio copy");
    }
}
