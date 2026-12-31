//! What a session waits for while its picture is drawn.
//!
//! ```text
//! cargo run --release -p farpane-canvas --example canvas-bench -- --live \
//!     --picture 1920x1080 --rate 30 --seconds 30 [--held 20 | --late 20]
//! ```
//!
//! The Mac is `fake-mac`, in this same process. The session is the real one, and the drawing
//! thread does what `draw` and `show` in the app's `desktop.rs` do. Keys and the pointer go
//! to the Mac all the time, and at the end the Mac has to have got every key in order.
//!
//! `--held` waits while the picture is locked, as a slow upload would, and `--late` after it
//! was let go. Both only sleep. They say what a slow graphics card would do to the rest, and
//! nothing about how long one takes. "Upload" and "show" are the time this processor spends on
//! them, as the card does its part later.
//!
//! What waits of Smooth's video is not looked at. If that is ever too much, it counts as
//! "behind". The age of a picture starts with its first part, so it includes the time in which
//! the Mac sends the others.
//!
//! With `--cycles`, sessions are opened, drawn and closed instead, and what the process has
//! by then is printed after every 10.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, ensure};
use fake_mac::{Desktop, Done, Script, media};
use farpane_canvas::layer::{Layer, Rows};
use farpane_canvas::view::View;
use farpane_session::input::{Input, Modifiers};
use farpane_session::screen::Picture;
use farpane_session::{Event, Login, Mode, Options, Route, Session};
use gpui::{
    App, AppContext as _, Bounds, Empty, WindowBackgroundAppearance, WindowBounds, WindowOptions,
    px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;

use crate::screen;

/// How often the queues are looked at.
const LOOK: Duration = Duration::from_millis(2);
/// How often the pointer moves, and how often a key goes down.
const MOVES: Duration = Duration::from_millis(8);
const KEYS: Duration = Duration::from_millis(100);
/// How many sessions are opened between two looks at the process. Long ones are looked at
/// one by one.
const BATCH: u32 = 10;
/// What ends by itself has the time to, before the process is looked at. Smooth's last
/// 240 MiB go a little over three seconds after its session.
const SETTLES: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(clap::Args)]
pub struct How {
    /// Wait this many milliseconds with the picture locked
    #[arg(long, default_value_t = 0)]
    held: u64,
    /// Wait this many milliseconds after the picture was let go
    #[arg(long, default_value_t = 0)]
    late: u64,
    /// How often to measure, after 10 seconds that do not count
    #[arg(long, default_value_t = 3)]
    samples: u32,
    /// Open and close this many sessions instead
    #[arg(long, default_value_t = 0)]
    cycles: u32,
    /// How many seconds each of them stays open at least
    #[arg(long, default_value_t = 0)]
    stays: u64,
    /// Smooth, with this HEVC in four strips. It needs FFmpeg beside this program
    #[arg(long)]
    strips: Option<PathBuf>,
    /// What decodes it: nvidia, intel, d3d11, vaapi or software
    #[arg(long, value_parser = parse_route)]
    decoder: Option<Route>,
}

fn parse_route(text: &str) -> anyhow::Result<Route> {
    Ok(match text {
        "nvidia" => Route::Nvidia,
        "intel" => Route::Intel,
        "d3d11" => Route::D3D11,
        "vaapi" => Route::Vaapi,
        "software" => Route::Software,
        _ => return Err(anyhow!("there is no such decoder")),
    })
}

/// The session, its Mac, and what the session tells from then on.
type Connected = (
    Arc<Session>,
    thread::JoinHandle<fake_mac::Seen>,
    mpsc::Receiver<Event>,
);

struct Work {
    how: How,
    picture: (u16, u16),
    window: (u32, u32),
    rate: u32,
    sample: Duration,
}

/// What it took to draw one picture.
struct Drawn {
    at: Instant,
    /// Until the picture could be locked, and how long it was.
    lock: Duration,
    held: Duration,
    /// How long the decoder waited for it since the picture before.
    held_up: Duration,
    upload: Duration,
    /// Giving it to Windows.
    show: Duration,
    /// From the first change in it until then.
    age: Duration,
    updates: u32,
    bytes: u64,
    decoding: Duration,
    pauses: u32,
    lost: u64,
}

struct Depth {
    at: Instant,
    bytes: usize,
    lag: Duration,
    inputs: usize,
}

