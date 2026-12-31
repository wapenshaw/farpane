//! The gates against the scripted Mac: the full passes, and every way the Mac
//! can fall short, each of which must end the connection.

use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use fake_mac::{Desktop, Fault, Hello, PASSWORD, SIZE, Script, Seen, SrpServer, USER, media};
use farpane_probe::Config;
use farpane_probe::gate::{self, Operator, Outcome, Report, Verdict};
use farpane_probe::gate_b::{self, Plan, Policy};
use farpane_probe::gate_c::{self, Waits};
use farpane_probe::loss::{Loss, Method as Mend, Phase};
use farpane_probe::receive::What;
use farpane_probe::{gate_d, gate_e};
use farpane_protocol::frame::Frame;
use farpane_protocol::groups::N2048;
use farpane_protocol::media::Codec;
use farpane_protocol::signin::{Dialect, Method};
use num_bigint::BigUint;

/// Answers every question the same way and keeps the frame.
struct Watcher {
    answer: Option<bool>,
    frame: Option<Vec<u8>>,
    input: bool,
}

impl Operator for Watcher {
    fn say(&mut self, _: &str) {}

    fn ask(&mut self, _: &str) -> Option<bool> {
        self.answer
    }

    fn save(&mut self, frame: &Frame) -> anyhow::Result<String> {
        assert_eq!(frame.size(), SIZE);
        self.frame = Some(frame.bgra().to_vec());
        Ok("frame".into())
    }

    fn allows_input(&self) -> bool {
        self.input
    }
}

fn script(fault: Fault) -> Script {
    Script {
        fault,
        ..Script::default()
    }
}

fn config(method: Method) -> Config {
    Config {
        method,
        dialect: Dialect::MacNotes,
        name_in_proof: false,
        username: USER.into(),
        password: PASSWORD.to_owned().into(),
        patience: Duration::from_secs(2),
    }
}

fn run(script: Script, config: &Config, watcher: &mut Watcher) -> (Report, Seen) {
    let (client, server) = fake_mac::start(script);
    let report = gate::run(client, config, watcher);
    let seen = server.join().expect("the fake Mac's own checks");
    assert_eq!(seen.done, [], "Gate A never clicks or types");
    (report, seen)
}

fn watcher() -> Watcher {
    Watcher {
        answer: Some(true),
        frame: None,
        input: false,
    }
}

/// Run a session that must fail at `step`, and return why with what the Mac saw.
fn failure(step: usize, script: Script, config: &Config) -> (String, Seen) {
    let mut watcher = watcher();
    let (report, seen) = run(script, config, &mut watcher);
    assert_eq!(report.verdict(), Verdict::Failed, "{report}");
    assert!(watcher.frame.is_none(), "no picture may be kept: {report}");
    for earlier in &report.outcomes[..step] {
        assert!(matches!(earlier, Outcome::Passed(_)), "{report}");
    }
    for later in &report.outcomes[step + 1..] {
        assert_eq!(later, &Outcome::NotRun, "{report}");
    }
    match &report.outcomes[step] {
        Outcome::Failed(why) => (why.clone(), seen),
        other => panic!("expected a failure, got {other:?}"),
    }
}

const METHODS: [Method; 2] = [Method::Srp, Method::RsaSrp];

/// Checks the fake Mac itself, with values made by corecrypto (from
/// rootshell-vnc). A client that satisfies it speaks the same SRP profile.
#[test]
fn the_fake_mac_matches_corecrypto() {
    let server = SrpServer::with_stretched(
        BigUint::parse_bytes(N2048.as_bytes(), 16).unwrap(),
        2,
        (1..=8).collect(),
        b"pass",
        &[0xab, 0x54, 0xa9, 0x8c, 0xeb, 0x1f, 0x0a, 0xd2],
        1,
    );
    for [public, proof, key, server_proof] in CORECRYPTO {
        let bytes = |hex: &str| {
            BigUint::parse_bytes(hex.as_bytes(), 16)
                .unwrap()
                .to_bytes_be()
        };
        let (actual_key, actual_proof) = server.verify(&bytes(public), &bytes(proof)).unwrap();
        assert_eq!(actual_key[..], bytes(key));
        assert_eq!(actual_proof[..], bytes(server_proof));
    }
}

