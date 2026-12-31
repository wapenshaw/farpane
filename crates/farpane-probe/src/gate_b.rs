//! Gate B: does Full Quality push changes while the screen scrolls, and does
//! input still get through when decoding is slow?
//!
//! The Mac shows `pages/scroll.html` full screen. The probe moves the pointer
//! between the page's halves and times how long the page's band takes to change
//! in the decoded picture. That covers the whole trip: the Mac reading the
//! input, drawing, sending, and this side decoding.

use std::fmt;
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use farpane_protocol::messages;

use crate::gate::{Operator, explain, open, then_shut};
use crate::updates::{self, Event};
use farpane_session::connect::{Config, Writer};
use farpane_session::flow::Flow;

/// Farpane's own bar for "responsive" while slowed: 95% of moves visible within
/// this time, and none lost. docs/SPEC.md gives no number for slowed decoding.
const RESPONSIVE: Duration = Duration::from_secs(1);
/// Pushes count as continuous if they never stop for longer than this.
const LONGEST_GAP: Duration = Duration::from_secs(1);
/// A move that has not shown by now is counted as lost.
const GIVE_UP: Duration = Duration::from_secs(3);

/// Make the Mac wait for the decoder, as a simple client would.
const WAIT_FOR_DECODER: usize = 1;
/// Keep reading whatever the decoder does. This is only a memory bound.
const KEEP_READING: usize = 256 << 20;
/// Stop pushes when the picture is this far behind, and resume below the second.
const PAUSE_AT: Duration = Duration::from_millis(100);
const RESUME_AT: Duration = Duration::from_millis(30);

#[derive(Debug, Clone, Copy)]
pub struct Plan {
    /// How long each of the six phases measures.
    pub phase: Duration,
    pub slowdown: Slowdown,
}

#[derive(Debug, Clone, Copy)]
pub enum Slowdown {
    /// Scale actual decode time for measurements on a real Mac.
    Factor(u32),
    /// Exercise backpressure even on a fast decoder in the scripted test.
    Delay(Duration),
}

impl fmt::Display for Slowdown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Factor(n) => write!(f, "{n}x slower"),
            Self::Delay(time) => write!(f, "delayed by {time:?} per rectangle"),
        }
    }
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            phase: Duration::from_secs(10),
            slowdown: Slowdown::Factor(4),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// The Mac pushes at will and waits for the decoder.
    Push,
    /// The Mac pushes at will. The socket is always emptied, and pushes are
    /// paused while the decoder is behind.
    PushWithPauses,
    /// The Mac leaves 33 ms between pushes.
    Paced,
    /// No pushes. Ask for the next change after each update.
    Requests,
}

impl fmt::Display for Policy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Push => "push",
            Self::PushWithPauses => "push, pause when behind",
            Self::Paced => "push every 33 ms",
            Self::Requests => "request each update",
        })
    }
}

#[derive(Debug)]
pub struct Phase {
    pub policy: Policy,
    pub slowed: bool,
    pub length: Duration,
    pub updates: usize,
    pub pixels: usize,
    pub bytes: usize,
    pub longest_gap: Duration,
    /// Time from each pointer move to the picture showing it, sorted.
    pub echoes: Vec<Duration>,
    pub lost: usize,
    pub pauses: usize,
}

impl Phase {
    fn new(policy: Policy, slowed: bool) -> Self {
        Self {
            policy,
            slowed,
            length: Duration::ZERO,
            updates: 0,
            pixels: 0,
            bytes: 0,
            longest_gap: Duration::ZERO,
            echoes: Vec::new(),
            lost: 0,
            pauses: 0,
        }
    }

    /// The echo time that `percent` of the moves were within.
    pub fn echo(&self, percent: usize) -> Option<Duration> {
        let rank = (self.echoes.len() * percent).div_ceil(100);
        self.echoes.get(rank.checked_sub(1)?).copied()
    }

    pub fn pushes_steadily(&self) -> bool {
        self.updates > 0 && self.longest_gap <= LONGEST_GAP
    }

