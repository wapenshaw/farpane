//! The files with statistics. There is one for each time that the user opens them.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::clock::{self, Day, Time};
use crate::folders;

/// How many are kept. Those of earlier versions are none of them: see [`is_former`].
const MOST: usize = 10;
/// How many can begin in the same second.
const MOST_AT_ONCE: usize = 100;

/// Those that are being written, which must stay however old they are. Two Farpanes never
/// have the same folder, so this one knows all of them.
static OPEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub struct StatsFile {
    path: PathBuf,
    file: File,
}

impl StatsFile {
    /// A new file in `folder`, which then has no more than it may.
    pub fn create(folder: &Path) -> io::Result<Self> {
        Self::create_at(folder, clock::utc())
    }

    fn create_at(folder: &Path, now: Time) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        // Held to the end, so that no other window deletes the file before it is listed.
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        let mut made = Err(ErrorKind::AlreadyExists.into());
        for count in 1..=MOST_AT_ONCE {
            let path = folder.join(name(now, count));
            made = File::create_new(&path).map(|file| Self { path, file });
            if !matches!(&made, Err(error) if error.kind() == ErrorKind::AlreadyExists) {
                break;
            }
        }
        let made = made?;
        open.push(made.path.clone());
        folders::keep_newest(&files(folder), &open, MOST);
        Ok(made)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&mut self, text: &str) -> io::Result<()> {
        self.file.write_all(text.as_bytes())
    }
}

impl Drop for StatsFile {
    fn drop(&mut self) {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|path| *path != self.path);
    }
}

/// Such as "stats-2026-12-27T120000Z.csv", in the time that is the same everywhere.
fn name(now: Time, count: usize) -> String {
    let (day, hour, minute, second) = (Day::of(now), now.hour, now.minute, now.second);
    let again = match count {
        1 => String::new(),
        _ => format!("-{count}"),
    };
    format!("stats-{day}T{hour:02}{minute:02}{second:02}Z{again}.csv")
}

