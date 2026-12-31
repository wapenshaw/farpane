//! Gate G answers two questions, over the sessions that the app uses.
//!
//! B15: does the Mac get every key and click from the moment on which Farpane's window
//! takes them? It ignores them for a while after signing in, and the session keeps them
//! back for that long. In each picture mode a numbered series of both goes to
//! `pages/input.html`, which lights a box for each one that arrives.
//!
//! C11: how does the pointer's shape come in Smooth? The video's session watches
//! one pixel once a second. That and each other area and interval gets a session of
//! its own, while the pointer moves between places of the page with different shapes.
//!
//! Nothing is typed or clicked until the page is found in the Mac's picture, and
//! every key and button is let go as soon as it is pressed. No picture is kept.

mod page;

pub use page::{KEYS, MOST, Page, Picture, Unseen};

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use farpane_session::input::{Button, Input};
use farpane_session::{Address, Event, Fault, IGNORES_INPUT, Login, Mode, Options, Session, Stage};
use zeroize::Zeroizing;

/// What the video's session asks for today: one pixel, once a second.
pub const TODAY: u32 = farpane_session::HOLD_INTERVAL;
/// The short interval, 30 times a second.
pub const SHORT: u32 = 33_333;
/// Pushes off, after asking for the area once, as OrchardScreen does.
pub const OFF: u32 = farpane_protocol::messages::PUSH_OFF;
/// An ignored start shorter than this could go unseen if the first key is this late.
const LATE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy)]
pub struct Plan {
    /// How many keys and clicks, and how long from one to the next.
    pub inputs: usize,
    pub every: Duration,
    /// How long the last of them may take to show.
    pub arrive: Duration,
    /// How long after the last one the page is empty again, with room to spare.
    pub empties: Duration,
    /// Before the pointer's first move, after each, and how often it goes round.
    pub settle: Duration,
    pub hold: Duration,
    pub rounds: usize,
    /// How long a session may take to open, and then to show the page.
    pub open: Duration,
    pub page: Duration,
    /// How long to wait for someone to put the page on the Mac's screen, if it is
    /// not there at first.
    pub put: Duration,
    /// Also measure Smooth, which needs FFmpeg.
    pub smooth: bool,
    /// For how long after signing in the session keeps input back.
    pub input_after: Duration,
    /// How long before Smooth is tried again while another viewer has it.
    pub again: Duration,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            inputs: MOST,
            every: Duration::from_millis(100),
            arrive: Duration::from_millis(1500),
            empties: Duration::from_secs(6),
            settle: Duration::from_secs(3),
            hold: Duration::from_secs(2),
            rounds: 2,
            open: Duration::from_secs(60),
            page: Duration::from_secs(5),
            put: Duration::from_secs(120),
            smooth: true,
            input_after: IGNORES_INPUT,
            again: Duration::from_secs(5),
        }
    }
}

/// The picture a session has now, if it has one.
pub type Look<'a> = &'a dyn Fn(&Session) -> Option<Picture>;

/// The decoded picture, made so small that reading it takes a moment only. The
/// page's boxes are still many pixels across.
pub fn decoded(session: &Session) -> Option<Picture> {
    let (size, bgra) = session.screen.still()?.small((800, 600));
    Some(Picture { size, bgra })
}

pub struct Mac<'a> {
    pub address: &'a Address,
    pub username: &'a str,
    pub password: &'a Zeroizing<String>,
}

/// What became of the keys and clicks of one mode.
#[derive(Debug, Clone)]
pub struct Series {
    pub mode: &'static str,
    /// How long before the window would take input the Mac had taken the password.
    pub signed_in: Duration,
    /// How many of each were kept back, and went out at once when the Mac listened.
    pub kept: usize,
    /// When each pair was sent, from the moment the window would take input.
    pub sent: Vec<Duration>,
    pub keys: Vec<bool>,
    pub clicks: Vec<bool>,
}

impl Series {
    /// The first of these that arrived, and how many were lost before it.
    fn first(&self, arrived: &[bool]) -> Option<(usize, Duration)> {
        let at = arrived.iter().position(|&arrived| arrived)?;
        Some((at, self.sent[at]))
    }
}

