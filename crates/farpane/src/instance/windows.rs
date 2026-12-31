//! One Farpane for each settings folder, on Windows: a named pipe that only the first one
//! has, and that takes the command line of a later one.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
use std::path::Path;
use std::sync::mpsc;
use std::thread;

use async_channel::Sender;
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::{Error, HSTRING, w};

use super::{AGAIN, Request, read};

/// What later ones find the first one by.
pub type Name = str;
/// What the first one holds.
pub type Listening = File;
/// Why it could not have that.
pub type Refused = windows::core::Error;

/// The same for each way to write the folder, and different for every other one.
pub fn pipe_name(folder: &Path) -> String {
    let folder = crate::folders::full_name(folder).to_lowercase();
    let hash = super::hash(folder.as_bytes());
    format!(r"\\.\pipe\Farpane-{hash:016x}")
}

/// A pipe that only this process has. By Windows' defaults, other users of this PC
/// cannot write to it, and other PCs do not get to it.
pub fn listen(name: &str) -> windows::core::Result<File> {
    // SAFETY: The name outlives the call.
    let pipe = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            None,
        )
    };
    if pipe.is_invalid() {
        return Err(Error::from_thread());
    }
    // SAFETY: The handle is new, and only the file has it.
    Ok(unsafe { File::from_raw_handle(pipe.0) })
}

/// Takes in one after another, until nobody wants to know of them any more. The pipe
/// stays open until then, whatever goes wrong, as it says that this one is there.
pub fn serve(pipe: File, requests: &Sender<Request>) {
    let handle = HANDLE(pipe.as_raw_handle());
    loop {
        // SAFETY: The pipe is open as long as `pipe`, and the call waits.
        let connected = unsafe { ConnectNamedPipe(handle, None) };
        let is_connected = match connected {
            Ok(()) => true,
            Err(error) => error.code() == ERROR_PIPE_CONNECTED.to_hresult(),
        };
        if !is_connected {
            // Such as one that has left again already.
            thread::sleep(AGAIN);
        } else if let Some(args) = read(&pipe) {
            let (taken, answer) = mpsc::channel();
            if requests.try_send(Request { args, taken }).is_err() {
                // This one is about to end. Closing the pipe has the other go on.
                return;
            }
            // However long it takes. The request is done only once.
            if answer.recv().is_ok() {
                let _ = (&pipe).write_all(&[1]);
                // Until the other one has read it.
                let _ = pipe.sync_all();
            }
        }
        // SAFETY: As above.
        let _ = unsafe { DisconnectNamedPipe(handle) };
    }
}

/// Sends the command line to the first one, and waits until it has taken it.
pub fn ask(name: &str, line: &[u8]) -> io::Result<()> {
    let mut pipe = OpenOptions::new().read(true).write(true).open(name)?;
    // Windows let the user's click bring this one to the front, and not the other.
    // SAFETY: It only passes that on.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    pipe.write_all(line)?;
    pipe.read_exact(&mut [0])
}

