//! Linux: a Farpane that runs from an AppImage puts the newer one in its place, and
//! starts it as it ends itself.
//!
//! The new one is written into a folder beside it, as only a rename within a file system is
//! done in one step. That folder is there for this alone, and only its user gets into it:
//! so whatever has the name of the update in there is one, and nobody else can exchange it
//! between the last check and the rename. Several Farpanes can run from the same AppImage,
//! so one holds the file from its first byte until it is in place.
//!
//! The AppImage's path is never logged, as it is usually in the user's home folder.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use super::{Checked, Place, Restart, Started};

/// Beside the AppImage, while there is an update.
const FOLDER: &str = ".Farpane-update";

/// What `main` starts once this Farpane has let go of everything.
static NEXT: Mutex<Option<Command>> = Mutex::new(None);

pub fn place(_: &Path) -> Option<Place> {
    let appimage = std::env::var_os("APPIMAGE");
    let mount = std::env::var_os("APPDIR");
    let program = std::env::current_exe().ok()?;
    place_of(appimage.as_deref(), mount.as_deref(), &program)
}

/// Both variables stay set for the programs that are started from an AppImage. So this
/// one has to be the one inside it, and the folder of the AppImage has to take another one.
fn place_of(appimage: Option<&OsStr>, mount: Option<&OsStr>, program: &Path) -> Option<Place> {
    let appimage = PathBuf::from(appimage?);
    let mount = fs::canonicalize(mount?).ok()?;
    let inside = fs::canonicalize(program).ok()?.starts_with(&mount);
    if !inside || !appimage.is_absolute() || !appimage.is_file() {
        return None;
    }
    let folder = appimage.parent()?.join(FOLDER);
    make_private(&folder).ok()?;
    leave(&folder);
    let part = folder.join("part");
    Some(Place {
        ready: part.clone(),
        part,
        target: Some(appimage),
    })
}

/// Whether only this user gets into this folder. Someone who may rename what is beside the
/// AppImage could still exchange the folder as a whole, but also the AppImage itself, so
/// that gains nothing. A file system without owners or modes has no such folder.
fn is_private(folder: &Path) -> bool {
    // Its owner is who this Farpane runs as.
    let (Ok(there), Ok(this)) = (fs::symlink_metadata(folder), fs::metadata("/proc/self")) else {
        return false;
    };
    there.is_dir() && there.uid() == this.uid() && there.mode() & 0o777 == 0o700
}

/// Make the folder of an update, unless an earlier or another Farpane did.
fn make_private(folder: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ if is_private(folder) => Ok(()),
        _ => Err(io::ErrorKind::PermissionDenied.into()),
    }
}

/// The folder of an update goes once nothing is in it. The system deletes no other.
fn leave(folder: &Path) {
    if is_private(folder) {
        let _ = fs::remove_dir(folder);
    }
}

/// Follows no link, and does not wait for a pipe that has the name.
pub fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    options
}

