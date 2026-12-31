//! Takes over what earlier versions kept in other places.
//!
//! Versions up to 27 December 2026 had the saved Macs in the folder that Windows can take
//! along to other PCs, and the statistics beside the log. Nothing that is there already is
//! ever written over, and the old file goes only once the new one is whole.

use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use super::Folders;
use crate::macs;
use crate::move_file::{move_file, write_whole};
use crate::stats_file;

/// Where the saved Macs may still be, if this `root` is the usual one. A folder that was
/// named with `--folder` has always had everything.
pub fn left_by_an_earlier_version(root: &Path) -> Option<PathBuf> {
    left_in(super::former()?, &super::usual()?, root)
}

fn left_in(former: PathBuf, usual: &Path, root: &Path) -> Option<PathBuf> {
    let is_left = super::is_same(root, usual) && may_be_there(&former.join(macs::FILE));
    is_left.then_some(former)
}

/// Also true if Windows does not say. Whoever reads it then finds out why.
fn may_be_there(file: &Path) -> bool {
    !matches!(fs::exists(file), Ok(false))
}

/// Moves everything below `root`, and returns the places to use with what the log shall
/// say about it. The saved Macs of `former` are used where they are if they cannot be
/// moved, and the next start tries again. An empty list must never take their place.
pub fn take_over(root: PathBuf, former: Option<&Path>) -> (Folders, Vec<String>) {
    let mut folders = Folders::below(root);
    let mut notes = Vec::new();
    if let Some(former) = former {
        notes.push(match take_macs(former, &folders.root) {
            Ok(()) => "the saved Macs were moved to the folder of the log".to_owned(),
            Err(_) if may_be_there(&folders.root.join(macs::FILE)) => {
                "there are saved Macs of an earlier version too, which are not used".to_owned()
            }
            Err(error) => {
                folders.settings = former.to_owned();
                format!("the saved Macs stay in their old folder: {}", error.kind())
            }
        });
    }
    let (moved, left) = take_statistics(&folders);
    if moved + left > 0 {
        notes.push(format!(
            "{moved} files with statistics were moved, and {left} could not be"
        ));
    }
    (folders, notes)
}

/// An error means that nothing of `from` has changed.
fn take_macs(from: &Path, to: &Path) -> io::Result<()> {
    copy(&from.join(macs::FILE), &to.join(macs::FILE))?;
    // The list itself is deleted last, as it is what shows that there is something to move.
    let copied = copy(&from.join(macs::DAMAGED), &to.join(macs::DAMAGED));
    if copied.is_ok() {
        let _ = fs::remove_file(from.join(macs::DAMAGED));
    }
    let _ = fs::remove_file(from.join(macs::FILE));
    // It stays if anything else is in it.
    let _ = fs::remove_dir(from);
    Ok(())
}

/// The two can be on different drives. A file that is there already stays as it is, which
/// is an error only if it is another one.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let all = fs::read(from)?;
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    match write_whole(to, false, |file| file.write_all(&all)) {
        // An earlier start got only this far.
        Err(error) if error.kind() == ErrorKind::AlreadyExists && fs::read(to)? == all => Ok(()),
        written => written,
    }
}