    pub fn is_responsive(&self) -> bool {
        self.lost == 0 && self.echo(95).is_some_and(|echo| echo <= RESPONSIVE)
    }
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.length.as_secs_f64().max(0.001);
        let echo = |percent| {
            self.echo(percent)
                .map_or("-".into(), |echo| echo.as_millis().to_string())
        };
        write!(
            f,
            "{:<24} {:<6} {:>9.0} {:>8.1} {:>8.0} {:>7} {:>6} {:>6} {:>5} {:>6} {:>6}",
            self.policy,
            if self.slowed { "slowed" } else { "full" },
            self.updates as f64 / seconds,
            self.pixels as f64 / 1e6 / seconds,
            self.bytes as f64 * 8.0 / 1e6 / seconds,
            self.longest_gap.as_millis(),
            echo(50),
            echo(95),
            self.echoes.len(),
            self.lost,
            self.pauses,
        )
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub plan: Plan,
    pub phases: Vec<Phase>,
    pub notes: Vec<String>,
    /// Why the run stopped early, if it did.
    pub failure: Option<String>,
    pub failed_login: bool,
}

impl Report {
    /// The way of pushing that kept input quickest while decoding was slowed.
    /// Requests are left out: they are what to fall back to if pushing fails.
    pub fn best_push_when_slowed(&self) -> Option<&Phase> {
        self.phases
            .iter()
            .filter(|phase| phase.slowed && phase.policy != Policy::Requests)
            // A phase that showed no move at all has no time to rank by.
            .min_by_key(|phase| (phase.echoes.is_empty(), phase.lost, phase.echo(95)))
    }

    /// The fallback, measured while decoding was slowed.
    pub fn requests(&self) -> Option<&Phase> {
        self.phases
            .iter()
            .find(|phase| phase.policy == Policy::Requests)
    }

    pub fn passed(&self) -> bool {
        self.failure.is_none()
            && self.phases.first().is_some_and(Phase::pushes_steadily)
            && self
                .best_push_when_slowed()
                .is_some_and(Phase::is_responsive)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.phases.is_empty() {
            writeln!(
                f,
                "{:<24} {:<6} {:>9} {:>8} {:>8} {:>7} {:>6} {:>6} {:>5} {:>6} {:>6}",
                "Updates",
                "Decode",
                "Updates/s",
                "Mpx/s",
                "Mbit/s",
                "Gap ms",
                "Echo50",
                "Echo95",
                "Moves",
                "Lost",
                "Pauses"
            )?;
            for phase in &self.phases {
                writeln!(f, "{phase}")?;
            }
            writeln!(
                f,
                "Echo50 and Echo95: milliseconds within which half and 95% of moves showed"
            )?;
        }
        if let Some(phase) = self.phases.first() {
            let result = if phase.pushes_steadily() {
                "PASS"
            } else {
                "FAIL"
            };
            writeln!(f, "{result}  Changes are pushed while scrolling")?;
        }
        if let Some(phase) = self.best_push_when_slowed() {
            let result = if phase.is_responsive() {
                "PASS"
            } else {
                "FAIL"
            };
            writeln!(
                f,
                "{result}  Input stays responsive with decoding {}, best with: {}",
                self.plan.slowdown, phase.policy
            )?;
        }
        if let Some(phase) = self.requests() {
            let result = if phase.is_responsive() {
                "usable"
            } else {
                "not usable"
            };
            writeln!(
                f,
                "Fallback, not part of the verdict: {} is {result}",
                phase.policy
            )?;
        }
        if let Some(why) = &self.failure {
            writeln!(f, "STOPPED  {why}")?;
        }
        for note in &self.notes {
            writeln!(f, "  - {note}")?;
        }
        let verdict = if self.passed() { "PASSED" } else { "FAILED" };
        writeln!(f, "Gate B: {verdict}")
    }
}

pub fn run(stream: TcpStream, config: &Config, operator: &mut dyn Operator, plan: Plan) -> Report {
    let mut report = Report {
        plan,
        ..Report::default()
    };
    let run = |stream| measure(stream, config, operator, &mut report);
    if let Err(error) = then_shut(stream, run) {
        report.failure = Some(explain(&error));
    }
    report
}

