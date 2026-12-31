//! Saves files of the Mac on this PC. They come into a folder of their own first, so
//! that nothing unfinished stands where the user looks for them. Once a job is to stop,
//! nothing more goes from there to the user.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use farpane_protocol::files::{self, Item, Kind, Said};
use farpane_protocol::frame::ZlibStream;

use super::{AT_ONCE, Act, Gone, Heard, Out, Outcome, Progress};

/// How long the Mac may send nothing of a file. One in iCloud has to come to the Mac
/// first.
const SILENT: Duration = Duration::from_secs(120);
/// The folder for what is not complete yet.
const UNFINISHED: &str = "Farpane is copying";
/// Windows takes no longer names, in UTF-16.
const LONGEST: usize = 255;
/// How long to go on if something else, like a virus scanner, holds a file open.
const HELD: Duration = Duration::from_secs(3);
const TOO_MUCH: &str = "The Mac sent more than it said.";

pub fn run(paths: Vec<(u32, String)>, folder: &Path, out: &Out, heard: &Receiver<Heard>) {
    let outcome = match Unfinished::new(folder) {
        Ok(mut unfinished) => {
            let mut result = save(folder, &unfinished, paths, out, heard, SILENT).ok();
            // The writers have closed. A cancellation is only clean if removal worked.
            if let Err(error) = unfinished.remove() {
                log::warn!("an unfinished copy stays on the disk: {}", error.kind());
                let name = unfinished
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let warning = format!(
                    "Could not remove “{name}”. Check that folder in Downloads for unfinished files."
                );
                let outcome = result.get_or_insert_default();
                outcome.why = Some(match outcome.why.take() {
                    Some(why) => format!("{why} {warning}"),
                    None => warning,
                });
            }
            result
        }
        Err(error) => Some(Outcome::failed(not_written(&error))),
    };
    let _ = out.tell(Act::Ended(out.job, outcome));
}

/// Goes away with all that is still in it.
struct Unfinished {
    path: PathBuf,
    attempted: bool,
}

impl Unfinished {
    fn new(folder: &Path) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let ((), path) = make(folder, UNFINISHED, |path| fs::create_dir(path))?;
        Ok(Self {
            path,
            attempted: false,
        })
    }

    fn remove(&mut self) -> io::Result<()> {
        // Never try this name again once it might belong to another job.
        self.attempted = true;
        match patiently(|| true, || fs::remove_dir_all(&self.path)) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if !self.attempted
            && let Err(error) = self.remove()
        {
            log::warn!("an unfinished copy stays on the disk: {}", error.kind());
        }
    }
}

