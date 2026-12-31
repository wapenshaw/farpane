//! Where a Linux desktop keeps the user's files, as the XDG rules say. The Windows side
//! is in `windows_folders.rs`.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::Context as _;

/// The folder that is used without `--folder`. None if the system does not say where.
pub fn usual() -> Option<PathBuf> {
    let base = data_home()?;
    Some(base.join("farpane"))
}

/// There was no earlier version on this system.
pub fn former() -> Option<PathBuf> {
    None
}

/// Only the Microsoft Store has a folder of its own for each package.
pub fn package() -> Option<String> {
    None
}

/// All the folders that may hold the user's own Macs. Also the place without
/// `XDG_DATA_HOME`, as a script that sets the variable to try something must not get at
/// the Macs that were saved without it.
pub fn real() -> Vec<PathBuf> {
    let without = home().map(|home| home.join(".local/share/farpane"));
    usual().into_iter().chain(without).collect()
}

/// Where `folder` would be once it is made. Windows works out a `..` from the text of a
/// path. Unix asks for the folder before it, and fails if that one is not there yet, which
/// must not make a real folder look like another one.
pub fn full(folder: &Path) -> Option<PathBuf> {
    let mut full = PathBuf::new();
    for part in std::path::absolute(folder).ok()?.components() {
        match part {
            Component::ParentDir => {
                full.pop();
            }
            part => full.push(part),
        }
        if let Ok(real) = full.canonicalize() {
            full = real;
        }
    }
    Some(full)
}

/// Unix takes names in another case for another folder.
pub fn in_one_case(name: String) -> String {
    name
}

/// The user's own folder.
pub fn home() -> Option<PathBuf> {
    env::home_dir().filter(|home| home.is_absolute())
}

/// Where programs keep what is their own, for this account on this PC.
pub fn data_home() -> Option<PathBuf> {
    data_home_of(env::var_os("XDG_DATA_HOME"), home())
}

/// The rules say to pass over a value that is not a whole path.
fn data_home_of(set: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    let set = set.map(PathBuf::from).filter(|path| path.is_absolute());
    set.or_else(|| Some(home?.join(".local/share")))
}

/// The same as [`data_home`], for what both systems ask of it.
pub fn local_app_data() -> anyhow::Result<PathBuf> {
    data_home().context("the system did not say where programs keep their files")
}

/// The folder for screenshots, which the desktop has inside the one for pictures. It may
/// not exist yet.
pub fn screenshots() -> anyhow::Result<PathBuf> {
    let pictures = user_folder("XDG_PICTURES_DIR", "Pictures")
        .context("the system did not say where screenshots go")?;
    Ok(pictures.join("Screenshots"))
}

/// The folder for what comes from elsewhere, likewise.
pub fn downloads() -> anyhow::Result<PathBuf> {
    user_folder("XDG_DOWNLOAD_DIR", "Downloads")
        .context("the system did not say where downloads go")
}

/// Where a save dialog for a document starts.
pub fn documents() -> PathBuf {
    user_folder("XDG_DOCUMENTS_DIR", "Documents").unwrap_or_default()
}

fn user_folder(key: &str, usual: &str) -> Option<PathBuf> {
    let home = home()?;
    let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let config = config.filter(|path| path.is_absolute());
    let config = config.unwrap_or_else(|| home.join(".config"));
    let dirs = fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    Some(named_in(&dirs, key, &home).unwrap_or_else(|| home.join(usual)))
}

/// What `user-dirs.dirs` has for `key`, such as `XDG_DOWNLOAD_DIR="$HOME/Downloads"`.
/// The home folder itself stands for "none".
fn named_in(dirs: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let line = dirs.lines().rev().find_map(|line| {
        let value = line
            .trim()
            .strip_prefix(key)?
            .trim_start()
            .strip_prefix('=')?;
        value.trim().strip_prefix('"')?.strip_suffix('"')
    })?;
    let path = match line.strip_prefix("$HOME/") {
        Some(below) => home.join(below),
        None => PathBuf::from(line),
    };
    (path.is_absolute() && path != home).then_some(path)
}

/// The kind of a failure to show a file that may go into a log.
pub fn code(error: &io::Error) -> io::ErrorKind {
    error.kind()
}

/// Open the folder of this file with the desktop's own file manager. It can take a while.
pub fn show(path: &Path) -> io::Result<()> {
    if !path.exists() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let status = Command::new("xdg-open")
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    match status.success() {
        true => Ok(()),
        false => Err(io::ErrorKind::Other.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_folder_is_the_named_one_only_if_that_is_a_whole_path() {
        let home = || Some(PathBuf::from("/home/someone"));
        let usual = Some(PathBuf::from("/home/someone/.local/share"));
        let of = |set: &str| data_home_of(Some(set.into()), home());
        assert_eq!(of("/elsewhere"), Some("/elsewhere".into()));
        assert_eq!(of("elsewhere"), usual);
        assert_eq!(of(""), usual);
        assert_eq!(data_home_of(None, home()), usual);
        assert_eq!(data_home_of(None, None), None);
    }

    #[test]
    fn a_folder_of_the_user_is_read_as_the_desktop_wrote_it() {
        let home = Path::new("/home/someone");
        let dirs = "# as written by the desktop\n\
                    XDG_DOWNLOAD_DIR=\"$HOME/Loads\"\n\
                    XDG_PICTURES_DIR=\"/pictures\"\n\
                    XDG_DOCUMENTS_DIR=\"$HOME/\"\n";
        let named = |key| named_in(dirs, key, home);
        assert_eq!(
            named("XDG_DOWNLOAD_DIR"),
            Some("/home/someone/Loads".into())
        );
        assert_eq!(named("XDG_PICTURES_DIR"), Some("/pictures".into()));
        assert_eq!(named("XDG_DOCUMENTS_DIR"), None);
        assert_eq!(named("XDG_MUSIC_DIR"), None);
    }

    #[test]
    fn a_file_that_is_gone_is_not_shown() {
        let gone = env::temp_dir()
            .join("farpane no such folder")
            .join("ä b.png");
        assert!(show(&gone).is_err());
    }
}