fn measure(
    stream: TcpStream,
    config: &Config,
    operator: &mut dyn Operator,
    report: &mut Report,
) -> anyhow::Result<()> {
    let notes = &mut report.notes;
    let note = &mut |line: String| {
        operator.say(&line);
        notes.push(line);
    };
    let encrypted = open(stream, config, &mut report.failed_login, note)?;

    let (flow, drained) = Flow::start(encrypted.reader, KEEP_READING);
    let slowdown = Arc::new(AtomicBool::new(false));
    let (sender, events) = mpsc::channel();
    let (size, slow) = (encrypted.size, Arc::clone(&slowdown));
    let policy = report.plan.slowdown;
    thread::spawn(move || {
        let delay = |elapsed: Duration| {
            if slow.load(Ordering::Relaxed) {
                thread::sleep(match policy {
                    Slowdown::Factor(n) => elapsed * n.saturating_sub(1),
                    Slowdown::Delay(time) => time,
                });
            }
        };
        updates::read(drained, size, &delay, sender);
    });
    let mut session = Session {
        writer: encrypted.writer,
        events,
        flow,
        slowdown,
        size,
        policy: Policy::Push,
        paused: false,
        bright: None,
        last_update: Instant::now(),
        phase: Phase::new(Policy::Push, false),
    };
    session.send(&messages::set_pixel_format())?;
    session.send(&messages::set_encodings())?;
    session.send(&messages::request_update(session.size, false))?;
    session.listen(Duration::from_secs(1))?;

    operator.say("On the Mac, open the test page and make its window full screen.");
    loop {
        if operator.ask("Is the scrolling page full screen and in front?") != Some(true) {
            anyhow::bail!("the test page was not ready");
        }
        operator.say("Checking that the page follows the pointer. Leave the Mac alone.");
        if session.page_follows()? {
            break;
        }
        operator
            .say("The middle of the screen does not follow the pointer yet. Click the page once.");
    }

    for (policy, slowed) in [
        (Policy::Push, false),
        (Policy::PushWithPauses, false),
        (Policy::Push, true),
        (Policy::PushWithPauses, true),
        (Policy::Paced, true),
        (Policy::Requests, true),
    ] {
        let phase = session.run_phase(policy, slowed, report.plan.phase)?;
        operator.say(&format!(
            "Measured: {policy}, {} decoding",
            if slowed { "slowed" } else { "full-speed" }
        ));
        report.phases.push(phase);
    }
    Ok(())
}

struct Session {
    writer: Writer,
    events: Receiver<Event>,
    flow: Arc<Flow>,
    slowdown: Arc<AtomicBool>,
    size: (u16, u16),
    policy: Policy,
    paused: bool,
    /// The last clear state of the band, and when it was decoded.
    bright: Option<(bool, Instant)>,
    last_update: Instant,
    phase: Phase,
}

impl Session {
    fn run_phase(
        &mut self,
        policy: Policy,
        slowed: bool,
        length: Duration,
    ) -> anyhow::Result<Phase> {
        // Catch up at full speed, so one phase's backlog is not the next one's.
        self.slowdown.store(false, Ordering::Relaxed);
        self.flow.set_limit(KEEP_READING);
        self.listen(Duration::from_millis(500))?;

        self.policy = policy;
        self.paused = false;
        self.flow.set_limit(if policy == Policy::PushWithPauses {
            KEEP_READING
        } else {
            WAIT_FOR_DECODER
        });
        self.slowdown.store(slowed, Ordering::Relaxed);
        self.arm()?;
        self.listen(Duration::from_secs(1))?;

        let started = Instant::now();
        self.phase = Phase::new(policy, slowed);
        self.last_update = started;
        let mut wait = 0;
        while started.elapsed() < length {
            match self.flip(GIVE_UP)? {
                Some(echo) => self.phase.echoes.push(echo),
                None => self.phase.lost += 1,
            }
            // Uneven gaps, so moves do not fall in step with the updates.
            wait = (wait + 73) % 200;
            self.listen(Duration::from_millis(100 + wait))?;
        }
        let mut phase = std::mem::replace(&mut self.phase, Phase::new(policy, slowed));
        phase.longest_gap = phase.longest_gap.max(self.last_update.elapsed());
        phase.length = started.elapsed();
        phase.echoes.sort_unstable();
        Ok(phase)
    }

