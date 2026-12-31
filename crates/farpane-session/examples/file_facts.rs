//! Checks, on a real Mac, how it copies files over the Screen Sharing connection. It
//! prints sizes and times only: never a name of the Mac's own files.
//!
//! ```text
//! FARPANE_PASSWORD=… cargo run --release -p farpane-session --example file_facts -- \
//!     <address> <user> <standard|exact|smooth> [<step>…]
//! ```
//!
//! Steps, one after another in one session:
//! - `get <path on the Mac>` copies it into a new folder in the PC's temporary files;
//! - `put <path here> <folder on the Mac>` copies it there;
//! - `puts` does so with each thing in a folder here;
//! - `drag <x,y> <path here>` drags it over the picture from there, 40 pixels on, and
//!   lets it go; `away <x,y> <path here>` leaves the picture instead;
//! - `take <x,y> <x,y>` drags what is at the first spot to the second, and takes it here;
//! - `look <x,y> <x,y>` drags the same way, says whether files came along, and lets
//!   nothing go;
//! - `stop <ms>` stops the next copy that long after it began;
//! - `wait <ms>`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use anyhow::Context as _;
use farpane_session::input::Button;
use farpane_session::{Address, Event, Files, Input, Login, Mode, Session};

const PATIENCE: Duration = Duration::from_secs(120);

/// Prints what the session logs. None of it names a file.
struct Log;