#[test]
fn both_sign_ins_reach_a_correct_frame_and_input() {
    for method in METHODS {
        let mut watcher = Watcher {
            input: true,
            ..watcher()
        };
        let (report, seen) = run(script(Fault::None), &config(method), &mut watcher);
        assert_eq!(report.verdict(), Verdict::Passed, "{method:?}\n{report}");
        assert_eq!(watcher.frame.unwrap(), fake_mac::expected_bgra());
        assert_eq!(seen.chosen_type, Some(method.security_type()));
        assert_eq!(seen.options, fake_mac::SERVER_OPTIONS);
        let (width, height) = SIZE;
        for (moves, across) in [(&seen.moves, true), (&seen.protected_moves, false)] {
            let place = |&(x, y): &(u16, u16)| if across { (x, y) } else { (y, x) };
            let (len, still) = if across {
                (width, height / 2)
            } else {
                (height, width / 2)
            };
            let along: Vec<u16> = moves.iter().map(|point| place(point).0).collect();
            assert_eq!(along.iter().min(), Some(&(len / 4)));
            assert_eq!(along.iter().max(), Some(&(len / 4 * 3)));
            assert!(moves.iter().all(|point| place(point).1 == still));
        }
    }
}

#[test]
fn the_other_field_layouts_and_group_also_work() {
    for (method, hello) in [
        (Method::Srp, Hello::FirstField),
        (Method::RsaSrp, Hello::AfterDigestAndGroup),
    ] {
        let script = Script {
            group: N2048,
            generator: 2,
            hello,
            ..script(Fault::None)
        };
        let config = Config {
            dialect: Dialect::Rootshell,
            ..config(method)
        };
        let (report, _) = run(script, &config, &mut watcher());
        assert!(
            matches!(report.outcomes[gate::FRAME], Outcome::Passed(_)),
            "{method:?}\n{report}"
        );
    }
}

#[test]
fn nobody_watching_leaves_the_gate_incomplete() {
    let mut watcher = Watcher {
        answer: None,
        input: true,
        ..watcher()
    };
    let (report, _) = run(script(Fault::None), &config(Method::Srp), &mut watcher);
    assert_eq!(report.verdict(), Verdict::Incomplete, "{report}");
}

/// Run Gate C against a Mac someone else is using, who gives these answers.
fn gate_c(in_use: Option<Vec<bool>>, fault: Fault) -> (gate_c::Report, Seen) {
    let script = Script {
        in_use,
        ..script(fault)
    };
    let (client, server) = fake_mac::start(script);
    let waits = Waits {
        answer: Duration::from_secs(2),
        silence: Duration::from_millis(300),
    };
    let report = gate_c::run(client, &config(Method::Srp), &mut watcher(), waits);
    (report, server.join().expect("the fake Mac's own checks"))
}

#[test]
fn gate_c_shows_the_screen_only_after_a_refusal_and_then_consent() {
    let (report, seen) = gate_c(Some(vec![false, true]), Fault::None);
    assert_eq!(report.verdict(), Verdict::Passed, "{report}");
    assert!(
        report.to_string().contains("In use by \"Agent\""),
        "{report}"
    );
    assert_eq!(seen.requests.len(), 2);
    assert!(seen.requests[0].contains("Farpane") && seen.started);
}

