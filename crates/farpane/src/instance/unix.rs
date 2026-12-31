//! One Farpane for each settings folder, on Unix.
//!
//! A lock on a file in the folder says who is first, as the system lets go of it however
//! that one ends. The socket beside it only takes the command line of a later one, so a
//! socket that was left behind says nothing, and the next first one takes its place.

use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

use async_channel::Sender;

use super::{AGAIN, ANSWER, Request, read};
use crate::folders;

/// The longest path that a socket can have, with the zero that ends it.
const MOST_PATH: usize = 108;

/// Where the lock and the socket of one folder are.
#[derive(Debug, Clone)]
pub struct Name {
    folder: PathBuf,
    /// None if no place has a short enough path. Then a later one cannot be heard.
    socket: Option<PathBuf>,
}

impl Name {
    fn lock(&self) -> PathBuf {
        self.folder.join("instance.lock")
    }
}

/// The socket first, so that it is closed before the lock is let go.
pub struct Listening {
    socket: Option<UnixListener>,
    _lock: File,
}

/// Why this one could not be the first.
#[derive(Debug)]
pub struct Refused(String);

impl Refused {
    pub fn message(&self) -> String {
        self.0.clone()
    }
}

impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Self {
        Self(error.to_string())
    }
}

/// The same for each way to write the folder, and different for every other one.
pub fn pipe_name(folder: &Path) -> Name {
    // Only the user gets into what is new here.
    let _ = DirBuilder::new().recursive(true).mode(0o700).create(folder);
    let folder = PathBuf::from(folders::full_name(folder));
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    Name {
        socket: socket_of(&folder, runtime.filter(|path| path.is_absolute())),
        folder,
    }
}

/// In the folder, or for a long one where the desktop keeps sockets, which only this user
/// gets into. Never a folder that others can write to.
fn socket_of(folder: &Path, runtime: Option<PathBuf>) -> Option<PathBuf> {
    let fits = |path: &PathBuf| path.as_os_str().len() < MOST_PATH;
    let here = folder.join("instance.sock");
    if fits(&here) {
        return Some(here);
    }
    let hash = super::hash(folder.as_os_str().as_bytes());
    let short = runtime?.join(format!("farpane-{hash:016x}.sock"));
    fits(&short).then_some(short)
}

fn lock_file(name: &Name) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(name.lock())
}

