//! Checks how far the way to a Mac is open, step by step. It never signs in and sends
//! nothing, so what it cannot know is said to be not tested.

use std::time::Duration;

use farpane_session::Address;
use farpane_session::check::{Check, Greeting, Name, Report, Step, Tcp};
use gpui::{Context, Div, FontWeight, SharedString, Stateful, Task, Window, div, prelude::*, px};

use super::panel::panel;
use super::{Home, Popover};
use crate::icons;
use crate::parts::{button, icon, label};
use crate::theme::Palette;

/// A check and what it found so far. What it found belongs to one address only.
#[derive(Default)]
pub(super) struct Checking {
    /// Dropping it cancels the check.
    runs: Option<(Check, Task<()>)>,
    address: SharedString,
    state: State,
}

#[derive(Default, Clone, Copy)]
enum State {
    /// What was typed is no address, so nothing was tried.
    #[default]
    NoAddress,
    /// A session has a connection there, which another one could disturb.
    Open,
    Report(Report),
}

impl Checking {
    /// What it found stays for as long as the panel fades.
    pub fn stop(&mut self) {
        self.runs = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sign {
    Good,
    Bad,
    Pending,
    NotTested,
}

type Line = (Sign, &'static str, Option<Duration>);

impl Home {
    pub(super) fn open_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The Mac takes one connection after the other.
        self.stop_looking();
        self.check(cx);
        self.open_popover(Popover::Check, window, cx);
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.checking = Checking::default();
        cx.notify();
        let Ok(address) = self.mac.address.parse::<Address>() else {
            return;
        };
        self.checking.address = address.typed().into();
        if self.is_open(cx) {
            self.checking.state = State::Open;
            return;
        }
        let (sender, reports) = async_channel::unbounded();
        let check = Check::start(address, move |report| {
            let _ = sender.try_send(report);
        });
        let news = cx.spawn(async move |this, cx| {
            while let Ok(report) = reports.recv().await {
                let told = this.update(cx, |this, cx| {
                    this.checking.state = State::Report(report);
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
        });
        self.checking.state = State::Report(Report::EMPTY);
        self.checking.runs = Some((check, news));
    }

    pub(super) fn check_panel(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let Checking { address, state, .. } = &self.checking;
        let (lines, next) = match state {
            State::NoAddress => (Vec::new(), "Enter a computer name or an IP address first."),
            State::Open => (
                Vec::new(),
                "This Mac is open now. The statistics in its window show how its video and sound \
                 arrive.",
            ),
            State::Report(report) => (lines(report).into(), next(report)),
        };
        let rows = lines
            .into_iter()
            .map(|(name, line)| row(name, line, palette));
        let again = matches!(state, State::Report(report) if report.done()).then(|| {
            button("check-again", "Check again", palette)
                .on_click(cx.listener(|this, _, _, cx| this.check(cx)))
        });
        let next = div()
            .id("check-next")
            .role(gpui::Role::Status)
            .min_h(px(40.0))
            .child(next);
        panel("check", "Check connection", palette)
            .children((!address.is_empty()).then(|| label(address.clone(), palette).mt(px(-10.0))))
            .child(div().flex().flex_col().gap(px(10.0)).children(rows))
            .child(next)
            .child(
                div()
                    .flex()
                    .children(again)
                    .child(div().flex_1())
                    .child(self.close_button("check-done", "Done", palette, cx)),
            )
    }
}

fn line<T: Copy>(step: Step<T>, says: impl Fn(T) -> (Sign, &'static str)) -> Line {
    match step {
        Step::Pending => (Sign::Pending, "…", None),
        Step::NotTested => (Sign::NotTested, "Not tested", None),
        Step::Done { outcome, took } => {
            let (sign, text) = says(outcome);
            (sign, text, Some(took))
        }
    }
}

/// Each stage, and what came of it.
fn lines(report: &Report) -> [(&'static str, Line); 4] {
    let mut name = line(report.name, |name| match name {
        Name::Skipped => (Sign::Good, "Not needed"),
        Name::Found { .. } => (Sign::Good, "Found"),
        Name::Unknown => (Sign::Bad, "Not found"),
        Name::TimedOut => (Sign::Bad, "No answer in time"),
        Name::Failed => (Sign::Bad, "The lookup failed"),
    });
    if report.name.outcome() == Some(Name::Skipped) {
        name.2 = None;
    }
    let tcp = line(report.tcp, |tcp| match tcp {
        Tcp::Connected => (Sign::Good, "Open"),
        Tcp::Refused => (Sign::Bad, "Refused"),
        Tcp::TimedOut => (Sign::Bad, "No answer in time"),
        Tcp::Unreachable => (Sign::Bad, "No way there"),
        Tcp::Failed => (Sign::Bad, "Failed"),
    });
    let greeting = line(report.greeting, |greeting| match greeting {
        Greeting::ScreenSharing => (Sign::Good, "Answers"),
        Greeting::OtherVnc => (Sign::Bad, "Another VNC server answers"),
        Greeting::NotVnc => (Sign::Bad, "Something else answers"),
        Greeting::Silent => (Sign::Bad, "Connected, but silent"),
        Greeting::Closed => (Sign::Bad, "Closed at once"),
    });
    let rest = (Sign::NotTested, "Not tested", None);
    [
        ("Name", name),
        ("Connection", tcp),
        ("Screen Sharing", greeting),
        ("Sign-in, video, sound", rest),
    ]
}

/// The one thing to do next, about the first stage that did not work.
fn next(report: &Report) -> &'static str {
    match report.name.outcome() {
        None => return "Looking up the name…",
        Some(Name::Unknown) => {
            return "Check the spelling. A name that ends in .local works only on the Mac's own \
                    network.";
        }
        Some(Name::TimedOut | Name::Failed) => {
            return "This PC could not ask for the name. Check its network, or try the Mac's IP \
                    address.";
        }
        Some(Name::Skipped | Name::Found { .. }) => {}
    }
    match (report.tcp, report.tcp.outcome()) {
        (Step::Pending, _) => return "Connecting…",
        (_, Some(Tcp::Connected)) => {}
        (_, Some(Tcp::Refused)) => {
            return "A computer is there, but nothing takes connections. Turn on Screen Sharing \
                    on the Mac, in System Settings under General, Sharing.";
        }
        (_, Some(Tcp::TimedOut)) => {
            return "Check that the Mac is awake, that Screen Sharing is on, and that this PC is \
                    on its network or VPN. A firewall can also be the reason.";
        }
        (_, Some(Tcp::Unreachable | Tcp::Failed)) => {
            return "This PC knows no way to that network. Check its network or VPN.";
        }
        (_, None) => return "There was no time for the rest. Check again.",
    }
    match (report.greeting, report.greeting.outcome()) {
        (Step::Pending, _) => "Waiting for Screen Sharing…",
        (_, Some(Greeting::ScreenSharing)) => {
            "The way is open. Whether the Mac lets you in shows only when you connect."
        }
        (_, Some(Greeting::OtherVnc)) => {
            "That is not macOS' own Screen Sharing, which Farpane needs. Check the address and \
             the port."
        }
        (_, Some(Greeting::NotVnc)) => "Check the port. Screen Sharing usually has 5900.",
        (_, Some(Greeting::Silent | Greeting::Closed)) => {
            "Screen Sharing may still be starting. Wait a moment and check again, or turn it off \
             and on again on the Mac."
        }
        (_, None) => "There was no time for the rest. Check again.",
    }
}

fn row(name: &'static str, (sign, text, took): Line, palette: &Palette) -> Div {
    let mark = match sign {
        Sign::Good => Some((icons::CHECK, palette.ink)),
        Sign::Bad => Some((icons::PROBLEM, palette.danger)),
        Sign::Pending | Sign::NotTested => None,
    };
    let ink = match mark {
        Some(_) => palette.ink,
        None => palette.dim,
    };
    let took = took.map(|took| match took.as_millis() {
        time @ 0..1000 => format!("{time} ms"),
        _ => format!("{:.1} s", took.as_secs_f32()),
    });
    div()
        .h(px(22.0))
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .flex_none()
                .size(px(18.0))
                .children(mark.map(|(path, color)| icon(path, 18.0, color))),
        )
        .child(div().flex_none().w(px(160.0)).child(name))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(ink)
                .font_weight(FontWeight::MEDIUM)
                .child(text),
        )
        .children(took.map(|took| label(took, palette).flex_none()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done<T>(outcome: T) -> Step<T> {
        let took = Duration::from_millis(5);
        Step::Done { outcome, took }
    }

    #[test]
    fn a_stage_that_was_not_reached_is_never_called_bad() {
        let report = Report {
            name: done(Name::Unknown),
            tcp: Step::NotTested,
            greeting: Step::NotTested,
        };
        let signs = lines(&report).map(|(_, (sign, ..))| sign);
        assert_eq!(
            signs,
            [Sign::Bad, Sign::NotTested, Sign::NotTested, Sign::NotTested]
        );
        assert!(next(&report).contains("spelling"));
    }

    #[test]
    fn an_open_way_claims_neither_a_sign_in_nor_which_mac_it_is() {
        let report = Report {
            name: done(Name::Skipped),
            tcp: done(Tcp::Connected),
            greeting: done(Greeting::ScreenSharing),
        };
        let lines = lines(&report);
        assert_eq!(lines[3].1, (Sign::NotTested, "Not tested", None));
        assert!(next(&report).contains("only when you connect"));
    }

    #[test]
    fn the_advice_is_about_the_first_stage_that_failed() {
        let with = |tcp, greeting| {
            next(&Report {
                name: done(Name::Found { count: 2 }),
                tcp,
                greeting,
            })
        };
        assert!(with(Step::Pending, Step::Pending).starts_with("Connecting"));
        assert!(with(done(Tcp::Refused), Step::NotTested).contains("Turn on Screen Sharing"));
        let late = with(done(Tcp::TimedOut), Step::NotTested);
        assert!(late.contains("can also be"), "it does not blame a firewall");
        assert!(with(done(Tcp::Connected), done(Greeting::NotVnc)).contains("port"));
        assert!(with(Step::NotTested, Step::NotTested).contains("no time"));
    }
}
