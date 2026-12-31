//! Sends files of this PC to the Mac.

use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use farpane_protocol::files::{self, Item, Kind, MOST_DATA, Said};

use super::{AT_ONCE, Act, Gone, Heard, Out, Outcome, Progress};

/// How long the Mac may take to say into which folder the files were let go.
const LET_GO: Duration = Duration::from_secs(20);
/// How long it may say nothing once all was sent, until it has saved it.
const SAVED: Duration = Duration::from_secs(60);

pub fn run(paths: Vec<(u32, PathBuf)>, folder: Option<String>, out: &Out, heard: &Receiver<Heard>) {
    let mut sending = Sending {
        out,
        heard,
        folder,
        may: None,
        open: Vec::new(),
        progress: Progress::new(0),
        unread: 0,
        links: false,
        failed: None,
    };
    // Nobody listens to a job that is gone.
    if let Ok(why) = sending.run(paths) {
        let _ = out.tell(Act::Ended(out.job, Some(Outcome { place: None, why })));
    }
}

/// One file or folder that was dropped, with all that is in it.
struct Root {
    copy: u32,
    entries: Vec<Entry>,
}

/// Each folder comes before what is in it.
struct Entry {
    path: PathBuf,
    name: String,
    level: u16,
    folder: bool,
    len: u64,
}

struct Sending<'a> {
    out: &'a Out,
    heard: &'a Receiver<Heard>,
    folder: Option<String>,
    /// The copy that can begin.
    may: Option<u32>,
    /// The copies that the Mac has not confirmed.
    open: Vec<u32>,
    progress: Progress,
    /// How many files could not be read here.
    unread: usize,
    /// Links were left out.
    links: bool,
    /// Why the Mac did not save a copy, the first time.
    failed: Option<String>,
}

