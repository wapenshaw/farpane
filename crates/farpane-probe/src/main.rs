#![forbid(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, ValueEnum};
use farpane_probe::Config;
use farpane_probe::gate::{self, Operator, Verdict};
use farpane_probe::gate_b::{self, Plan};
use farpane_probe::gate_c::{self, Waits};
use farpane_probe::receive::{Incident, Outage};
use farpane_probe::{gate_d, gate_e, gate_f, gate_g, matroska};
use farpane_protocol::frame::Frame;
use farpane_protocol::media::{Codec, VIDEO_CLOCK};
use farpane_protocol::signin::{Dialect, Method};
use farpane_session::Address;
use zeroize::Zeroizing;
const PATIENCE: Duration = Duration::from_secs(20);
/// Between two High Performance sessions.
const PAUSE: Duration = Duration::from_secs(5);

/// Check Farpane's gates against a real Mac.
///
/// Gate A: SRP sign-in, encryption, one lossless frame and pointer movement. It
/// saves a screenshot of whatever the Mac is showing, including another user's
/// desktop if someone else is logged in.
///
/// Gate B: pushed updates and input response while the Mac shows
/// pages/scroll.html full screen. It saves measurements only.
///
/// Gate C: signs in as an account other than the one in use at the Mac, and has
/// the Mac ask the person there, who refuses once and then agrees. It saves no
/// picture and moves nothing.
///
/// Gate D: records 20 seconds each of High Performance HEVC and H.264 with sound,
/// while the Mac shows pages/media.html full screen. The recordings show whatever
/// is on the Mac's screen. The Mac's own screens go blank meanwhile.
///
/// Gate E: receives the same video for about two and a half minutes and throws
/// away some of its packets on this computer, to see how the picture comes back.
/// It needs the same page and records the same way.
///
/// Gate F: receives the same video for 5 seconds from a copy of the probe that
/// Windows Firewall does not allow. It needs no page and saves no recording.
///
/// Gate G finds out whether the Mac gets every key and click right after
/// connecting, in each picture mode, and what brings its pointer's shape in Smooth:
///
/// 1. Copy crates\farpane-probe\pages\input.html to the Mac.
/// 2. There, on the main display, open it in Safari and press Control-Command-F.
///    Safari's toolbar may stay.
/// 3. Click once in the page, then leave the Mac alone. Close every Farpane window
///    that shows this Mac, on every computer.
/// 4. On Windows, in PowerShell at the root of the repository, run this one line:
/// 5. $env:FARPANE_FFMPEG="$pwd\target\windows-ffmpeg\ffmpeg"; cargo run -p farpane-probe -- <address> --user <user> --gate g
/// 6. Type the password of the Mac's account. If the page cannot be seen, or
///    another viewer has Smooth, the probe says so and waits for two minutes.
/// 7. On the Mac, boxes light up and the pointer jumps between the grey boxes below.
/// 8. After building, it takes about 3 minutes.
/// 9. Send back all from "Gate G" to the last line (probe-output\gate-g-report.txt).
///
/// Only Gate G clicks and types, and only once it has found its page in the Mac's
/// picture, onto that page. The probe never uses a sign-in weaker than SRP.
///
/// Exit code: 0 if the gate passes, 1 if it fails, 2 if a step of Gate A or C
/// could not be confirmed, or Windows already allows the probe in Gate F. For
/// Gate D, 0 means every recording was made, and for Gate G, that all was measured,
/// and 2 that something was not.
#[derive(Parser)]
#[command(version, name = "farpane-probe", verbatim_doc_comment)]
struct Args {
    /// Mac to test: a name, IPv4 or [IPv6] address, with an optional :port.
    computer: String,

    /// Account on the Mac that is allowed to use Screen Sharing.
    #[arg(long)]
    user: String,

    /// Which gate to run.
    #[arg(long, value_enum, default_value_t = Gate::A)]
    gate: Gate,

