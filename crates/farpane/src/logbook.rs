//! What Farpane does, in a file on this PC, to find out later what went wrong.
//!
//! It never holds the password or name to sign in with, keys, typed text or
//! anything of the picture. Addresses, host names and the names of users are
//! replaced by placeholders before a line is written, as errors can name them.
//! Nothing sends it anywhere.

#[cfg(windows)]
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::TryLockError;
use std::sync::{OnceLock, PoisonError, RwLock, RwLockReadGuard};
use std::{panic, process, thread};

use log::{Level, LevelFilter, Log, Metadata, Record};
#[cfg(windows)]
use windows::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, HMODULE};
#[cfg(windows)]
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
};
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameA, GetModuleHandleExA,
};
#[cfg(windows)]
use windows::Win32::System::Threading::GetCurrentThreadId;
#[cfg(windows)]
use windows::core::PCSTR;

use crate::clock::{self, Day, Time};
use crate::{folders, own_names};

/// How many files are kept, with the one of today and those of earlier versions.
const MOST: usize = 7;
/// What earlier versions wrote to, from the oldest. They go like the others, and first.
const FORMER: [&str; 2] = ["farpane.old.log", "farpane.log"];

static LOGBOOK: OnceLock<Logbook> = OnceLock::new();

/// Has one file for each day. Every line goes to the system at once, so that a crash
/// loses none.
struct Logbook {
    folder: PathBuf,
    /// Only a new day locks out the others. A crash must never have to wait for that.
    today: RwLock<Today>,
}

struct Today {
    day: Day,
    path: PathBuf,
    file: File,
}

impl Today {
    /// Goes on with the file of this day if there is one.
    fn open(folder: &Path, day: Day) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let path = folder.join(format!("farpane-{day}.log"));
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self { day, path, file })
    }
}

impl Logbook {
    fn open(folder: &Path, day: Day) -> io::Result<Self> {
        Ok(Self {
            folder: folder.to_owned(),
            today: RwLock::new(Today::open(folder, day)?),
        })
    }

    /// The file to write to now. Begins the one of a new day, which also deletes the
    /// oldest.
    fn today(&self, day: impl Fn() -> Day) -> RwLockReadGuard<'_, Today> {
        let today = self.read();
        if today.day == day() {
            return today;
        }
        drop(today);
        let mut today = self.today.write().unwrap_or_else(PoisonError::into_inner);
        // Asked again, as another thread may have begun the day since.
        let day = day();
        let is_new = today.day != day;
        if is_new {
            match Today::open(&self.folder, day) {
                Ok(next) => *today = next,
                // Better in the file of the day before than nowhere. The next day tries
                // again, and not every line.
                Err(_) => today.day = day,
            }
        }
        drop(today);
        if is_new {
            self.tidy();
        }
        self.read()
    }

    fn read(&self) -> RwLockReadGuard<'_, Today> {
        self.today.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Deletes the oldest files. If one of them cannot be deleted, the next one goes in
    /// its place, so that there are never more than [`MOST`].
    fn tidy(&self) {
        let mut used = vec![self.read().path.clone()];
        let left = folders::keep_newest(&files(&self.folder), &used, MOST);
        if !left.is_empty() {
            used.extend(left);
            folders::keep_newest(&files(&self.folder), &used, MOST);
        }
    }
}

/// Every file of the log, the newest last. The names say which that is, so that opening or
/// copying one does not change it.
pub fn files(folder: &Path) -> Vec<PathBuf> {
    let place = |name: &str| {
        let day = name.strip_prefix("farpane-")?.strip_suffix(".log")?;
        Day::is_written(day).then(|| day.to_owned())
    };
    let order = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let former = FORMER.iter().position(|former| *former == name);
        (former.unwrap_or(FORMER.len()), place(&name))
    };
    let is_ours = |name: &str| FORMER.contains(&name) || place(name).is_some();
    let mut files = folders::files(folder, is_ours);
    files.sort_by_cached_key(order);
    files
}

