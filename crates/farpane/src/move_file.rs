//! Moves a finished file into place in one step, also where no file may be there yet,
//! which Rust cannot ask of a rename.

use std::fs::{self, File};
use std::io;
use std::path::Path;

#[cfg(windows)]
use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
#[cfg(windows)]
use windows::core::HSTRING;

/// Both are on the same drive. Without `replace` it fails with `AlreadyExists` and
/// leaves what is there.
#[cfg(windows)]
pub fn move_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    let (from, to) = (HSTRING::from(from), HSTRING::from(to));
    let mut how = MOVEFILE_WRITE_THROUGH;
    if replace {
        how |= MOVEFILE_REPLACE_EXISTING;
    }
    // SAFETY: Both paths are ended by a zero and outlive the call.
    let moved = unsafe { MoveFileExW(&from, &to, how) };
    // The error wraps Windows' own number, which is what `io` knows the kinds of.
    moved.map_err(|error| io::Error::from_raw_os_error(error.code().0 & 0xFFFF))
}

#[cfg(not(windows))]
pub fn move_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if replace {
        fs::rename(from, to)?;
    } else {
        // A rename would replace what is there. A second name for the file is refused
        // then, in the same step that would make it. A file system without such names,
        // such as FAT, refuses too, and nothing is moved there.
        fs::hard_link(from, to)?;
        fs::remove_file(from)?;
    }
    // Only now is the new name sure to be there after a power cut. The file is in place
    // whatever comes of this, so a failure is not one of the move.
    if let Some(folder) = to.parent().filter(|folder| !folder.as_os_str().is_empty()) {
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
    }
    Ok(())
}

/// Has `fill` write a file beside `path`, and moves it there only once it is whole. So
/// `path` has all of it, or is as it was.
pub fn write_whole(
    path: &Path,
    replace: bool,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    // The full name also works where the path is long.
    let folder = folder.unwrap_or(Path::new("."));
    // Not every drive can tell the full name.
    let full = folder.canonicalize();
    let folder = full.or_else(|_| std::path::absolute(folder))?;
    let new = folder.join(format!(".farpane-{:016x}.tmp", rand::random::<u64>()));
    let mut file = File::create_new(&new)?;
    let filled = fill(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let placed = filled.and_then(|()| move_file(&new, &folder.join(name), replace));
    if placed.is_err() {
        let _ = fs::remove_file(&new);
    }
    placed
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use crate::folders::Trial;

    #[test]
    fn without_replacing_what_is_there_stays_and_so_does_what_was_to_go() {
        let trial = Trial::new();
        let (from, to) = (trial.0.join("new"), trial.0.join("old"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();
        let error = move_file(&from, &to, false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&to).unwrap(), "old");
        assert_eq!(fs::read_to_string(&from).unwrap(), "new");

        move_file(&from, &to, true).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        move_file(&to, &from, false).unwrap();
        assert_eq!(Trial::names(&trial.0), ["new"]);
    }
}
