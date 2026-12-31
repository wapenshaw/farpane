//! Runs Gate A's steps in order over one connection and records each result.

use std::fmt;
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::updates::{self, Event};
use farpane_protocol::frame::Frame;
use farpane_protocol::messages;
use farpane_protocol::signin::Method;
use farpane_protocol::srp::SessionKey;
use farpane_session::connect::{Clear, Config, Encrypted, Writer, describe};

/// Whoever is watching the Mac while the probe runs.
pub trait Operator {
    fn say(&mut self, line: &str);
    /// Ask a yes or no question. `None` means nobody can tell.
    fn ask(&mut self, question: &str) -> Option<bool>;
    /// Keep the frame and return where it went.
    fn save(&mut self, frame: &Frame) -> anyhow::Result<String>;
    /// Whether the probe may move the Mac's pointer.
    fn allows_input(&self) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Passed(String),
    Failed(String),
    /// The step ran, but nothing confirmed its effect.
    Unconfirmed(String),
    NotRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Passed,
    Failed,
    Incomplete,
}

pub const SIGN_IN: usize = 0;
pub const ENCRYPTION: usize = 1;
pub const FRAME: usize = 2;
pub const INPUT: usize = 3;
pub const PROTECTED_INPUT: usize = 4;

const STEPS: [&str; 5] = [
    "SRP sign-in, Mac's proof checked",
    "Encryption started with the SRP key",
    "Lossless frame received",
    "Input over the encrypted connection",
    "Protected input event",
];

#[derive(Debug)]
pub struct Report {
    pub outcomes: [Outcome; STEPS.len()],
    pub notes: Vec<String>,
    /// Sign-in failed after the password proof was sent, so the Mac may have
    /// counted a failed login.
    pub failed_login: bool,
}

impl Report {
    pub fn verdict(&self) -> Verdict {
        verdict(&self.outcomes)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_steps(f, &STEPS, &self.outcomes, &self.notes)?;
        writeln!(f, "Gate A with this sign-in: {}", self.verdict())
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Verdict::Passed => "PASSED",
            Verdict::Failed => "FAILED",
            Verdict::Incomplete => "INCOMPLETE",
        })
    }
}

pub(crate) fn verdict(outcomes: &[Outcome]) -> Verdict {
    let any = |test: fn(&Outcome) -> bool| outcomes.iter().any(test);
    if any(|outcome| matches!(outcome, Outcome::Failed(_))) {
        Verdict::Failed
    } else if any(|outcome| !matches!(outcome, Outcome::Passed(_))) {
        Verdict::Incomplete
    } else {
        Verdict::Passed
    }
}

pub(crate) fn write_steps(
    f: &mut fmt::Formatter<'_>,
    steps: &[&str],
    outcomes: &[Outcome],
    notes: &[String],
) -> fmt::Result {
    for (step, outcome) in steps.iter().zip(outcomes) {
        let (label, detail) = match outcome {
            Outcome::Passed(detail) => ("PASS", detail.as_str()),
            Outcome::Failed(detail) => ("FAIL", detail.as_str()),
            Outcome::Unconfirmed(detail) => ("UNCONFIRMED", detail.as_str()),
            Outcome::NotRun => ("NOT RUN", ""),
        };
        write!(f, "{label:<12} {step}")?;
        if !detail.is_empty() {
            write!(f, ": {detail}")?;
        }
        writeln!(f)?;
    }
    for note in notes {
        writeln!(f, "  - {note}")?;
    }
    Ok(())
}

/// Try each sign-in in turn, but stop after a failed login. The next one would
/// send the same password and could help lock the account. Returns the reports
/// so far, in the order of `methods`.
pub fn run_each(
    methods: &[Method],
    mut attempt: impl FnMut(Method) -> anyhow::Result<Report>,
) -> anyhow::Result<Vec<Report>> {
    let mut reports = Vec::new();
    for &method in methods {
        let report = attempt(method)?;
        let stop = report.failed_login;
        reports.push(report);
        if stop {
            break;
        }
    }
    Ok(reports)
}

pub fn run(stream: TcpStream, config: &Config, operator: &mut dyn Operator) -> Report {
    let mut report = Report {
        outcomes: [const { Outcome::NotRun }; STEPS.len()],
        notes: Vec::new(),
        failed_login: false,
    };
    let run = |stream| steps(stream, config, operator, &mut report);
    if let Err((step, error)) = then_shut(stream, run) {
        report.outcomes[step] = Outcome::Failed(explain(&error));
    }
    report
}