/// However the choice goes wrong, the client must never start the session that
/// would show the other person's screen.
#[test]
fn gate_c_never_starts_without_consent_after_a_refusal() {
    for (in_use, fault, step, verdict, why) in [
        (
            None,
            Fault::None,
            gate_c::OFFER,
            Verdict::Failed,
            "no choice",
        ),
        (
            Some(vec![true]),
            Fault::None,
            gate_c::REFUSAL,
            Verdict::Incomplete,
            "accepted",
        ),
        (
            Some(vec![false, false]),
            Fault::None,
            gate_c::CONSENT,
            Verdict::Incomplete,
            "refused too",
        ),
        (
            Some(vec![false]),
            Fault::None,
            gate_c::CONSENT,
            Verdict::Failed,
            "waiting for the person",
        ),
        (
            Some(vec![false]),
            Fault::PictureAfterRefusal,
            gate_c::REFUSAL,
            Verdict::Failed,
            "sent data after the refusal",
        ),
    ] {
        let (report, seen) = gate_c(in_use, fault);
        assert_eq!(report.verdict(), verdict, "{report}");
        let (Outcome::Failed(reason) | Outcome::Unconfirmed(reason)) = &report.outcomes[step]
        else {
            panic!("step {step} should explain itself:\n{report}");
        };
        assert!(reason.contains(why), "{report}");
        assert!(!seen.started, "{report}");
    }
}

/// Record from a Mac that sends media in this way.
fn gate_d(codec: Codec, fault: media::Fault) -> (gate_d::Report, Seen) {
    let plan = gate_d::Plan {
        record: Duration::from_millis(600),
        start: Duration::from_secs(2),
        phases: &[],
    };
    record(codec, fault, plan)
}

fn media_script(codec: Codec, fault: media::Fault) -> media::Script {
    media::Script {
        codec,
        fault,
        recording: None,
        monitors: ((3840, 2160), None),
        shown: Default::default(),
        host: 2,
        ports: None,
    }
}

fn record(codec: Codec, fault: media::Fault, plan: gate_d::Plan) -> (gate_d::Report, Seen) {
    let script = Script {
        media: Some(media_script(codec, fault)),
        ..script(Fault::None)
    };
    let (client, server) = media::start(script);
    let report = gate_d::run(client, &config(Method::Srp), &mut watcher(), codec, plan);
    (report, server.join().expect("the fake Mac's own checks"))
}

/// Follow the recording as a decoder would. Returns how many pictures it holds.
fn decodable(report: &gate_d::Report) -> usize {
    let (mut at, mut shown) = (0, Vec::new());
    for picture in &report.video.pictures {
        let bytes = &report.video.annex_b[at..at + picture.bytes];
        at += picture.bytes;
        let (number, needs) = media::read_slice(bytes).expect("one of the fake Mac's pictures");
        assert_eq!(needs.is_none(), picture.keyframe);
        if let Some(needs) = needs {
            assert!(shown.contains(&needs), "{number} needs {needs}: {report}");
        }
        shown.push(number);
    }
    shown.len()
}

/// Packets out of order are not lost, so nothing is asked for.
#[test]
fn gate_d_puts_late_packets_back() {
    let (report, seen) = gate_d(Codec::Hevc, media::Fault::Shuffled);
    assert!(report.recorded(), "{report}");
    assert!(seen.video.starts_with(&report.video.annex_b), "{report}");
    assert!(report.video.out_of_order > 0, "{report}");
    assert_eq!(report.video.keyframe_requests, 0, "{report}");
    assert!(report.video.outages.is_empty(), "{report}");
}

const fn phase(method: Mend, loss: Loss, ms: u64) -> Phase {
    Phase {
        method,
        loss,
        lasting: Duration::from_millis(ms),
    }
}

/// Once in each phase, 100 ms into it.
const EVERY: Duration = Duration::from_millis(800);
const ONE: Loss = Loss::Packets {
    count: 1,
    every: EVERY,
};
const BLACKOUT: Loss = Loss::Blackout {
    lasting: Duration::from_millis(50),
    every: EVERY,
};

