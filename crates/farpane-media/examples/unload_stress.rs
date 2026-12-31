//! Opens and closes FFmpeg's decoders over and over, and says after each step
//! whether the Intel driver's library is loaded. It shows whether the library
//! goes away with a decoder, or only when FFmpeg is unloaded, and whether the
//! process keeps growing.
//!
//! ```text
//! cargo run --release -p farpane-media --example unload_stress -- <ffmpeg folder> <held|kept|reload> <rounds> [route] [changing]
//! ```
//!
//! `held` loads FFmpeg once and keeps it. `kept` also keeps one decoder of each route
//! open all the time, so that the graphics driver stays in use. `reload` loads and unloads it in every
//! round. Each round opens every route, or only the one named, decodes a sample
//! on each, and closes them in a different order from round to round.
//!
//! Each decoder gets one kind of video, as in a session, in turn 4:2:0 and 4:4:4. With
//! `changing` it goes back and forth between the two. That leaves a handle and some
//! memory behind on graphics cards each time, which no session does.

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::path::PathBuf;

    use anyhow::Context as _;
    use farpane_media::{FFmpeg, Route, Video, adapters};

    const SAMPLE_444: &[u8] = include_bytes!("../src/sample_444.hevc");
    const SAMPLE_420: &[u8] = include_bytes!("../src/sample_420.hevc");
    const ROUTES: [Route; 4] = [Route::Nvidia, Route::Intel, Route::D3D11, Route::Software];
    const DRIVER: &str = "IntelControlLib.dll";
    const CODEC: &str = "avcodec-63.dll";

    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, mode, rounds, rest @ ..] = args.as_slice() else {
        anyhow::bail!(
            "usage: unload_stress <ffmpeg folder> <held|kept|reload> <rounds> [route] [changing]"
        );
    };
    let folder = PathBuf::from(folder);
    let reload = match mode.as_str() {
        "held" | "kept" => false,
        "reload" => true,
        other => anyhow::bail!("the mode is held, kept or reload, not {other}"),
    };
    let rounds: usize = rounds.parse().context("the rounds are a number")?;
    let changing = rest.last().is_some_and(|last| last == "changing");
    let route = rest.first().filter(|first| *first != "changing");
    let routes: Vec<Route> = match route.map(String::as_str) {
        None => ROUTES.to_vec(),
        Some("nvidia") => vec![Route::Nvidia],
        Some("intel") => vec![Route::Intel],
        Some("d3d11") => vec![Route::D3D11],
        Some("software") => vec![Route::Software],
        Some(other) => anyhow::bail!("unknown route {other}"),
    };

    for adapter in adapters() {
        println!("adapter: vendor {:04x}, {}", adapter.vendor, adapter.name);
    }
    println!(
        "mode {mode}, {rounds} rounds, routes {routes:?}, start: {}",
        usage()
    );

    let held = if reload {
        None
    } else {
        Some(FFmpeg::load_from(&folder)?)
    };
    let mut kept = Vec::new();
    if let Some(ffmpeg) = held.as_ref().filter(|_| mode == "kept") {
        for route in &routes {
            let mut video = Video::on_route(ffmpeg, *route)?;
            let _ = video.decode(SAMPLE_420);
            kept.push(video);
        }
    }
    for round in 0..rounds {
        let mut lines = Vec::new();
        let before = probe(DRIVER);
        let ffmpeg = match &held {
            Some(ffmpeg) => ffmpeg.clone(),
            None => FFmpeg::load_from(&folder)?,
        };
        let loaded = probe(DRIVER);

        // A different order each round, so that a close after an open is not always the same.
        let mut order = routes.clone();
        order.rotate_left(round % routes.len().max(1));
        if round % 2 == 1 {
            order.reverse();
        }
        let samples = match (changing, round % 2) {
            (true, _) => [SAMPLE_444, SAMPLE_420, SAMPLE_444, SAMPLE_420],
            (false, 0) => [SAMPLE_420; 4],
            (false, _) => [SAMPLE_444; 4],
        };
        let mut open = Vec::new();
        for route in order {
            match Video::on_route(&ffmpeg, route) {
                Ok(mut video) => {
                    let mut frames = 0;
                    for sample in samples {
                        if let Ok(Some(_)) = video.decode(sample) {
                            frames += 1;
                        }
                    }
                    frames += video.push_out().map_or(0, |out| out.len());
                    lines.push(format!("{route:?} {frames} pictures"));
                    open.push(video);
                }
                Err(error) => lines.push(format!("{route:?} refused: {error:#}")),
            }
        }
        let opened = probe(DRIVER);

        // Even rounds close in the order they opened, odd ones in reverse.
        if round % 2 == 0 {
            drop(open);
        } else {
            while let Some(video) = open.pop() {
                drop(video);
            }
        }
        let closed = probe(DRIVER);

        // Unloads FFmpeg's libraries in reload mode, once no decoder is left.
        drop(ffmpeg);
        let unloaded = probe(DRIVER);
        let codec = probe(CODEC);
        println!(
            "round {round}: {DRIVER} before {before} loaded {loaded} opened {opened} closed {closed} \
             unloaded {unloaded} | {CODEC} {codec} | {} | {}",
            usage(),
            lines.join("; ")
        );
    }
    println!("end: {}", usage());
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This checks the Windows driver, so it runs on Windows only.");
}

/// Whether a module with this name is loaded in the process. Looking it up takes no
/// reference, so it does not keep the module loaded.
#[cfg(windows)]
fn probe(name: &str) -> &'static str {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::core::HSTRING;

    let name = HSTRING::from(name);
    // SAFETY: The name is a valid wide string for the call, and nothing is kept.
    let found = unsafe { GetModuleHandleW(&name) };
    if found.is_ok() { "yes" } else { "no" }
}

/// What the process has: its private memory and its working set in megabytes, and
/// its open handles. Only private memory that keeps growing can be a leak, as the
/// working set also has what other processes share and what Windows may take back.
#[cfg(windows)]
fn usage() -> String {
    use windows::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let mut handles = 0;
    // SAFETY: Each pointer is to a local of the size that the call is told. The
    // longer structure begins with the shorter one, as Windows documents.
    let known = unsafe {
        let shorter = (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>();
        K32GetProcessMemoryInfo(GetCurrentProcess(), shorter, size).as_bool()
            && GetProcessHandleCount(GetCurrentProcess(), &mut handles).is_ok()
    };
    if !known {
        return "usage unknown".into();
    }
    let mb = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
    format!(
        "private {:.1} MB, working set {:.1} MB, {handles} handles",
        mb(memory.PrivateUsage),
        mb(memory.WorkingSetSize)
    )
}
