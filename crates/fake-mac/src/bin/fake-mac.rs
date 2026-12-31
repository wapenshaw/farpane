//! Stands in for a Mac, on this computer only, until it is stopped.

#![forbid(unsafe_code)]

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use clap::Parser;
use fake_mac::lab::{Lab, Shapes};
use fake_mac::{Desktop, Fault, PASSWORD, Script, Shelf, USER, media, serve_one};
use farpane_protocol::media::{Codec, STRIPS, strips};

/// How many can be connected at once.
const VIEWERS: usize = 3;

/// A pretend Mac to try Farpane with.
#[derive(Parser)]
struct Args {
    #[arg(long, default_value_t = 5999)]
    port: u16,
    #[arg(long, default_value_t = 1920)]
    width: u16,
    #[arg(long, default_value_t = 1080)]
    height: u16,
    /// How many times a second the page scrolls. 0 keeps it still.
    #[arg(long, default_value_t = 0)]
    rate: u32,
    /// Have a second display beside this one
    #[arg(long)]
    two_displays: bool,
    /// Have displays of these sizes beside this one, like 1080x1920
    #[arg(long, value_parser = size, conflicts_with = "two_displays")]
    beside: Vec<(u16, u16)>,
    /// Offer High Performance with this HEVC, which must start with a keyframe. For
    /// a screen above 8.9 million pixels, each strip is a picture of its own
    #[arg(long)]
    video: Option<PathBuf>,
    /// The sound for it: AAC units, each after its length in two bytes
    #[arg(long, requires = "video")]
    sound: Option<PathBuf>,
    /// Lose a packet of that video every two seconds
    #[arg(long, requires = "video")]
    lose: bool,
    /// Bring the main monitor back at 2560 x 1440 after a virtual screen
    #[arg(long, requires = "video")]
    forgetful: bool,
    /// Say that someone else is using the Mac, who agrees to share
    #[arg(long)]
    in_use: bool,
    /// Refuse every other sign-in, starting with the second
    #[arg(long)]
    moody: bool,
    /// Refuse only this sign-in, counted from 1
    #[arg(long, default_value_t = 0)]
    refuse: u32,
    /// Say, on this connection, that someone at the Mac ended it, counted from 1
    #[arg(long, default_value_t = 0)]
    end: u32,
    /// Drag a file of this many MiB whenever the pointer moves with the button down
    #[arg(long, default_value_t = 0)]
    drag: usize,
    /// Take this many milliseconds over each key. With 1500, it cannot be locked in time
    #[arg(long, default_value_t = 0)]
    slow_keys: u64,
    /// Show the page of the input test, and send another shape of the pointer over each
    /// of the four places at its lower end. With a video, that is the picture instead
    #[arg(long)]
    shapes: bool,
}

fn size(text: &str) -> Result<(u16, u16), String> {
    let sides = text.split_once('x');
    sides
        .and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)))
        .ok_or_else(|| "a size is like 1080x1920".into())
}

fn recording(
    video: &Path,
    sound: Option<&Path>,
    size: (u16, u16),
) -> std::io::Result<media::Recording> {
    let sound = sound.map(fs::read).transpose()?.unwrap_or_default();
    let video = fs::read(video)?;
    let mut recording = media::Recording::new(&video, &sound);
    let mut large = media::Recording::new(&video, &sound);
    large.strips = STRIPS;
    recording.large = Some(large.into());
    recording.strips = strips(size);
    Ok(recording)
}

fn main() -> std::io::Result<()> {
    let args = Args::parse();
    // Media uses the same port on both sides, so they need different addresses.
    let address = match args.video {
        Some(_) => Ipv4Addr::new(127, 0, 0, 2),
        None => Ipv4Addr::LOCALHOST,
    };
    let listener = TcpListener::bind((address, args.port))?;
    println!(
        "{address}:{}, user {USER:?}, password {PASSWORD:?}",
        args.port
    );
    // For as long as this runs.
    let beside: &'static [(u16, u16)] = args.beside.clone().leak();
    // The size after a virtual screen, and how many have come.
    let state = Mutex::new((None, 0));
    // One session starts while the last still runs, and one more may hold the Mac.
    let one = || -> std::io::Result<()> {
        loop {
            let (size, rate) = ((args.width, args.height), args.rate);
            let (refuse, end) = {
                let mut state = state.lock().unwrap();
                state.1 += 1;
                let refuse = state.1 == args.refuse || args.moody && state.1 % 2 == 0;
                (refuse, state.1 == args.end)
            };
            let script = Script {
                desktop: if end {
                    Desktop::Still
                } else if !beside.is_empty() {
                    Desktop::Displays {
                        size,
                        others: beside,
                        rate,
                    }
                } else if args.two_displays {
                    Desktop::TwoDisplays {
                        size,
                        rate,
                        stubborn: false,
                    }
                } else {
                    Desktop::Page {
                        size,
                        rate,
                        last: u64::MAX,
                    }
                },
                // The connection that is ended has only a small, still desktop.
                media: match args.video.as_ref().filter(|_| !end) {
                    Some(video) => Some(media::Script {
                        codec: Codec::Hevc,
                        fault: if args.lose {
                            media::Fault::LostPacket
                        } else {
                            media::Fault::None
                        },
                        recording: Some(recording(video, args.sound.as_deref(), size)?),
                        shown: Default::default(),
                        host: 2,
                        ports: None,
                        monitors: (
                            state.lock().unwrap().0.unwrap_or(size),
                            args.two_displays.then_some((640, 400)),
                        ),
                    }),
                    None => None,
                },
                in_use: args.in_use.then(|| vec![true]),
                fault: match (refuse, end) {
                    (true, _) => Fault::RefusedResult,
                    (_, true) => Fault::EndedThere,
                    _ => Fault::None,
                },
                shelf: Shelf {
                    files: vec![("/Users/alex/Holiday.mov".into(), vec![7; args.drag << 20])],
                    dragged: match args.drag {
                        0 => Vec::new(),
                        _ => vec![vec!["/Users/alex/Holiday.mov".into()]; 100],
                    },
                    slow: Duration::from_millis(5),
                    ..Shelf::default()
                },
                slow_keys: Duration::from_millis(args.slow_keys),
                lab: args.shapes.then(|| {
                    Arc::new(Lab {
                        size,
                        ..Lab::new(Duration::ZERO, Shapes::Always)
                    })
                }),
                ..Script::default()
            };
            match serve_one(&listener, &script) {
                Ok(seen) => {
                    if seen.virtual_display && args.forgetful {
                        state.lock().unwrap().0 = Some((2560, 1440));
                    }
                    println!("The viewer left. It moved the pointer to {:?}", seen.moves);
                    seen.done.iter().for_each(|done| println!("  {done:x?}"));
                    println!("Pushes: {:?}", seen.intervals);
                    println!("Drags: {:?}, let go: {}", seen.drags, seen.dropped);
                    for (path, bytes) in &seen.files {
                        println!("  {path}: {} bytes", bytes.len());
                    }
                }
                Err(error) => println!("The session failed: {error}"),
            }
        }
    };
    thread::scope(|threads| {
        let all = [(); VIEWERS].map(|()| threads.spawn(one));
        all.into_iter()
            .try_for_each(|viewer| viewer.join().expect("a viewer's thread"))
    })
}