/// Farpane goes on without a log if there can be none in this folder.
pub fn start(folder: &Path) {
    // Errors name paths that have the user's name, so these go too.
    for (kind, name) in own_names::all() {
        farpane_session::address::hide(kind, &name);
    }
    let logbook = match Logbook::open(folder, today()) {
        Ok(logbook) => LOGBOOK.get_or_init(|| logbook),
        Err(error) => {
            eprintln!("There will be no log: {error}");
            return;
        }
    };
    if log::set_logger(logbook).is_ok() {
        log::set_max_level(LevelFilter::Debug);
    }
    logbook.tidy();
    let before = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        log::error!("{panic}");
        before(panic);
    }));
    // Only Windows has a crash of native code noted here. Elsewhere the system's own
    // report has it, and a panic has its line all the same.
    #[cfg(windows)]
    // SAFETY: The filter only reads what Windows hands it.
    unsafe {
        SetUnhandledExceptionFilter(Some(crashed))
    };
    let kind = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let version = version();
    log::info!(
        "Farpane {version}, {kind}, starts, process {}",
        process::id()
    );
}

/// Farpane's version, and in what `installer` builds also the commit it was built from,
/// as builds between two releases have the same version.
pub fn version() -> String {
    let release = release();
    match option_env!("FARPANE_COMMIT").filter(|commit| !commit.is_empty()) {
        Some(commit) => format!("{release} ({commit})"),
        None => release,
    }
}

/// Farpane's version, and in a test build (`.github/workflows/release.yml`) its number.
pub fn release() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("FARPANE_TEST_BUILD").filter(|number| !number.is_empty()) {
        Some(number) => format!("{version}+test.{number}"),
        None => version.to_owned(),
    }
}

fn today() -> Day {
    Day::of(clock::local())
}

impl Log for Logbook {
    /// Of other libraries, only what went wrong.
    fn enabled(&self, about: &Metadata) -> bool {
        about.target().starts_with("farpane") || about.level() <= Level::Warn
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let text = farpane_session::address::hidden(&record.args().to_string());
            let today = self.today(today);
            let line = format!(
                "{} {:<5} {}: {text}\n",
                stamp(),
                record.level(),
                record.target(),
            );
            let _ = (&today.file).write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

/// The date and time here, for the name of a file.
pub fn now() -> String {
    let now = clock::local();
    format!(
        "{} {:02}.{:02}.{:02}",
        Day::of(now),
        now.hour,
        now.minute,
        now.second,
    )
}

/// The time here, and which thread this is.
fn stamp() -> String {
    let id = thread_id();
    let thread = thread::current();
    let name = thread.name().unwrap_or("-");
    format!("{} {name:<8}", When(clock::local(), id))
}

/// The number that the system has for this thread.
#[cfg(windows)]
fn thread_id() -> u32 {
    // SAFETY: It only returns a value.
    unsafe { GetCurrentThreadId() }
}

#[cfg(not(windows))]
fn thread_id() -> u32 {
    thread_local! {
        // The link names the process and then the thread.
        static ID: u32 = fs::read_link("/proc/thread-self")
            .ok()
            .and_then(|link| link.file_name()?.to_str()?.parse().ok())
            .unwrap_or(0);
    }
    ID.with(|id| *id)
}

/// The start of a line: the time here, and the number of a thread.
struct When(Time, u32);

impl std::fmt::Display for When {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let Self(now, id) = self;
        write!(
            f,
            "{} {:02}:{:02}:{:02}.{:03} {id:>5}",
            Day::of(*now),
            now.hour,
            now.minute,
            now.second,
            now.milliseconds,
        )
    }
}

/// Text in a fixed place, as a crash may have broken the heap.
#[cfg(windows)]
struct Text {
    bytes: [u8; 512],
    len: usize,
}

#[cfg(windows)]
impl std::fmt::Write for Text {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let room = &mut self.bytes[self.len..];
        let count = text.len().min(room.len());
        room[..count].copy_from_slice(&text.as_bytes()[..count]);
        self.len += count;
        Ok(())
    }
}

