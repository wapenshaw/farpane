//! Checks, on a real Mac, the facts that the pointer shape, the clipboard and
//! the monitor names depend on. It prints numbers and shapes only: never the
//! pixels of the Mac's screen, nor the text of its clipboard. Run it once and
//! copy its output.
//!
//! ```text
//! FARPANE_PASSWORD=… cargo run --release -p farpane-session --example mac_facts -- \
//!     <address> <user> [--wait <seconds>] [--clipboard]
//! cargo run -p farpane-session --example mac_facts -- --fake
//! ```
//!
//! `--fake` runs the same checks against the scripted Mac, to test this file.
//! Each part opens its own session, one after another, as rule 10 asks.
//!
//! What to look for in the output:
//! - `pointer`: the shapes come as `0x450` only; `cursor messages` counts them
//!   in view only and in control, per quality. `pointer painted` is `yes` when
//!   the picture changed where the pointer was, and nowhere else. Otherwise the
//!   Mac leaves its pointer out of the picture while it sends the shape.
//! - `clipboard`: a text that is sent has to come back when it is asked for.

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{env, thread};

use anyhow::Context as _;
use fake_mac::{Answer, Board, Desktop, Script};
use farpane_session::input::Input;
use farpane_session::screen::Picture;
use farpane_session::{Address, Cursor, Event, Login, Mode, Options, Session};

const PATIENCE: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_millis(1500);
/// Pixels either side of the pointer that are compared.
const AROUND: usize = 24;

/// Where the Mac is, and how the user signs in.
struct Target {
    address: Address,
    user: String,
    password: String,
    /// Whether each session is a scripted Mac of its own, from `fake_mac`.
    fake: bool,
}

/// What the scripted Mac does, when there is one.
fn scripted() -> Script {
    Script {
        desktop: Desktop::Shapes,
        board: Board {
            text: Some("from the fake Mac".into()),
            changed: true,
            answer: Answer::Finished,
            picture: None,
        },
        ..Script::default()
    }
}

struct Opened {
    session: Session,
    events: Receiver<Event>,
    /// What came before the picture opened.
    before: Vec<Event>,
    size: (u16, u16),
}

fn open(target: &Target, options: Options) -> anyhow::Result<Opened> {
    let (sender, events) = mpsc::channel();
    let login = Login {
        username: target.user.clone(),
        password: target.password.clone().into(),
        viewer: "Farpane".into(),
    };
    let address = if target.fake {
        // One scripted Mac serves one session.
        let (address, _mac) = fake_mac::listen(scripted());
        Address {
            host: "127.0.0.1".into(),
            port: address.port(),
        }
    } else {
        target.address.clone()
    };
    let session = Session::start(address, login, options, move |event| {
        let _ = sender.send(event);
    });
    let mut before = Vec::new();
    loop {
        match events
            .recv_timeout(PATIENCE)
            .context("the Mac did not open")?
        {
            Event::Opened { size, .. } => {
                return Ok(Opened {
                    session,
                    events,
                    before,
                    size,
                });
            }
            Event::Ended { why, .. } => anyhow::bail!("the session ended: {why}"),
            event => before.push(event),
        }
    }
}

/// The pixels of the picture around a point, as blue, green, red and alpha,
/// with the picture's width. The point is in the picture's own pixels.
fn around(session: &Session, desktop: (u16, u16), at: (usize, usize)) -> Option<(Vec<u8>, usize)> {
    let mut out = None;
    session.screen.take(true, |picture| {
        let (width, height, rows) = match picture {
            Picture::Pixels(frame, _) => {
                let (width, height) = frame.size();
                (
                    usize::from(width),
                    usize::from(height),
                    frame.bgra().to_vec(),
                )
            }
            // The luma of a video frame, one byte a pixel.
            Picture::Video(video) => {
                let (width, height) = video.size();
                let mut luma = vec![0; usize::from(width) * usize::from(height)];
                for (top, rows, strip) in video.strips(true) {
                    for (row, line) in strip.rows(0).take(usize::from(rows)).enumerate() {
                        let start = (usize::from(top) + row) * usize::from(width);
                        luma[start..start + usize::from(width)]
                            .copy_from_slice(&line[..usize::from(width)]);
                    }
                }
                (usize::from(width), usize::from(height), luma)
            }
        };
        let bytes = if rows.len() == width * height * 4 {
            4
        } else {
            1
        };
        // The desktop's point, in the picture's pixels.
        let at = (
            at.0 * width / usize::from(desktop.0).max(1),
            at.1 * height / usize::from(desktop.1).max(1),
        );
        let (x0, y0) = (at.0.saturating_sub(AROUND), at.1.saturating_sub(AROUND));
        let (x1, y1) = ((at.0 + AROUND).min(width), (at.1 + AROUND).min(height));
        let mut area = Vec::new();
        for y in y0..y1 {
            let from = (y * width + x0) * bytes;
            area.extend_from_slice(&rows[from..from + (x1 - x0) * bytes]);
        }
        out = Some((area, bytes));
    });
    out
}