pub fn run(
    how: How,
    picture: (u32, u32),
    window: (u32, u32),
    rate: u32,
    seconds: u64,
) -> anyhow::Result<()> {
    let work = Work {
        how,
        picture: (picture.0.try_into()?, picture.1.try_into()?),
        window,
        rate,
        sample: Duration::from_secs(seconds),
    };
    let result = Arc::new(Mutex::new(Err(anyhow!("the window did not open"))));
    gpui_platform::application().run({
        let result = Arc::clone(&result);
        move |cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(800.0), px(450.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };
            let (tell, told) = mpsc::channel();
            let opening = cx.open_window(options, move |window, cx| {
                if let Ok(RawWindowHandle::Win32(handle)) =
                    HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
                {
                    let _ = tell.send(handle.hwnd.get());
                }
                cx.new(|_| Empty)
            });
            cx.spawn(async move |cx| {
                let done = match opening.await {
                    Ok(_) => {
                        let work = async move {
                            let hwnd = told.recv().context("no window handle")?;
                            screen::place(HWND(hwnd as _), None, work.window)?;
                            work.run(hwnd)
                        };
                        cx.background_executor().spawn(work).await
                    }
                    Err(error) => Err(error),
                };
                *result.lock().unwrap() = done;
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
    std::mem::replace(&mut *result.lock().unwrap(), Ok(()))
}

impl Work {
    fn script(&self) -> anyhow::Result<Script> {
        let media = match &self.how.strips {
            None => None,
            Some(video) => {
                let video = std::fs::read(video)?;
                let recording = || {
                    let mut recording = media::Recording::new(&video, &[]);
                    recording.strips = 4;
                    recording
                };
                let mut whole = recording();
                whole.large = Some(recording().into());
                Some(media::Script {
                    codec: farpane_protocol::media::Codec::Hevc,
                    fault: media::Fault::None,
                    recording: Some(whole),
                    monitors: (self.picture, None),
                    shown: Arc::default(),
                    host: 2,
                    ports: None,
                })
            }
        };
        Ok(Script {
            desktop: Desktop::Page {
                size: self.picture,
                rate: self.rate,
                last: u64::MAX,
            },
            media,
            ..Script::default()
        })
    }

    /// A session with a Mac of its own, and what that Mac has seen in the end.
    fn connect(&self) -> anyhow::Result<Connected> {
        let (address, mac) = fake_mac::listen(self.script()?);
        let login = Login {
            username: fake_mac::USER.into(),
            password: zeroize::Zeroizing::new(fake_mac::PASSWORD.into()),
            viewer: "Farpane's measuring".into(),
        };
        let mode = match self.how.strips {
            Some(_) => Mode::HighPerformance(None),
            None => Mode::Standard,
        };
        let options = Options {
            sound: false,
            decoder: self.how.decoder,
            ..mode.into()
        };
        let (tell, events) = mpsc::channel();
        let session = Session::start(address.to_string().parse()?, login, options, move |event| {
            let _ = tell.send(event);
        });
        loop {
            match events.recv_timeout(PATIENCE)? {
                Event::Opened { .. } => break,
                Event::Ended { why, .. } => return Err(anyhow!("{why}")),
                _ => {}
            }
        }
        Ok((Arc::new(session), mac, events))
    }

    fn run(self, hwnd: isize) -> anyhow::Result<()> {
        let build = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        println!(
            "{} on {}, {}x{}, {build} build, window {}x{}",
            if self.how.strips.is_some() {
                "Smooth"
            } else {
                "Standard"
            },
            screen::graphics()?,
            self.picture.0,
            self.picture.1,
            self.window.0,
            self.window.1,
        );
        if self.how.cycles > 0 {
            return self.cycle(hwnd);
        }
        let sends = match self.how.strips {
            Some(_) => "the Mac sends its recording at its own rate".into(),
            None => format!("the Mac's page changes {} times a second", self.rate),
        };
        println!(
            "held for {} ms more, late by {} ms, {sends}",
            self.how.held, self.how.late
        );
        let (session, mac, events) = self.connect()?;
        let stop = AtomicBool::new(false);
        let (drawn, depths) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        let keys = AtomicUsize::new(0);
        let (cpu, memory, starts) = thread::scope(|threads| {
            threads.spawn(|| self.draw(&session, hwnd, &drawn));
            threads.spawn(|| look(&session, &stop, &depths));
            threads.spawn(|| act(&session, &stop, &keys));
            thread::sleep(Duration::from_secs(10));
            let (cpu, _) = screen::used()?;
            let mut starts = vec![Instant::now()];
            // While the session runs, as closing it frees most of its memory.
            let mut memory = vec![screen::used()?.1];
            for _ in 0..self.how.samples {
                thread::sleep(self.sample);
                starts.push(Instant::now());
                memory.push(screen::used()?.1);
            }
            stop.store(true, Ordering::Relaxed);
            let used = screen::used()?.0 - cpu;
            // A session that ended by itself was not measured all the time.
            let ended = events.try_iter().find_map(|event| match event {
                Event::Ended { why, .. } => Some(why),
                _ => None,
            });
            if let Some(decoder) = session.meter.take(Instant::now()).decoder {
                println!("decoded by: {decoder:?}");
            }
            // So that the Mac gets what is still on its way.
            thread::sleep(Duration::from_millis(500));
            session.close();
            ensure!(ended.is_none(), "the session ended: {ended:?}");
            anyhow::Ok((used, memory, starts))
        })?;
        let seen = mac.join().map_err(|_| anyhow!("the scripted Mac failed"))?;
        let (drawn, depths) = (drawn.into_inner().unwrap(), depths.into_inner().unwrap());
        for pair in starts.windows(2) {
            table(&drawn, &depths, (pair[0], pair[1]), "sample");
        }
        let all = (starts[0], *starts.last().expect("at least one"));
        table(&drawn, &depths, all, "all");
        drop(session);
        thread::sleep(SETTLES);
        println!(
            "one core: {:.0}%, memory before and after each sample: {memory:?} MiB, and {} MiB \
             once the session is gone",
            cpu / (all.1 - all.0).as_secs_f64() * 100.0,
            screen::used()?.1
        );
        let got: Vec<bool> = seen
            .done
            .iter()
            .filter_map(|done| match done {
                Done::Key(_, down) => Some(*down),
                _ => None,
            })
            .collect();
        let sent = keys.load(Ordering::Relaxed);
        let in_order = got
            .iter()
            .enumerate()
            .all(|(at, down)| *down == (at % 2 == 0));
        println!(
            "keys: {sent} pressed and released, {} of {} events came, in order: {in_order}; \
             the Mac was asked for updates {} times",
            got.len(),
            sent * 2,
            seen.intervals.len()
        );
        ensure!(in_order && got.len() == sent * 2, "keys were lost");
        Ok(())
    }

    /// As the app draws, with the waits that were asked for.
    fn draw(
        &self,
        session: &Session,
        hwnd: isize,
        all: &Mutex<Vec<Drawn>>,
    ) -> windows::core::Result<()> {
        let mut layer = Layer::new(HWND(hwnd as _))?;
        let wait = |ms: u64| (ms > 0).then(|| thread::sleep(Duration::from_millis(ms)));
        while session.screen.wait() {
            let asked = Instant::now();
            let (mut done, mut took) = (Ok(()), None);
            session.screen.take(false, |picture| {
                let locked = Instant::now();
                done = match picture {
                    Picture::Pixels(frame, rects) => {
                        layer.upload(frame.size(), frame.bgra(), rects)
                    }
                    Picture::Video(video) => {
                        let parts = video.strips(false).map(|(top, count, frame)| Rows {
                            top,
                            count,
                            planes: frame.planes(),
                        });
                        layer.upload_video(video.size(), video.half_color(), parts)
                    }
                };
                let upload = locked.elapsed();
                wait(self.how.held);
                took = Some((locked - asked, locked.elapsed(), upload));
            });
            done?;
            let (Some(picture), Some((lock, held, upload))) = (layer.picture(), took) else {
                continue;
            };
            let began = Instant::now();
            layer.show(self.window, &View::fit(self.window, picture), 0.0)?;
            session.meter.drew(asked.elapsed());
            let (show, at) = (began.elapsed(), Instant::now());
            // Nobody else asks for these here, so this is about this one picture.
            let stats = session.meter.take(at);
            all.lock().unwrap().push(Drawn {
                at,
                lock,
                held,
                upload,
                show,
                held_up: stats.held_up,
                age: stats.draw_wait,
                updates: stats.updates,
                bytes: stats.bytes,
                decoding: stats.decoding,
                pauses: stats.pauses,
                lost: stats.lost,
            });
            wait(self.how.late);
        }
        Ok(())
    }

    /// Sessions one after the other, each with a layer of its own as in a new window.
    fn cycle(&self, hwnd: isize) -> anyhow::Result<()> {
        // The first one loads what stays.
        for number in 0..=self.how.cycles {
            let (session, mac, _events) = self.connect()?;
            let drawn = Mutex::new(Vec::new());
            let (stop, keys) = (AtomicBool::new(false), AtomicUsize::new(0));
            thread::scope(|threads| {
                threads.spawn(|| self.draw(&session, hwnd, &drawn));
                threads.spawn(|| act(&session, &stop, &keys));
                let late = Instant::now() + PATIENCE;
                let draws = || drawn.lock().unwrap().len() >= 5;
                while !draws() && Instant::now() < late {
                    thread::sleep(LOOK);
                }
                let in_time = draws();
                if in_time {
                    thread::sleep(Duration::from_secs(self.how.stays));
                }
                stop.store(true, Ordering::Relaxed);
                session.close();
                ensure!(in_time, "nothing was drawn");
                Ok(())
            })?;
            drop(session);
            mac.join().map_err(|_| anyhow!("the scripted Mac failed"))?;
            if number % BATCH == 0 || self.how.stays >= 30 {
                thread::sleep(SETTLES);
                println!("after {number} more sessions: {}", process()?);
            }
        }
        Ok(())
    }
}

/// How many threads and handles this process has, and its private memory.
fn process() -> anyhow::Result<String> {
    let ask = format!(
        "$p = Get-Process -Id {}; \"$($p.Threads.Count) threads, $($p.HandleCount) handles, \
         $([math]::Round($p.PrivateMemorySize64 / 1MB)) MiB\"",
        std::process::id()
    );
    let answer = Command::new("powershell")
        .args(["-NoProfile", "-Command", &ask])
        .output()?;
    Ok(String::from_utf8(answer.stdout)?.trim().to_owned())
}

fn look(session: &Session, stop: &AtomicBool, all: &Mutex<Vec<Depth>>) {
    while !stop.load(Ordering::Relaxed) {
        if let Some((bytes, lag)) = session.undecoded() {
            all.lock().unwrap().push(Depth {
                at: Instant::now(),
                bytes,
                lag,
                inputs: session.queued_inputs(),
            });
        }
        thread::sleep(LOOK);
    }
}

/// Moves the pointer all the time, and presses a key now and then.
fn act(session: &Session, stop: &AtomicBool, keys: &AtomicUsize) {
    let (began, mut moves) = (Instant::now(), 0_u32);
    while !stop.load(Ordering::Relaxed) {
        moves += 1;
        let place = (moves % 300) as u16;
        session.input(Input::Move(place, place / 2));
        let at = moves * MOVES.as_millis() as u32;
        let every = KEYS.as_millis() as u32;
        if at % every < MOVES.as_millis() as u32 {
            session.input(Input::KeyDown("a".into(), Modifiers::default()));
            session.input(Input::Move(place + 1, place / 2));
            session.input(Input::KeyUp("a".into()));
            keys.fetch_add(1, Ordering::Relaxed);
        }
        let next = began + MOVES * moves;
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// The middle, 95%, 99% and the most of these.
fn spread(mut all: Vec<f64>) -> String {
    all.sort_by(f64::total_cmp);
    let Some(most) = all.last() else {
        return "none".into();
    };
    let at = |percent: usize| all[(all.len() - 1) * percent / 100];
    format!("{:.2} / {:.2} / {:.2} / {most:.2}", at(50), at(95), at(99))
}

fn table(drawn: &[Drawn], depths: &[Depth], (from, to): (Instant, Instant), name: &str) {
    let inside = |at: Instant| at >= from && at < to;
    let drawn: Vec<_> = drawn.iter().filter(|drawn| inside(drawn.at)).collect();
    let depths: Vec<_> = depths.iter().filter(|depth| inside(depth.at)).collect();
    let seconds = (to - from).as_secs_f64();
    let sum = |of: &dyn Fn(&Drawn) -> f64| drawn.iter().map(|drawn| of(drawn)).sum::<f64>();
    let ms = |of: &dyn Fn(&Drawn) -> Duration| {
        spread(
            drawn
                .iter()
                .map(|drawn| of(drawn).as_secs_f64() * 1e3)
                .collect(),
        )
    };
    let deep = |of: &dyn Fn(&Depth) -> f64| spread(depths.iter().map(|depth| of(depth)).collect());
    let mut out = format!(
        "{name}: {:.1} pictures drawn a second ({}), {:.1} updates and {:.1} Mbit/s, \
         decoding {:.1} ms a second, behind {} times, {} packets lost\n",
        drawn.len() as f64 / seconds,
        drawn.len(),
        sum(&|drawn| f64::from(drawn.updates)) / seconds,
        sum(&|drawn| drawn.bytes as f64) * 8.0 / 1e6 / seconds,
        sum(&|drawn| drawn.decoding.as_secs_f64()) * 1e3 / seconds,
        sum(&|drawn| f64::from(drawn.pauses)),
        sum(&|drawn| drawn.lost as f64),
    );
    for (what, spread) in [
        ("drawing waits, ms", ms(&|drawn| drawn.lock)),
        ("lock held, ms", ms(&|drawn| drawn.held)),
        ("decoder waits, ms", ms(&|drawn| drawn.held_up)),
        ("upload, ms", ms(&|drawn| drawn.upload)),
        ("show, ms", ms(&|drawn| drawn.show)),
        ("age when shown, ms", ms(&|drawn| drawn.age)),
        (
            "undecoded TCP, KiB",
            deep(&|depth| depth.bytes as f64 / 1024.0),
        ),
        (
            "undecoded for, ms",
            deep(&|depth| depth.lag.as_secs_f64() * 1e3),
        ),
        ("inputs waiting", deep(&|depth| depth.inputs as f64)),
    ] {
        let _ = writeln!(out, "  {what:<22} {spread}");
    }
    print!("{out}");
}