pub fn listen(name: &Name) -> Result<Listening, Refused> {
    let lock = lock_file(name)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(Refused("another Farpane has it".into())),
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    let socket = match &name.socket {
        Some(path) => {
            // Whoever made it has ended, or it would still have the lock.
            match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
            let socket = UnixListener::bind(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            Some(socket)
        }
        None => None,
    };
    Ok(Listening {
        socket,
        _lock: lock,
    })
}

/// Takes in one after another, until nobody wants to know of them any more.
pub fn serve(listening: Listening, requests: &Sender<Request>) {
    let Some(socket) = &listening.socket else {
        while !requests.is_closed() {
            thread::sleep(AGAIN);
        }
        return;
    };
    for stream in socket.incoming() {
        let Ok(mut stream) = stream else {
            thread::sleep(AGAIN);
            continue;
        };
        // One that says nothing must not keep the others waiting.
        let _ = stream.set_read_timeout(Some(ANSWER));
        let Some(args) = read(&stream) else {
            continue;
        };
        let (taken, answer) = mpsc::channel();
        if requests.try_send(Request { args, taken }).is_err() {
            // This one is about to end. Letting go of both has the other go on.
            return;
        }
        // However long it takes. The request is done only once.
        if answer.recv().is_ok() {
            let _ = stream.write_all(&[1]);
        }
    }
}

/// Sends the command line to the first one, and waits until it has taken it.
pub fn ask(name: &Name, line: &[u8]) -> io::Result<()> {
    let connected = match &name.socket {
        Some(path) => UnixStream::connect(path),
        None => Err(io::ErrorKind::NotFound.into()),
    };
    let mut stream = connected.map_err(|error| {
        // Without a socket, but with someone who has the lock, the first one is there
        // and does not answer. Only without one can this one not be had at all.
        let held = lock_file(name)
            .is_ok_and(|lock| matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
        match held {
            true => io::ErrorKind::ConnectionRefused.into(),
            false => error,
        }
    })?;
    stream.write_all(line)?;
    stream.read_exact(&mut [0])
}

/// Linux has no installer that would have to know.
pub fn show_running() {}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::trial::{aside, next, start, within};
    use super::super::{Trouble, end, first_or};
    use super::*;
    use crate::folders::Trial;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_later_one_hands_its_command_line_to_the_first() {
        let trial = Trial::new();
        let folder = trial.0.join("one");
        let requests = start(&folder, &[]).expect("the first");
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&folder.join("instance.sock")), 0o600);
        assert_eq!(mode(&folder.join("instance.lock")), 0o600);
        let args = ["--connect".to_owned(), "a \"b\"\nZoë".to_owned()];
        // However the folder is written.
        let link = trial.0.join("link");
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        for (folder, args) in [(folder.clone(), args.to_vec()), (link, Vec::new())] {
            let asked = args.clone();
            let later = aside(move || start(&folder, &asked).is_none());
            let request = next(&requests, "the request");
            assert_eq!(request.args, args);
            request.taken.send(()).unwrap();
            assert!(within(&later, "the later one's end"));
        }
        // Another folder is another Farpane.
        assert!(start(&trial.0.join("other"), &[]).is_some());

        // One that comes and leaves without a word does not end it.
        for _ in 0..3 {
            let _ = UnixStream::connect(folder.join("instance.sock"));
        }
        thread::sleep(3 * AGAIN);
        assert!(
            listen(&pipe_name(&folder)).is_err(),
            "it still has the lock"
        );

        // The first one ends, and takes no more. So a later one goes on by itself.
        drop(requests);
        let later = {
            let folder = folder.clone();
            aside(move || start(&folder, &args).is_some())
        };
        assert!(within(&later, "the next one"));
    }

    #[test]
    fn one_that_answers_late_stays_the_only_one_and_is_asked_once() {
        let trial = Trial::new();
        let folder = trial.0.join("one");
        let requests = start(&folder, &[]).expect("the first");
        let (telling, told) = mpsc::channel();
        let later = {
            let folder = folder.clone();
            aside(move || {
                let tell = move |trouble| {
                    let _ = telling.send(trouble);
                };
                let short = Duration::from_millis(200);
                first_or(&folder, &["late".into()], short, listen, tell).is_none()
            })
        };
        assert_eq!(within(&told, "a word to the user"), Trouble::NoAnswer);
        assert!(within(&later, "the end once the user knows"));
        assert_eq!(next(&requests, "its request").args, ["late"]);
        assert!(requests.is_empty(), "nothing is asked twice");
    }

    #[test]
    fn one_that_cannot_have_the_lock_does_not_open() {
        let trial = Trial::new();
        let (telling, told) = mpsc::channel();
        let folder = trial.0.clone();
        let opened = aside(move || {
            let refuse = |_: &Name| Err(Refused("made up".into()));
            let tell = move |trouble| telling.send(trouble).unwrap();
            first_or(&folder, &[], Duration::from_millis(200), refuse, tell).is_some()
        });
        assert!(!within(&opened, "the end without a lock"));
        let told = within(&told, "a word to the user");
        assert_eq!(told, Trouble::NoPipe("made up".into()));
        assert!(
            start(&trial.0, &[]).is_some(),
            "the only one that may write"
        );
    }

    #[test]
    fn a_socket_that_was_left_behind_does_not_keep_the_next_one_out() {
        let trial = Trial::new();
        // As after a crash: the socket is there, and nobody has the lock.
        drop(UnixListener::bind(trial.0.join("instance.sock")).unwrap());
        let requests = start(&trial.0, &[]).expect("the first");
        let later = {
            let folder = trial.0.clone();
            aside(move || start(&folder, &["next".into()]).is_none())
        };
        next(&requests, "the request").taken.send(()).unwrap();
        assert!(within(&later, "the later one's end"));
        end(&requests);
    }

    #[test]
    fn a_folder_with_a_long_path_keeps_its_socket_where_only_this_user_gets_in() {
        let long = PathBuf::from(format!("/{}", "a".repeat(120)));
        let runtime = socket_of(&long, Some("/run/user/1000".into())).unwrap();
        assert!(runtime.starts_with("/run/user/1000"));
        assert_ne!(
            socket_of(&long.join("other"), Some("/run/user/1000".into())),
            Some(runtime)
        );
        assert_eq!(socket_of(&long, None), None);

        // Then the lock alone keeps a second one out.
        let trial = Trial::new();
        let name = Name {
            folder: trial.0.clone(),
            socket: None,
        };
        let first = listen(&name).expect("the first");
        assert!(listen(&name).is_err());
        let refused = ask(&name, b"[]\n").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
        drop(first);
        assert!(listen(&name).is_ok());
    }
}