fn save(
    folder: &Path,
    unfinished: &Unfinished,
    paths: Vec<(u32, String)>,
    out: &Out,
    heard: &Receiver<Heard>,
    silent: Duration,
) -> Result<Outcome, Gone> {
    let mut outcome = Outcome::default();
    // The Mac says how much each is only once it is asked for it. So of many, the ones
    // that are done count, and not their bytes.
    let counts = paths.len() > AT_ONCE;
    let mut progress = Progress::new(if counts { paths.len() as u64 } else { 0 });
    let (mut asked, mut copies) = (Vec::new(), Vec::<Copy>::new());
    let mut paths = paths.into_iter();
    loop {
        while asked.len() + copies.len() < AT_ONCE
            && let Some((copy, path)) = paths.next()
        {
            let Some(ask) = files::download(copy, &path) else {
                outcome.why = Some("The path of a file is too long.".into());
                continue;
            };
            out.tell(Act::Wants(out.job, copy))?;
            asked.push((copy, ask));
        }
        if asked.is_empty() && copies.is_empty() {
            return Ok(outcome);
        }
        // Only what is waited for here counts, and not what this PC's disk takes.
        let quietest = copies.iter().map(|copy| copy.silent).max();
        let wait = silent.saturating_sub(quietest.unwrap_or_default());
        let began = Instant::now();
        let heard = match quietest {
            Some(_) => heard.recv_timeout(wait),
            None => heard.recv().map_err(RecvTimeoutError::from),
        };
        // Much can be waiting here that came before the job was stopped.
        out.goes_on()?;
        let waited = began.elapsed();
        copies.iter_mut().for_each(|copy| copy.silent += waited);
        if !matches!(heard, Ok(Heard::Said(..))) {
            give_up(&mut copies, silent, &mut outcome, out)?;
        }
        let (id, said, _space) = match heard {
            Ok(Heard::Said(id, said, space)) => (id, said, space),
            Ok(Heard::Go(id)) => {
                if let Some(at) = asked.iter().position(|(copy, _)| *copy == id) {
                    out.part(asked.remove(at).1)?;
                    copies.push(Copy::new(id, unfinished.path.join(id.to_string())));
                }
                continue;
            }
            Ok(Heard::Folder(_)) | Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(Gone),
        };
        if let Some(copy) = copies.iter_mut().find(|copy| copy.id == id) {
            copy.silent = Duration::ZERO;
        }
        give_up(&mut copies, silent, &mut outcome, out)?;
        let Some(at) = copies.iter().position(|copy| copy.id == id) else {
            continue;
        };
        let copy = &mut copies[at];
        let step = match said {
            Said::Total(bytes) => {
                if !counts {
                    progress.total = progress.total.saturating_add(bytes);
                }
                Ok(0)
            }
            Said::Item(item) => copy.begin(&item).map(|()| 0),
            Said::Data(bytes) => copy.write(&bytes),
            Said::Packed(bytes, len) => copy.write_packed(&bytes, len),
            Said::End(status) => {
                let copy = copies.remove(at);
                match copy.finish(status, folder, out)? {
                    Ok((place, whole)) => {
                        outcome.place.get_or_insert(place);
                        if !whole {
                            let why = "Links were left out.";
                            outcome.why.get_or_insert(why.into());
                        }
                    }
                    Err(why) => {
                        outcome.why.get_or_insert(why);
                    }
                }
                if counts {
                    progress.add(1, out)?;
                }
                continue;
            }
            Said::Unreadable => Err("A file from the Mac could not be read.".into()),
            Said::Progress | Said::Completed(_) => Ok(0),
        };
        match step {
            Ok(bytes) if !counts => progress.add(bytes, out)?,
            Ok(_) => {}
            Err(why) => {
                outcome.why.get_or_insert(why);
                copies.remove(at);
                out.tell(Act::Quits(out.job, id))?;
            }
        }
    }
}

/// Wait no longer for the copies that the Mac has said nothing about for this long. The
/// others go on.
fn give_up(
    copies: &mut Vec<Copy>,
    silent: Duration,
    outcome: &mut Outcome,
    out: &Out,
) -> Result<(), Gone> {
    while let Some(at) = copies.iter().position(|copy| copy.silent >= silent) {
        let why = "The Mac stopped sending. Drag the files here again.";
        outcome.why.get_or_insert(why.into());
        out.tell(Act::Quits(out.job, copies.remove(at).id))?;
    }
    Ok(())
}

/// One of the files or folders that were dragged.
struct Copy {
    id: u32,
    /// Where it goes until all of it is there. The others go into the last of them that
    /// was made for their level.
    folders: Vec<PathBuf>,
    tops: Vec<PathBuf>,
    file: Option<Open>,
    packed: ZlibStream,
    /// Something in it was left out.
    links: bool,
    /// How long this PC has waited since the Mac last said something about it.
    silent: Duration,
}

/// The file whose bytes come now.
struct Open {
    file: File,
    left: u64,
    /// What follows them has no place on this PC.
    resource_left: u64,
    modified: Option<SystemTime>,
}

impl Copy {
    fn new(id: u32, folder: PathBuf) -> Self {
        Self {
            id,
            folders: vec![folder],
            tops: Vec::new(),
            file: None,
            packed: ZlibStream::default(),
            links: false,
            silent: Duration::ZERO,
        }
    }