impl Sending<'_> {
    /// Copy all of it. The result says what is missing, if anything is.
    fn run(&mut self, paths: Vec<(u32, PathBuf)>) -> Result<Option<String>, Gone> {
        let mut roots = Vec::new();
        for (copy, path) in paths {
            let entries = self.list(path)?;
            if !entries.is_empty() {
                roots.push(Root { copy, entries });
            }
        }
        if roots.is_empty() {
            return Ok(Some(match self.links && self.unread == 0 {
                true => "Links cannot be copied.".into(),
                false => "The files could not be read.".into(),
            }));
        }
        let asked = Instant::now();
        let folder = loop {
            if let Some(folder) = self.folder.take() {
                break folder;
            }
            let left = LET_GO.saturating_sub(asked.elapsed());
            if !self.hear(left)? {
                return Ok(Some(
                    "The Mac did not take the files there. Drop them on its desktop or a folder."
                        .into(),
                ));
            }
        };
        let files = roots.iter().flat_map(|root| &root.entries);
        self.progress.total = files.map(|entry| entry.len).sum();
        for root in &roots {
            if !self.wait_until_open(AT_ONCE - 1)? || !self.wait_for_room(root.copy)? {
                return Ok(self.missing());
            }
            self.open.push(root.copy);
            self.out.part(files::upload(root.copy, &folder))?;
            self.send(root)?;
        }
        self.wait_until_open(0)?;
        Ok(self.missing())
    }

    /// Wait until the Mac works on no more copies than this. False if it goes silent.
    fn wait_until_open(&mut self, most: usize) -> Result<bool, Gone> {
        while self.open.len() > most {
            if !self.hear(SAVED)? {
                return Ok(self.is_silent());
            }
        }
        Ok(true)
    }

    /// Wait until this copy can begin. Other jobs may take long, but if the Mac is silent
    /// about the ones that are open here, the result is false.
    fn wait_for_room(&mut self, copy: u32) -> Result<bool, Gone> {
        self.out.tell(Act::Wants(self.out.job, copy))?;
        while self.may != Some(copy) {
            if !self.hear(SAVED)? && !self.open.is_empty() {
                return Ok(self.is_silent());
            }
        }
        Ok(true)
    }

    fn is_silent(&mut self) -> bool {
        let why = "The Mac did not say whether it saved all of it.";
        self.failed.get_or_insert_with(|| why.into());
        false
    }

    fn missing(&mut self) -> Option<String> {
        self.failed.take().or(match self.unread {
            0 if self.links => Some("Links were left out.".into()),
            0 => None,
            1 => Some("One file could not be read.".into()),
            count => Some(format!("{count} files could not be read.")),
        })
    }

    /// Take in what the Mac says. False if it says nothing for this long.
    fn hear(&mut self, wait: Duration) -> Result<bool, Gone> {
        let heard = match wait {
            Duration::ZERO => self.heard.try_recv().map_err(|error| match error {
                TryRecvError::Empty => RecvTimeoutError::Timeout,
                TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
            }),
            wait => self.heard.recv_timeout(wait),
        };
        match heard {
            Ok(Heard::Folder(folder)) => self.folder = Some(folder),
            Ok(Heard::Go(copy)) => self.may = Some(copy),
            Ok(Heard::Said(copy, Said::Unreadable, _)) if self.open.contains(&copy) => {
                self.open.retain(|&open| open != copy);
                self.failed
                    .get_or_insert_with(|| "The Mac sent an unreadable reply about a file.".into());
                self.out.tell(Act::Quits(self.out.job, copy))?;
            }
            Ok(Heard::Said(copy, Said::Completed(status), _)) => {
                self.open.retain(|&open| open != copy);
                if status != 0 {
                    self.failed.get_or_insert_with(|| not_saved(status));
                }
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return Ok(false),
            Err(RecvTimeoutError::Disconnected) => return Err(Gone),
        }
        Ok(true)
    }

    /// All that is to be copied for a dropped path. What cannot be read is left out, and
    /// so are links, as they can lead to much more than the user sees here.
    fn list(&mut self, path: PathBuf) -> Result<Vec<Entry>, Gone> {
        let mut entries = Vec::new();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let about = fs::symlink_metadata(&path).ok();
        let mut left = vec![(path.clone(), name.into_owned(), 0, about)];
        while let Some((path, name, level, about)) = left.pop() {
            self.out.goes_on()?;
            // On Windows, also a folder that stands for another one.
            if about.as_ref().is_some_and(Metadata::is_symlink) {
                self.links = true;
                continue;
            }
            let Some(about) = about.filter(|about| about.is_dir() || about.is_file()) else {
                self.unread += 1;
                continue;
            };
            if about.is_dir() {
                match self.inside(&path, level) {
                    Some(inside) => left.extend(inside),
                    None => {
                        self.unread += 1;
                        continue;
                    }
                }
            }
            entries.push(Entry {
                path,
                name,
                level,
                folder: about.is_dir(),
                len: if about.is_dir() { 0 } else { about.len() },
            });
        }
        Ok(entries)
    }

    #[allow(clippy::type_complexity)]
    fn inside(
        &self,
        folder: &Path,
        level: u16,
    ) -> Option<Vec<(PathBuf, String, u16, Option<Metadata>)>> {
        let level = level.checked_add(1)?;
        let mut inside = Vec::new();
        for entry in fs::read_dir(folder).ok()? {
            let entry = entry.ok()?;
            // It does not follow links.
            let about = entry.metadata().ok();
            let name = entry.file_name().to_string_lossy().into_owned();
            inside.push((entry.path(), name, level, about));
        }
        Some(inside)
    }

    fn send(&mut self, root: &Root) -> Result<(), Gone> {
        let copy = root.copy;
        let folders = root.entries.iter().filter(|entry| entry.folder).count() as u64;
        let bytes = root.entries.iter().map(|entry| entry.len).sum();
        let files = root.entries.len() as u64 - folders;
        self.out.part(files::total(copy, bytes, files, folders))?;
        for entry in &root.entries {
            if !self.send_entry(copy, entry)? {
                return Ok(());
            }
        }
        self.out.part(files::end(copy))
    }

    /// False if this copy does not go on.
    fn send_entry(&mut self, copy: u32, entry: &Entry) -> Result<bool, Gone> {
        while self.hear(Duration::ZERO)? {}
        if !self.open.contains(&copy) {
            return Ok(false);
        }
        // Its size has to be right, and it may have changed since it was listed.
        let file = match entry.folder {
            true => None,
            false => match File::open(&entry.path).and_then(|file| Ok((file.metadata()?, file))) {
                Ok(file) => Some(file),
                Err(error) => {
                    log::warn!("a file could not be opened: {}", error.kind());
                    self.unread += 1;
                    return Ok(true);
                }
            },
        };
        let len = file.as_ref().map_or(0, |(about, _)| about.len());
        let item = Item {
            kind: if entry.folder {
                Kind::Folder
            } else {
                Kind::File
            },
            name: entry.name.clone(),
            level: entry.level,
            len,
            resource_len: 0,
            modified: match &file {
                Some((about, _)) => about.modified().ok(),
                None => fs::metadata(&entry.path)
                    .and_then(|about| about.modified())
                    .ok(),
            },
        };
        let Some(item) = files::item(copy, &item) else {
            self.unread += 1;
            return Ok(true);
        };
        self.out.part(item)?;
        let Some((_, mut file)) = file else {
            return Ok(true);
        };
        let (mut left, mut bytes) = (len, vec![0; MOST_DATA]);
        while left > 0 {
            while self.hear(Duration::ZERO)? {}
            if !self.open.contains(&copy) {
                return Ok(false);
            }
            let most = left.min(MOST_DATA as u64) as usize;
            let read = match file.read(&mut bytes[..most]) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => {
                    log::warn!("a file could not be read: {}", error.kind());
                    0
                }
                Ok(read) => read,
            };
            if read == 0 {
                // The Mac waits for the rest of this file, so nothing can follow it.
                self.open.retain(|&open| open != copy);
                let why = "A file changed or could not be read while it was copied.";
                self.failed.get_or_insert_with(|| why.into());
                self.out.tell(Act::Quits(self.out.job, copy))?;
                return Ok(false);
            }
            self.out.part(files::data(copy, &bytes[..read]))?;
            left -= read as u64;
            self.progress.add(read as u64, self.out)?;
        }
        Ok(true)
    }
}

/// What the Mac's status means.
fn not_saved(status: i16) -> String {
    match status {
        -34 => "The Mac's disk is full.".into(),
        -54 | -61 | -5000 => "The Mac does not allow saving there.".into(),
        5 => "The Mac could not save it there.".into(),
        status => format!("The Mac could not save it (error {status})."),
    }
}