    /// Whether the band reliably follows the pointer.
    fn page_follows(&mut self) -> anyhow::Result<bool> {
        self.arm()?;
        self.flip(GIVE_UP)?;
        for _ in 0..3 {
            self.listen(Duration::from_millis(200))?;
            if self.flip(GIVE_UP)?.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Move the pointer to the other half and time how long the band takes to
    /// show it. `None` if it does not within `patience`.
    fn flip(&mut self, patience: Duration) -> anyhow::Result<Option<Duration>> {
        let target = !self.bright.is_some_and(|(bright, _)| bright);
        let (width, height) = self.size;
        let x = if target { width / 4 * 3 } else { width / 4 };
        let sent = Instant::now();
        self.send(&messages::move_pointer(0, x, height / 2))?;
        while sent.elapsed() < patience {
            self.listen_until(sent + patience, |session| {
                session.bright.is_some_and(|(bright, _)| bright == target)
            })?;
            if let Some((bright, seen)) = self.bright
                && bright == target
            {
                return Ok(Some(seen.saturating_duration_since(sent)));
            }
        }
        Ok(None)
    }

    fn listen(&mut self, time: Duration) -> anyhow::Result<()> {
        self.listen_until(Instant::now() + time, |_| false)
    }

    /// Handle events until `deadline` or until `done`, checking often whether
    /// the decoder has fallen behind.
    fn listen_until(
        &mut self,
        deadline: Instant,
        done: impl Fn(&Self) -> bool,
    ) -> anyhow::Result<()> {
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match self.events.recv_timeout(left.min(Duration::from_millis(5))) {
                Ok(event) => self.handle(event)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => anyhow::bail!("the session ended"),
            }
            self.pause_or_resume()?;
        }
        Ok(())
    }

    fn pause_or_resume(&mut self) -> anyhow::Result<()> {
        if self.policy != Policy::PushWithPauses {
            return Ok(());
        }
        let lag = self.flow.lag();
        if !self.paused && lag > PAUSE_AT {
            self.paused = true;
            self.phase.pauses += 1;
            self.arm()?;
        } else if self.paused && lag < RESUME_AT {
            self.paused = false;
            self.arm()?;
        }
        Ok(())
    }

    /// Tell the Mac how to send updates under the current policy.
    fn arm(&mut self) -> anyhow::Result<()> {
        let interval = match self.policy {
            Policy::PushWithPauses if self.paused => messages::PUSH_OFF,
            Policy::Push | Policy::PushWithPauses => messages::PUSH_AT_ONCE,
            Policy::Paced => 33_333,
            Policy::Requests => messages::PUSH_OFF,
        };
        self.send(&messages::push_updates(self.size, interval))?;
        if self.policy == Policy::Requests {
            self.send(&messages::request_update(self.size, true))?;
        }
        Ok(())
    }

    fn handle(&mut self, event: Event) -> anyhow::Result<()> {
        match event {
            Event::Layout(layout) => {
                self.size = layout.size;
                self.arm()?;
                self.send(&messages::request_update(self.size, false))?;
            }
            Event::Update { pixels, bytes, at } => {
                self.phase.updates += 1;
                self.phase.pixels += pixels;
                self.phase.bytes += bytes;
                let gap = at.saturating_duration_since(self.last_update);
                self.phase.longest_gap = self.phase.longest_gap.max(gap);
                self.last_update = at;
                if self.policy == Policy::Requests {
                    self.send(&messages::request_update(self.size, true))?;
                }
            }
            Event::Centre { bright, at } => self.bright = Some((bright, at)),
            Event::Frame(_) | Event::Pointer(..) | Event::Media(_) => {}
            Event::Ended(why) => anyhow::bail!(why),
        }
        Ok(())
    }

    fn send(&mut self, message: &[u8]) -> anyhow::Result<()> {
        Ok(self.writer.send(message)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phase(slowed: bool, echoes: &[u64], lost: usize) -> Phase {
        Phase {
            updates: 10,
            echoes: echoes.iter().copied().map(Duration::from_millis).collect(),
            lost,
            ..Phase::new(Policy::Push, slowed)
        }
    }

    #[test]
    fn a_lost_move_or_a_slow_tail_is_not_responsive() {
        let mostly_fast: Vec<u64> = [vec![50; 19], vec![2000]].concat();
        assert!(phase(true, &mostly_fast, 0).is_responsive());
        assert!(!phase(true, &mostly_fast, 1).is_responsive());
        assert!(!phase(true, &[50, 50, 2000], 0).is_responsive());
        assert!(!phase(true, &[], 0).is_responsive());
    }

    #[test]
    fn the_verdict_uses_the_best_slowed_policy() {
        let mut report = Report {
            phases: vec![
                phase(false, &[50], 0),
                phase(true, &[10], 1),
                phase(true, &[400], 0),
            ],
            ..Report::default()
        };
        assert_eq!(
            report.best_push_when_slowed().unwrap().echo(95),
            Some(Duration::from_millis(400))
        );
        assert!(report.passed());
        report.phases[0].longest_gap = LONGEST_GAP * 2;
        assert!(!report.passed(), "pushes stopped");
    }

    #[test]
    fn a_working_fallback_does_not_pass_the_gate() {
        for starved in [phase(true, &[10], 1), phase(true, &[], 3)] {
            let requests = Phase {
                policy: Policy::Requests,
                ..phase(true, &[10], 0)
            };
            let report = Report {
                phases: vec![phase(false, &[50], 0), starved, requests],
                ..Report::default()
            };
            assert!(!report.passed(), "{report}");
            assert!(report.requests().unwrap().is_responsive());
            assert!(report.to_string().contains("FAIL  Input stays responsive"));
        }
    }
}