    /// The next file or folder.
    fn begin(&mut self, item: &Item) -> Result<(), String> {
        self.close()?;
        let level = usize::from(item.level);
        if level >= self.folders.len() {
            return Err("The Mac sent the files in a wrong order.".into());
        }
        self.folders.truncate(level + 1);
        let parent = &self.folders[level];
        let name = safe_name(&item.name);
        let made = match item.kind {
            Kind::Link => {
                self.links = true;
                return Ok(());
            }
            Kind::Folder => {
                if level == 0 {
                    fs::create_dir_all(parent).map_err(|error| not_written(&error))?;
                }
                make(parent, &name, |path| fs::create_dir(path)).map(|((), path)| {
                    self.folders.push(path.clone());
                    path
                })
            }
            Kind::File => {
                if level == 0 {
                    fs::create_dir_all(parent).map_err(|error| not_written(&error))?;
                }
                let new = |path: &Path| OpenOptions::new().write(true).create_new(true).open(path);
                make(parent, &name, new).map(|(file, path)| {
                    self.file = Some(Open {
                        file,
                        left: item.len,
                        resource_left: item.resource_len,
                        modified: item.modified,
                    });
                    path
                })
            }
        };
        let made = made.map_err(|error| not_written(&error))?;
        if level == 0 {
            self.tops.push(made);
        }
        Ok(())
    }

    /// The bytes that were expected are counted.
    fn write(&mut self, bytes: &[u8]) -> Result<u64, String> {
        let Some(open) = &mut self.file else {
            return match bytes {
                [] => Ok(0),
                _ => Err(TOO_MUCH.into()),
            };
        };
        let now = open.left.min(bytes.len() as u64);
        let (data, resource) = bytes.split_at(now as usize);
        let Some(resource_left) = open.resource_left.checked_sub(resource.len() as u64) else {
            return Err(TOO_MUCH.into());
        };
        open.file
            .write_all(data)
            .map_err(|error| not_written(&error))?;
        open.left -= now;
        open.resource_left = resource_left;
        Ok(bytes.len() as u64)
    }

    fn write_packed(&mut self, bytes: &[u8], len: usize) -> Result<u64, String> {
        let mut packed = std::mem::take(&mut self.packed);
        let written = match packed.inflate(bytes, len) {
            Ok(bytes) => self.write(bytes),
            Err(_) => Err("A file from the Mac could not be unpacked.".into()),
        };
        self.packed = packed;
        written
    }

    /// The file is complete, or else this is an error.
    fn close(&mut self) -> Result<(), String> {
        let Some(open) = self.file.take() else {
            return Ok(());
        };
        if open.left > 0 || open.resource_left > 0 {
            return Err("A file from the Mac did not come whole.".into());
        }
        if let Some(modified) = open.modified {
            let _ = open.file.set_modified(modified);
        }
        Ok(())
    }

    /// Move it to where the user looks for it, unless the job is to stop. Returns the
    /// place, and whether nothing was left out.
    #[allow(clippy::type_complexity)]
    fn finish(
        mut self,
        status: i32,
        folder: &Path,
        out: &Out,
    ) -> Result<Result<(PathBuf, bool), String>, Gone> {
        if status != 0 {
            return Ok(Err(match status {
                -54 | -61 | -5000 => "The Mac does not allow reading it.".into(),
                -43 | -120 => "It is not on the Mac any more.".into(),
                status => format!("The Mac could not send it (error {status})."),
            }));
        }
        if let Err(why) = self.close() {
            return Ok(Err(why));
        }
        let mut first = None;
        for top in &self.tops {
            match move_to(top, folder, out)? {
                Ok(place) => first.get_or_insert(place),
                Err(error) => return Ok(Err(not_written(&error))),
            };
        }
        Ok(first
            .map(|place| (place, !self.links))
            .ok_or_else(|| match self.links {
                true => "Links cannot be copied.".into(),
                false => "The Mac sent nothing.".into(),
            }))
    }
}