    /// Which SRP sign-in to test. Each uses its own connection, and testing
    /// stops after one failed login. The other gates need only one, so there
    /// "both" means type 36.
    #[arg(long, value_enum, default_value_t = SignIn::Both)]
    sign_in: SignIn,

    /// Which reading of the disputed SRP fields to send. The default worked on
    /// macOS 27.3.
    #[arg(long, value_enum, default_value_t = Fields::MacNotes)]
    fields: Fields,

    /// Hash the user name into the SRP proof. Both sources leave it out.
    #[arg(long)]
    name_in_proof: bool,

    /// Which video to use for Gates D, E and F. Gate F needs only one, so there
    /// "both" means HEVC.
    #[arg(long, value_enum, default_value_t = Video::Both)]
    video: Video,

    /// Do not move the Mac's pointer. Gate A then stays incomplete. Gate B
    /// cannot run without it.
    #[arg(long)]
    no_input: bool,

    /// Folder for the screenshots and report.
    #[arg(long, default_value = "probe-output")]
    out: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Gate {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
}

#[derive(Clone, Copy, ValueEnum)]
enum Video {
    /// Full colour.
    Hevc,
    /// The compatible format, with less colour detail.
    H264,
    Both,
}

#[derive(Clone, Copy, ValueEnum)]
enum SignIn {
    /// Type 36.
    Srp,
    /// Type 33 carrying SRP.
    RsaSrp,
    Both,
}

#[derive(Clone, Copy, ValueEnum)]
enum Fields {
    /// zDesk's notes on the Mac's own code.
    MacNotes,
    /// The layout in rootshell-vnc and OpenScreens.
    Rootshell,
}

struct Terminal {
    screenshot: PathBuf,
    input: bool,
}

impl Operator for Terminal {
    fn say(&mut self, line: &str) {
        println!("  {line}");
    }

    fn ask(&mut self, question: &str) -> Option<bool> {
        if !io::stdin().is_terminal() {
            return None;
        }
        loop {
            print!("  {question} [y]es, [n]o, [s]kip: ");
            io::stdout().flush().ok()?;
            let mut answer = String::new();
            if io::stdin().lock().read_line(&mut answer).ok()? == 0 {
                return None;
            }
            match answer.trim().to_ascii_lowercase().as_str() {
                "y" | "yes" => return Some(true),
                "n" | "no" => return Some(false),
                "s" | "skip" => return None,
                _ => {}
            }
        }
    }

    fn save(&mut self, frame: &Frame) -> anyhow::Result<String> {
        let path = self.screenshot.display().to_string();
        let file = File::create(&self.screenshot).with_context(|| format!("creating {path}"))?;
        let (width, height) = frame.size();
        let mut encoder = png::Encoder::new(BufWriter::new(file), width.into(), height.into());
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let pixels = frame.bgra().as_chunks::<4>().0.iter();
        let rgb: Vec<u8> = pixels
            .flat_map(|&[blue, green, red, _]| [red, green, blue])
            .collect();
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgb)?;
        writer.finish()?;
        Ok(path)
    }

    fn allows_input(&self) -> bool {
        self.input
    }
}