/// How many were moved, and how many could not be. They get a folder of their own, where
/// the limit for new ones does not count them.
fn take_statistics(folders: &Folders) -> (usize, usize) {
    let files = super::files(&folders.logs(), stats_file::is_former);
    let to = folders.earlier_statistics();
    if !files.is_empty() {
        let _ = fs::create_dir_all(&to);
    }
    let is_moved = |file: &&PathBuf| {
        let name = file.file_name().unwrap_or_default();
        move_file(file, &to.join(name), false).is_ok()
    };
    let moved = files.iter().filter(is_moved).count();
    (moved, files.len() - moved)
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use std::fs::OpenOptions;
    #[cfg(windows)]
    use std::os::windows::fs::OpenOptionsExt as _;

    use super::*;
    use crate::folders::Trial;
    #[cfg(windows)]
    use crate::macs::Closed;
    use crate::macs::Store;
    use crate::stats_file::StatsFile;

    const LIST: &str = r#"{ "version": 1, "soundOn": true, "macs": [
        { "id": "try-1", "address": "one.test", "user": "al", "remember": true, "later": 7 }
    ] }"#;

    /// The folder of an earlier version with this list, and where it is to go.
    fn folders(list: &str) -> (Trial, PathBuf, PathBuf) {
        let trial = Trial::new();
        let (former, root) = (trial.0.join("Roaming"), trial.0.join("Local"));
        fs::create_dir(&former).unwrap();
        fs::write(former.join(macs::FILE), list).unwrap();
        (trial, former, root)
    }

    #[test]
    fn the_saved_macs_and_the_copy_of_a_damaged_list_are_moved_as_they_are() {
        // Also one that this version cannot read, or only in part.
        for list in [LIST, "{ not json", ""] {
            let (_trial, former, root) = folders(list);
            fs::write(former.join(macs::DAMAGED), "harmed").unwrap();
            let (folders, notes) = take_over(root.clone(), Some(&former));
            assert_eq!(folders, Folders::below(root.clone()));
            assert_eq!(notes.len(), 1);
            assert_eq!(fs::read_to_string(root.join(macs::FILE)).unwrap(), list);
            let damaged = fs::read_to_string(root.join(macs::DAMAGED)).unwrap();
            assert_eq!(damaged, "harmed");
            assert!(!former.exists());
            assert_eq!(Trial::names(&root), [macs::DAMAGED, macs::FILE]);
        }
    }

    /// Its password is found by the ID, the address and the user.
    #[test]
    fn a_moved_mac_keeps_what_its_password_is_found_by() {
        let (_trial, former, root) = folders(LIST);
        let (before, _) = Store::load(former.clone());
        let (folders, _) = take_over(root, Some(&former));
        let (after, problem) = Store::load(folders.settings().to_owned());
        assert_eq!((after.macs, problem), (before.macs, None));
    }

    #[test]
    fn what_is_there_already_is_never_written_over() {
        let (_trial, former, root) = folders(LIST);
        fs::create_dir(&root).unwrap();
        fs::write(root.join(macs::FILE), "newer").unwrap();
        let (folders, notes) = take_over(root.clone(), Some(&former));
        assert_eq!(folders.settings(), root);
        assert!(notes[0].contains("not used"), "{notes:?}");
        assert_eq!(fs::read_to_string(root.join(macs::FILE)).unwrap(), "newer");
        assert_eq!(fs::read_to_string(former.join(macs::FILE)).unwrap(), LIST);

        // A copy of a damaged list stays where it is, if there is another one.
        fs::remove_file(root.join(macs::FILE)).unwrap();
        fs::write(root.join(macs::DAMAGED), "one").unwrap();
        fs::write(former.join(macs::DAMAGED), "two").unwrap();
        take_over(root.clone(), Some(&former));
        assert_eq!(fs::read_to_string(root.join(macs::FILE)).unwrap(), LIST);
        assert_eq!(fs::read_to_string(root.join(macs::DAMAGED)).unwrap(), "one");
        assert_eq!(Trial::names(&former), [macs::DAMAGED]);
    }

    /// Farpane ended after the new list was written, and before the old one was deleted.
    #[test]
    fn a_move_that_was_cut_short_is_finished() {
        let (_trial, former, root) = folders(LIST);
        fs::create_dir(&root).unwrap();
        fs::write(root.join(macs::FILE), LIST).unwrap();
        let (folders, _) = take_over(root.clone(), Some(&former));
        assert_eq!(folders.settings(), root);
        assert!(!former.exists());
    }

    /// Another program has the old list open, so that it cannot be read. Windows only:
    /// Linux has no earlier folder to move from, and no way to hold a file like that.
    #[cfg(windows)]
    #[test]
    fn a_list_that_cannot_be_moved_is_not_replaced_by_an_empty_one() {
        let (_trial, former, root) = folders(LIST);
        let path = former.join(macs::FILE);
        let held = OpenOptions::new().read(true).share_mode(0).open(&path);
        let (folders, _) = take_over(root.clone(), Some(&former));
        assert_eq!(folders.settings(), former);
        assert_eq!(folders.logs(), root.join("logs"));
        let (store, problem) = Store::load(folders.settings().to_owned());
        assert!(problem.is_some() && store.closed() == Some(Closed::Unread));
        drop(held);
        assert!(!root.join(macs::FILE).exists());
        let (folders, _) = take_over(root.clone(), Some(&former));
        assert_eq!(folders.settings(), root);
        assert_eq!(fs::read_to_string(root.join(macs::FILE)).unwrap(), LIST);
    }

    /// Something is where the new folder should be, so it can only stay. Windows only:
    /// Linux has no earlier folder to move from, and there a path below a file is an error
    /// and not a file that is missing.
    #[cfg(windows)]
    #[test]
    fn a_list_that_has_no_place_to_go_stays_and_is_saved_where_it_is() {
        let (trial, former, _) = folders(LIST);
        let blocked = trial.0.join("a file");
        fs::write(&blocked, "").unwrap();
        let (folders, notes) = take_over(blocked, Some(&former));
        assert_eq!(folders.settings(), former);
        assert!(notes[0].contains("stay in their old folder"));
        let (store, problem) = Store::load(folders.settings().to_owned());
        assert_eq!((store.macs.len(), problem), (1, None));
        store.save().unwrap();
    }

    #[test]
    fn the_statistics_leave_the_folder_of_the_log_in_any_root() {
        let trial = Trial::new();
        let folders = Folders::below(trial.0.clone());
        fs::create_dir(folders.logs()).unwrap();
        fs::create_dir_all(folders.earlier_statistics()).unwrap();
        for name in [
            "farpane.log",
            "stats-1.csv",
            "stats-2.csv",
            "stats-mine.csv",
        ] {
            fs::write(folders.logs().join(name), "old").unwrap();
        }
        fs::write(folders.earlier_statistics().join("stats-2.csv"), "there").unwrap();
        let (same, notes) = take_over(trial.0.clone(), None);
        assert_eq!(same, folders);
        assert_eq!(
            notes,
            ["1 files with statistics were moved, and 1 could not be"]
        );
        let left = ["farpane.log", "stats-2.csv", "stats-mine.csv"];
        assert_eq!(Trial::names(&folders.logs()), left);
        let moved = ["stats-1.csv", "stats-2.csv"];
        assert_eq!(Trial::names(&folders.earlier_statistics()), moved);
        let there = fs::read_to_string(folders.earlier_statistics().join("stats-2.csv"));
        assert_eq!(there.unwrap(), "there");
    }

    /// Someone can have many, as nothing has ever deleted them.
    #[test]
    fn no_statistics_of_an_earlier_version_are_deleted() {
        let trial = Trial::new();
        let folders = Folders::below(trial.0.clone());
        fs::create_dir(folders.logs()).unwrap();
        for number in 0..40 {
            fs::write(folders.logs().join(format!("stats-{number}.csv")), "").unwrap();
        }
        take_over(trial.0.clone(), None);
        for _ in 0..12 {
            StatsFile::create(&folders.statistics()).unwrap();
        }
        stats_file::tidy(&folders.statistics());
        assert_eq!(Trial::names(&folders.earlier_statistics()).len(), 40);
        assert_eq!(Trial::names(&folders.statistics()).len(), 10);
        assert!(Trial::names(&folders.logs()).is_empty());
    }

    #[test]
    fn only_the_usual_folder_takes_over_from_the_former_one() {
        let (trial, former, usual) = folders(LIST);
        let left = |root: &Path| left_in(former.clone(), &usual, root);
        // Also if the user names the usual one, in whatever way.
        // Only Windows takes another case for the same folder.
        let name = if cfg!(windows) { "LOCAL" } else { "Local" };
        for root in [usual.clone(), trial.0.join("x").join("..").join(name)] {
            assert_eq!(left(&root), Some(former.clone()));
        }
        assert_eq!(left(&trial.0.join("another")), None);
        assert_eq!(left_by_an_earlier_version(&trial.0), None);
        fs::remove_file(former.join(macs::FILE)).unwrap();
        assert_eq!(left(&usual), None);
    }
}