fn locked(file: File) -> io::Result<File> {
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(io::ErrorKind::WouldBlock.into()),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Whether an earlier Farpane left this file, so that it may be deleted: only a file in the
/// folder that Farpane made for updates is one.
pub fn can_be_left(file: &File, path: &Path) -> bool {
    path.parent().is_some_and(is_private) && file.metadata().is_ok_and(|file| file.is_file())
}

/// The file that an update is written to, for this Farpane alone, in a folder that is made
/// for it. One that an earlier Farpane left goes first. If the folder is not only this
/// user's, or something else has the name, all stays as it is and nothing is written.
pub fn create(part: &Path) -> io::Result<File> {
    super::remove_unused(part);
    make_private(part.parent().ok_or(io::ErrorKind::NotFound)?)?;
    let mut options = options();
    options.read(true).write(true).create_new(true).mode(0o600);
    locked(options.open(part)?)
}

/// Whether `path` leads to `file` itself, and not through a link or to another one.
pub fn is_at(file: &File, path: &Path) -> bool {
    let (Ok(file), Ok(there)) = (file.metadata(), fs::symlink_metadata(path)) else {
        return false;
    };
    file.is_file() && (file.dev(), file.ino()) == (there.dev(), there.ino())
}

/// The lock goes after the name does, so that no other Farpane takes the file up between.
pub fn remove(file: File, path: &Path) {
    if is_at(&file, path) {
        let _ = fs::remove_file(path);
        path.parent().map(leave);
    }
}

/// Give the file that arrived its final name. It stays open, and so this Farpane's.
pub fn finish(file: File, part: &Path, ready: &Path) -> io::Result<Option<File>> {
    fs::rename(part, ready)?;
    Ok(Some(file))
}

pub fn hold(path: &Path) -> io::Result<File> {
    locked(options().read(true).open(path)?)
}

/// Put the new AppImage in the place of the old one, which goes on running from its
/// mount until Farpane ends.
pub fn install(checked: Checked, place: &Place, restart: &Restart) -> io::Result<Option<Started>> {
    let target = place.target.as_deref().ok_or(io::ErrorKind::NotFound)?;
    if !is_at(&checked.held, &checked.path) {
        return Err(io::Error::other(
            "another file has the name of the checked one",
        ));
    }
    let mode = fs::metadata(target)?.permissions().mode();
    checked
        .held
        .set_permissions(fs::Permissions::from_mode(mode | 0o100))?;
    // In one step, so that there is always an AppImage that is whole.
    fs::rename(&checked.path, target)?;
    checked.path.parent().map(leave);
    let mut next = Command::new(target);
    if let Some(folder) = &restart.folder {
        next.arg("--folder").arg(folder);
    }
    if restart.x11 {
        next.arg("--x11");
    }
    *NEXT.lock().expect("no holder panics") = Some(next);
    Ok(None)
}

pub fn restart_waiting() -> Option<Command> {
    NEXT.lock().expect("no holder panics").take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::Trial;

    fn writes(path: &Path, text: &str, mode: u32) {
        fs::write(path, text).unwrap();
        modes(path, mode);
    }

    fn modes(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// The folder that Farpane makes for an update.
    fn folder(trial: &Trial) -> PathBuf {
        let folder = trial.0.join(FOLDER);
        make_private(&folder).unwrap();
        folder
    }

    #[test]
    fn only_a_program_inside_the_mount_of_an_appimage_replaces_it() {
        let trial = Trial::new();
        let (mount, home) = (trial.0.join("mount"), trial.0.join("home"));
        fs::create_dir_all(mount.join("usr/bin")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let program = mount.join("usr/bin/farpane");
        let appimage = home.join("Farpane.AppImage");
        writes(&program, "program", 0o755);
        writes(&appimage, "old", 0o755);
        let place = |appimage: &Path, mount: &Path, program: &Path| {
            place_of(Some(appimage.as_os_str()), Some(mount.as_os_str()), program)
        };
        let here = place(&appimage, &mount, &program).expect("an AppImage");
        assert_eq!(here.target.as_deref(), Some(appimage.as_path()));
        assert_eq!(here.part, home.join(".Farpane-update/part"));
        assert_eq!(here.ready, here.part);
        // Started by another program that runs from an AppImage.
        assert_eq!(place(&appimage, &mount, &appimage), None);
        assert_eq!(place(&home.join("gone"), &mount, &program), None);
        assert_eq!(place_of(None, None, &program), None);
        assert!(!home.join(".Farpane-update").exists());
    }

    #[test]
    fn the_new_appimage_takes_the_place_and_keeps_its_mode() {
        let trial = Trial::new();
        let folder = folder(&trial);
        let (part, target) = (folder.join("part"), trial.0.join("Farpane.AppImage"));
        writes(&target, "old", 0o750);
        writes(&part, "new", 0o600);
        let place = Place {
            part: part.clone(),
            ready: part.clone(),
            target: Some(target.clone()),
        };
        let checked = Checked {
            held: hold(&part).unwrap(),
            path: part.clone(),
        };
        let restart = Restart {
            folder: Some("/a folder".into()),
            x11: true,
        };
        assert!(install(checked, &place, &restart).unwrap().is_none());
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
        assert!(!folder.exists(), "nothing is left behind");
        let next = restart_waiting().expect("one to start");
        assert_eq!(next.get_program(), target.as_os_str());
        let args: Vec<_> = next.get_args().collect();
        assert_eq!(args, ["--folder", "/a folder", "--x11"]);
        assert!(restart_waiting().is_none());
    }

    fn reads(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn only_the_file_that_was_checked_is_put_in_place() {
        let trial = Trial::new();
        let (part, target) = (trial.0.join("part"), trial.0.join("Farpane.AppImage"));
        let place = Place {
            part: part.clone(),
            ready: part.clone(),
            target: Some(target.clone()),
        };
        writes(&target, "old", 0o750);
        let others: [fn(&Path, &Path); 3] = [
            |part, other| fs::rename(other, part).unwrap(),
            |part, other| {
                fs::remove_file(part).unwrap();
                std::os::unix::fs::symlink(other, part).unwrap();
            },
            |part, _| fs::remove_file(part).unwrap(),
        ];
        for swaps in others {
            writes(&part, "checked", 0o600);
            let checked = Checked {
                held: hold(&part).unwrap(),
                path: part.clone(),
            };
            let other = trial.0.join("other");
            writes(&other, "never checked", 0o600);
            swaps(&part, &other);
            assert!(install(checked, &place, &Restart::default()).is_err());
            assert_eq!(reads(&target), "old");
            assert!(restart_waiting().is_none(), "nothing starts");
            let _ = fs::remove_file(&part);
        }
    }

    #[test]
    fn what_else_has_the_name_is_neither_written_nor_deleted() {
        let trial = Trial::new();
        let (part, mine) = (folder(&trial).join("part"), trial.0.join("mine"));
        writes(&mine, "a file of the user", 0o600);
        std::os::unix::fs::symlink(&mine, &part).unwrap();
        assert!(create(&part).is_err());
        super::super::remove_unused(&part);
        assert!(fs::symlink_metadata(&part).unwrap().is_symlink());
        assert_eq!(reads(&mine), "a file of the user");
        // One that leads nowhere yet.
        fs::remove_file(&mine).unwrap();
        assert!(create(&part).is_err() && !mine.exists());

        fs::remove_file(&part).unwrap();
        fs::create_dir(&part).unwrap();
        assert!(create(&part).is_err());
        super::super::remove_unused(&part);
        assert!(part.is_dir());
    }

    /// Whatever its mode is. Farpane never made such a folder, so nothing in it is Farpane's.
    #[test]
    fn a_folder_that_others_get_into_is_not_used_and_keeps_its_files() {
        let trial = Trial::new();
        let (folder, elsewhere) = (trial.0.join(FOLDER), trial.0.join("elsewhere"));
        let part = folder.join("part");
        let stays = |why: &str| {
            super::super::remove_unused(&part);
            assert!(create(&part).is_err(), "{why}");
            assert_eq!(reads(&part), "a file of the user", "{why}");
        };
        fs::create_dir(&folder).unwrap();
        for mode in [0o755, 0o750, 0o770, 0o777, 0o701] {
            modes(&folder, mode);
            for file in [0o600, 0o700, 0o755, 0o644] {
                writes(&part, "a file of the user", file);
                stays(&format!("{mode:o} {file:o}"));
            }
        }
        // A link, also to a folder that only the user gets into.
        modes(&folder, 0o700);
        fs::rename(&folder, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
        stays("a link");
    }

    #[test]
    fn what_an_earlier_farpane_left_is_cleared_away() {
        let trial = Trial::new();
        // As a download leaves it, and as an installation does right before the end.
        for mode in [0o600, 0o700, 0o755] {
            let folder = folder(&trial);
            let part = folder.join("part");
            writes(&part, "of an earlier Farpane that was ended", mode);
            super::super::remove_unused(&part);
            assert!(!folder.exists(), "{mode:o}");
        }
    }

    /// Two that run from the same AppImage have the same name for the file.
    #[test]
    fn another_farpane_leaves_the_file_alone_until_it_is_in_place() {
        let trial = Trial::new();
        let folder = folder(&trial);
        let (part, ready) = (folder.join("part"), folder.join("ready"));
        writes(&part, "of an earlier Farpane that was ended", 0o600);
        let file = create(&part).expect("what is left behind goes");
        assert_eq!(reads(&part), "");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        // The other one starts, and then downloads too.
        let leaves = |path: &Path| {
            super::super::remove_unused(path);
            assert!(create(path).is_err());
            assert!(hold(path).is_err());
            assert!(is_at(&file, path));
        };
        leaves(&part);
        let held = finish(file.try_clone().unwrap(), &part, &ready).unwrap();
        leaves(&ready);
        // Farpane was ended before the installation.
        drop((held, file));
        super::super::remove_unused(&ready);
        assert!(!ready.exists());
    }

    #[test]
    fn a_folder_that_others_prepared_does_not_lead_the_probe_elsewhere() {
        let trial = Trial::new();
        let (mount, home) = (trial.0.join("mount"), trial.0.join("home"));
        fs::create_dir_all(&mount).unwrap();
        fs::create_dir_all(&home).unwrap();
        let (program, appimage) = (mount.join("farpane"), home.join("Farpane.AppImage"));
        writes(&program, "program", 0o755);
        writes(&appimage, "old", 0o755);
        let place = || {
            let (appimage, mount) = (appimage.as_os_str(), mount.as_os_str());
            place_of(Some(appimage), Some(mount), &program)
        };
        let (folder, elsewhere) = (home.join(FOLDER), trial.0.join("elsewhere"));
        std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
        assert_eq!(place(), None);
        assert!(!elsewhere.exists());
        fs::remove_file(&folder).unwrap();
        fs::create_dir(&folder).unwrap();
        modes(&folder, 0o777);
        assert_eq!(place(), None);
        assert!(folder.exists(), "it is not Farpane's");
        // One that was left behind, and one that another Farpane has just now.
        modes(&folder, 0o700);
        assert!(place().is_some() && !folder.exists());
        let part = folder.join("part");
        let _other = create(&part).unwrap();
        assert!(place().is_some() && part.exists());
    }
}