/// Gates D and E: one recording per video format, each on its own connection.
fn record(
    gate: Gate,
    mac: &Address,
    config: &Config,
    operator: &mut Terminal,
    video: Video,
    out: &Path,
) -> anyhow::Result<ExitCode> {
    let codecs: &[_] = match video {
        Video::Hevc => &[(Codec::Hevc, "hevc")],
        Video::H264 => &[(Codec::H264, "h264")],
        Video::Both => &[(Codec::Hevc, "hevc"), (Codec::H264, "h264")],
    };
    operator.say("On the Mac, open the test page, make its window full screen and click it once.");
    if operator.ask("Is the page full screen, moving and playing its two tones?") != Some(true) {
        anyhow::bail!("the test page was not ready");
    }
    let letter = if gate == Gate::E { 'e' } else { 'd' };
    let mut all_passed = true;
    for (i, &(codec, name)) in codecs.iter().enumerate() {
        if i > 0 {
            operator.say("Waiting for the Mac to finish the last session");
            thread::sleep(PAUSE);
        }
        println!("\nRecording {codec:?}");
        let plan = match gate {
            Gate::E => gate_e::plan(codec),
            _ => gate_d::Plan::default(),
        };
        let report =
            gate_d::run_after_another(|| mac.connect(), config, operator, codec, plan, PAUSE)?;
        let judged = gate_e::Judged {
            report: &report,
            phases: plan.phases,
        };
        let (text, passed) = match gate {
            Gate::E => (judged.to_string(), judged.passed()),
            _ => (report.to_string(), report.recorded()),
        };
        all_passed &= passed;
        println!("\n{text}");
        let save = |file: String, bytes: &[u8]| {
            let path = out.join(file);
            std::fs::write(&path, bytes).with_context(|| format!("writing {}", path.display()))
        };
        let files = format!("gate-{letter}-{name}");
        save(format!("{files}.txt"), text.as_bytes())?;
        if !report.video.pictures.is_empty() {
            save(format!("gate-{letter}.{name}"), &report.video.annex_b)?;
            save(format!("{files}.csv"), timing(&report).as_bytes())?;
        }
        if !report.video.incidents.is_empty() {
            let incidents = incidents(&report.video.incidents);
            save(format!("{files}-incidents.csv"), incidents.as_bytes())?;
        }
        if gate == Gate::E {
            let outages = outages(&judged);
            save(format!("{files}-outages.csv"), outages.as_bytes())?;
        }
        if !report.sound.units.is_empty() {
            let sound = matroska::sound(&report.sound.units);
            save(format!("{files}.mka"), &sound)?;
        }
        if report.failed_login {
            println!("Stopped after one failed login. Check the password.");
            break;
        }
    }
    println!(
        "Saved in {}\nThe Mac's own screens can take about a minute to come back.",
        out.display()
    );
    Ok(ExitCode::from(u8::from(!all_passed)))
}

/// Gate G: its sessions are the app's, so only the address and the account are needed.
fn input_and_pointer(
    mac: &Address,
    user: &str,
    password: &Zeroizing<String>,
    out: &Path,
) -> anyhow::Result<ExitCode> {
    let mac = gate_g::Mac {
        address: mac,
        username: user,
        password,
    };
    let report = gate_g::run(
        &mac,
        gate_g::Plan::default(),
        &gate_g::decoded,
        &mut |line| {
            println!("  {line}");
        },
    );
    println!("\n{report}");
    let path = out.join("gate-g-report.txt");
    std::fs::write(&path, report.to_string())
        .with_context(|| format!("writing {}", path.display()))?;
    println!("Report saved to {}", path.display());
    Ok(ExitCode::from(if report.complete() { 0 } else { 2 }))
}

/// Gate F: one short recording, which is not kept.
fn receive_unallowed(
    mac: &Address,
    config: &Config,
    operator: &mut Terminal,
    video: Video,
    out: &Path,
) -> anyhow::Result<ExitCode> {
    let codec = match video {
        Video::Hevc | Video::Both => Codec::Hevc,
        Video::H264 => Codec::H264,
    };
    let program = std::env::current_exe().context("finding this program's own path")?;
    let before = gate_f::rules_for(&program)?;
    let report = gate_d::run_after_another(
        || mac.connect(),
        config,
        operator,
        codec,
        gate_f::plan(),
        PAUSE,
    )?;
    let judged = gate_f::Judged {
        report: &report,
        before,
        after: gate_f::rules_for(&program)?,
    };
    println!("\n{judged}");
    // Added to, because the gate takes several runs.
    let path = out.join("gate-f-report.txt");
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{}\n{judged}", program.display()))
        .with_context(|| format!("writing {}", path.display()))?;
    println!("Report added to {}", path.display());
    Ok(ExitCode::from(match judged.verdict() {
        Verdict::Passed => 0,
        Verdict::Failed => 1,
        Verdict::Incomplete => 2,
    }))
}