impl log::Log for Log {
    fn enabled(&self, about: &log::Metadata) -> bool {
        about.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            println!("  {} {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

fn main() -> anyhow::Result<()> {
    log::set_logger(&Log).map_err(|error| anyhow::anyhow!("{error}"))?;
    log::set_max_level(log::LevelFilter::Info);
    let mut args = env::args().skip(1);
    let mut next = move || args.next();
    let mut arg = |what: &str| next().with_context(|| format!("give {what}"));
    let address: Address = arg("an address")?.parse()?;
    let username = arg("a user name")?;
    let mode = match &*arg("a mode")? {
        "standard" => Mode::Standard,
        "exact" => Mode::FullQuality,
        "smooth" => Mode::HighPerformance(None),
        other => anyhow::bail!("no mode {other}"),
    };
    let (tell, events) = mpsc::channel();
    let login = Login {
        username,
        password: env::var("FARPANE_PASSWORD")
            .context("FARPANE_PASSWORD")?
            .into(),
        viewer: "Farpane".into(),
    };
    let session = Session::start(address, login, mode.into(), move |event| {
        let _ = tell.send((Instant::now(), event));
    });
    let until = Instant::now() + PATIENCE;
    loop {
        match events
            .recv_timeout(until.saturating_duration_since(Instant::now()))?
            .1
        {
            Event::Opened { size, control, .. } => {
                println!("opened at {size:?}, control {control}");
                break;
            }
            Event::Ended { why, .. } => anyhow::bail!("the session ended: {why}"),
            _ => {}
        }
    }
    thread::sleep(Duration::from_millis(1500));
    let folder = env::temp_dir().join(format!("farpane-facts-{}", std::process::id()));
    let mut stop = None;
    while let Ok(step) = arg("a step") {
        match &*step {
            "wait" => thread::sleep(Duration::from_millis(arg("a time")?.parse()?)),
            "stop" => stop = Some(Duration::from_millis(arg("a time")?.parse()?)),
            "get" => {
                let before = bytes(&folder);
                session.get_files(vec![arg("a path")?], folder.clone());
                let size = || bytes(&folder) - before;
                report("get", &session, &events, stop.take(), &size)?;
            }
            "puts" => {
                let here = PathBuf::from(arg("a folder here")?);
                let inside = fs::read_dir(&here)?;
                let paths = inside.map(|entry| Ok(entry?.path()));
                let paths = paths.collect::<anyhow::Result<_>>()?;
                session.put_files(paths, arg("a folder")?);
                report("puts", &session, &events, stop.take(), &|| bytes(&here))?;
            }
            "put" => {
                let path = PathBuf::from(arg("a path")?);
                session.put_files(vec![path.clone()], arg("a folder")?);
                report("put", &session, &events, stop.take(), &|| bytes(&path))?;
            }
            "drag" | "away" => {
                let (x, y) = spot(&arg("a spot")?)?;
                let path = PathBuf::from(arg("a path")?);
                let name = path.file_name().context("a name")?.to_string_lossy();
                session.drag_files(vec![name.into_owned()], (x, y));
                for by in 1..=40 {
                    thread::sleep(Duration::from_millis(25));
                    session.input(Input::Move(x + by, y));
                }
                thread::sleep(Duration::from_millis(500));
                if step == "away" {
                    session.drag_files_away();
                } else {
                    session.drop_files(vec![path.clone()], (x + 40, y));
                    report("drag", &session, &events, stop.take(), &|| bytes(&path))?;
                }
            }
            "look" => {
                let (from, to) = (spot(&arg("a spot")?)?, spot(&arg("a spot")?)?);
                while events.try_recv().is_ok() {}
                drag(&session, from, to);
                let found = events.try_iter().find_map(|(_, event)| match event {
                    Event::Files(Files::Dragged(items)) => Some(items),
                    _ => None,
                });
                println!("look: from {from:?}: {found:?} dragged on the Mac");
                let none = Default::default();
                session.input(Input::KeyDown("escape".into(), none));
                session.input(Input::KeyUp("escape".into()));
                thread::sleep(Duration::from_millis(300));
                session.input(Input::ReleaseAll);
                thread::sleep(Duration::from_millis(500));
            }
            "take" => {
                let (from, to) = (spot(&arg("a spot")?)?, spot(&arg("a spot")?)?);
                let before = bytes(&folder);
                take(&session, from, to, &folder);
                let size = || bytes(&folder) - before;
                report("take", &session, &events, stop.take(), &size)?;
            }
            other => anyhow::bail!("no step {other}"),
        }
    }
    session.close();
    let mut all = Vec::new();
    list(&folder, &mut all);
    for (path, len) in &all {
        let name = path.strip_prefix(&folder)?.components().count();
        println!("here: {len} bytes, {name} deep, sum {:016x}", sum(path));
    }
    println!("in {}", folder.display());
    Ok(())
}

fn spot(text: &str) -> anyhow::Result<(u16, u16)> {
    let (x, y) = text.split_once(',').context("a spot is x,y")?;
    Ok((x.parse()?, y.parse()?))
}

/// Drag what is there on the Mac, and let it go here.
fn take(session: &Session, from: (u16, u16), to: (u16, u16), folder: &Path) {
    drag(session, from, to);
    session.take_files(folder.to_owned(), to);
}

/// Drag what is there on the Mac, and hold it.
fn drag(session: &Session, from: (u16, u16), to: (u16, u16)) {
    let button = Button::Left;
    session.input(Input::Move(from.0, from.1));
    thread::sleep(Duration::from_millis(300));
    let press = Input::Press {
        button,
        click: 1,
        at: from,
    };
    session.input(press);
    for step in 1..=60 {
        let on = |from: u16, to: u16| {
            (i32::from(from) + (i32::from(to) - i32::from(from)) * step / 60) as u16
        };
        thread::sleep(Duration::from_millis(25));
        session.input(Input::Move(on(from.0, to.0), on(from.1, to.1)));
    }
    thread::sleep(Duration::from_millis(1000));
}

/// Prints how the copy goes until it is over. The `size` of all that was copied is taken
/// from the disk then, as what the session says on the way is late, and can count files.
fn report(
    what: &str,
    session: &Session,
    events: &Receiver<(Instant, Event)>,
    stop: Option<Duration>,
    size: &dyn Fn() -> u64,
) -> anyhow::Result<()> {
    let asked = Instant::now();
    let (mut began, mut moved) = (asked, (0, 0));
    let (mut job, mut is_stopped) = (0, false);
    loop {
        let wait = stop
            .filter(|_| !is_stopped)
            .map_or(PATIENCE, |stop| stop.saturating_sub(began.elapsed()));
        let (at, event) = match events.recv_timeout(wait) {
            Ok(event) => event,
            Err(_) if !is_stopped && stop.is_some() => {
                is_stopped = true;
                println!("{what}: stopped at {moved:?}");
                session.stop_copy(job);
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        match event {
            Event::Files(Files::Dragged(items)) => println!("{what}: {items} dragged on the Mac"),
            Event::Files(Files::Review { .. }) => anyhow::bail!("the drag needs confirmation"),
            Event::Files(Files::Began {
                job: new, items, ..
            }) => {
                (job, began) = (new, at);
                println!("{what}: {items} began after {:?}", at - asked);
            }
            Event::Files(Files::Moved { done, total, .. }) => moved = (done, total),
            Event::Files(Files::Ended { why, place, .. }) => {
                let took = at - began;
                println!(
                    "{what}: over after {took:?}, here {}, {why:?}",
                    place.is_some()
                );
                // Of a part, this PC does not know how much the Mac has.
                if why.is_none() {
                    let size = size();
                    let speed = size as f64 / took.as_secs_f64() / 1e6;
                    println!("{what}: {size} bytes, {speed:.1} MB/s");
                }
                return Ok(());
            }
            Event::Files(Files::Refused(why)) => {
                println!("{what}: refused: {why}");
                return Ok(());
            }
            Event::Ended { why, .. } => anyhow::bail!("the session ended: {why}"),
            _ => {}
        }
    }
}

fn list(folder: &Path, all: &mut Vec<(PathBuf, u64)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.metadata() {
            Ok(about) if about.is_dir() => list(&entry.path(), all),
            Ok(about) => all.push((entry.path(), about.len())),
            Err(_) => {}
        }
    }
}

/// How much is in this file, or in all files of this folder.
fn bytes(path: &Path) -> u64 {
    match fs::metadata(path) {
        Ok(about) if about.is_file() => about.len(),
        _ => {
            let mut all = Vec::new();
            list(path, &mut all);
            all.iter().map(|(_, len)| len).sum()
        }
    }
}

/// FNV-1a, to compare with what was sent.
fn sum(path: &Path) -> u64 {
    let bytes = fs::read(path).unwrap_or_default();
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |sum, &byte| {
        (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    })
}