/// What one way of asking brought.
#[derive(Debug, Clone)]
pub struct Watch {
    pub whole: bool,
    pub interval: u32,
    pub moves: usize,
    /// How long after each move that brought a shape it came.
    pub after: Vec<Duration>,
    /// How many different shapes came.
    pub shapes: usize,
    pub bytes_a_second: f64,
    pub pictures_a_second: f64,
}

impl Watch {
    /// A shape for most moves.
    fn works(&self) -> bool {
        self.after.len() * 4 >= self.moves * 3
    }

    fn middle(&self) -> Option<Duration> {
        let mut after = self.after.clone();
        after.sort_unstable();
        after.get(after.len() / 2).copied()
    }

    fn name(&self) -> String {
        let area = if self.whole {
            "whole screen"
        } else {
            "one pixel"
        };
        let interval = match self.interval {
            TODAY => "once a second",
            SHORT => "30 a second",
            _ => "pushes off",
        };
        format!("{area}, {interval}")
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub series: Vec<Series>,
    pub watches: Vec<Watch>,
    /// Why the gate stopped early, without names or addresses.
    pub stopped: Option<String>,
    /// What could not be measured, although the gate went on.
    pub unread: Vec<String>,
    /// How long from one key and click to the next.
    pub every: Duration,
    pub plan_series: usize,
    pub plan_watches: usize,
}

impl Report {
    pub fn complete(&self) -> bool {
        self.stopped.is_none()
            && self.series.len() == self.plan_series
            && self.watches.len() == self.plan_watches
    }

    /// What follows for B15.
    pub fn input_follows(&self) -> String {
        if self.series.is_empty() {
            return "B15: not measured.".into();
        }
        let mut follows = self.losses_follow();
        for series in &self.series {
            let first = series.sent.first().copied().unwrap_or_default();
            if first > LATE {
                follows.push_str(&format!(
                    " In {} the first went {} ms late, so a shorter wait would not show.",
                    series.mode,
                    first.as_millis()
                ));
            }
        }
        if self.series.len() < self.plan_series {
            follows.push_str(" Not all of it was measured.");
        }
        follows
    }

    /// What was kept back is lost, although all that was sent later arrived: how many
    /// of it, and how many there were.
    fn lost_at_once(&self) -> Option<(usize, usize)> {
        let (mut lost, mut kept) = (0, 0);
        for series in &self.series {
            for arrived in [&series.keys, &series.clicks] {
                let (early, live) = arrived.split_at(series.kept.min(arrived.len()));
                if live.contains(&false) {
                    return None;
                }
                lost += early.iter().filter(|&&arrived| !arrived).count();
                kept += early.len();
            }
        }
        (lost > 0).then_some((lost, kept))
    }

    fn losses_follow(&self) -> String {
        if let Some((lost, kept)) = self.lost_at_once() {
            return format!(
                "B15: the Mac took all that was sent once it listened, but lost {lost} of the \
                 {kept} keys and clicks that were kept back for it and sent at once. They have to \
                 go out one after another, or a little later."
            );
        }
        let (mut longest, mut since_sign_in) = (Duration::ZERO, Duration::ZERO);
        let mut ignoring = Vec::new();
        for series in &self.series {
            for arrived in [&series.keys, &series.clicks] {
                let Some((first, at)) = series.first(arrived) else {
                    return format!(
                        "B15: in {} no key or no click arrived at all, so this says nothing. Check \
                         that the page was in front, and run it again.",
                        series.mode
                    );
                };
                if arrived[first..].contains(&false) {
                    return "B15: some were lost in between, not only at the start. Run it again \
                            before changing anything."
                        .into();
                }
                if first > 0 {
                    longest = longest.max(at);
                    since_sign_in = since_sign_in.max(at + series.signed_in);
                    if !ignoring.contains(&series.mode) {
                        ignoring.push(series.mode);
                    }
                }
            }
        }
        if ignoring.is_empty() {
            return "B15: no key or click was lost right after connecting. Nothing to change."
                .into();
        }
        // Rounded up, so that it is not too short.
        let up = |time: Duration| (time.as_secs_f64() * 10.0).ceil() / 10.0;
        format!(
            "B15: the Mac ignored input at the start in {}, for up to {:.1} s after the window \
             takes it, which is {:.1} s after signing in. Farpane has to keep it back for longer.",
            ignoring.join(", "),
            up(longest),
            up(since_sign_in)
        )
    }

