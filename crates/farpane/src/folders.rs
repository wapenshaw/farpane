//! Where Farpane keeps what is its own: the saved Macs, the log and the statistics.
//!
//! All of it is below one folder, so that `--folder` moves everything, and so that there
//! is one place to look. Passwords are never there: see `vault.rs`.
//!
//! Only [`usual`], [`former`], [`real`] and how two names of a folder are compared differ
//! between systems, and are in `windows_folders.rs` and `linux_folders.rs`. `docs/SPEC.md`,
//! section 5, has the places.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::user_folders;
pub use crate::user_folders::{former, real, usual};

pub mod former;

/// The name of a file that has the name the user gave a Mac. Windows does not take every
/// character, and the rest of the path needs room too.
pub fn file_name(mac: &str) -> String {
    let odd = |letter: char| letter.is_control() || r#"<>:"/\|?*"#.contains(letter);
    let letters = mac.chars().take(60);
    letters.map(|c| if odd(c) { '-' } else { c }).collect()
}

/// The places for each kind of file.
#[derive(Debug, Clone, PartialEq)]
pub struct Folders {
    root: PathBuf,
    settings: PathBuf,
}

impl Folders {
    pub fn below(root: PathBuf) -> Self {
        Self {
            settings: root.clone(),
            root,
        }
    }

    /// For the saved Macs.
    pub fn settings(&self) -> &Path {
        &self.settings
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn statistics(&self) -> PathBuf {
        self.root.join("stats")
    }

    /// For those of earlier versions, which had no limit. Farpane deletes nothing here.
    pub fn earlier_statistics(&self) -> PathBuf {
        self.statistics().join("earlier")
    }
}

static HERE: OnceLock<Folders> = OnceLock::new();

/// From now on, everything goes there.
pub fn keep_in(folders: Folders) {
    let _ = HERE.set(folders);
}

pub fn here() -> &'static Folders {
    HERE.get().expect("`main` says where before anything opens")
}