/// Notes a crash in Farpane or in a library, which is no panic. Windows then
/// goes on to report it as it would have.
#[cfg(windows)]
unsafe extern "system" fn crashed(about: *const EXCEPTION_POINTERS) -> i32 {
    let mut text = Text {
        bytes: [0; 512],
        len: 0,
    };
    // SAFETY: Windows hands over a record that lives for this call.
    let (record, id) = unsafe { (&*(*about).ExceptionRecord, GetCurrentThreadId()) };
    let _ = write!(
        text,
        "{} CRASH {:#010x} at {:p} in ",
        When(clock::local(), id),
        record.ExceptionCode.0,
        record.ExceptionAddress
    );
    let mut module = HMODULE::default();
    let mut path = [0; 260];
    // SAFETY: It only looks up the address, and `path` has the size it is told.
    let len = unsafe {
        let from = PCSTR(record.ExceptionAddress.cast_const().cast());
        let flags =
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        match GetModuleHandleExA(flags, from, &mut module) {
            Ok(()) => GetModuleFileNameA(Some(module), &mut path) as usize,
            Err(_) => 0,
        }
    };
    let path = path.get(..len).and_then(|path| str::from_utf8(path).ok());
    let _ = text.write_str(match path {
        Some(path) if !path.is_empty() => path.rsplit('\\').next().unwrap_or(path),
        _ => "no loaded library",
    });
    if record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION {
        let does = match record.ExceptionInformation[0] {
            0 => "reading",
            1 => "writing",
            _ => "running",
        };
        let _ = write!(text, ", {does} {:#x}", record.ExceptionInformation[1]);
    }
    let _ = writeln!(text);
    // It never waits for the file, as whoever begins a new day may be what crashed.
    let today = match LOGBOOK.get().map(|logbook| logbook.today.try_read()) {
        Some(Ok(today)) => Some(today),
        Some(Err(TryLockError::Poisoned(poisoned))) => Some(poisoned.into_inner()),
        Some(Err(TryLockError::WouldBlock)) | None => None,
    };
    if let Some(today) = today {
        let _ = (&today.file).write_all(&text.bytes[..text.len]);
    }
    EXCEPTION_CONTINUE_SEARCH
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::folders::Trial;

    const DAY: Day = Day(2026, 12, 30);

    fn name(day: Day) -> String {
        format!("farpane-{day}.log")
    }

    fn write(logbook: &Logbook, day: Day, text: &str) {
        let today = logbook.today(|| day);
        (&today.file).write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn each_day_has_a_file_and_a_start_goes_on_with_it() {
        let trial = Trial::new();
        // The folder is made too.
        let folder = trial.0.join("logs");
        let logbook = Logbook::open(&folder, DAY).unwrap();
        write(&logbook, DAY, "one\n");
        drop(logbook);
        let logbook = Logbook::open(&folder, DAY).unwrap();
        write(&logbook, DAY, "two\n");
        // Midnight comes while it runs, and the year ends too.
        write(&logbook, Day(2026, 12, 31), "three\n");
        write(&logbook, Day(2027, 1, 1), "four\n");
        write(&logbook, Day(2027, 1, 1), "five\n");
        let has = |day, text: &str| {
            assert_eq!(fs::read_to_string(folder.join(name(day))).unwrap(), text);
        };
        has(DAY, "one\ntwo\n");
        has(Day(2026, 12, 31), "three\n");
        has(Day(2027, 1, 1), "four\nfive\n");
        assert_eq!(Trial::names(&folder).len(), 3);
    }

    /// A thread was stopped just before midnight, and another one has begun the day since.
    #[test]
    fn a_late_thread_does_not_go_back_to_the_day_before() {
        let trial = Trial::new();
        let next = Day(2026, 12, 31);
        let logbook = Logbook::open(&trial.0, next).unwrap();
        let asked = Cell::new(0);
        let clock = || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 { DAY } else { next }
        };
        assert_eq!(logbook.today(clock).day, next);
        assert_eq!(Trial::names(&trial.0), [name(next)]);
    }

    #[test]
    fn there_are_seven_files_at_most_with_those_of_earlier_versions() {
        let trial = Trial::new();
        for old in FORMER {
            fs::write(trial.0.join(old), old).unwrap();
        }
        fs::write(trial.0.join("farpane-notes.log"), "the user's").unwrap();
        fs::write(trial.0.join("farpane-2026-12-01 - Copy.log"), "").unwrap();
        let logbook = Logbook::open(&trial.0, Day(2026, 12, 1)).unwrap();
        for day in 1..=5 {
            write(&logbook, Day(2026, 12, day), "x");
        }
        let days = |days: std::ops::RangeInclusive<u16>| {
            let paths = days.map(|day| trial.0.join(name(Day(2026, 12, day))));
            paths.collect::<Vec<_>>()
        };
        let former = FORMER.map(|old| trial.0.join(old)).to_vec();
        assert_eq!(files(&trial.0), [former.clone(), days(1..=5)].concat());
        write(&logbook, Day(2026, 12, 6), "x");
        assert_eq!(
            files(&trial.0),
            [former[1..].to_vec(), days(1..=6)].concat()
        );
        write(&logbook, Day(2026, 12, 9), "x");
        write(&logbook, Day(2026, 12, 10), "x");
        assert_eq!(files(&trial.0), [days(2..=6), days(9..=10)].concat());
        // Those that only look like ours are still there.
        assert_eq!(Trial::names(&trial.0).len(), MOST + 2);
    }

    /// The clock of this PC was wrong for a while.
    #[test]
    fn the_file_in_use_stays_even_if_all_others_seem_newer() {
        let trial = Trial::new();
        for year in 2090..2099 {
            fs::write(trial.0.join(name(Day(year, 1, 1))), "").unwrap();
        }
        let logbook = Logbook::open(&trial.0, DAY).unwrap();
        logbook.tidy();
        write(&logbook, DAY, "here");
        assert_eq!(files(&trial.0).len(), MOST);
        assert_eq!(fs::read_to_string(trial.0.join(name(DAY))).unwrap(), "here");
    }

    // Windows only: it holds a file so that nothing may delete it. On Unix that right
    // belongs to the folder, so one file cannot be kept alone.
    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_deleted_costs_the_next_one_its_place() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let trial = Trial::new();
        for day in 1..=9 {
            fs::write(trial.0.join(name(Day(2026, 12, day))), "").unwrap();
        }
        let oldest = trial.0.join(name(Day(2026, 12, 1)));
        let held = OpenOptions::new().read(true).share_mode(1).open(&oldest);
        let logbook = Logbook::open(&trial.0, DAY).unwrap();
        logbook.tidy();
        let left = files(&trial.0);
        assert_eq!((left.len(), &left[0]), (MOST, &oldest));
        drop(held);
    }

    /// Something else has the name of the next day's file.
    #[test]
    fn a_day_that_cannot_begin_goes_on_in_the_file_before() {
        let trial = Trial::new();
        let logbook = Logbook::open(&trial.0, DAY).unwrap();
        let next = Day(2026, 12, 31);
        fs::create_dir(trial.0.join(name(next))).unwrap();
        assert!(Logbook::open(&trial.0, next).is_err());
        write(&logbook, next, "late");
        assert_eq!(fs::read_to_string(trial.0.join(name(DAY))).unwrap(), "late");
        write(&logbook, Day(2027, 1, 1), "new year");
        let new = fs::read_to_string(trial.0.join(name(Day(2027, 1, 1))));
        assert_eq!(new.unwrap(), "new year");
    }
}