    /// What follows for C11.
    pub fn pointer_follows(&self) -> String {
        let today = self
            .watches
            .iter()
            .find(|watch| !watch.whole && watch.interval == TODAY);
        let Some(today) = today else {
            return "C11: not measured.".into();
        };
        if today.works() {
            return "C11: what Smooth asks for brings the shape. If the app shows an arrow, that \
                    has another cause."
                .into();
        }
        let enough = today.pictures_a_second * 0.9;
        let working = self.watches.iter().filter(|watch| watch.works());
        let free = working
            .clone()
            .filter(|watch| watch.pictures_a_second >= enough)
            // Waits and data this close are the same, and then the first of
            // them is the nearest to today's.
            .min_by_key(|watch| {
                let wait = watch.middle().map_or(0, |wait| wait.as_millis() / 250);
                (wait, watch.bytes_a_second as u64 / 10_000)
            });
        if let Some(watch) = free {
            return format!(
                "C11: \"{}\" brings the shape without costing pictures. Smooth should ask for that.",
                watch.name()
            );
        }
        match working.max_by(|a, b| a.pictures_a_second.total_cmp(&b.pictures_a_second)) {
            Some(watch) => format!(
                "C11: the shape comes, but costs pictures, {:.0} a second rather than {:.0} at best \
                 (\"{}\"). Decide whether it is worth it.",
                watch.pictures_a_second,
                today.pictures_a_second,
                watch.name()
            ),
            None => {
                "C11: no way of asking that was tried brought the shape for most moves. Smooth \
                     keeps the PC's arrow."
                    .into()
            }
        }
    }
}

/// The numbers of those that did not arrive, counted from 1, such as `1-18, 25`.
fn lost(arrived: &[bool]) -> String {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (at, _) in arrived.iter().enumerate().filter(|(_, arrived)| !**arrived) {
        match ranges.last_mut() {
            Some((_, last)) if *last == at => *last = at + 1,
            _ => ranges.push((at + 1, at + 1)),
        }
    }
    if ranges.is_empty() {
        return "none".into();
    }
    let range = |&(first, last): &(usize, usize)| match first == last {
        true => first.to_string(),
        false => format!("{first}-{last}"),
    };
    ranges.iter().map(range).collect::<Vec<_>>().join(", ")
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let milliseconds = |time: Option<Duration>| {
            time.map_or("-".into(), |time| format!("{} ms", time.as_millis()))
        };
        writeln!(f, "Gate G, Farpane {}", env!("CARGO_PKG_VERSION"))?;
        if let Some(series) = self.series.first() {
            writeln!(
                f,
                "\nB15: {} keys and {} clicks, one of each every {} ms, from when the window takes input",
                series.sent.len(),
                series.sent.len(),
                self.every.as_millis()
            )?;
            writeln!(
                f,
                "{:<9} {:>9} {:>10} {:>9} {:>10} {:>11}  {:<14} Clicks lost",
                "Mode",
                "Signed in",
                "First sent",
                "Kept back",
                "First key",
                "First click",
                "Keys lost"
            )?;
        }
        for series in &self.series {
            let first = |arrived: &[bool]| milliseconds(series.first(arrived).map(|(_, at)| at));
            writeln!(
                f,
                "{:<9} {:>9} {:>10} {:>9} {:>10} {:>11}  {:<14} {}",
                series.mode,
                format!("-{} ms", series.signed_in.as_millis()),
                milliseconds(series.sent.first().copied()),
                series.kept,
                first(&series.keys),
                first(&series.clicks),
                lost(&series.keys),
                lost(&series.clicks)
            )?;
        }
        if !self.watches.is_empty() {
            writeln!(
                f,
                "\nC11: the pointer's shape in Smooth, with the video running"
            )?;
            writeln!(
                f,
                "{:<46} {:>8} {:>6} {:>11} {:>9} {:>9} {:>10}",
                "Watched", "Shapes", "Kinds", "Middle wait", "Longest", "TCP KB/s", "Pictures/s"
            )?;
        }
        for watch in &self.watches {
            writeln!(
                f,
                "{:<46} {:>8} {:>6} {:>11} {:>9} {:>9.1} {:>10.1}",
                watch.name(),
                format!("{} of {}", watch.after.len(), watch.moves),
                watch.shapes,
                milliseconds(watch.middle()),
                milliseconds(watch.after.iter().max().copied()),
                watch.bytes_a_second / 1000.0,
                watch.pictures_a_second
            )?;
        }
        for why in &self.unread {
            writeln!(f, "\nNOT MEASURED: {why}")?;
        }
        if let Some(why) = &self.stopped {
            writeln!(f, "\nSTOPPED: {why}")?;
        }
        writeln!(f, "\n{}\n{}", self.input_follows(), self.pointer_follows())
    }
}