/// Losses and recovery, in microseconds from the first packet.
fn incidents(incidents: &[Incident]) -> String {
    let mut table = String::from("at_us,what,sequence,packets,bytes,took_us\n");
    for incident in incidents {
        table.push_str(&format!(
            "{},{:?},{},{},{},{}\n",
            incident.at.duration_since(incidents[0].at).as_micros(),
            incident.what,
            incident.sequence,
            incident.packets,
            incident.bytes,
            incident.took.as_micros()
        ));
    }
    table
}

/// Times without a new picture, in microseconds from the first picture.
fn outages(judged: &gate_e::Judged<'_>) -> String {
    let mut table = String::from("since_us,phase,frozen_us,mended_by,bytes,asked,dropped\n");
    let Some(first) = judged.report.video.pictures.first() else {
        return table;
    };
    for (phase, outage) in judged.outages() {
        let &Outage {
            since,
            asked,
            dropped,
            ref mended,
        } = outage;
        let start = since.duration_since(first.arrived).as_micros();
        let (frozen, by, bytes) = match mended {
            Some(mended) => (
                mended.at.duration_since(since).as_micros().to_string(),
                if mended.keyframe {
                    "keyframe"
                } else {
                    "refresh"
                },
                mended.bytes,
            ),
            None => (String::new(), "", 0),
        };
        table.push_str(&format!(
            "{start},{phase},{frozen},{by},{bytes},{asked},{dropped}\n"
        ));
    }
    table
}

/// When each picture was made and arrived, in microseconds from the first.
fn timing(report: &gate_d::Report) -> String {
    let mut table = String::from("made_us,arrived_us,bytes,keyframe\n");
    let pictures = &report.video.pictures;
    for picture in pictures {
        let ticks = picture.timestamp.wrapping_sub(pictures[0].timestamp);
        table.push_str(&format!(
            "{},{},{},{}\n",
            u64::from(ticks) * 1_000_000 / u64::from(VIDEO_CLOCK),
            picture
                .arrived
                .duration_since(pictures[0].arrived)
                .as_micros(),
            picture.bytes,
            u8::from(picture.keyframe)
        ));
    }
    table
}

