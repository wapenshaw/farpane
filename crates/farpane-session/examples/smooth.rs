//! Measures what a real Mac does with the limits that Smooth asks for, through
//! the same session that the app uses, on the Mac's own monitor.
//!
//! ```text
//! FARPANE_PASSWORD=… FARPANE_FFMPEG=<folder> cargo run --release -p farpane-session \
//!     --example smooth -- <address> <user> [--move] [--save <folder>] <Mbit/s>:<seconds>…
//! ```
//!
//! Each step changes the limit within the one session, or keeps the limit it
//! starts with if it has the same. With `--move` it opens and closes Mission
//! Control all the time, so that enough of the screen changes to reach a limit.
//! With `--save <folder>` the last picture of each step is kept as raw 8-bit
//! video, to see how sharp the text is. It shows the Mac's screen.
//! It needs a password only once and never signs in again after a refusal.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use anyhow::Context as _;
use farpane_protocol::frame::plane_size;
use farpane_session::input::{Input, Modifiers};
use farpane_session::screen::{Picture, Video};
use farpane_session::{Event, Login, Mode, Options, Session};

const SECOND: Duration = Duration::from_secs(1);
/// Mission Control opens or closes in less than this.
const TOGGLE: Duration = Duration::from_millis(900);

fn toggle(session: &Session) {
    let keys = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    session.input(Input::KeyDown("up".into(), keys));
    session.input(Input::ReleaseAll);
}

fn keep(path: &Path, video: &Video) {
    let mut out = Vec::new();
    for plane in 0..3 {
        let (size, half) = (video.size(), video.half_color());
        let (width, _) = plane_size(size, half, plane);
        for (_, rows, strip) in video.strips(true) {
            let rows = strip
                .rows(plane)
                .take(plane_size((size.0, rows), half, plane).1);
            out.extend(rows.flat_map(|row| &row[..width]));
        }
    }
    if let Err(error) = fs::write(path, out) {
        println!("not saved: {error}");
    }
}

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let moves = args.iter().position(|arg| arg == "--move");
    let moves = moves.map(|at| args.remove(at)).is_some();
    let save = args.iter().position(|arg| arg == "--save");
    let save = save.map(|at| PathBuf::from(args.drain(at..at + 2).nth(1).expect("two")));
    let [address, user, steps @ ..] = &args[..] else {
        anyhow::bail!("give an address, a user and steps such as 30:15");
    };
    let steps = steps
        .iter()
        .map(|step| {
            let (limit, seconds) = step
                .split_once(':')
                .context("a step is <Mbit/s>:<seconds>")?;
            Ok((limit.parse::<u32>()?, seconds.parse::<u32>()?))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let &(first, _) = steps.first().context("no steps")?;
    let login = Login {
        username: user.clone(),
        password: env::var("FARPANE_PASSWORD")
            .context("FARPANE_PASSWORD")?
            .into(),
        viewer: "Farpane".into(),
    };
    let options = Options {
        control: moves,
        most_bits: first * 1_000_000,
        ..Mode::HighPerformance(None).into()
    };
    let (sender, events) = mpsc::channel();
    let session = Session::start(address.parse()?, login, options, move |event| {
        let _ = sender.send(event);
    });
    loop {
        match events.recv()? {
            Event::Opened { size, control, .. } => {
                println!("opened at {size:?}, control {control}");
                break;
            }
            Event::Ended { why, .. } => anyhow::bail!(why),
            _ => {}
        }
    }

    let (mut open, mut toggled) = (false, Instant::now());
    session.meter.take(Instant::now());
    let mut outcome = Ok(());
    'steps: for (step, (limit, seconds)) in steps.into_iter().enumerate() {
        session.set_limit(limit * 1_000_000);
        println!("limit {limit} Mbit/s\n  second  Mbit/s  pictures  longest gap  lost");
        let began = Instant::now();
        for second in 1..=seconds {
            let until = began + second * SECOND;
            while Instant::now() < until {
                if moves && toggled.elapsed() > TOGGLE {
                    toggle(&session);
                    (open, toggled) = (!open, Instant::now());
                }
                thread::sleep(Duration::from_millis(20));
            }
            let stats = session.meter.take(Instant::now());
            println!(
                "  {second:6}  {:6.1}  {:8}  {:8} ms  {:4}",
                stats.bytes as f64 * 8.0 / stats.over.as_secs_f64() / 1e6,
                stats.updates,
                stats.longest_gap.as_millis(),
                stats.lost,
            );
            for event in events.try_iter() {
                if let Event::Ended { why, .. } = event {
                    outcome = Err(anyhow::anyhow!(why));
                    break 'steps;
                }
            }
        }
        if let Some(folder) = &save {
            session.screen.take(true, |picture| {
                if let Picture::Video(video) = picture {
                    let (width, height) = video.size();
                    let color = if video.half_color() { "420" } else { "444" };
                    let name = format!("{step}-{limit}-{width}x{height}-{color}.yuv");
                    keep(&folder.join(name), video);
                }
            });
        }
    }
    if open {
        thread::sleep(TOGGLE);
        toggle(&session);
    }
    session.close();
    outcome
}
