//! One Farpane for each settings folder. Two would each save the whole list of Macs,
//! and the last one to do so would undo what the other did.
//!
//! The first one listens on a pipe, and nobody else can have that as long as it does.
//! So whoever has the pipe may write the settings. A later Farpane, which a shortcut or
//! the taskbar's list starts, hands its command line over there and ends. The pipe is in
//! `instance/windows.rs`. On Linux a lock on a file says who is first, and a socket takes
//! the command line: see `instance/unix.rs`.

use std::io::{self, BufRead as _, BufReader, Read};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Receiver;

use crate::message_box::{self, Asks};
use crate::words::{SYSTEM, TASKS};

#[cfg_attr(windows, path = "instance/windows.rs", allow(unsafe_code))]
#[cfg_attr(not(windows), path = "instance/unix.rs")]
mod system;
pub use system::show_running;
use system::{Listening, Name, Refused, ask, listen, pipe_name, serve};

#[cfg(test)]
mod trial;

/// The other one can be about to end, or be busy with a third.
const AGAIN: Duration = Duration::from_millis(100);
/// How long the other one may take to answer before the user is told.
const ANSWER: Duration = Duration::from_secs(5);
/// How often to look whether it has.
const LOOK: Duration = Duration::from_millis(10);
/// Longer than any command line.
const MOST_BYTES: u64 = 70_000;

/// FNV-1a, for the name to listen at. The same in every version, and nobody gains from two
/// that are equal.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What a later Farpane was started with.
pub struct Request {
    pub args: Vec<String>,
    /// The other one ends once it hears this, and waits until then. If this is dropped
    /// instead, it looks again for who has the pipe.
    pub taken: mpsc::Sender<()>,
}

/// Why this one does not open, which only the user can change.
#[derive(Debug, PartialEq)]
enum Trouble {
    /// The first one has the pipe, and does not answer.
    NoAnswer,
    /// Nobody has the pipe, and Windows does not make it, for this reason.
    NoPipe(String),
    /// It was started for a link that cannot be used.
    BadLink,
    /// Windows does not say where a program may keep its files.
    NoFolder,
}

/// What later ones ask for, if this is the first Farpane for `folder`. Otherwise the
/// first one has taken `args`, or the user knows why this one does not open. Then this
/// one has nothing left to do.
pub fn first(folder: &Path, args: &[String]) -> Option<Receiver<Request>> {
    first_or(folder, args, ANSWER, listen, tell)
}

/// The same, with how long to wait before `tell` tells the user, and with what makes the
/// pipe. This one ends when `tell` returns.
fn first_or(
    folder: &Path,
    args: &[String],
    patience: Duration,
    listen: impl Fn(&Name) -> Result<Listening, Refused>,
    tell: impl Fn(Trouble) + Clone + Send + 'static,
) -> Option<Receiver<Request>> {
    let name = pipe_name(folder);
    let mut told = Told {
        at: Instant::now() + patience,
        tell: Some(tell.clone()),
        seen: None,
    };
    // Since when nobody has had the pipe.
    let mut free = None;
    loop {
        let refused = match listen(&name) {
            Ok(pipe) => return Some(serve_later_ones(pipe)),
            Err(error) => error,
        };
        match hand_over(&name, args, &mut told) {
            Ok(()) => return None,
            // Nobody has the pipe, and Windows does not let this one have it either.
            // Without it another one could open too and write the settings.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // So nobody is late with an answer.
                told.at = Instant::now() + patience;
                if free.get_or_insert_with(Instant::now).elapsed() > patience {
                    tell(Trouble::NoPipe(refused.message()));
                    return None;
                }
            }
            // It has just ended, or is busy with a third.
            Err(_) if told.is_seen(Duration::ZERO) => return None,
            Err(_) => free = None,
        }
        thread::sleep(AGAIN);
    }
}

fn serve_later_ones(pipe: Listening) -> Receiver<Request> {
    let (sender, requests) = async_channel::unbounded();
    thread::spawn(move || serve(pipe, &sender));
    requests
}

/// Tells the user once that the other one does not answer.
struct Told<F> {
    at: Instant,
    tell: Option<F>,
    /// Closed once the user has seen it.
    seen: Option<mpsc::Receiver<()>>,
}

impl<F: Fn(Trouble) + Send + 'static> Told<F> {
    /// Waits for this long, and says whether the user has seen it by then.
    fn is_seen(&mut self, wait: Duration) -> bool {
        if Instant::now() >= self.at
            && let Some(tell) = self.tell.take()
        {
            let (open, seen) = mpsc::channel::<()>();
            self.seen = Some(seen);
            thread::spawn(move || {
                tell(Trouble::NoAnswer);
                drop(open);
            });
        }
        match &self.seen {
            Some(seen) => seen.recv_timeout(wait) == Err(mpsc::RecvTimeoutError::Disconnected),
            None => {
                thread::sleep(wait);
                false
            }
        }
    }
}

/// For a link that Windows started Farpane with and that nothing can be done with.
pub fn refuse_link() {
    tell(Trouble::BadLink);
}

/// For a start that has nowhere to keep the saved Macs. Any other place could be one that
/// others can read, or a new one each time.
pub fn refuse_without_folder() {
    tell(Trouble::NoFolder);
}

fn tell(trouble: Trouble) {
    let text = match trouble {
        Trouble::NoFolder => format!(
            "Farpane could not open, as {SYSTEM} did not say where it can keep your Macs. \
             Restart {SYSTEM}, or name a folder with --folder."
        ),
        Trouble::BadLink => "Farpane cannot use that link.".to_owned(),
        Trouble::NoAnswer => format!(
            "Farpane is already open, but it does not answer. If it stays like this, end it \
             in {TASKS} and start it again."
        ),
        Trouble::NoPipe(why) => format!(
            "Farpane could not open, as {SYSTEM} did not let it protect its settings. Start it \
             again. If that does not help, restart {SYSTEM}.\n\n{why}"
        ),
    };
    message_box::show(&text, Asks::Nothing);
}

fn read(pipe: impl Read) -> Option<Vec<String>> {
    let mut line = String::new();
    let mut from = BufReader::new(pipe.take(MOST_BYTES));
    from.read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// Has the first one do what this one was started for. Also returns once the user has
/// been told that it does not answer. It is never asked twice, as it may still do it.
fn hand_over<F: Fn(Trouble) + Send + 'static>(
    name: &Name,
    args: &[String],
    told: &mut Told<F>,
) -> io::Result<()> {
    let mut line = serde_json::to_vec(args)?;
    line.push(b'\n');
    let (sender, answer) = mpsc::channel();
    let name = name.to_owned();
    // On a thread of its own, as each step can take as long as the other one hangs.
    thread::spawn(move || {
        let _ = sender.send(ask(&name, &line));
    });
    loop {
        // An error means that the other one has ended before it did anything.
        match answer.try_recv() {
            Ok(answer) => return answer,
            Err(_) if told.is_seen(LOOK) => return Ok(()),
            Err(_) => {}
        }
    }
}

/// This one takes no more. Whoever still waits for an answer goes on by itself.
pub fn end(requests: &Receiver<Request>) {
    requests.close();
    while requests.try_recv().is_ok() {}
}