/// Shows the installer that Farpane runs, so that it asks the user to close it
/// and never ends a session itself. `installer/farpane.iss` has the same name.
pub fn show_running() {
    // SAFETY: It only makes a mutex. Windows closes it when Farpane ends.
    let _ = unsafe { CreateMutexW(None, false, w!("Farpane-is-running")) };
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::E_OUTOFMEMORY;

    use super::super::trial::{LONG, aside, next, start, within};
    use std::time::{Duration, Instant};

    use super::super::{AGAIN, LOOK, Trouble, end, first_or};
    use super::*;
    use crate::folders::Trial;

    #[test]
    fn a_later_one_hands_its_command_line_to_the_first() {
        let trial = Trial::new();
        let folder = trial.0.join("one");
        let requests = start(&folder, &[]).expect("the first");
        let args = ["--connect".to_owned(), "a \"b\"\nZoë".to_owned()];
        // However the folder is written.
        let other_way = folder.join("..").join(folder.file_name().unwrap());
        for (folder, args) in [(folder.clone(), args.to_vec()), (other_way, Vec::new())] {
            let asked = args.clone();
            let later = aside(move || start(&folder, &asked).is_none());
            let request = next(&requests, "the request");
            assert_eq!(request.args, args);
            request.taken.send(()).unwrap();
            assert!(within(&later, "the later one's end"));
        }

        // Another folder is another Farpane.
        let other = trial.0.join("other");
        assert!(start(&other, &[]).is_some());

        // One that comes and leaves without a word does not end it.
        for _ in 0..3 {
            let _ = OpenOptions::new().write(true).open(pipe_name(&folder));
        }
        thread::sleep(3 * AGAIN);
        let taken = listen(&pipe_name(&folder)).is_err();
        assert!(taken, "it still has the pipe");

        // The first one ends, and takes no more. So a later one goes on by itself.
        drop(requests);
        let later = {
            let folder = folder.clone();
            aside(move || start(&folder, &args).is_some())
        };
        assert!(within(&later, "the next one"));
    }

    /// The first one is busy for longer than a later one waits before it tells the user.
    #[test]
    fn one_that_answers_late_stays_the_only_one_and_is_asked_once() {
        let trial = Trial::new();
        let folder = trial.0.join("one");
        let requests = start(&folder, &[]).expect("the first");
        let short = Duration::from_millis(200);
        let (telling, told) = mpsc::channel();
        let (seen, sees) = mpsc::channel::<()>();
        let sees = std::sync::Arc::new(std::sync::Mutex::new(sees));
        let later = {
            let folder = folder.clone();
            aside(move || {
                let tell = move |trouble| {
                    let _ = telling.send(trouble);
                    // The user leaves the message open.
                    let _ = sees.lock().unwrap().recv();
                };
                first_or(&folder, &["late".into()], short, listen, tell).is_none()
            })
        };
        assert_eq!(within(&told, "a word to the user"), Trouble::NoAnswer);
        assert!(later.try_recv().is_err(), "it still waits for the answer");
        let request = next(&requests, "the late request");
        assert_eq!(request.args, ["late"]);
        request.taken.send(()).unwrap();
        assert!(within(&later, "the end once it was heard"));
        assert!(requests.is_empty(), "nothing is asked twice");
        drop(seen);

        // The user closes the message, and the first one never answers. The later one
        // ends all the same, and does not open.
        let later = {
            let folder = folder.clone();
            aside(move || first_or(&folder, &["never".into()], short, listen, |_| {}).is_none())
        };
        assert!(within(&later, "the end once the user knows"));
        assert_eq!(next(&requests, "its request").args, ["never"]);
        assert!(requests.is_empty());
    }

    /// The first one ends with a request that it has not looked at.
    #[test]
    fn a_later_one_takes_over_from_one_that_ends_without_an_answer() {
        let trial = Trial::new();
        let folder = trial.0.join("one");
        let requests = start(&folder, &[]).expect("the first");
        let later = {
            let folder = folder.clone();
            aside(move || start(&folder, &["next".into()]).is_some())
        };
        let began = Instant::now();
        while requests.is_empty() {
            assert!(began.elapsed() < LONG, "no request came");
            thread::sleep(LOOK);
        }
        end(&requests);
        assert!(within(&later, "the takeover"));
    }

    /// Windows makes no pipe for one, and then does for the next.
    #[test]
    fn one_that_cannot_have_the_pipe_does_not_open() {
        let trial = Trial::new();
        let folder = trial.0.join("one");
        let (telling, told) = mpsc::channel();
        let opened = {
            let folder = folder.clone();
            aside(move || {
                let refuse = |_: &str| Err(Error::from_hresult(E_OUTOFMEMORY));
                let tell = move |trouble| telling.send(trouble).unwrap();
                first_or(&folder, &[], Duration::from_millis(200), refuse, tell).is_some()
            })
        };
        assert!(!within(&opened, "the end without a pipe"));
        let told = within(&told, "a word to the user");
        assert!(matches!(told, Trouble::NoPipe(why) if !why.is_empty()));
        assert!(start(&folder, &[]).is_some(), "the only one that may write");
    }
}
