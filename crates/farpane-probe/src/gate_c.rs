//! Gate C: someone else is using the Mac. The Mac must say so and offer to ask
//! them, a refusal must end in no picture, and only their consent may show it.
//!
//! The probe only ever asks. It never takes the Mac's other offers, which are
//! to share the screen without asking and to log in separately.

use std::fmt;
use std::net::TcpStream;
use std::time::Duration;

use farpane_protocol::messages::Answer;

use crate::gate::{
    Operator, Outcome, Session, Verdict, explain, sign_in, then_shut, verdict, write_steps,
};
use farpane_session::connect::Config;

pub const SIGN_IN: usize = 0;
pub const OFFER: usize = 1;
pub const REFUSAL: usize = 2;
pub const CONSENT: usize = 3;

const STEPS: [&str; 4] = [
    "SRP sign-in, Mac's proof checked",
    "The Mac says someone else is using it and offers to ask them",
    "Refusal respected, nothing shown",
    "Encrypted picture only after consent",
];

/// Shown to the person at the Mac, so they know who is asking.
const VIEWER: &str = "Farpane Gate C test";

#[derive(Debug, Clone, Copy)]
pub struct Waits {
    /// How long the person at the Mac has to click.
    pub answer: Duration,
    /// How long the Mac must stay silent after a refusal.
    pub silence: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(120),
            silence: Duration::from_secs(3),
        }
    }
}

#[derive(Debug)]
pub struct Report {
    pub outcomes: [Outcome; STEPS.len()],
    pub notes: Vec<String>,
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
        writeln!(f, "Gate C: {}", self.verdict())
    }
}

pub fn run(
    stream: TcpStream,
    config: &Config,
    operator: &mut dyn Operator,
    waits: Waits,
) -> Report {
    let mut report = Report {
        outcomes: [const { Outcome::NotRun }; STEPS.len()],
        notes: Vec::new(),
        failed_login: false,
    };
    let run = |stream| steps(stream, config, operator, waits, &mut report);
    if let Err((step, error)) = then_shut(stream, run) {
        report.outcomes[step] = Outcome::Failed(explain(&error));
    }
    report
}

fn steps(
    stream: TcpStream,
    config: &Config,
    operator: &mut dyn Operator,
    waits: Waits,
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

    let (mut clear, session_key) =
        sign_in(stream, config, failed_login, note).map_err(at(SIGN_IN))?;
    outcomes[SIGN_IN] = Outcome::Passed(String::new());

    let opened = clear.open_with_choice(note).map_err(at(OFFER))?;
    let Some(offer) = opened.offer else {
        outcomes[OFFER] = Outcome::Failed(format!(
            "it offered no choice. Someone other than {} must be logged in at the Mac",
            config.username
        ));
        return Ok(());
    };
    note(format!(
        "In use by {:?}. Offers: ask them {}, share without asking {}, separate login {}",
        offer.console_user,
        offer.can_ask(),
        offer.can_share_unasked(),
        offer.can_log_in_separately(),
    ));
    if !offer.can_ask() {
        outcomes[OFFER] = Outcome::Failed("it does not offer to ask them".into());
        return Ok(());
    }
    outcomes[OFFER] = Outcome::Passed(String::new());

    let seconds = waits.answer.as_secs();
    operator.say(&format!(
        "The Mac now shows a request from \"{VIEWER}\". Click Cancel within {seconds} seconds."
    ));
    match clear
        .ask_to_share(VIEWER, waits.answer)
        .map_err(at(REFUSAL))?
    {
        Answer::Accepted => {
            outcomes[REFUSAL] =
                Outcome::Unconfirmed("the request was accepted, not refused".into());
            return Ok(());
        }
        Answer::Declined => {}
    }
    clear.stays_silent(waits.silence).map_err(at(REFUSAL))?;
    outcomes[REFUSAL] = Outcome::Passed(String::new());

    operator.say(&format!(
        "Refused, and nothing was shown. The Mac now asks again. Click Share Screen within \
         {seconds} seconds."
    ));
    match clear
        .ask_to_share(VIEWER, waits.answer)
        .map_err(at(CONSENT))?
    {
        Answer::Accepted => {}
        Answer::Declined => {
            outcomes[CONSENT] = Outcome::Unconfirmed("the second request was refused too".into());
            return Ok(());
        }
    }
    let encrypted = clear
        .start_encryption(&session_key, opened.size, config.patience)
        .map_err(at(CONSENT))?;
    let mut session = Session::start(encrypted, config.patience);
    session.open().map_err(at(CONSENT))?;
    let (width, height) = session.first_frame().map_err(at(CONSENT))?.size();
    outcomes[CONSENT] = Outcome::Passed(format!("{width}x{height}, not saved"));
    Ok(())
}