/// Move this into the folder without writing over anything there.
fn move_to(from: &Path, folder: &Path, out: &Out) -> Result<io::Result<PathBuf>, Gone> {
    let name = from.file_name().unwrap_or_default().to_string_lossy();
    let goes_on = || out.goes_on().is_ok();
    let moved = if from.is_dir() {
        make(folder, &name, |to| match to.try_exists()? {
            true => Err(ErrorKind::AlreadyExists.into()),
            false => patiently(goes_on, || fs::rename(from, to)),
        })
        .map(|((), place)| place)
    } else {
        // The name is taken first, as a file that moves there would write over another.
        make(folder, &name, |to| File::create_new(to).map(drop)).and_then(|((), place)| {
            let moved = patiently(goes_on, || fs::rename(from, &place));
            moved.map(|()| place.clone()).inspect_err(|_| {
                let _ = fs::remove_file(&place);
            })
        })
    };
    match moved {
        // It is there, even if the job is to stop now.
        Ok(place) => Ok(Ok(place)),
        Err(error) => out.goes_on().map(|()| Err(error)),
    }
}

/// Whether another program can be the reason. Rust has no kind for a file that is open
/// there, only for a folder with one.
fn is_held(error: &io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let shared = cfg!(windows) && error.raw_os_error() == Some(ERROR_SHARING_VIOLATION);
    shared || error.kind() == ErrorKind::PermissionDenied
}