/// Why something was not measured.
enum Fail {
    /// The session is gone, so the gate ends.
    Stop(String),
    /// The page could not be read in this one.
    Unread(String),
}

/// One session, and what it shows.
struct Live {
    session: Session,
    events: Receiver<Event>,
    /// How many pictures the window would have drawn.
    pictures: Arc<AtomicU32>,
    /// The desktop's size, which input refers to.
    size: (u16, u16),
    /// When the Mac had taken the password.
    signed_in: Instant,
    /// When the window would have taken input.
    ready: Instant,
}

/// Why there is no session.
enum Closed {
    /// Another viewer has Smooth, which the Mac gives only one.
    Held,
    Other(String),
}

impl Live {
    /// Connect, and wait for another viewer to let go of Smooth.
    fn open(mac: &Mac, mode: Mode, plan: Plan, say: &mut dyn FnMut(&str)) -> Result<Self, String> {
        let until = Instant::now() + plan.put;
        let mut said = false;
        loop {
            match Self::try_open(mac, mode, plan, say) {
                Ok(live) => return Ok(live),
                Err(Closed::Other(why)) => return Err(why),
                Err(Closed::Held) if Instant::now() > until => {
                    return Err("another viewer has Smooth".into());
                }
                Err(Closed::Held) if !said => {
                    said = true;
                    say(&format!(
                        "Another viewer has Smooth, which the Mac gives only one. It may be a \
                         Farpane window: close it. Waiting up to {} s.",
                        plan.put.as_secs()
                    ));
                }
                Err(Closed::Held) => {}
            }
            thread::sleep(plan.again);
        }
    }

    /// Connect as the app does, and wait for what its window waits for before it
    /// takes input: the session has opened, its picture is there, and the session
    /// takes input.
    fn try_open(
        mac: &Mac,
        mode: Mode,
        plan: Plan,
        say: &mut dyn FnMut(&str),
    ) -> Result<Self, Closed> {
        let login = Login {
            username: mac.username.to_owned(),
            password: mac.password.clone(),
            viewer: "Farpane probe".into(),
        };
        let options = Options {
            sound: false,
            // Someone else at the Mac is left alone.
            ask: false,
            input_after: plan.input_after,
            ..mode.into()
        };
        let (sender, events) = mpsc::channel();
        let session = Session::start(mac.address.clone(), login, options, move |event| {
            let _ = sender.send(event);
        });
        let pictures = Arc::new(AtomicU32::new(0));
        let (screen, drawn) = (Arc::clone(&session.screen), Arc::clone(&pictures));
        thread::spawn(move || {
            while screen.wait() {
                screen.take(false, |_| {
                    drawn.fetch_add(1, Ordering::Relaxed);
                });
            }
        });
        let until = Instant::now() + plan.open;
        let mut signed_in = Instant::now();
        let mut opened = None;
        loop {
            match events.recv_timeout(Duration::from_millis(1)) {
                Ok(Event::Stage(Stage::Securing)) => signed_in = Instant::now(),
                Ok(Event::Opened { size, control, .. }) => {
                    if !control {
                        let why = "this account may only watch the Mac";
                        return Err(Closed::Other(why.into()));
                    }
                    opened = Some(size);
                }
                Ok(Event::Ended {
                    fault: Some(Fault::Held),
                    ..
                }) => return Err(Closed::Held),
                Ok(Event::Ended {
                    why, cause, fault, ..
                }) => {
                    // It can name the Mac, so it is not part of the report.
                    say(&format!("Not for the report: {why}"));
                    let why = format!("the session ended ({cause:?}, {fault:?})");
                    return Err(Closed::Other(why));
                }
                _ => {}
            }
            if let Some(size) = opened
                && pictures.load(Ordering::Relaxed) > 0
                && session.takes_input()
            {
                let ready = Instant::now();
                return Ok(Self {
                    session,
                    events,
                    pictures,
                    size,
                    signed_in,
                    ready,
                });
            }
            if Instant::now() > until {
                let why = "the session did not open in time";
                return Err(Closed::Other(why.into()));
            }
        }
    }