fn main() -> anyhow::Result<ExitCode> {
    let args = Args::parse();
    let mac: Address = args.computer.parse()?;
    let host = &mac.host;
    match args.gate {
        Gate::A => {
            println!("Farpane will save what {host} is showing now, whoever is logged in.");
        }
        Gate::B => {
            anyhow::ensure!(
                !args.no_input,
                "Gate B measures input, so it needs the pointer"
            );
            println!("Gate B takes about 90 seconds and moves the Mac's pointer throughout.");
        }
        Gate::C => {
            println!(
                "Be at the Mac, logged in there as someone other than {}. You will click Cancel \
                 once,\nthen Share Screen.",
                args.user
            );
        }
        Gate::D => {
            println!(
                "Gate D records what {host} is showing, with sound, for about a minute in all.\n\
                 The Mac's own screens go blank and its sound is muted while it records. They can \
                 take\nabout a minute to come back afterwards."
            );
        }
        Gate::E => {
            println!(
                "Gate E records what {host} is showing for about two and a half minutes in all, \
                 and loses\nsome of its packets here on purpose. The Mac's own screens go blank \
                 and its sound is muted\nmeanwhile. They can take about a minute to come back \
                 afterwards."
            );
        }
        Gate::F => {
            println!(
                "Gate F receives what {host} is showing for 5 seconds and keeps none of it. The \
                 Mac's own\nscreens go blank and its sound is muted meanwhile. They can take \
                 about a minute to come\nback afterwards."
            );
        }
        Gate::G => {
            // Without it, Smooth would only fail after the password.
            anyhow::ensure!(
                farpane_session::decodes(),
                "Smooth cannot be measured without FFmpeg: {}",
                farpane_session::ffmpeg()
            );
            println!(
                "Gate G takes about 3 minutes. On the Mac, {host}, pages/input.html has to be full \
                 screen\nin Safari and clicked once. Close every Farpane window that shows this \
                 Mac, and leave\nthe Mac alone until this ends."
            );
        }
    }
    let password = Zeroizing::new(rpassword::prompt_password(format!(
        "Password for {}: ",
        args.user
    ))?);
    std::fs::create_dir_all(&args.out)
        .with_context(|| format!("creating {}", args.out.display()))?;
    if args.gate == Gate::G {
        return input_and_pointer(&mac, &args.user, &password, &args.out);
    }

    let config = |method| Config {
        method,
        dialect: match args.fields {
            Fields::MacNotes => Dialect::MacNotes,
            Fields::Rootshell => Dialect::Rootshell,
        },
        name_in_proof: args.name_in_proof,
        username: args.user.clone(),
        password: password.clone(),
        patience: PATIENCE,
    };
    if args.gate != Gate::A {
        let method = match args.sign_in {
            SignIn::RsaSrp => Method::RsaSrp,
            SignIn::Srp | SignIn::Both => Method::Srp,
        };
        let mut operator = Terminal {
            screenshot: PathBuf::new(),
            input: true,
        };
        if args.gate == Gate::F {
            let (config, out) = (config(method), &args.out);
            return receive_unallowed(&mac, &config, &mut operator, args.video, out);
        }
        if matches!(args.gate, Gate::D | Gate::E) {
            let (config, out) = (config(method), &args.out);
            return record(args.gate, &mac, &config, &mut operator, args.video, out);
        }
        let (stream, config) = (mac.connect()?, config(method));
        let (name, report, code) = if args.gate == Gate::B {
            let report = gate_b::run(stream, &config, &mut operator, Plan::default());
            let code = u8::from(!report.passed());
            ("gate-b-report.txt", report.to_string(), code)
        } else {
            let report = gate_c::run(stream, &config, &mut operator, Waits::default());
            let code = match report.verdict() {
                Verdict::Passed => 0,
                Verdict::Failed => 1,
                Verdict::Incomplete => 2,
            };
            ("gate-c-report.txt", report.to_string(), code)
        };
        println!("\n{report}");
        let path = args.out.join(name);
        std::fs::write(&path, report).with_context(|| format!("writing {}", path.display()))?;
        println!("Report saved to {}", path.display());
        return Ok(ExitCode::from(code));
    }

    let methods: &[Method] = match args.sign_in {
        SignIn::Srp => &[Method::Srp],
        SignIn::RsaSrp => &[Method::RsaSrp],
        SignIn::Both => &[Method::Srp, Method::RsaSrp],
    };
    let report_path = args.out.join("gate-a-report.txt");
    let mut full_report = String::new();
    let reports = gate::run_each(methods, |method| {
        let name = match method {
            Method::Srp => "type-36",
            Method::RsaSrp => "type-33-srp",
        };
        println!("\nTesting sign-in {name}");
        let mut operator = Terminal {
            screenshot: args.out.join(format!("gate-a-{name}.png")),
            input: !args.no_input,
        };
        let report = gate::run(mac.connect()?, &config(method), &mut operator);
        println!("\n{report}");
        if report.failed_login {
            println!(
                "The Mac does not say why it refuses. Check the password and that this account \
                 is allowed under\nSystem Settings > General > Sharing > Screen Sharing. If both \
                 are right, try --fields rootshell\nor --name-in-proof, one at a time so that \
                 failed attempts do not lock the account."
            );
        }
        full_report.push_str(&format!("Sign-in {name}\n{report}\n"));
        // Saved each time, so a failed second connection keeps the first result.
        std::fs::write(&report_path, &full_report)
            .with_context(|| format!("writing {}", report_path.display()))?;
        Ok(report)
    })?;

    if reports.len() < methods.len() {
        println!(
            "Stopped after one failed login, so type-33-srp was not tested. To test it, use \
             --sign-in rsa-srp."
        );
    }
    println!("Report saved to {}", report_path.display());
    let any = |verdict| reports.iter().any(|report| report.verdict() == verdict);
    Ok(ExitCode::from(if any(Verdict::Passed) {
        0
    } else if any(Verdict::Incomplete) {
        2
    } else {
        1
    }))
}
