//! Gate D: record what High Performance sends, so that decoders can be tested
//! with the Mac's own streams.
//!
//! The Mac shows its desktop on a temporary virtual display while recording.
//! Its real screens go blank and its sound is muted until the session ends.

use std::fmt;
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use farpane_protocol::media::{Codec, Offer, Reply, VIDEO_CLOCK};
use farpane_protocol::messages::{self, VirtualDisplay};

use crate::gate::{Operator, explain, open, then_shut};
use crate::loss::Phase;
use crate::receive::{Receivers, Sound, Video};
use crate::updates::{self, Event};
use farpane_session::connect::Config;

#[derive(Debug, Clone, Copy)]
pub struct Plan {
    /// How long to record once pictures and sound arrive.
    pub record: Duration,
    /// How long the Mac may take over each step before that.
    pub start: Duration,
    /// Losses to cause while recording.
    pub phases: &'static [Phase],
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            record: Duration::from_secs(20),
            start: Duration::from_secs(15),
            phases: &[],
        }
    }
}

pub struct Report {
    pub codec: Codec,
    pub video: Video,
    pub sound: Sound,
    pub notes: Vec<String>,
    /// Why the recording stopped early.
    pub failure: Option<String>,
    pub failed_login: bool,
}

impl Report {
    /// Whether there is something of both to decode. Says nothing about how well
    /// it decodes.
    pub fn recorded(&self) -> bool {
        self.failure.is_none() && !self.video.pictures.is_empty() && !self.sound.units.is_empty()
    }

    /// The Mac hung up before it offered any sign-in, so nothing was sent that
    /// could count as a failed login. Every later step leaves a note.
    fn turned_away(&self) -> bool {
        self.failure.is_some() && self.notes.is_empty()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { video, sound, .. } = self;
        if let [first, .., last] = &video.pictures[..] {
            let ticks = last.timestamp.wrapping_sub(first.timestamp);
            let seconds = f64::from(ticks) / f64::from(VIDEO_CLOCK);
            let largest = video.pictures.iter().map(|picture| picture.bytes).max();
            writeln!(
                f,
                "{:?}: {} pictures over {seconds:.1} s, {:.1} a second, {:.1} Mbit/s",
                self.codec,
                video.pictures.len(),
                (video.pictures.len() - 1) as f64 / seconds,
                video.annex_b.len() as f64 * 8.0 / seconds / 1e6,
            )?;
            writeln!(
                f,
                "  Keyframes {}, requests for one {}, for a refresh {}, largest picture {} KB",
                video.pictures.iter().filter(|p| p.keyframe).count(),
                video.keyframe_requests,
                video.refresh_requests,
                largest.unwrap_or_default() / 1000,
            )?;
        }
        writeln!(
            f,
            "  Video packets {}, thrown away {}, missing {}, forged {}",
            video.packets, video.thrown_away, video.missing, video.forged
        )?;
        writeln!(
            f,
            "  Out of order {}, by up to {:.1} ms, too late or repeated {}",
            video.out_of_order,
            video.latest.as_secs_f64() * 1000.0,
            video.too_late
        )?;
        writeln!(
            f,
            "Sound: {} units, lost {}, forged {}",
            sound.units.len(),
            sound.missing,
            sound.forged
        )?;
        for note in &self.notes {
            writeln!(f, "  - {note}")?;
        }
        match &self.failure {
            Some(why) => writeln!(f, "STOPPED  {why}"),
            None => writeln!(f, "Recorded. Decoding is checked separately"),
        }
    }
}

/// Record one session, trying again if the Mac hangs up at once. For a second or
/// so after a session, it can close a new connection in place of the old one.
pub fn run_after_another(
    mut connect: impl FnMut() -> anyhow::Result<TcpStream>,
    config: &Config,
    operator: &mut dyn Operator,
    codec: Codec,
    plan: Plan,
    pause: Duration,
) -> anyhow::Result<Report> {
    const TRIES: usize = 3;
    let mut tries = 1;
    loop {
        let report = run(connect()?, config, operator, codec, plan);
        if tries == TRIES || !report.turned_away() {
            return Ok(report);
        }
        tries += 1;
        operator.say("The Mac is not ready yet. Trying again");
        thread::sleep(pause);
    }
}

/// Record one session in `codec`.
pub fn run(
    stream: TcpStream,
    config: &Config,
    operator: &mut dyn Operator,
    codec: Codec,
    plan: Plan,
) -> Report {
    let mut report = Report {
        codec,
        video: Video::default(),
        sound: Sound::default(),
        notes: Vec::new(),
        failure: None,
        failed_login: false,
    };
    let run = |stream| record(stream, config, operator, plan, &mut report);
    if let Err(error) = then_shut(stream, run) {
        report.failure = Some(explain(&error));
    }
    report
}