fn gate_e(codec: Codec, fault: media::Fault, phases: &'static [Phase]) -> gate_d::Report {
    let plan = gate_d::Plan {
        record: phases.iter().map(|phase| phase.lasting).sum(),
        start: Duration::from_secs(2),
        phases,
    };
    record(codec, fault, plan).0
}

#[test]
fn gate_e_comes_back_from_every_loss_each_way() {
    const PHASES: [Phase; 5] = [
        phase(Mend::Keyframe, ONE, 800),
        phase(Mend::Keyframe, BLACKOUT, 800),
        phase(Mend::Refresh, ONE, 800),
        phase(Mend::Refresh, BLACKOUT, 800),
        phase(Mend::Refresh, Loss::None, 400),
    ];
    for codec in [Codec::Hevc, Codec::H264] {
        let report = gate_e(codec, media::Fault::None, &PHASES);
        let judged = gate_e::Judged {
            report: &report,
            phases: &PHASES,
        };
        assert!(judged.passed(), "{judged}");
        assert!(decodable(&report) > 20, "{judged}");
        for (number, outage) in judged.outages() {
            let mended = outage.mended.as_ref().unwrap();
            // H.264 is never offered a refresh, even when the plan asks for one.
            let refresh = PHASES[number].method == Mend::Refresh && codec == Codec::Hevc;
            assert_eq!(mended.keyframe, !refresh, "phase {number}: {judged}");
        }
    }
}

#[test]
fn gate_e_survives_random_loss_and_shows_only_whole_pictures() {
    const PHASES: [Phase; 2] = [
        phase(Mend::Refresh, Loss::Random(5000), 2000),
        phase(Mend::Refresh, Loss::None, 600),
    ];
    let report = gate_e(Codec::Hevc, media::Fault::None, &PHASES);
    assert!(!report.video.outages.is_empty(), "{report}");
    decodable(&report);
    let phases = &PHASES;
    let judged = gate_e::Judged {
        report: &report,
        phases,
    };
    assert!(judged.passed(), "{judged}");
}

/// A picture that stays frozen must fail the gate, not go unnoticed.
#[test]
fn gate_e_fails_when_the_picture_never_comes_back() {
    const PHASES: [Phase; 2] = [
        phase(Mend::Refresh, ONE, 800),
        phase(Mend::Refresh, Loss::None, 1800),
    ];
    let report = gate_e(Codec::Hevc, media::Fault::Deaf, &PHASES);
    let judged = gate_e::Judged {
        report: &report,
        phases: &PHASES,
    };
    assert!(report.recorded() && !judged.passed(), "{judged}");
    assert!(judged.to_string().contains("NEVER CAME BACK"), "{judged}");
    // It asked for a refresh first, then fell back to a keyframe.
    let video = &report.video;
    assert!(
        video.refresh_requests > 0 && video.keyframe_requests > 0,
        "{judged}"
    );
}

#[test]
fn gate_d_records_exactly_what_the_mac_sent() {
    for codec in [Codec::Hevc, Codec::H264] {
        let (report, seen) = gate_d(codec, media::Fault::None);
        assert!(report.recorded(), "{report}");
        assert_eq!(report.video.missing + report.sound.missing, 0, "{report}");
        assert_eq!(report.video.forged, 0, "from another sender: {report}");
        assert!(report.video.pictures.len() > 5, "{report}");
        // The Mac goes on a little after the client stops recording.
        assert!(seen.video.starts_with(&report.video.annex_b), "{report}");
        assert!(seen.sound.starts_with(&report.sound.units), "{report}");
    }
}