/// Runs this with the connection, and ends it whatever comes of that. This ends the thread
/// that reads as well as the session, and the Mac puts its own screens back then.
pub(crate) fn then_shut<T>(stream: TcpStream, run: impl FnOnce(TcpStream) -> T) -> T {
    let closer = stream.try_clone();
    let done = run(stream);
    if let Ok(stream) = closer {
        let _ = stream.shutdown(Shutdown::Both);
    }
    done
}

/// Signs in. `failed_login` says whether the Mac may count that as a failed login, after
/// which nothing may try again.
pub(crate) fn sign_in(
    stream: TcpStream,
    config: &Config,
    failed_login: &mut bool,
    note: &mut dyn FnMut(String),
) -> anyhow::Result<(Clear, SessionKey)> {
    let mut clear = Clear::new(stream, config.patience)?;
    let signed_in = clear.sign_in(config, note);
    *failed_login = signed_in.is_err() && clear.proof_sent;
    Ok((clear, signed_in?))
}

/// Signs in and encrypts.
pub(crate) fn open(
    stream: TcpStream,
    config: &Config,
    failed_login: &mut bool,
    note: &mut dyn FnMut(String),
) -> anyhow::Result<Encrypted> {
    let (clear, session_key) = sign_in(stream, config, failed_login, note)?;
    clear.encrypt(&session_key, config.patience, note)
}

pub(crate) fn explain(error: &anyhow::Error) -> String {
    match error.root_cause().downcast_ref::<std::io::Error>() {
        Some(cause) if error.chain().count() > 1 => format!("{} while {error}", describe(cause)),
        Some(cause) => describe(cause),
        None => format!("{error:#}"),
    }
}

/// Every step returns its own index with an error, so the report names the step
/// that broke.
fn steps(
    stream: TcpStream,
    config: &Config,
    operator: &mut dyn Operator,
    report: &mut Report,
) -> Result<(), (usize, anyhow::Error)> {
    let at = |step: usize| move |error: anyhow::Error| (step, error);
    let Report {
        outcomes,
        notes,
        failed_login,
    } = report;
    let note = &mut |line: String| {
        operator.say(&line);
        notes.push(line);
    };

    let (clear, session_key) = sign_in(stream, config, failed_login, note).map_err(at(SIGN_IN))?;
    outcomes[SIGN_IN] = Outcome::Passed(String::new());

    let encrypted = clear
        .encrypt(&session_key, config.patience, note)
        .map_err(at(ENCRYPTION))?;
    let mut session = Session::start(encrypted, config.patience);
    // The key is only known to be right once the Mac's first record checks out.
    session.open().map_err(at(ENCRYPTION))?;
    outcomes[ENCRYPTION] = Outcome::Passed(String::new());

    let frame = session.first_frame().map_err(at(FRAME))?;
    let (width, height) = frame.size();
    let size = format!("{width}x{height}");
    let saved = operator.save(&frame).map_err(at(FRAME))?;
    outcomes[FRAME] = if frame.is_blank() {
        Outcome::Unconfirmed(format!(
            "{size}, but it is a single colour. Wake the display and run again"
        ))
    } else {
        let question = format!("Saved {saved}. Does it match the Mac's screen exactly?");
        match operator.ask(&question) {
            Some(true) => Outcome::Passed(size),
            Some(false) => Outcome::Failed(format!("{size} decoded but does not match")),
            None => Outcome::Unconfirmed(format!("{size} decoded, not compared with the Mac")),
        }
    };
    drop(frame);

    if operator.allows_input() {
        for (step, direction) in [(INPUT, "side to side"), (PROTECTED_INPUT, "up and down")] {
            outcomes[step] = session
                .sweep(step == PROTECTED_INPUT, direction, operator)
                .map_err(at(step))?;
        }
    }
    let decoded = session.updates;
    report
        .notes
        .push(format!("Later updates decoded correctly: {decoded}"));
    Ok(())
}

pub(crate) struct Session {
    writer: Writer,
    input: farpane_protocol::record::InputCipher,
    events: Receiver<Event>,
    waiting: Option<Event>,
    size: (u16, u16),
    patience: Duration,
    updates: usize,
    pointer: Vec<(u16, u16)>,
    have_frame: bool,
}

impl Session {
    pub(crate) fn start(encrypted: Encrypted, patience: Duration) -> Self {
        let Encrypted {
            reader,
            writer,
            input,
            size,
        } = encrypted;
        let (sender, events) = mpsc::channel();
        thread::spawn(move || updates::read(reader, size, &|_| {}, sender));
        Self {
            writer,
            input,
            events,
            waiting: None,
            size,
            patience,
            updates: 0,
            pointer: Vec::new(),
            have_frame: false,
        }
    }