    /// The events since the last look. An error once the session has ended.
    fn events(&self, say: &mut dyn FnMut(&str)) -> Result<Vec<Event>, Fail> {
        let events: Vec<Event> = self.events.try_iter().collect();
        for event in &events {
            if let Event::Ended { why, cause, .. } = event {
                say(&format!("Not for the report: {why}"));
                return Err(Fail::Stop(format!("the session ended ({cause:?})")));
            }
        }
        Ok(events)
    }

    /// Wait for the page to be in the picture and to pass `check`.
    fn page(
        &self,
        wait: Duration,
        look: Look,
        say: &mut dyn FnMut(&str),
        check: fn(&Page) -> bool,
    ) -> Result<Page, Fail> {
        let until = Instant::now() + wait;
        loop {
            self.events(say)?;
            let why = match look(&self.session).map(|picture| Page::find(&picture)) {
                None => "the Mac sent no picture".into(),
                Some(Err(unseen)) => unseen.to_string(),
                Some(Ok(page)) if !page.focused => {
                    "keys would not go to the page: click it once on the Mac".into()
                }
                Some(Ok(page)) if !check(&page) => "the page did not empty its boxes".into(),
                Some(Ok(page)) => return Ok(page),
            };
            if Instant::now() > until {
                return Err(Fail::Unread(why));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn series(
        &self,
        mode: &'static str,
        plan: Plan,
        look: Look,
        say: &mut dyn FnMut(&str),
    ) -> Result<Series, Fail> {
        let page = self.page(plan.page, look, say, Page::is_empty)?;
        if self.ready.elapsed() > LATE {
            return Err(Fail::Unread("the page was not there at first".into()));
        }
        let mut sent = Vec::new();
        let began = Instant::now();
        for (number, key) in KEYS.chars().enumerate().take(plan.inputs) {
            let due = began + plan.every * number as u32;
            thread::sleep(due.saturating_duration_since(Instant::now()));
            self.events(say)?;
            let at = page.click(number, self.size);
            sent.push(self.ready.elapsed());
            // Each is let go at once, so that nothing stays held however this ends.
            self.session.input(Input::Text(key.into()));
            let button = Button::Left;
            // The pointer goes there first, as the app's does.
            self.session.input(Input::Move(at.0, at.1));
            self.session.input(Input::Press {
                button,
                click: 1,
                at,
            });
            self.session.input(Input::Release { button, at });
        }
        thread::sleep(plan.arrive);
        self.events(say)?;
        let after = self.page(plan.page, look, say, |_| true)?;
        Ok(Series {
            mode,
            signed_in: self.ready - self.signed_in,
            kept: sent
                .iter()
                .filter(|&&at| self.ready + at < self.signed_in + plan.input_after)
                .count(),
            keys: after.keys[..sent.len()].to_vec(),
            clicks: after.clicks[..sent.len()].to_vec(),
            sent,
        })
    }

    fn watch(
        &self,
        way: Way,
        plan: Plan,
        look: Look,
        say: &mut dyn FnMut(&str),
    ) -> Result<Watch, Fail> {
        let page = self.page(plan.page, look, say, |_| true)?;
        let arrow = page.shape(0, self.size);
        self.session.input(Input::Move(arrow.0, arrow.1));
        // Today's way is what the session does by itself.
        if (way.whole, way.interval) != (false, TODAY) {
            self.session.watch_screen(way.whole, way.interval);
        }
        thread::sleep(plan.settle);
        self.events(say)?;
        let (bytes, pictures) = (
            self.session.received(),
            self.pictures.load(Ordering::Relaxed),
        );
        let began = Instant::now();
        let mut after = Vec::new();
        // With `None` for the arrow, which the Mac may only name.
        let mut kinds: Vec<Option<farpane_session::Cursor>> = Vec::new();
        let moves = 4 * plan.rounds;
        for number in 1..=moves {
            let (x, y) = page.shape(number % 4, self.size);
            let moved = Instant::now();
            self.session.input(Input::Move(x, y));
            let mut came = None;
            while moved.elapsed() < plan.hold {
                for event in self.events(say)? {
                    if let Event::Cursor(shape) = event {
                        came.get_or_insert(moved.elapsed());
                        if !kinds.contains(&shape) {
                            kinds.push(shape);
                        }
                    }
                }
                thread::sleep(Duration::from_millis(2));
            }
            after.extend(came);
        }
        let seconds = began.elapsed().as_secs_f64();
        let drawn = self.pictures.load(Ordering::Relaxed) - pictures;
        Ok(Watch {
            whole: way.whole,
            interval: way.interval,
            moves,
            after,
            shapes: kinds.len(),
            bytes_a_second: (self.session.received() - bytes) as f64 / seconds,
            pictures_a_second: f64::from(drawn) / seconds,
        })
    }
}

/// An area and an interval to ask for.
#[derive(Clone, Copy)]
struct Way {
    whole: bool,
    interval: u32,
}

const fn way(whole: bool, interval: u32) -> Way {
    Way { whole, interval }
}

/// The ways of asking that C11 compares. Today's comes first.
const WAYS: [Way; 4] = [
    way(false, TODAY),
    way(false, SHORT),
    way(true, TODAY),
    way(true, OFF),
];

pub fn run(mac: &Mac, plan: Plan, look: Look, say: &mut dyn FnMut(&str)) -> Report {
    // Smooth first, as the Mac refuses it while another viewer has it, and the
    // others are not to be measured beside one. It shows the Mac's own main
    // monitor, as a Mac saved in the app does at first.
    let smooth = ("Smooth", Mode::HighPerformance(None));
    let others = [("Standard", Mode::Standard), ("Exact", Mode::FullQuality)];
    let modes: Vec<_> = plan
        .smooth
        .then_some(smooth)
        .into_iter()
        .chain(others)
        .collect();
    let ways = if plan.smooth { &WAYS[..] } else { &[] };
    let mut report = Report {
        every: plan.every,
        plan_series: modes.len(),
        plan_watches: ways.len(),
        ..Report::default()
    };
    report.stopped = measure(mac, plan, look, say, &modes, ways, &mut report).err();
    report
}

fn measure(
    mac: &Mac,
    plan: Plan,
    look: Look,
    say: &mut dyn FnMut(&str),
    modes: &[(&'static str, Mode)],
    ways: &[Way],
    report: &mut Report,
) -> Result<(), String> {
    for &(name, mode) in modes {
        let what = format!("B15, {name}");
        // Until something was measured, someone may still have to put the page there.
        let put = report.series.is_empty().then_some(plan.put);
        let series = attempt(mac, mode, plan, put, &what, say, |live, say| {
            live.series(name, plan, look, say)
        });
        match series {
            Ok(series) => report.series.push(series),
            Err(fail) => unread(report, what, fail)?,
        }
        thread::sleep(plan.empties.saturating_sub(plan.arrive));
    }
    for (number, &way) in ways.iter().enumerate() {
        let what = format!("C11, {} of {}", number + 1, ways.len());
        let smooth = Mode::HighPerformance(None);
        let watch = attempt(mac, smooth, plan, None, &what, say, |live, say| {
            live.watch(way, plan, look, say)
        });
        match watch {
            Ok(watch) => report.watches.push(watch),
            Err(fail) => unread(report, what, fail)?,
        }
    }
    Ok(())
}

/// Measure this in a session of its own, and once more if the page cannot be read there.
/// The real Mac showed its screen three times as large in every second connection, which
/// the next one ended. With `put` it goes on trying for that long.
fn attempt<T>(
    mac: &Mac,
    mode: Mode,
    plan: Plan,
    put: Option<Duration>,
    what: &str,
    say: &mut dyn FnMut(&str),
    measures: impl Fn(&Live, &mut dyn FnMut(&str)) -> Result<T, Fail>,
) -> Result<T, Fail> {
    let mut again = false;
    let mut until = None;
    loop {
        say(&format!("{what}: connecting"));
        // One that fails ends the gate, so that no refused sign-in is tried again.
        let live = Live::open(mac, mode, plan, say).map_err(Fail::Stop)?;
        let done = measures(&live, say);
        // As the app disconnects. The next connection waits for the Mac's rest.
        live.session.close();
        let Err(Fail::Unread(why)) = &done else {
            return done;
        };
        if again && until.is_none() {
            let Some(put) = put else {
                return done;
            };
            until = Some(Instant::now() + put);
            say(&format!(
                "Waiting up to {} s for the page. On the Mac: unlock it, bring the page to the \
                 front, and click once in the page. The rest goes on by itself.",
                put.as_secs()
            ));
        }
        if until.is_some_and(|until| Instant::now() > until) {
            return done;
        }
        again = true;
        say(&format!("Not read: {why}. Trying again"));
    }
}

/// Note what could not be measured. If nothing could be so far, the page is
/// probably not on the screen at all, and the gate ends.
fn unread(report: &mut Report, what: String, fail: Fail) -> Result<(), String> {
    match fail {
        Fail::Unread(why) if !(report.series.is_empty() && report.watches.is_empty()) => {
            report.unread.push(format!("{what}: {why}"));
            Ok(())
        }
        Fail::Unread(why) | Fail::Stop(why) => Err(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(keys: &[bool], clicks: &[bool]) -> Report {
        let sent = (0..keys.len() as u64)
            .map(|i| Duration::from_millis(5 + i * 100))
            .collect();
        Report {
            series: vec![Series {
                mode: "Exact",
                signed_in: Duration::from_millis(400),
                kept: 0,
                sent,
                keys: keys.to_vec(),
                clicks: clicks.to_vec(),
            }],
            plan_series: 1,
            ..Report::default()
        }
    }

    #[test]
    fn only_losses_at_the_start_say_how_long_to_wait() {
        let start = series(&[false, false, true], &[false, true, true]);
        let follows = start.input_follows();
        assert!(follows.contains("up to 0.3 s after"), "{follows}");
        assert!(follows.contains("0.7 s after signing in"), "{follows}");
        assert!(
            series(&[true; 3], &[true; 3])
                .input_follows()
                .contains("Nothing to change")
        );
        assert!(
            series(&[true, false, true], &[true; 3])
                .input_follows()
                .contains("in between")
        );
        assert!(
            series(&[false; 3], &[true; 3])
                .input_follows()
                .contains("says nothing")
        );
        assert_eq!(lost(&[false, false, true, false]), "1-2, 4");
    }

    #[test]
    fn what_was_kept_back_is_told_from_what_was_sent_later() {
        let follows = |keys: &[bool]| {
            let mut report = series(keys, &[true; 4]);
            report.series[0].kept = 2;
            report.input_follows()
        };
        assert!(follows(&[true; 4]).contains("Nothing to change"));
        for keys in [[true, false, true, true], [false, false, true, true]] {
            assert!(follows(&keys).contains("of the 4 keys and clicks that were kept back"));
        }
        // Also what came later is lost, so that it all went out at once is not the reason.
        assert!(follows(&[false, false, false, true]).contains("for longer"));
        assert!(follows(&[false, true, false, true]).contains("in between"));
    }

    #[test]
    fn a_way_that_costs_pictures_is_not_recommended() {
        let watch = |whole, shapes: u64, pictures| Watch {
            whole,
            interval: TODAY,
            moves: 8,
            after: (0..shapes).map(Duration::from_millis).collect(),
            shapes: 4,
            bytes_a_second: 100.0,
            pictures_a_second: pictures,
        };
        let report = |watches: Vec<Watch>| Report {
            plan_watches: watches.len(),
            watches,
            ..Report::default()
        };
        let follows = |other| report(vec![watch(false, 0, 60.0), other]).pointer_follows();
        assert!(follows(watch(true, 8, 59.0)).contains("without costing pictures"));
        assert!(follows(watch(true, 8, 30.0)).contains("costs pictures"));
        assert!(follows(watch(true, 1, 60.0)).contains("no way of asking"));
        // A first key that went late cannot say that nothing is ignored.
        let mut late = series(&[true; 3], &[true; 3]);
        late.series[0].sent = vec![Duration::from_millis(900); 3];
        assert!(late.input_follows().contains("900 ms late"));
        let today = report(vec![watch(false, 8, 60.0)]).pointer_follows();
        assert!(today.contains("another cause"));
    }
}