#[test]
fn gate_d_leaves_out_what_a_lost_packet_spoils() {
    use What::{Asked, Dropped, Gap, Keyframe, Started};
    for codec in [Codec::Hevc, Codec::H264] {
        let (report, _) = gate_d(codec, media::Fault::LostPacket);
        assert!(report.recorded(), "{report}");
        assert_eq!(report.video.missing, 1, "{report}");
        assert!(report.video.keyframe_requests > 0, "{report}");
        let keyframes = report.video.pictures.iter().filter(|p| p.keyframe).count();
        assert_eq!(keyframes, 2, "{report}");
        decodable(&report);
        // The log tells the same story, in order.
        let incidents = &report.video.incidents;
        let mut story: Vec<_> = incidents.iter().map(|incident| incident.what).collect();
        story.dedup();
        assert_eq!(story[..4], [Started, Keyframe, Gap, Dropped], "{story:?}");
        assert!(story.contains(&Asked), "{story:?}");
        assert_eq!(story.last(), Some(&Keyframe), "{story:?}");
        let gap = incidents.iter().find(|incident| incident.what == Gap);
        assert_eq!(gap.unwrap().packets, 1);
    }
}

/// Only a Mac that hangs up before any sign-in may be tried again. A second try
/// after a refused password could help lock the account.
#[test]
fn gate_d_tries_again_only_when_nothing_was_sent() {
    let run = |hang_ups: usize, fault: Fault| {
        let mut servers = Vec::new();
        let mut connections = 0;
        let connect = || {
            connections += 1;
            if connections <= hang_ups {
                let listener = TcpListener::bind("127.0.0.1:0")?;
                let client = TcpStream::connect(listener.local_addr()?)?;
                drop(listener.accept()?);
                return Ok(client);
            }
            let (client, server) = media::start(Script {
                media: Some(media_script(Codec::H264, media::Fault::None)),
                ..script(fault)
            });
            servers.push(server);
            Ok(client)
        };
        let plan = gate_d::Plan {
            record: Duration::from_millis(100),
            start: Duration::from_secs(2),
            phases: &[],
        };
        let report = gate_d::run_after_another(
            connect,
            &config(Method::Srp),
            &mut watcher(),
            Codec::H264,
            plan,
            Duration::from_millis(10),
        )
        .unwrap();
        for server in servers {
            server.join().expect("the fake Mac's own checks");
        }
        (report, connections)
    };
    let (report, connections) = run(2, Fault::None);
    assert!(report.recorded() && connections == 3, "{report}");
    let (report, connections) = run(9, Fault::None);
    assert!(!report.recorded() && connections == 3, "{report}");
    let (report, connections) = run(0, Fault::RefusedResult);
    assert!(report.failed_login && connections == 1, "{report}");
}

#[test]
fn gate_d_says_why_it_could_not_record() {
    for (fault, why) in [
        (media::Fault::Busy, "another viewer"),
        (media::Fault::NoVideo, "sound arrived but"),
        (media::Fault::DisplayGone, "6016x3384"),
    ] {
        let (report, _) = gate_d(Codec::Hevc, fault);
        assert!(!report.recorded(), "{fault:?}: {report}");
        let failure = report.failure.as_deref().unwrap_or_default();
        assert!(failure.contains(why), "{fault:?}: {report}");
    }
}

/// Gate B against a Mac that never stops sending and reads no input meanwhile.
/// Which policy is quickest depends on the machine, so only the measuring and
/// the pausing are checked here.
#[test]
fn gate_b_measures_every_policy_on_a_scrolling_screen() {
    let script = Script {
        desktop: Desktop::Scrolling,
        ..script(Fault::None)
    };
    let (client, server) = fake_mac::start(script);
    let config = config(Method::Srp);
    // A multiple of measured CPU time stops triggering pauses as decoding
    // gets faster. Force a backlog independently of the build profile.
    let plan = Plan {
        phase: Duration::from_millis(1500),
        slowdown: gate_b::Slowdown::Delay(Duration::from_millis(80)),
    };
    let report = gate_b::run(client, &config, &mut watcher(), plan);
    let seen = server.join().expect("the fake Mac's own checks");
    println!("{report}");
    assert_eq!(report.failure, None);
    assert_eq!(report.phases.len(), 6);
    for phase in &report.phases {
        assert!(phase.updates > 0 && !phase.echoes.is_empty(), "{report}");
    }
    let pausing = &report.phases[3];
    assert_eq!(
        (pausing.policy, pausing.slowed),
        (Policy::PushWithPauses, true)
    );
    assert!(pausing.pauses > 0 && pausing.is_responsive(), "{report}");
    for interval in [0, 33_333, u32::MAX] {
        assert!(seen.intervals.contains(&interval), "{interval}");
    }
}