fn middle(name: &str) -> Option<&str> {
    name.strip_prefix("stats-")?.strip_suffix(".csv")
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether [`name`] made this. Nothing else is ever deleted: not what the user copied or
/// renamed, and not what is from an earlier version.
fn is_ours(name: &str) -> bool {
    let parts = middle(name).and_then(|middle| middle.split_once('T'));
    parts.is_some_and(|(day, time)| {
        let (time, again) = time.split_once('Z').unwrap_or_default();
        let again = again.is_empty() || again.strip_prefix('-').is_some_and(is_number);
        Day::is_written(day) && time.len() == 6 && is_number(time) && again
    })
}

/// Whether an earlier version made this, which only counted the seconds. It kept all of
/// them, so the user may count on those, and they stay until the user deletes them.
pub fn is_former(name: &str) -> bool {
    middle(name).is_some_and(is_number)
}

/// All of them, the one that was written last at the end. That is what counts, and not the
/// name or when it began.
pub fn files(folder: &Path) -> Vec<PathBuf> {
    let files = folders::files(folder, is_ours).into_iter();
    // Asked of each file, as Windows' list of a folder is behind for those that are open.
    // One that does not say is not judged.
    let written = |path: PathBuf| Some((fs::metadata(&path).ok()?.modified().ok()?, path));
    let mut files: Vec<_> = files.filter_map(written).collect();
    files.sort();
    files.into_iter().map(|(_, path)| path).collect()
}

/// Deletes the old ones. What cannot be deleted now is tried again the next time.
pub fn tidy(folder: &Path) {
    let open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    let left = folders::keep_newest(&files(folder), &open, MOST);
    drop(open);
    if !left.is_empty() {
        log::warn!("{} old statistics could not be deleted", left.len());
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::folders::Trial;

    const NOON: Time = Time {
        year: 2026,
        month: 12,
        day: 27,
        hour: 12,
        minute: 0,
        second: 5,
        milliseconds: 9,
    };

    fn of_day(day: u64) -> String {
        format!("stats-2026-12-{day:02}T000000Z.csv")
    }

    /// A file that was last written this many minutes ago.
    fn written(folder: &Path, name: &str, minutes: u64) {
        let file = File::create_new(folder.join(name)).unwrap();
        let time = SystemTime::now() - Duration::from_secs(60 * minutes);
        file.set_modified(time).unwrap();
    }

    #[test]
    fn a_name_tells_the_time_and_is_never_taken_twice() {
        let trial = Trial::new();
        let mut first = StatsFile::create_at(&trial.0, NOON).unwrap();
        first.write("first").unwrap();
        let second = StatsFile::create_at(&trial.0, NOON).unwrap();
        assert_ne!(first.path(), second.path());
        assert_eq!(fs::read_to_string(first.path()).unwrap(), "first");
        assert_eq!(
            Trial::names(&trial.0),
            [
                "stats-2026-12-27T120005Z-2.csv",
                "stats-2026-12-27T120005Z.csv"
            ]
        );
        assert!(Trial::names(&trial.0).iter().all(|name| is_ours(name)));
    }

    #[test]
    fn only_what_farpane_named_is_ours() {
        for name in [
            "stats-2026-12-27T120005Z.csv",
            "stats-2026-12-27T120005Z-12.csv",
        ] {
            assert!(is_ours(name) && !is_former(name), "{name}");
        }
        let former = "stats-1798097515.csv";
        assert!(is_former(former) && !is_ours(former));
        for name in [
            "stats-.csv",
            "stats-mine.csv",
            "stats-1798097515 - Copy.csv",
            "stats-2026-12-27.csv",
            "stats-2026-12-27T120005.csv",
            "stats-2026-12-27T120005Z-.csv",
            "stats-2026-12-27T1200Z.csv",
            "stats-1.csv.bak",
            "farpane-2026-12-27.log",
        ] {
            assert!(!is_ours(name) && !is_former(name), "{name}");
        }
    }

    #[test]
    fn a_new_file_leaves_ten_and_those_are_the_ones_written_last() {
        let trial = Trial::new();
        // The names say the opposite of when they were written.
        for minutes in 1..=12 {
            written(&trial.0, &of_day(minutes), minutes);
        }
        // Neither of these is one that may go.
        let others = ["stats-1798097515.csv", "stats-mine.csv"];
        for name in others {
            written(&trial.0, name, 1_000_000);
        }
        let new = StatsFile::create(&trial.0).unwrap();
        let mut kept: Vec<_> = (1..=9).map(of_day).collect();
        kept.push(new.path().file_name().unwrap().to_str().unwrap().into());
        kept.extend(others.map(str::to_owned));
        kept.sort();
        assert_eq!(Trial::names(&trial.0), kept);
    }

    #[test]
    fn one_that_is_being_written_stays_however_old_it_seems() {
        let trial = Trial::new();
        let mut open = StatsFile::create_at(&trial.0, NOON).unwrap();
        // As if this PC had slept, or its clock had been wrong.
        open.file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        for minutes in 1..=12 {
            written(&trial.0, &of_day(minutes), minutes);
        }
        tidy(&trial.0);
        assert_eq!(Trial::names(&trial.0).len(), MOST);
        open.write("goes on").unwrap();
        assert_eq!(fs::read_to_string(open.path()).unwrap(), "goes on");

        // Once it is closed it is one like the others.
        open.file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        let path = open.path().to_owned();
        drop(open);
        written(&trial.0, &of_day(13), 0);
        tidy(&trial.0);
        assert!(!path.exists());
        assert_eq!(Trial::names(&trial.0).len(), MOST);
    }

    #[test]
    fn a_folder_that_is_not_there_or_not_one_is_no_trouble() {
        let trial = Trial::new();
        tidy(&trial.0.join("none"));
        let file = trial.0.join("a file");
        fs::write(&file, "").unwrap();
        tidy(&file);
        assert!(StatsFile::create(&file).is_err());
    }
}