/// However the folder is written, this is the same for it. It is made if it is not
/// there.
pub fn full_name(folder: &Path) -> String {
    // Only one that exists has a full name.
    let _ = fs::create_dir_all(folder);
    let full = folder
        .canonicalize()
        .or_else(|_| std::path::absolute(folder))
        .unwrap_or_else(|_| folder.to_owned());
    let full = full.to_string_lossy();
    full.trim_start_matches(r"\\?\").to_owned()
}

/// Whether both lead to the same folder, however they are written. Makes neither.
pub fn is_same(one: &Path, other: &Path) -> bool {
    let text = |path: PathBuf| {
        let path = user_folders::in_one_case(path.to_string_lossy().into_owned());
        path.trim_start_matches(r"\\?\").to_owned()
    };
    let full = user_folders::full;
    full(one).map(text) == full(other).map(text)
}

/// The files directly in `folder` whose names are `ours`. None if there is no folder, or
/// it cannot be read. A folder or a link with such a name is not one of them.
pub fn files(folder: &Path, ours: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_name().to_str().is_some_and(&ours))
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect()
}

/// Deletes the oldest of these files, which come from the oldest to the newest, until
/// `most` are left. Those in `used` count, and always stay. Returns the ones that could
/// not be deleted, such as one that another program has open.
pub fn keep_newest(files: &[PathBuf], used: &[PathBuf], most: usize) -> Vec<PathBuf> {
    let (used, others): (Vec<_>, Vec<_>) = files.iter().partition(|file| used.contains(file));
    let room = most.saturating_sub(used.len());
    let old = &others[..others.len().saturating_sub(room)];
    let is_left = |file: &&PathBuf| match fs::remove_file(file) {
        Ok(()) => false,
        Err(error) => error.kind() != ErrorKind::NotFound,
    };
    old.iter().copied().filter(is_left).cloned().collect()
}

/// An empty folder for a test, which goes with everything in it.
#[cfg(test)]
pub struct Trial(pub PathBuf);

#[cfg(test)]
impl Trial {
    pub fn new() -> Self {
        let name = format!("farpane-trial-{:016x}", rand::random::<u64>());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    /// The names of all files directly in `folder`, in order.
    pub fn names(folder: &Path) -> Vec<String> {
        let name = |file: &PathBuf| file.file_name().unwrap().to_string_lossy().into_owned();
        let mut names: Vec<_> = files(folder, |_| true).iter().map(name).collect();
        names.sort();
        names
    }
}

#[cfg(test)]
impl Drop for Trial {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_below_one_folder() {
        let folders = Folders::below("x".into());
        assert_eq!(folders.settings(), Path::new("x"));
        assert_eq!(folders.logs(), Path::new("x").join("logs"));
        assert_eq!(folders.statistics(), Path::new("x").join("stats"));
    }

    #[cfg(windows)]
    #[test]
    fn the_usual_folder_is_local_and_the_former_one_is_another() {
        let local = user_folders::local_app_data().unwrap();
        let usual = usual().unwrap();
        assert_eq!(usual, local.join("Farpane"));
        assert!(!is_same(&usual, &former().unwrap()));
    }

    #[test]
    fn the_newest_stay_and_those_in_use_are_never_deleted() {
        let trial = Trial::new();
        let files: Vec<_> = (0..6).map(|n| trial.0.join(format!("{n}"))).collect();
        let fill = || files.iter().for_each(|file| fs::write(file, "").unwrap());

        fill();
        assert!(keep_newest(&files, &[], 6).is_empty());
        assert_eq!(Trial::names(&trial.0).len(), 6);
        assert!(keep_newest(&files, &[], 2).is_empty());
        assert_eq!(Trial::names(&trial.0), ["4", "5"]);
        // Some are gone already.
        assert!(keep_newest(&files, &[], 1).is_empty());
        assert_eq!(Trial::names(&trial.0), ["5"]);

        // The one in use takes one of the places, however old it is.
        fill();
        keep_newest(&files, &files[..1], 3);
        assert_eq!(Trial::names(&trial.0), ["0", "4", "5"]);
        fill();
        keep_newest(&files, &files[..4], 3);
        assert_eq!(Trial::names(&trial.0), ["0", "1", "2", "3"]);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_usual_folder_is_one_of_the_real_ones_and_there_is_no_former_one() {
        let usual = usual().unwrap();
        assert!(usual.is_absolute() && usual.ends_with("farpane"));
        assert!(real().contains(&usual));
        assert_eq!(former(), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn another_name_of_a_folder_leads_to_it_and_another_case_does_not() {
        let trial = Trial::new();
        let (real, link) = (trial.0.join("real"), trial.0.join("link"));
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(is_same(&real, &link));
        assert!(is_same(
            &real,
            &trial.0.join("link").join("..").join("real")
        ));
        fs::create_dir(trial.0.join("Real")).unwrap();
        assert!(!is_same(&real, &trial.0.join("Real")));
        // Also through a folder that is not there yet, which would be made on the way.
        let around = trial.0.join("none").join("..").join("link");
        assert!(is_same(&real, &around));
        assert!(!trial.0.join("none").exists());
        assert_ne!(full_name(&real), full_name(&trial.0.join("Real")));
    }

    // Windows only: it holds a file so that nothing may delete it. On Unix that right
    // belongs to the folder, so one file cannot be kept alone.
    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_deleted_is_told_and_costs_no_other() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let trial = Trial::new();
        let files: Vec<_> = (0..4).map(|n| trial.0.join(format!("{n}"))).collect();
        files.iter().for_each(|file| fs::write(file, "").unwrap());
        // As a program does that lets nobody delete it meanwhile.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&files[0]);
        assert_eq!(keep_newest(&files, &[], 2), files[..1]);
        assert_eq!(Trial::names(&trial.0), ["0", "2", "3"]);
        drop(held);
        assert!(keep_newest(&files, &[], 2).is_empty());
        assert_eq!(Trial::names(&trial.0), ["2", "3"]);
    }

    #[test]
    fn only_files_with_our_names_are_found() {
        let trial = Trial::new();
        fs::write(trial.0.join("ours 1"), "").unwrap();
        fs::write(trial.0.join("notes"), "").unwrap();
        fs::create_dir(trial.0.join("ours 2")).unwrap();
        let found = files(&trial.0, |name| name.starts_with("ours"));
        assert_eq!(found, [trial.0.join("ours 1")]);
        assert!(files(&trial.0.join("none"), |_| true).is_empty());
    }
}