    /// Ask for the picture and wait for the Mac's first encrypted answer.
    pub(crate) fn open(&mut self) -> anyhow::Result<()> {
        self.send(&messages::set_pixel_format())?;
        self.send(&messages::set_encodings())?;
        self.send(&messages::request_update(self.size, false))?;
        match self.events.recv_timeout(self.patience) {
            Ok(Event::Ended(why)) => anyhow::bail!(why),
            Ok(event) => self.waiting = Some(event),
            Err(_) => anyhow::bail!("nothing arrived after encryption started"),
        }
        Ok(())
    }

    pub(crate) fn first_frame(&mut self) -> anyhow::Result<Box<Frame>> {
        let deadline = Instant::now() + self.patience;
        loop {
            let event = match self.waiting.take() {
                Some(event) => event,
                None => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    self.events.recv_timeout(left).map_err(|_| {
                        anyhow::anyhow!("no complete frame within {:?}", self.patience)
                    })?
                }
            };
            if let Event::Frame(frame) = event {
                self.have_frame = true;
                return Ok(frame);
            }
            self.handle(event)?;
        }
    }

    fn handle(&mut self, event: Event) -> anyhow::Result<()> {
        match event {
            Event::Layout(layout) => {
                self.size = layout.size;
                self.send(&messages::push_updates(self.size, messages::PUSH_AT_ONCE))?;
                if !self.have_frame {
                    self.send(&messages::request_update(self.size, false))?;
                }
            }
            Event::Pointer(x, y) => self.pointer.push((x, y)),
            Event::Update { .. } => self.updates += usize::from(self.have_frame),
            Event::Frame(_) | Event::Centre { .. } | Event::Media(_) => {}
            Event::Ended(why) => anyhow::bail!(why),
        }
        Ok(())
    }

    /// Handle events for `time`, so layouts are answered while waiting.
    fn listen(&mut self, time: Duration) -> anyhow::Result<()> {
        let deadline = Instant::now() + time;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(event) => self.handle(event)?,
                Err(RecvTimeoutError::Timeout) => return Ok(()),
                Err(RecvTimeoutError::Disconnected) => anyhow::bail!("the session ended"),
            }
        }
    }

    /// Move the pointer in a line through the middle of the desktop. It never
    /// presses a button.
    fn sweep(
        &mut self,
        protected: bool,
        direction: &str,
        operator: &mut dyn Operator,
    ) -> anyhow::Result<Outcome> {
        const POINTS: u32 = 60;
        operator.say(&format!(
            "Watch the Mac. Its pointer will move {direction} three times."
        ));
        self.listen(Duration::from_secs(1))?;
        self.pointer.clear();
        let mut sent = Vec::new();
        for i in 0..=POINTS * 3 {
            // A triangle wave between one quarter and three quarters.
            let phase = i % POINTS;
            let along = phase.min(POINTS - phase);
            let place = |len: u16| (u32::from(len) / 4 + u32::from(len) * along / POINTS) as u16;
            let (width, height) = self.size;
            let (x, y) = if protected {
                (width / 2, place(height))
            } else {
                (place(width), height / 2)
            };
            if protected {
                let message = messages::move_pointer_protected(&self.input, 0, None, x, y);
                self.send(&message)?;
            } else {
                self.send(&messages::move_pointer(0, x, y))?;
            }
            sent.push((x, y));
            self.listen(Duration::from_millis(15))?;
        }
        self.listen(Duration::from_millis(500))?;
        if self.pointer.iter().any(|point| sent.contains(point)) {
            return Ok(Outcome::Passed("the Mac reported the new position".into()));
        }
        let question = format!("Did the Mac's pointer move {direction}?");
        Ok(match operator.ask(&question) {
            Some(true) => Outcome::Passed("seen on the Mac".into()),
            Some(false) => Outcome::Failed("sent, but the pointer did not move".into()),
            None => Outcome::Unconfirmed("sent, but nobody saw the result".into()),
        })
    }

    /// Send, preferring the Mac's own reason if it has already ended things.
    fn send(&mut self, message: &[u8]) -> anyhow::Result<()> {
        let Err(error) = self.writer.send(message) else {
            return Ok(());
        };
        while let Ok(event) = self.events.recv_timeout(Duration::from_millis(200)) {
            if let Event::Ended(why) = event {
                anyhow::bail!(why);
            }
        }
        Err(error.into())
    }
}