/// How many pixels differ between two areas, comparing each pixel's bytes.
fn changed(before: &(Vec<u8>, usize), after: &(Vec<u8>, usize)) -> usize {
    if before.0.len() != after.0.len() || before.1 != after.1 {
        return usize::MAX;
    }
    before
        .0
        .chunks(before.1)
        .zip(after.0.chunks(after.1))
        .filter(|(a, b)| a != b)
        .count()
}

fn shape_of(cursor: &Option<Cursor>) -> String {
    match cursor {
        Some(cursor) => {
            // None at all, and the colors come multiplied with their alpha.
            let (pixels, _) = cursor.bgra.as_chunks::<4>();
            let above = |pixel: &&[u8; 4]| pixel[..3].iter().any(|color| *color > pixel[3]);
            format!(
                "{}x{} hotspot {},{}, {} of {} pixels brighter than their alpha",
                cursor.size.0,
                cursor.size.1,
                cursor.hotspot.0,
                cursor.hotspot.1,
                pixels.iter().filter(above).count(),
                pixels.len()
            )
        }
        None => "arrow".into(),
    }
}

fn displays(target: &Target) -> anyhow::Result<()> {
    println!("== displays");
    let opened = open(target, Mode::FullQuality.into())?;
    // The displays are told before the picture opens.
    let monitors = opened
        .before
        .iter()
        .find_map(|event| match event {
            Event::Monitors(monitors) => Some(monitors.clone()),
            _ => None,
        })
        .unwrap_or_default();
    println!(
        "displays: {}, desktop {}x{}",
        monitors.len(),
        opened.size.0,
        opened.size.1
    );
    for monitor in &monitors {
        println!(
            "  main {:5}  points {}x{}  pixels {}x{}",
            monitor.main, monitor.points.0, monitor.points.1, monitor.pixels.0, monitor.pixels.1,
        );
    }
    opened.session.close();
    Ok(())
}

/// The pointer, in each quality and in view only and in control.
fn pointer(target: &Target) -> anyhow::Result<()> {
    println!("== pointer (encoding 0x450 for shapes; the position, 0x44c, is not visible here)");
    let qualities = [
        ("standard", Mode::Standard),
        ("full", Mode::FullQuality),
        ("high performance", Mode::HighPerformance(None)),
    ];
    for (name, mode) in qualities {
        if target.fake && matches!(mode, Mode::HighPerformance(_)) {
            println!("{name}: not run against the scripted Mac, which has no video");
            continue;
        }
        for control in [false, true] {
            let options = Options {
                control,
                ..mode.into()
            };
            let opened = open(target, options)?;
            let session = &opened.session;
            let (mut messages, mut shapes) = (0, Vec::<String>::new());
            let until = Instant::now() + Duration::from_secs(4);
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                match opened.events.recv_timeout(left) {
                    Ok(Event::Cursor(cursor)) => {
                        messages += 1;
                        let shape = shape_of(&cursor);
                        if !shapes.contains(&shape) {
                            shapes.push(shape);
                        }
                    }
                    Ok(Event::Ended { why, .. }) => anyhow::bail!("the session ended: {why}"),
                    Ok(_) | Err(_) => {}
                }
            }
            println!(
                "{name}, {}: cursor messages {messages} in 4 s, shapes {shapes:?}",
                if control { "control" } else { "view only" },
            );
            if control && !matches!(mode, Mode::HighPerformance(_)) {
                paints(session, &opened.events, opened.size)?;
            }
            session.close();
        }
    }
    Ok(())
}

/// Move the pointer to one spot and then away, and compare the same area of
/// the picture. Before the pointer and after it, nothing may differ.
fn paints(session: &Session, events: &Receiver<Event>, desktop: (u16, u16)) -> anyhow::Result<()> {
    let at = (usize::from(desktop.0) / 4, usize::from(desktop.1) / 4);
    let far = (
        usize::from(desktop.0) * 3 / 4,
        usize::from(desktop.1) * 3 / 4,
    );
    let settle = |spot: (usize, usize)| {
        session.input(Input::Move(spot.0 as u16, spot.1 as u16));
        let until = Instant::now() + SETTLE;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            let _ = events.recv_timeout(left);
        }
    };
    settle(at);
    let with = around(session, desktop, at).context("no picture")?;
    settle(far);
    let away = around(session, desktop, at).context("no picture")?;
    settle(far);
    let later = around(session, desktop, at).context("no picture")?;
    let (moved, still) = (changed(&with, &away), changed(&away, &later));
    println!(
        "  pointer painted: {} (pixels of {} that differ with the pointer there: {moved}; \
         between two moments without it: {still})",
        if moved > 0 && still == 0 { "yes" } else { "no" },
        with.0.len() / with.1,
    );
    Ok(())
}