/// Try again while something else holds a file open, and only as long as it `goes_on`.
fn patiently<T>(
    goes_on: impl Fn() -> bool,
    mut work: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let began = Instant::now();
    loop {
        if !goes_on() {
            return Err(ErrorKind::Interrupted.into());
        }
        match work() {
            Err(error) if is_held(&error) && began.elapsed() < HELD => {
                thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// Make something with this name, or with a number after it if the name is taken.
fn make<T>(
    folder: &Path,
    name: &str,
    mut new: impl FnMut(&Path) -> io::Result<T>,
) -> io::Result<(T, PathBuf)> {
    let (stem, end) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    for number in 1..10_000 {
        let path = folder.join(match number {
            1 => name.to_owned(),
            number => {
                let number = format!(" ({number}){end}");
                let room = LONGEST.saturating_sub(number.encode_utf16().count());
                format!("{}{number}", cut(stem, room))
            }
        });
        match new(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|made| (made, path)),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// A name that Windows takes, and that stays in its folder.
fn safe_name(name: &str) -> String {
    let mut safe: String = name
        .chars()
        .map(|letter| match letter {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            letter if letter.is_control() => '_',
            letter => letter,
        })
        .collect();
    if safe.encode_utf16().count() > LONGEST {
        let end = safe.rfind('.').map_or("", |dot| &safe[dot..]).to_owned();
        let end = if end.len() > 20 { String::new() } else { end };
        safe = format!("{}{end}", cut(&safe, LONGEST - end.encode_utf16().count()));
    }
    // Windows drops these, and `..` would lead elsewhere.
    let kept = safe.trim_end_matches(['.', ' ']);
    let mut safe = match kept {
        "" => "_".to_owned(),
        kept => kept.to_owned(),
    };
    if is_device(&safe) {
        safe.insert(0, '_');
    }
    safe
}

/// Windows takes these names for its devices, whatever follows a dot.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_uppercase();
    if matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    let number = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    number.is_some_and(|number| {
        let mut letters = number.chars();
        matches!(letters.next(), Some('0'..='9' | '¹' | '²' | '³')) && letters.next().is_none()
    })
}

/// The first part, of at most so many UTF-16 units.
fn cut(text: &str, units: usize) -> &str {
    let mut used = 0;
    let end = text.char_indices().find(|(_, letter)| {
        used += letter.len_utf16();
        used > units
    });
    end.map_or(text, |(at, _)| &text[..at])
}

/// The last part of a path of the Mac.
pub fn name_of(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

fn not_written(error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::StorageFull => "This PC's disk is full.".into(),
        ErrorKind::PermissionDenied => "This PC does not allow saving there.".into(),
        kind => format!("This PC could not save it ({kind})."),
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Sender};

    use super::super::{MOST_UNSENT, Note, Room};
    use super::*;
    use crate::connect::Pace;

    /// A job without a session.
    struct Rig {
        folder: PathBuf,
        out: Out,
        tell: Sender<Heard>,
        room: Arc<Room>,
    }

    impl Rig {
        fn new() -> (Self, Receiver<Heard>, Receiver<Note>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let name = format!("farpane-job-{}", std::process::id());
            // Never one that is there already.
            let made = make(&std::env::temp_dir(), &name, |path| fs::create_dir(path));
            let folder = made.unwrap().1;
            let (sender, notes) = mpsc::channel();
            let (tell, heard) = mpsc::channel();
            let room = Room::new(MOST_UNSENT);
            let rig = Self {
                folder,
                out: Out {
                    job: 1,
                    notes: sender,
                    room: Arc::clone(&room),
                    pace: Pace::new(stream),
                    gone: Arc::new(AtomicBool::new(false)),
                },
                tell,
                room,
            };
            (rig, heard, notes)
        }

        fn say(&self, copy: u32, said: Said) {
            let said = Heard::Said(copy, said, self.room.take(0));
            self.tell.send(said).unwrap();
        }

        fn begins(&self, copy: u32, name: &str, len: u64) {
            self.tell.send(Heard::Go(copy)).unwrap();
            self.say(
                copy,
                Said::Item(Item {
                    kind: Kind::File,
                    name: name.into(),
                    level: 0,
                    len,
                    resource_len: 0,
                    modified: None,
                }),
            );
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    /// How the job says that it went.
    fn ended(notes: &Receiver<Note>) -> Option<Outcome> {
        let end = notes.try_iter().find_map(|note| match note {
            Note::Files(Act::Ended(1, outcome)) => Some(outcome),
            _ => None,
        });
        end.expect("the end of the job")
    }

    #[test]
    fn a_job_that_is_to_stop_takes_nothing_more_from_what_came() {
        let (rig, heard, notes) = Rig::new();
        rig.begins(7, "a", 1);
        rig.say(7, Said::Data(vec![1]));
        rig.say(7, Said::End(0));
        rig.out.gone.store(true, Ordering::Relaxed);
        run(vec![(7, "/a".into())], &rig.folder, &rig.out, &heard);
        assert!(ended(&notes).is_none());
        assert_eq!(rig.names(), Vec::<String>::new());
    }

    /// It is stopped between the last byte and the moment that the file gets its place.
    #[cfg(windows)]
    #[test]
    fn a_file_that_waits_for_its_place_does_not_get_it_after_a_stop() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let (rig, heard, notes) = Rig::new();
        rig.begins(7, "a", 1);
        rig.say(7, Said::Data(vec![1]));
        let unfinished = rig.folder.join(UNFINISHED).join("7").join("a");
        let gone = Arc::clone(&rig.out.gone);
        let here = &rig;
        thread::scope(|threads| {
            threads.spawn(move || run(vec![(7, "/a".into())], &here.folder, &here.out, &heard));
            let until = Instant::now() + Duration::from_secs(5);
            while fs::read(&unfinished).map_or(0, |bytes| bytes.len()) == 0 {
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            }
            // As a virus scanner does, so that it cannot be moved.
            let reads = OpenOptions::new()
                .read(true)
                .share_mode(3)
                .open(&unfinished);
            rig.say(7, Said::End(0));
            while !rig.folder.join("a").exists() {
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            }
            gone.store(true, Ordering::Relaxed);
            thread::sleep(Duration::from_millis(100));
            drop(reads.unwrap());
        });
        assert!(ended(&notes).is_none());
        assert_eq!(rig.names(), Vec::<String>::new());
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_is_held_for_a_moment_gets_its_place_after_that() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let (rig, ..) = Rig::new();
        let from = rig.folder.join("a");
        let to = rig.folder.join("to");
        fs::write(&from, b"1").unwrap();
        fs::create_dir(&to).unwrap();
        let held = OpenOptions::new().read(true).share_mode(3).open(&from);
        let held = held.unwrap();
        let moved = thread::scope(|threads| {
            threads.spawn(move || {
                thread::sleep(Duration::from_millis(200));
                drop(held);
            });
            move_to(&from, &to, &rig.out)
        });
        assert_eq!(moved.unwrap().unwrap(), to.join("a"));
    }

    /// Takes away the right to change what is in a folder, until dropped. So nothing
    /// can be moved out of it, which is what a folder that does not allow it does.
    #[cfg(unix)]
    struct Locked(PathBuf);

    #[cfg(unix)]
    impl Locked {
        fn new(folder: &Path) -> Self {
            use std::os::unix::fs::PermissionsExt as _;

            fs::set_permissions(folder, fs::Permissions::from_mode(0o500)).unwrap();
            Self(folder.to_owned())
        }
    }

    /// Whether taking that right away stops this user. It does not stop root, and
    /// then the tests that need it can show nothing.
    #[cfg(unix)]
    fn permissions_hold(rig: &Rig) -> bool {
        let folder = rig.folder.join("probe");
        fs::create_dir(&folder).unwrap();
        let locked = Locked::new(&folder);
        let held = File::create(folder.join("try")).is_err();
        drop(locked);
        fs::remove_dir_all(&folder).unwrap();
        if !held {
            eprintln!("NOT CHECKED: permissions do not stop this user. Run the tests as another.");
        }
        held
    }

    #[cfg(unix)]
    impl Drop for Locked {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt as _;

            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        }
    }

    /// As the test for Windows above, with a folder that the file cannot leave.
    #[cfg(unix)]
    #[test]
    fn a_file_that_may_not_leave_its_folder_yet_gets_no_place_after_a_stop() {
        let (rig, heard, notes) = Rig::new();
        if !permissions_hold(&rig) {
            return;
        }
        rig.begins(7, "a", 1);
        rig.say(7, Said::Data(vec![1]));
        let folder = rig.folder.join(UNFINISHED).join("7");
        let unfinished = folder.join("a");
        let gone = Arc::clone(&rig.out.gone);
        let here = &rig;
        thread::scope(|threads| {
            threads.spawn(move || run(vec![(7, "/a".into())], &here.folder, &here.out, &heard));
            let until = Instant::now() + Duration::from_secs(5);
            while fs::read(&unfinished).map_or(0, |bytes| bytes.len()) == 0 {
                assert!(Instant::now() < until, "the file's bytes did not arrive");
                thread::sleep(Duration::from_millis(5));
            }
            let locked = Locked::new(&folder);
            rig.say(7, Said::End(0));
            while !rig.folder.join("a").exists() {
                assert!(Instant::now() < until, "no place was taken for the file");
                thread::sleep(Duration::from_millis(5));
            }
            gone.store(true, Ordering::Relaxed);
            thread::sleep(Duration::from_millis(100));
            drop(locked);
        });
        assert!(ended(&notes).is_none());
        assert_eq!(rig.names(), Vec::<String>::new());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_may_not_leave_its_folder_for_a_moment_gets_its_place_after_that() {
        let (rig, ..) = Rig::new();
        if !permissions_hold(&rig) {
            return;
        }
        let source = rig.folder.join("source");
        let from = source.join("a");
        let to = rig.folder.join("to");
        fs::create_dir(&source).unwrap();
        fs::write(&from, b"1").unwrap();
        fs::create_dir(&to).unwrap();
        let locked = Locked::new(&source);
        let moved = thread::scope(|threads| {
            threads.spawn(move || {
                thread::sleep(Duration::from_millis(200));
                drop(locked);
            });
            move_to(&from, &to, &rig.out)
        });
        assert_eq!(moved.unwrap().unwrap(), to.join("a"));
        assert_eq!(fs::read(to.join("a")).unwrap(), b"1");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_does_not_allow_saving_is_left_as_it_was() {
        let (rig, ..) = Rig::new();
        if !permissions_hold(&rig) {
            return;
        }
        let from = rig.folder.join("a");
        let to = rig.folder.join("to");
        fs::write(&from, b"1").unwrap();
        fs::create_dir(&to).unwrap();
        let locked = Locked::new(&to);
        let error = move_to(&from, &to, &rig.out).unwrap().unwrap_err();
        assert_eq!(not_written(&error), "This PC does not allow saving there.");
        drop(locked);
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
        assert_eq!(fs::read(&from).unwrap(), b"1");
    }

    /// Unix lets a file be moved while another program has it open. It must still
    /// not take the place of one that is there, open or not.
    #[cfg(unix)]
    #[test]
    fn files_that_another_program_has_open_are_neither_waited_for_nor_written_over() {
        let (rig, ..) = Rig::new();
        let from = rig.folder.join("a");
        let to = rig.folder.join("to");
        fs::write(&from, b"new").unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(to.join("a"), b"old").unwrap();
        let _reads = (
            File::open(&from).unwrap(),
            File::open(to.join("a")).unwrap(),
        );
        let moved = move_to(&from, &to, &rig.out);
        assert_eq!(moved.unwrap().unwrap(), to.join("a (2)"));
        assert_eq!(fs::read(to.join("a")).unwrap(), b"old");
        assert_eq!(fs::read(to.join("a (2)")).unwrap(), b"new");
    }

    #[test]
    fn a_copy_that_the_mac_forgets_ends_and_the_others_go_on() {
        let (rig, heard, notes) = Rig::new();
        rig.begins(7, "forgotten", 9);
        rig.begins(8, "whole", 30);
        let paths = vec![(7, "/forgotten".into()), (8, "/whole".into())];
        let silent = Duration::from_millis(400);
        let outcome = thread::scope(|threads| {
            threads.spawn(|| {
                for _ in 0..30 {
                    thread::sleep(Duration::from_millis(30));
                    rig.say(8, Said::Data(vec![1]));
                }
                rig.say(8, Said::End(0));
            });
            let unfinished = Unfinished::new(&rig.folder).unwrap();
            save(&rig.folder, &unfinished, paths, &rig.out, &heard, silent)
        });
        let outcome = outcome.unwrap();
        let why = "The Mac stopped sending. Drag the files here again.";
        assert_eq!(outcome.why.as_deref(), Some(why));
        assert_eq!(outcome.place, Some(rig.folder.join("whole")));
        assert_eq!(rig.names(), ["whole"]);
        let quits = |note: &Note| matches!(note, Note::Files(Act::Quits(1, 7)));
        assert_eq!(notes.try_iter().filter(|note| quits(note)).count(), 1);
    }

    #[test]
    fn a_word_about_another_copy_at_the_deadline_does_no_harm() {
        let (rig, heard, _notes) = Rig::new();
        rig.begins(7, "a", 1);
        let silent = Duration::from_millis(50);
        let paths = vec![(7, "/a".into()), (8, "/b".into())];
        let outcome = thread::scope(|threads| {
            threads.spawn(|| {
                for _ in 0..200 {
                    thread::sleep(Duration::from_millis(1));
                    // One that is not asked for changes nothing.
                    let _ = rig.tell.send(Heard::Go(9));
                }
                let _ = rig.tell.send(Heard::Go(8));
                rig.say(8, Said::Unreadable);
            });
            let unfinished = Unfinished::new(&rig.folder).unwrap();
            save(&rig.folder, &unfinished, paths, &rig.out, &heard, silent)
        });
        let why = "The Mac stopped sending. Drag the files here again.";
        assert_eq!(outcome.unwrap().why.as_deref(), Some(why));
        assert_eq!(rig.names(), Vec::<String>::new());
    }

    #[test]
    fn what_this_disk_takes_is_not_the_silence_of_the_mac() {
        let (rig, heard, _notes) = Rig::new();
        rig.begins(7, "a", 1);
        rig.say(7, Said::Data(vec![1]));
        rig.say(7, Said::End(0));
        thread::sleep(Duration::from_millis(50));
        let unfinished = Unfinished::new(&rig.folder).unwrap();
        let paths = vec![(7, "/a".into())];
        let silent = Duration::from_millis(20);
        let outcome = save(&rig.folder, &unfinished, paths, &rig.out, &heard, silent);
        assert_eq!(outcome.unwrap().why, None);
    }
}