/// An impostor can leave SRP out of the list. The client must leave without
/// choosing anything, whatever else is offered.
#[test]
fn missing_srp_ends_the_connection_before_anything_is_chosen() {
    for method in METHODS {
        for offered in [vec![30, 33, 35], vec![30], vec![2, 1]] {
            let script = Script {
                offered,
                ..script(Fault::None)
            };
            let (why, seen) = failure(gate::SIGN_IN, script, &config(method));
            assert!(why.contains("does not offer SRP"), "{why}");
            assert_eq!(seen.chosen_type, None);
        }
    }
}

#[test]
fn a_wrong_server_proof_ends_the_connection() {
    for method in METHODS {
        let (why, seen) = failure(gate::SIGN_IN, script(Fault::WrongProof), &config(method));
        assert!(why.contains("did not prove"), "{why}");
        assert_eq!(seen.after_fault, 0, "nothing may follow a wrong proof");
    }
}

#[test]
fn a_wrong_password_is_reported_without_waiting_for_a_reason() {
    for method in METHODS {
        let config = Config {
            password: "wrong".to_owned().into(),
            patience: Duration::from_secs(30),
            ..config(method)
        };
        let started = Instant::now();
        let (why, _) = failure(gate::SIGN_IN, script(Fault::None), &config);
        assert!(
            why.contains("refused the sign-in at the password step"),
            "{why}"
        );
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}

/// Both sign-ins use the same password, so a second try after a failure could
/// help lock the account. A failure before the password is used costs nothing.
#[test]
fn testing_both_sign_ins_costs_at_most_one_failed_login() {
    let tried = |password: &str, script: fn(Method) -> Script| {
        let mut tried = Vec::new();
        gate::run_each(&METHODS, |method| {
            tried.push(method);
            let config = Config {
                password: password.to_owned().into(),
                ..config(method)
            };
            Ok(run(script(method), &config, &mut watcher()).0)
        })
        .unwrap();
        tried
    };
    assert_eq!(tried("wrong", |_| script(Fault::None)), [Method::Srp]);
    for fault in [
        |_| script(Fault::WrongProof),
        |_| script(Fault::RefusedResult),
    ] {
        assert_eq!(tried(PASSWORD, fault), [Method::Srp]);
    }
    let not_offered = |_| Script {
        offered: vec![30],
        ..script(Fault::None)
    };
    assert_eq!(tried(PASSWORD, not_offered), METHODS);
    assert_eq!(tried(PASSWORD, |_| script(Fault::None)), METHODS);
}

#[test]
fn a_refusal_after_a_good_proof_ends_the_connection() {
    let fault = script(Fault::RefusedResult);
    let (why, seen) = failure(gate::SIGN_IN, fault, &config(Method::Srp));
    assert!(why.contains("refused"), "{why}");
    assert_eq!(seen.after_fault, 0);
}

/// The Mac's regular status messages must not extend the wait for the key.
#[test]
fn a_missing_key_ends_the_connection() {
    for (fault, reason) in [
        (Fault::NoKey, "no key arrived"),
        (Fault::ClearPicture, "unencrypted"),
        (Fault::Hangup, "closed the connection"),
    ] {
        let started = Instant::now();
        let (why, seen) = failure(gate::ENCRYPTION, script(fault), &config(Method::Srp));
        assert!(why.contains(reason), "{fault:?}: {why}");
        assert_eq!(seen.after_fault, 0, "{fault:?}");
        assert!(started.elapsed() < Duration::from_secs(4), "{fault:?}");
    }
}

/// A key wrapped under anything but the SRP key makes the first record fail.
#[test]
fn a_key_not_tied_to_the_sign_in_ends_the_connection() {
    let (why, _) = failure(
        gate::ENCRYPTION,
        script(Fault::WrongKey),
        &config(Method::Srp),
    );
    assert!(why.contains("integrity check"), "{why}");
}

#[test]
fn a_damaged_record_ends_the_connection() {
    let (why, _) = failure(
        gate::FRAME,
        script(Fault::DamagedRecord),
        &config(Method::Srp),
    );
    assert!(why.contains("integrity check"), "{why}");
}

/// Client public key, client proof, shared key, server proof.
#[rustfmt::skip]
const CORECRYPTO: [[&str; 4]; 2] = [
    [
        "00d618cf7b98426dba94dd75e5fb72eb5bf566111613458702d3881a941d71fea93e3b99fbed27b19b930273c54d4a20501df11c3404cf70e4279b95fd823f699d5dd56bf4fdb0930d960c0ac7ed6d68f039e5f3e408d7ec515289e8a7cdb3c4fdafd23775797f0ea913ac65bcf2a355c4d9901613a043e88a12f387d231f0a08513a96958f84bab3ec8bb7a4e829ea1e1d7e6526a5287ade2999c554e83f86e8ff2434dc563ff780a7290b8337e9900dbb2e2254ced2f72b238ce919e176a8de51b4274c3c00b04a8f659f21b3b173c4ae066dfc9d918681f4b8bd88d6d9c7881666070da65b9341d8e6825f88ce8eea4200221469784217a022365b73d3bc6",
        "58b2652f8f13660cbd4bbb6e9a4ced5365c4157391abb14c2e3197a85cdc5043f2a7b2990c4514a3a495945ed11e04f0843b18c029480f2fa2ff2fc831d33cf2",
        "142259478ffa74a35f031cb832006aea488145181b637477ff3f1bd5d1f710c2baab260232c8b3d1e0651f4d7a1f6c5ec20a32438925ee3c8f360cee7173baaf",
        "f3167a65a72e5f93c88c23a44094827f13cc90defa8570be117e06d1a504aefa40396cb417d281e3931c89789679e28af448ed95a6bf9f646f8f00613f3b7d66",
    ],
    [
        "56f5e85883cf9718eb2514c683addbae5a20ac1546e8791a86cf14dd381b3a865462e1986f9c340d9d19942d3028e5fd303e38573cb18d26fdac427238d6dbee9616d1baee9ac62c46aa56e57d4af71aac06cf910e1fff7613dc6303ffbab7af6a96822267a50620113150688f0d7741c4d36519d149d7ef9de1c8ca974b401f0f45cc139ff1c78717172faa309b4de0179479150dcfbd498e81f141f835f02d321052e3445f1d56da4edff98467d1fec5aa2dbea06681283c44e284c080477ff9ec764ba3deececeff9998799e1164faf6f094cdcb5b40e8a0772199dd8d778781de8440edaa92c4f3e8b5e19b9e7af1b134e5e2c8cfd206c680f407eae2d47",
        "a6149f3e3c6f229fabddb0d6073943f1136328ea2fc595c0aff56bd9c5632730d253a66855c59a875011460038fca4e5077df76fd3556800187b646b2c1ee3ee",
        "336dcabc2917b31d476abf699b0ce70e2cc0132407d478c61e7d1b3dbc5114aad0b1f87e24018c31fa22d0a3aecec20c16ed7e0e179b554eb626cae5eb4f2c0e",
        "8d248c05bc0f7fe126be9a440082416d5706359d1f46e419adb890ea4d66abd3d373acdf88f0bd843aa44f098fdd499ae8d5c47f62b16e925846e9097f4df8a7",
    ],
];