fn record(
    stream: TcpStream,
    config: &Config,
    operator: &mut dyn Operator,
    plan: Plan,
    report: &mut Report,
) -> anyhow::Result<()> {
    let ends = (stream.local_addr()?, stream.peer_addr()?);
    let codec = report.codec;
    let notes = &mut report.notes;
    let note = &mut |line: String| {
        operator.say(&line);
        notes.push(line);
    };
    let encrypted = open(stream, config, &mut report.failed_login, note)?;
    let (sender, events) = mpsc::channel();
    let (reader, size) = (encrypted.reader, encrypted.size);
    thread::spawn(move || updates::read(reader, size, &|_| {}, sender));

    let mut session = Session {
        writer: encrypted.writer,
        events,
        ends,
        codec,
        phases: plan.phases,
        offer: Arc::new(Offer::new()),
        shown: false,
        receivers: None,
        offered: false,
        accepted: false,
    };
    session.send(&messages::set_virtual_display(VirtualDisplay::OPENING, 60))?;
    session.send(&messages::set_media_encodings())?;
    session.hold_pixels()?;
    let outcome = session.run(plan, note);
    if let Some(receivers) = session.receivers.take() {
        (report.video, report.sound) = receivers.finish()?;
    }
    outcome
}

struct Session {
    writer: farpane_session::connect::Writer,
    events: Receiver<Event>,
    /// This side and the Mac.
    ends: (SocketAddr, SocketAddr),
    codec: Codec,
    phases: &'static [Phase],
    offer: Arc<Offer>,
    /// The Mac moved its desktop to the virtual display.
    shown: bool,
    receivers: Option<Receivers>,
    offered: bool,
    accepted: bool,
}

impl Session {
    fn send(&mut self, message: &[u8]) -> anyhow::Result<()> {
        self.writer.send(message).context("sending to the Mac")
    }

    /// The picture comes over UDP, so ask for next to nothing here.
    fn hold_pixels(&mut self) -> anyhow::Result<()> {
        self.send(&messages::push_updates(
            (1, 1),
            farpane_session::HOLD_INTERVAL,
        ))
    }

    fn run(&mut self, plan: Plan, note: &mut dyn FnMut(String)) -> anyhow::Result<()> {
        let deadline = Instant::now() + plan.start;
        while !self.accepted {
            if !self.handle_next(deadline)? {
                anyhow::bail!(match (self.shown, self.receivers.is_some()) {
                    (false, _) => "the Mac did not create the virtual display",
                    (true, false) => "the Mac did not say where its media comes from",
                    (true, true) => "the Mac did not answer the media offer",
                });
            }
        }
        let receivers = self.receivers.as_ref().expect("offered only with these");
        let (picture, sound) = (Arc::clone(&receivers.picture), Arc::clone(&receivers.sound));
        let deadline = Instant::now() + plan.start;
        while picture.get().is_none() || sound.get().is_none() {
            if Instant::now() >= deadline {
                anyhow::bail!(match (picture.get(), sound.get()) {
                    (None, None) => {
                        "no video or sound arrived. A firewall may be blocking UDP from the Mac"
                    }
                    (None, _) => "sound arrived but no complete picture did",
                    _ => "video arrived but no sound did",
                });
            }
            self.handle_next(Instant::now() + Duration::from_millis(50))?;
        }
        note(format!("Recording for {} seconds", plan.record.as_secs()));
        let end = Instant::now() + plan.record;
        while self.handle_next(end)? {}
        Ok(())
    }

    /// Handle one event. False if none came before `deadline`.
    fn handle_next(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.events.recv_timeout(left) {
            Ok(event) => self.handle(event)?,
            Err(RecvTimeoutError::Timeout) => return Ok(false),
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("the session ended"),
        }
        Ok(true)
    }

    fn handle(&mut self, event: Event) -> anyhow::Result<()> {
        match event {
            Event::Layout(layout) => {
                if layout.virtual_display && layout.size == VirtualDisplay::OPENING.pixels {
                    self.shown = true;
                } else if self.offered {
                    anyhow::bail!(
                        "the Mac left the virtual display for one of {}x{}",
                        layout.size.0,
                        layout.size.1
                    );
                }
                self.send(&messages::set_pixel_format())?;
                self.hold_pixels()?;
            }
            Event::Media(body) => match Reply::parse(&body)? {
                Reply::Ports { sound, video } => {
                    if self.offered {
                        anyhow::bail!("the Mac stopped its media streams");
                    }
                    if self.receivers.is_none() {
                        let ports = (sound, video);
                        let receivers = Receivers::start(
                            self.ends,
                            ports,
                            &self.offer,
                            self.codec,
                            self.phases,
                        )?;
                        self.receivers = Some(receivers);
                    }
                }
                Reply::Accepted => {
                    if !self.accepted {
                        // As Apple's viewer does after every answer.
                        self.send(&messages::set_media_encodings())?;
                    }
                    self.accepted = true;
                }
                Reply::Refused { kind: 1, code: 1 } => {
                    anyhow::bail!("another viewer is already using High Performance")
                }
                Reply::Refused { kind, code } => {
                    anyhow::bail!("the Mac refused the media offer (error {kind}, {code})")
                }
                Reply::Unknown(_) => {}
            },
            Event::Ended(why) => anyhow::bail!(why),
            _ => {}
        }
        if self.shown && self.receivers.is_some() && !self.offered {
            self.offered = true;
            let message = self
                .offer
                .message(VirtualDisplay::OPENING.pixels, self.codec);
            self.send(&message)?;
        }
        Ok(())
    }
}