/// The clipboard: what the Mac's holds, then a text sent there and asked back.
/// The Mac's own text is put back after. If it holds anything else, nothing is
/// sent, as that could not be put back.
fn clipboard(target: &Target, wait: Duration) -> anyhow::Result<()> {
    println!("== clipboard (only counts and shapes are shown)");
    let opened = open(target, Mode::FullQuality.into())?;
    let session = &opened.session;
    session.share_clipboard(true, true);
    session.set_focused(true);
    session.ask_for_clipboard();
    let (mut formats, mut original) = (None, None);
    listen(&opened.events, wait, |event| match event {
        Event::Formats(found) => formats = Some(found),
        Event::Clipboard { text, .. } => original = Some(text.0),
        _ => {}
    })?;
    let Some(formats) = formats else {
        println!("no answer to a request in {} s", wait.as_secs());
        session.close();
        return Ok(());
    };
    for (name, size) in &formats {
        println!("  {name}: {size} B");
    }
    let only_text = formats
        .iter()
        .all(|(name, _)| name.contains("plain-text") || name.contains("String") || name.is_empty());
    println!(
        "text: {:?} bytes, only text: {only_text}",
        original.as_ref().map(String::len)
    );
    if !only_text {
        println!("nothing sent, as this could not be put back");
        session.close();
        return Ok(());
    }

    let token = format!("token {:x}\nZoë 🙂", std::process::id());
    session.send_clipboard(token.clone());
    let mut changes = 0;
    let mut came = 0;
    let mut hear = |event| match event {
        Event::ClipboardChanged => changes += 1,
        Event::Clipboard { text, echo } if text.0 == token && echo => came += 1,
        _ => {}
    };
    listen(&opened.events, wait, &mut hear)?;
    session.ask_for_clipboard();
    listen(&opened.events, wait, &mut hear)?;
    println!("the Mac told of {changes} changes, and gave the sent text back {came} times");
    session.send_clipboard(original.clone().unwrap_or_default());
    session.ask_for_clipboard();
    let mut back = false;
    listen(&opened.events, wait, |event| {
        if let Event::Clipboard { text, .. } = event {
            back = Some(&text.0) == original.as_ref();
        }
    })?;
    println!("the Mac's own text is back: {back}");
    session.close();
    Ok(())
}

/// Hand each event of a while to `hear`.
fn listen(
    events: &Receiver<Event>,
    wait: Duration,
    mut hear: impl FnMut(Event),
) -> anyhow::Result<()> {
    let until = Instant::now() + wait;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(Event::Ended { why, .. }) => anyhow::bail!("the session ended: {why}"),
            Ok(event) => hear(event),
            Err(_) => {}
        }
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let fake = args.iter().position(|arg| arg == "--fake");
    let fake = fake.map(|at| args.remove(at)).is_some();
    let only_clipboard = args.iter().position(|arg| arg == "--clipboard");
    let only_clipboard = only_clipboard.map(|at| args.remove(at)).is_some();
    let wait = match args.iter().position(|arg| arg == "--wait") {
        Some(at) => {
            args.remove(at);
            Duration::from_secs(args.remove(at).parse()?)
        }
        None => Duration::from_secs(3),
    };
    let target = if fake {
        Target {
            address: Address {
                host: "127.0.0.1".into(),
                port: 0,
            },
            user: fake_mac::USER.into(),
            password: fake_mac::PASSWORD.into(),
            fake,
        }
    } else {
        let [address, user] = &args[..] else {
            anyhow::bail!(
                "give an address and a user name, and FARPANE_PASSWORD in the environment"
            );
        };
        Target {
            address: address.parse()?,
            user: user.clone(),
            password: env::var("FARPANE_PASSWORD").context("FARPANE_PASSWORD")?,
            fake,
        }
    };
    if !only_clipboard {
        displays(&target)?;
        pointer(&target)?;
    }
    clipboard(&target, wait)?;
    thread::sleep(Duration::from_millis(100));
    println!("done");
    Ok(())
}
