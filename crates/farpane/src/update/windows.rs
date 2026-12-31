//! Windows: an installed Farpane runs the newer installer, which waits for this one to
//! end, installs over it and starts it again. See `installer/farpane.iss`.

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use super::{Checked, Place, Restart, Started};

/// `FILE_SHARE_READ`: others can read and run the file, and not change or delete it.
const SHARE_READ: u32 = 1;

/// Antivirus looks at a file as it is closed, and holds it for a moment.
const HELD_FOR: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_millis(100);
/// How long Setup may take to say that it runs. Its program is looked at by antivirus
/// first, which is slow for a new one.
const STARTS_WITHIN: Duration = Duration::from_secs(60);

/// Do `what` again for a moment while another program still has the file.
fn once_let_go<T>(mut what: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let began = Instant::now();
    loop {
        match what() {
            // ERROR_ACCESS_DENIED and ERROR_SHARING_VIOLATION.
            Err(error)
                if matches!(error.raw_os_error(), Some(5 | 32)) && began.elapsed() < HELD_FOR =>
            {
                thread::sleep(AGAIN);
            }
            done => return done,
        }
    }
}

pub fn options() -> OpenOptions {
    OpenOptions::new()
}

/// The file that an update is written to, for this Farpane alone. The folder is that of the
/// settings, which only one Farpane has at a time.
pub fn create(part: &Path) -> io::Result<File> {
    if let Some(folder) = part.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut options = options();
    let file = options.read(true).write(true).create(true).truncate(false);
    let file = file.open(part)?;
    match file.try_lock() {
        Ok(()) => file.set_len(0).map(|()| file),
        Err(TryLockError::WouldBlock) => Err(io::ErrorKind::WouldBlock.into()),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Windows deletes no file that is open.
pub fn remove(file: File, path: &Path) {
    drop(file);
    let _ = std::fs::remove_file(path);
}

/// The folder is that of the settings, where nobody else keeps a file of that name.
pub fn can_be_left(_: &File, _: &Path) -> bool {
    true
}

/// Who opens a file with [`hold`] keeps it where it is.
pub fn is_at(_: &File, _: &Path) -> bool {
    true
}

/// Give the file that arrived its final name, for which it must be closed. So nothing holds
/// it until it is checked again.
pub fn finish(file: File, part: &Path, ready: &Path) -> io::Result<Option<File>> {
    drop(file);
    once_let_go(|| std::fs::rename(part, ready))?;
    Ok(None)
}

/// Only a copy that the installer made has its uninstaller beside it. Another one would
/// be left as it is, and the installed one changed.
pub fn place(settings: &Path) -> Option<Place> {
    let program = std::env::current_exe().ok()?;
    program.parent()?.join("unins000.exe").is_file().then(|| {
        let folder = settings.join("update");
        Place {
            part: folder.join("Farpane-update.part"),
            ready: folder.join("Farpane-update.exe"),
            target: None,
        }
    })
}

pub fn hold(path: &Path) -> io::Result<File> {
    once_let_go(|| {
        OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ)
            .open(path)
    })
}

/// Start the installer. Farpane ends once Setup says that it runs, and Setup waits for
/// that. Windows can refuse a program that is not signed, and can also do so only at the
/// second program that Setup unpacks and runs, so a start alone says too little.
pub fn install(checked: Checked, place: &Place, restart: &Restart) -> io::Result<Option<Started>> {
    let started = place.ready.with_file_name("Farpane-update.started");
    let _ = std::fs::remove_file(&started);
    let mut setup = Command::new(&checked.path);
    setup.args(["/SILENT", "/SP-", "/NORESTART", "/UPDATE=1"]);
    // As Setup reads them: the quotes hold the spaces, and a backslash is only that. A
    // path cannot hold a quote.
    let mut with = |name: &str, path: &Path| {
        let mut option = OsString::from(format!("/{name}=\""));
        option.push(path);
        option.push("\"");
        setup.raw_arg(option);
    };
    with("READY", &started);
    if let Some(folder) = &restart.folder {
        with("FOLDER", folder);
    }
    Ok(Some(Box::new(move || {
        run(setup, &started, STARTS_WITHIN)?;
        // Until this process ends, when Windows itself holds the file that runs.
        std::mem::forget(checked.held);
        Ok(())
    })))
}

/// Run `setup`, and wait until it has made the file `started`.
fn run(mut setup: Command, started: &Path, within: Duration) -> io::Result<()> {
    let mut running = setup.spawn()?;
    let began = Instant::now();
    loop {
        if started.exists() {
            let _ = std::fs::remove_file(started);
            return Ok(());
        }
        if let Some(status) = running.try_wait()? {
            let ended = format!("Setup ended at once, with {status}");
            return Err(io::Error::other(ended));
        }
        if began.elapsed() > within {
            let _ = running.kill();
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(AGAIN);
    }
}

/// The installer starts the new one.
pub fn restart_waiting() -> Option<Command> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::Trial;

    #[test]
    fn a_file_that_another_program_holds_for_a_moment_is_still_renamed() {
        let trial = Trial::new();
        let (part, ready) = (trial.0.join("part"), trial.0.join("ready"));
        std::fs::write(&part, "all of it").unwrap();
        let held = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&part)
            .unwrap();
        let lets_go = thread::spawn(move || {
            thread::sleep(3 * AGAIN);
            drop(held);
        });
        // Of another file, as this one is held by the test.
        let any = File::create(trial.0.join("any")).unwrap();
        assert!(finish(any, &part, &ready).unwrap().is_none());
        lets_go.join().unwrap();
        assert_eq!(std::fs::read_to_string(ready).unwrap(), "all of it");
    }

    /// A command of Windows in the place of Setup.
    fn command(line: &str) -> Command {
        let mut command = Command::new("cmd.exe");
        command.args(["/d", "/c"]).raw_arg(line);
        command
    }

    #[test]
    fn farpane_goes_on_unless_setup_says_that_it_runs() {
        let trial = Trial::new();
        let started = trial.0.join("started");
        let within = Duration::from_secs(20);
        // It cannot be started at all, as a blocked program.
        let blocked = Command::new(trial.0.join("nothing.exe"));
        assert!(run(blocked, &started, within).is_err());
        // It ends before it says anything, as when its second program is blocked.
        let ended = run(command("exit 4551"), &started, within);
        assert!(ended.unwrap_err().to_string().contains("4551"));
        // It hangs.
        let hangs = command("ping -n 30 127.0.0.1 >nul");
        let timed_out = run(hangs, &started, Duration::from_millis(500)).unwrap_err();
        assert_eq!(timed_out.kind(), io::ErrorKind::TimedOut);
        // It says that it runs.
        let says = command(&format!(
            "type nul > \"{}\" & ping -n 3 127.0.0.1 >nul",
            started.display()
        ));
        run(says, &started, within).unwrap();
        assert!(!started.exists());
    }
}
