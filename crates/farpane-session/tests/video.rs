//! High Performance against the scripted Mac. These need FFmpeg's libraries:
//! `FARPANE_FFMPEG=<folder> cargo test -p farpane-session --test video -- --ignored`

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use fake_mac::lab::{Lab, Shapes};
use fake_mac::media::{Fault, Recording, Script as Media};
use fake_mac::{Done, PASSWORD, Script, listen};
use farpane_protocol::media::Codec;
use farpane_session::input::{Input, Modifiers};
use farpane_session::screen::Picture;
use farpane_session::{Event, Mode, Options, Route, Session, VirtualDisplay};

mod common;

use common::{Connected, close, start_with};

/// Longer than any of the session's own limits.
const PATIENCE: Duration = Duration::from_secs(30);

/// The second has as many pixels as the display every session starts with, and the
/// third comes in strips.
const DISPLAYS: [VirtualDisplay; 3] = [
    VirtualDisplay {
        pixels: (2560, 1440),
        points: (2560, 1440),
    },
    VirtualDisplay {
        pixels: (3840, 2160),
        points: (3840, 2160),
    },
    VirtualDisplay {
        pixels: (5120, 2880),
        points: (2560, 1440),
    },
];

const MAIN: (u16, u16) = (3840, 2160);
const LARGE: (u16, u16) = (5120, 2880);

/// The size of the main monitor, and that of the other one.
type Monitors = ((u16, u16), Option<(u16, u16)>);

fn connect(fault: Fault) -> Connected {
    connect_to(fault, VirtualDisplay::OPENING)
}

fn connect_to(fault: Fault, display: VirtualDisplay) -> Connected {
    let options = Mode::HighPerformance(Some(display)).into();
    connect_with(fault, options, (MAIN, None))
}

fn connect_with(fault: Fault, options: Options, monitors: Monitors) -> Connected {
    let serve = Serve::new(fault, options);
    Serve { monitors, ..serve }.start()
}

/// What a Mac sends: pictures, and 200 units of sound that no decoder takes, so that
/// the tests are quiet.
fn recorded() -> Recording {
    let sound = [0, 2, 0xff, 0xff].repeat(200);
    let mut recording = Recording::new(include_bytes!("pictures.hevc"), &sound);
    recording.large = Some(strips().into());
    recording
}

/// What it sends of 5120 x 2880 pixels.
fn strips() -> Recording {
    let mut recording = Recording::new(include_bytes!("strips.hevc"), &[]);
    recording.strips = 4;
    recording
}

/// A Mac that sends video, and how this PC connects to it.
struct Serve {
    fault: Fault,
    options: Options,
    monitors: Monitors,
    recording: Recording,
    /// It is at 127.0.0.`host`, and names these ports if there are some.
    host: u8,
    ports: Option<(u16, u16)>,
    /// More about how it behaves.
    script: Script,
    /// How long the window is busy once the desktop has opened.
    busy: Duration,
}

impl Serve {
    fn new(fault: Fault, options: Options) -> Self {
        Self {
            fault,
            options,
            monitors: (MAIN, None),
            recording: recorded(),
            host: 2,
            ports: None,
            script: Script::default(),
            busy: Duration::ZERO,
        }
    }

    fn start(self) -> Connected {
        let shown = Arc::new(AtomicBool::new(false));
        let (address, mac) = listen(Script {
            media: Some(Media {
                shown: Arc::clone(&shown),
                codec: Codec::Hevc,
                fault: self.fault,
                recording: Some(self.recording),
                monitors: self.monitors,
                host: self.host,
                ports: self.ports,
            }),
            ..self.script
        });
        let busy = self.busy;
        let hears = move |event: Event, events: &Sender<Event>| {
            let opened = matches!(event, Event::Opened { .. });
            if opened {
                shown.store(true, Ordering::Release);
            }
            let _ = events.send(event);
            if opened {
                thread::sleep(busy);
            }
        };
        let (session, events) = start_with(address, PASSWORD, self.options, hears);
        (session, events, mac)
    }
}

/// A Mac whose screen is so large that it comes in strips.
fn serve_large(fault: Fault, options: Options, recording: Recording) -> Connected {
    let serve = Serve {
        monitors: (LARGE, None),
        recording,
        ..Serve::new(fault, options)
    };
    serve.start()
}

/// Try all cases side by side, as each waits for one of the session's limits.
fn at_once<T: Copy + Send>(cases: impl IntoIterator<Item = T>, check: impl Fn(T) + Sync) {
    let check = &check;
    thread::scope(|scope| {
        for case in cases {
            scope.spawn(move || check(case));
        }
    });
}

/// Whether the desktop was ever shown, why the session ended, and the kind of
/// the video mode's failure if it was one.
fn ending(events: &Receiver<Event>) -> (bool, String, Option<farpane_session::Fault>) {
    let (shown, why, _, fault) = ended(events);
    (shown, why, fault)
}

/// Like [`ending`], and whether a new connection may be tried.
fn ended(events: &Receiver<Event>) -> (bool, String, bool, Option<farpane_session::Fault>) {
    let mut shown = false;
    loop {
        match events.recv_timeout(PATIENCE).expect("an ending") {
            Event::Ended {
                why, again, fault, ..
            } => return (shown, why, again, fault),
            Event::Opened { .. } => shown = true,
            _ => {}
        }
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn video_goes_on_after_the_mac_restarts_it_and_without_sound() {
    let (session, events, mac) = connect(Fault::Restarts);
    // The Mac restarts after 60, too early to give up on the sound. That comes
    // about a second later.
    watch_each(&session, 200, |picture| {
        assert!(matches!(picture, Picture::Video(_)));
    });
    // On a slow computer, which loses packets, the session can also ask for less.
    assert!(close(&session, mac).offers >= 2);
    let events: Vec<Event> = events.try_iter().collect();
    let count = |kind: fn(&Event) -> bool| events.iter().filter(|event| kind(event)).count();
    assert_eq!(count(|event| matches!(event, Event::Opened { .. })), 1);
    assert_eq!(count(|event| matches!(event, Event::Silent(_))), 1);
    assert_eq!(count(|event| matches!(event, Event::Ended { .. })), 0);
}

/// Wait for this many new pictures.
fn watch(session: &Session, pictures: u32) {
    watch_each(session, pictures, |_| {});
}

/// Wait for this many new pictures, and check each. Fails if they take too long,
/// also when no more come at all.
fn watch_each(session: &Session, pictures: u32, mut check: impl FnMut(Picture)) {
    let screen = Arc::clone(&session.screen);
    let (_done, waiting) = mpsc::channel::<()>();
    thread::spawn(move || {
        if waiting.recv_timeout(PATIENCE) == Err(RecvTimeoutError::Timeout) {
            // This ends the wait for a picture.
            screen.close();
        }
    });
    let mut shown = 0;
    while shown < pictures {
        assert!(session.screen.wait(), "only {shown} pictures came");
        let mut checked = Ok(());
        session.screen.take(false, |picture| {
            // A panic in here would have the picture's lock, which the session needs
            // to close. That is a second panic, and the program ends without a word.
            checked = catch_unwind(AssertUnwindSafe(|| check(picture)));
            shown += 1;
        });
        checked.unwrap_or_else(|panic| resume_unwind(panic));
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn the_limit_changes_while_the_video_runs() {
    let options = Options {
        most_bits: 30_000_000,
        ..Mode::HighPerformance(None).into()
    };
    let (session, events, mac) = connect_with(Fault::None, options, (MAIN, None));
    wait_opened(&events);
    // A new limit is asked for once the last offer is taken and its video runs,
    // so each one is waited for before the next.
    session.set_limit(10_000_000);
    wait_for_limit(&session, 10_000_000);
    session.set_limit(60_000_000);
    wait_for_limit(&session, 60_000_000);
    watch(&session, 60);
    let limits = close(&session, mac).limits;
    assert_eq!(limits, [30_000_000, 10_000_000, 60_000_000]);
    let ended = |event| matches!(event, Event::Ended { .. } | Event::Struggling);
    assert!(!events.try_iter().any(ended));
}

/// Wait until the Mac was asked for this limit, as the meter shows it. The owner
/// of the session asks once the video it waits for has come, so nothing else
/// tells when that is.
fn wait_for_limit(session: &Session, most_bits: u32) {
    let deadline = Instant::now() + PATIENCE;
    while session.meter.take(Instant::now()).limit != most_bits {
        assert!(
            Instant::now() < deadline,
            "the limit never went to {most_bits}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// High Performance that may take 30 Mbit/s at first.
fn limited_to_30() -> Options {
    Options {
        most_bits: 30_000_000,
        ..Mode::HighPerformance(None).into()
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_limit_asked_for_before_the_answer_waits_for_it_and_is_sent_once() {
    // The video starts before the Mac answers the offer, so the limits come while
    // that offer is still unanswered.
    // It comes within the five seconds after which the session may lower a limit by
    // itself, as a slow computer loses packets.
    let fault = Fault::LateAnswer {
        at: 120,
        restarts: false,
    };
    let (session, events, mac) = connect_with(fault, limited_to_30(), (MAIN, None));
    wait_opened(&events);
    session.set_limit(10_000_000);
    session.set_limit(60_000_000);
    wait_for_limit(&session, 60_000_000);
    let seen = close(&session, mac);
    assert_eq!(seen.offer_overlaps, 0, "an offer came before the answer");
    // On a slow computer the answer can come before the first limit is chosen, and
    // the session can lower a limit by itself, which is none of these.
    let mut limits = seen.limits.clone();
    limits.retain(|limit| [10_000_000, 30_000_000, 60_000_000].contains(limit));
    assert!(
        matches!(
            limits[..],
            [30_000_000, 60_000_000] | [30_000_000, 10_000_000, 60_000_000]
        ),
        "{:?}",
        seen.limits
    );
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::Ended { .. }))
    );
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_limit_asked_for_after_the_answer_is_sent_once_the_video_is_running() {
    let (session, events, mac) = connect_with(Fault::None, limited_to_30(), (MAIN, None));
    wait_opened(&events);
    session.set_limit(10_000_000);
    session.set_limit(60_000_000);
    wait_for_limit(&session, 60_000_000);
    let seen = close(&session, mac);
    assert_eq!(seen.offer_overlaps, 0, "an offer came before the answer");
    assert_eq!(seen.limits.last(), Some(&60_000_000));
    assert!((2..=3).contains(&seen.offers), "{} offers", seen.offers);
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_mac_that_restarts_its_video_before_the_answer_gets_one_offer_after_it() {
    let fault = Fault::LateAnswer {
        at: 300,
        restarts: true,
    };
    let (session, events, mac) = connect_with(fault, limited_to_30(), (MAIN, None));
    wait_opened(&events);
    watch(&session, 60);
    let seen = close(&session, mac);
    assert_eq!(seen.offer_overlaps, 0, "an offer came before the answer");
    assert_eq!(seen.offers, 2);
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::Ended { .. }))
    );
}

#[test]
#[ignore = "needs FFmpeg"]
fn an_offer_that_is_never_answered_ends_at_its_deadline() {
    let fault = Fault::LateAnswer {
        at: u32::MAX,
        restarts: false,
    };
    let (_session, events, _mac) = connect_with(fault, limited_to_30(), (MAIN, None));
    let (_, why, fault) = ending(&events);
    assert_eq!(fault, Some(farpane_session::Fault::NoAnswer), "{why}");
    assert!(why.contains("never confirmed it"), "{why}");
}

#[test]
#[ignore = "needs FFmpeg"]
fn view_only_keeps_the_size_chosen_for_opening_and_not_the_windows_later_ones() {
    let options = Options {
        watching: true,
        ..Mode::HighPerformance(Some(DISPLAYS[0])).into()
    };
    let (session, events, mac) = connect_with(Fault::None, options, (MAIN, None));
    assert_eq!(opened_size(&events), DISPLAYS[0].pixels);
    // Asked after the first change, and before the session closes.
    session.set_virtual_display(DISPLAYS[1]);
    let seen = close(&session, mac);
    assert_eq!(seen.display, Some((DISPLAYS[0].pixels, DISPLAYS[0].points)));
    assert_eq!(seen.changes, 1, "a change came in view only");
}

#[test]
#[ignore = "needs FFmpeg"]
fn control_back_asks_for_the_size_the_window_wants_now() {
    let options = Options {
        watching: true,
        ..Mode::HighPerformance(Some(DISPLAYS[0])).into()
    };
    let (session, events, mac) = connect_with(Fault::None, options, (MAIN, None));
    assert_eq!(opened_size(&events), DISPLAYS[0].pixels);
    session.set_virtual_display(DISPLAYS[1]);
    session.set_view_only(false);
    wait_for_size(&events, DISPLAYS[1].pixels);
    let seen = close(&session, mac);
    assert_eq!(seen.display, Some((DISPLAYS[1].pixels, DISPLAYS[1].points)));
    assert_eq!(seen.changes, 2);
}

#[test]
#[ignore = "needs FFmpeg"]
fn view_only_before_a_late_answer_keeps_the_chosen_size_and_drops_the_windows() {
    let fault = Fault::LateAnswer {
        at: 180,
        restarts: false,
    };
    let options = Options {
        watching: true,
        ..Mode::HighPerformance(Some(DISPLAYS[0])).into()
    };
    let (session, events, mac) = connect_with(fault, options, (MAIN, None));
    wait_opened(&events);
    // As the window does when it takes the session over, and follows its own size.
    session.set_view_only(true);
    session.set_virtual_display(DISPLAYS[1]);
    wait_for_size(&events, DISPLAYS[0].pixels);
    let seen = close(&session, mac);
    assert_eq!(seen.display, Some((DISPLAYS[0].pixels, DISPLAYS[0].points)));
    assert_eq!(seen.changes, 1, "the window's size came in view only");
}

#[test]
#[ignore = "needs FFmpeg"]
fn view_only_drops_a_size_of_the_window_that_still_waits_for_the_answer() {
    let fault = Fault::LateAnswer {
        at: 180,
        restarts: false,
    };
    let (session, events, mac) = connect_to(fault, VirtualDisplay::OPENING);
    wait_opened(&events);
    session.set_virtual_display(DISPLAYS[0]);
    session.set_view_only(true);
    watch(&session, 200);
    let seen = close(&session, mac);
    assert_eq!((seen.display, seen.changes), (None, 0));
}

/// The Mac may refuse control. Then the window's choice to control changes nothing.
#[test]
#[ignore = "needs FFmpeg"]
fn a_viewer_without_control_does_not_change_the_size() {
    let script = Script {
        observe_only: true,
        ..Script::default()
    };
    let options = Options {
        watching: true,
        ..Mode::HighPerformance(Some(DISPLAYS[0])).into()
    };
    let serve = Serve::new(Fault::None, options);
    let (session, events, mac) = Serve { script, ..serve }.start();
    let control = loop {
        match events.recv_timeout(PATIENCE).expect("a desktop") {
            Event::Opened { control, .. } => break control,
            Event::Ended { why, .. } => panic!("{why}"),
            _ => {}
        }
    };
    assert!(!control);
    session.set_view_only(false);
    session.set_virtual_display(DISPLAYS[1]);
    let seen = close(&session, mac);
    assert_eq!(seen.display, Some((DISPLAYS[0].pixels, DISPLAYS[0].points)));
    assert_eq!(seen.changes, 1, "a change came without control");
}

/// Two Macs on this computer, which name the same ports. Their sessions stream at
/// once, and either can close first while the other goes on.
#[test]
#[ignore = "needs FFmpeg"]
fn two_macs_that_name_the_same_ports_stream_at_once() {
    let free = || {
        let socket = std::net::UdpSocket::bind("127.0.0.2:0").expect("a free port");
        socket.local_addr().expect("its port").port()
    };
    let ports = Some((free(), free()));
    let on = |host| {
        let serve = Serve::new(Fault::None, Mode::HighPerformance(None).into());
        let serve = Serve {
            host,
            ports,
            ..serve
        };
        serve.start()
    };
    let (first, events_first, mac_first) = on(2);
    let (second, events_second, mac_second) = on(3);
    wait_opened(&events_first);
    wait_opened(&events_second);
    watch(&first, 30);
    watch(&second, 30);
    first.close();
    watch(&second, 60);
    second.close();
    // A busy computer may make a session ask for less, so there can be more offers.
    for mac in [mac_first, mac_second] {
        mac.join().expect("the fake Mac's own checks");
    }
    let ended = |event| matches!(event, Event::Ended { .. });
    assert!(!events_second.try_iter().any(ended));
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_video_that_stops_after_it_ran_may_be_connected_again() {
    // Nothing more comes over UDP after a second, while the connection goes on.
    let (_session, events, mac) = connect(Fault::GoesSilent);
    let (shown, why, again, fault) = ended(&events);
    assert!(shown);
    assert!(why.contains("stopped sending its video"), "{why}");
    assert!(again, "{why}");
    assert_eq!(
        fault, None,
        "a video that stopped is not a failure of the mode"
    );
    mac.join().expect("the fake Mac's own checks");
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_video_refused_or_never_begun_is_not_connected_again() {
    use farpane_session::Fault::{Held, NoAnswer};
    for (fault, kind) in [(Fault::Busy, Held), (Fault::NoVideo, NoAnswer)] {
        let (_session, events, mac) = connect(fault);
        let (_shown, why, again, found) = ended(&events);
        assert!(!again, "{fault:?}: {why}");
        assert_eq!(found, Some(kind), "{fault:?}");
        mac.join().expect("the fake Mac's own checks");
    }
}

/// The Mac sends it with its own monitor as well. The units here cannot be decoded,
/// so nothing is heard, but the player gets them.
#[test]
#[ignore = "needs FFmpeg"]
fn sound_plays_with_the_macs_own_monitor_too_if_it_is_wanted() {
    for wanted in [true, false] {
        let options = Options {
            sound: wanted,
            ..Mode::HighPerformance(None).into()
        };
        let (session, events, mac) = connect_with(Fault::None, options, (MAIN, None));
        wait_opened(&events);
        watch(&session, 30);
        // Without a sound device, as on a server, that is what is told.
        let mut told = events.try_iter();
        let silent = told.any(|event| has_no_output(&event));
        let units = session.meter.take(Instant::now()).sound.units;
        assert_eq!(units > 0 || silent, wanted, "{units} units");
        if !wanted {
            // A window takes the session, and the user wants sound now.
            session.set_sound(true);
            assert!(hear(&session, &events, 1).is_none_or(|why| why.contains(NO_OUTPUT)));
        }
        close(&session, mac);
    }
}

/// What is told without a sound device, as on a server.
const NO_OUTPUT: &str = "gave no sound output";

fn has_no_output(event: &Event) -> bool {
    matches!(event, Event::Silent(why) if why.contains(NO_OUTPUT))
}

/// Wait for this many units of sound, or for why there are none.
fn hear(session: &Session, events: &Receiver<Event>, most: u32) -> Option<String> {
    let (deadline, mut units) = (Instant::now() + PATIENCE, 0);
    while units < most {
        assert!(Instant::now() < deadline, "only {units} of {most} units");
        match events.recv_timeout(Duration::from_millis(20)) {
            Ok(Event::Silent(why)) => return Some(why),
            Ok(Event::Ended { why, .. }) => panic!("{why}"),
            _ => {}
        }
        units += session.meter.take(Instant::now()).sound.units;
    }
    None
}

/// No unit here can be decoded, so the player gives up after a second of them.
#[test]
#[ignore = "needs FFmpeg"]
fn sound_that_failed_is_tried_again_while_the_video_goes_on() {
    let options = Mode::HighPerformance(None).into();
    let (session, events, mac) = connect_with(Fault::None, options, (MAIN, None));
    wait_opened(&events);
    let first = hear(&session, &events, u32::MAX).expect("only units that fail");
    // It stays off until someone asks for it.
    session.meter.take(Instant::now());
    watch(&session, 60);
    assert_eq!(session.meter.take(Instant::now()).sound.units, 0);
    assert_eq!(events.try_iter().count(), 0);

    session.try_sound_again();
    let device = !first.contains(NO_OUTPUT);
    if device {
        assert_eq!(
            hear(&session, &events, 50),
            None,
            "the player has them again"
        );
    }
    // Failing again is told again. Off and on is another try.
    assert_eq!(hear(&session, &events, u32::MAX).as_ref(), Some(&first));
    session.set_sound(false);
    session.set_sound(true);
    assert_eq!(hear(&session, &events, u32::MAX), Some(first));
    watch(&session, 10);
    let seen = close(&session, mac);
    assert_eq!(seen.offers, 1, "the video was not asked for again");
}

/// As a session is started that a window may take later. The Mac sends its sound
/// here, but no video, so none ever does.
#[test]
#[ignore = "needs FFmpeg"]
fn a_session_that_never_opens_plays_nothing() {
    let options = Options {
        sound: false,
        ..Mode::HighPerformance(None).into()
    };
    let (session, events, mac) = connect_with(Fault::NoVideo, options, (MAIN, None));
    let (shown, why, ..) = ended(&events);
    assert!(!shown, "{why}");
    let units = session.meter.take(Instant::now()).sound.units;
    assert_eq!(units, 0);
    mac.join().expect("the fake Mac's own checks");
}

/// A connection beside a session that has no sound. Its video may take little, and
/// nobody takes its pictures.
#[test]
#[ignore = "needs FFmpeg"]
fn sound_goes_on_while_nobody_takes_the_pictures() {
    let options = Options {
        control: false,
        ask: false,
        most_bits: 1_000_000,
        ..Mode::HighPerformance(None).into()
    };
    let (session, events, mac) = connect_with(Fault::None, options, (MAIN, None));
    wait_opened(&events);
    let (deadline, mut units, mut told) = (Instant::now() + PATIENCE, 0, Vec::new());
    let mut silent = false;
    while units < 100 && !silent {
        assert!(Instant::now() < deadline, "only {units} units: {told:?}");
        thread::sleep(Duration::from_millis(20));
        units += session.meter.take(Instant::now()).sound.units;
        told.extend(events.try_iter());
        // Without a sound device, as on a server.
        silent = told.iter().any(has_no_output);
    }
    let ended = |event: &Event| matches!(event, Event::Ended { .. });
    assert!(!told.iter().any(ended), "{told:?}");
    let seen = close(&session, mac);
    assert_eq!(seen.limits, [1_000_000]);
}

#[test]
#[ignore = "needs FFmpeg"]
fn sound_that_stops_is_told_and_the_picture_goes_on() {
    let (session, events, mac) = connect(Fault::SoundStops);
    let began = Instant::now();
    // The sound stops after 0.3 s and is told about after its 10 s of silence.
    let why = loop {
        match events.recv_timeout(PATIENCE).expect("a word on the sound") {
            Event::Silent(why) => break why,
            Event::Ended { why, .. } => panic!("the session ended: {why}"),
            _ => {}
        }
    };
    // Trouble with the sound is told once. Without a sound device, as on a server,
    // that is what is told, and before the sound stops.
    if !why.contains("stopped sending its sound") {
        assert!(why.contains(NO_OUTPUT), "{why}");
        assert!(began.elapsed() < Duration::from_secs(8), "{why}");
        println!("no sound here: {why}");
        thread::sleep(Duration::from_secs(12));
    }
    watch(&session, 60);
    close(&session, mac);
    let again = |event| matches!(event, Event::Silent(_) | Event::Ended { .. });
    assert!(!events.try_iter().any(again));
}

/// The next word on the sound, and how long it took. The picture goes on meanwhile.
fn silent(session: &Session, events: &Receiver<Event>) -> (String, Duration) {
    let began = Instant::now();
    loop {
        assert!(began.elapsed() < PATIENCE, "no word on the sound");
        watch(session, 10);
        for event in events.try_iter() {
            match event {
                Event::Silent(why) => return (why, began.elapsed()),
                Event::Ended { why, .. } => panic!("the session ended: {why}"),
                _ => {}
            }
        }
    }
}

/// The next word on the sound the Mac sends. Without a sound device, as on a server,
/// that is told first, and only another try finds out more.
fn silent_mac(session: &Session, events: &Receiver<Event>) -> (String, Duration) {
    let began = Instant::now();
    loop {
        assert!(began.elapsed() < PATIENCE, "the sound goes on");
        let (why, took) = silent(session, events);
        if !why.contains(NO_OUTPUT) {
            return (why, took);
        }
        session.try_sound_again();
    }
}

/// A slow PC, such as a server, cannot lower this limit any more. A lower one would ask
/// for the video again.
const LEAST_BITS: u32 = 3_000_000;

/// Muted while it was missing, it stays silent once the Mac sends it again.
#[test]
#[ignore = "needs FFmpeg"]
fn sound_that_comes_back_while_it_is_off_is_not_played() {
    let options = Options {
        most_bits: LEAST_BITS,
        ..Mode::HighPerformance(None).into()
    };
    let (session, events, mac) = connect_with(Fault::SoundPauses, options, (MAIN, None));
    wait_opened(&events);
    let began = Instant::now();
    let (why, _) = silent_mac(&session, &events);
    assert!(why.contains("stopped sending its sound"), "{why}");
    session.set_sound(false);
    watch(&session, 10);
    session.meter.take(Instant::now());
    while began.elapsed() < Duration::from_secs(17) {
        watch(&session, 10);
    }
    assert_eq!(session.meter.take(Instant::now()).sound.units, 0);
    assert_eq!(events.try_iter().count(), 0);
    // It has come back, and is played as soon as it is wanted.
    session.set_sound(true);
    let wanted = Instant::now();
    if let Some(why) = hear(&session, &events, 1) {
        assert!(why.contains(NO_OUTPUT), "{why}");
    }
    assert!(wanted.elapsed() < Duration::from_secs(5));
    let seen = close(&session, mac);
    assert_eq!(seen.offers, 1, "the video was not asked for again");
}

/// Nobody is told until it is wanted. Each try waits in full, also right after the one
/// before.
#[test]
#[ignore = "needs FFmpeg"]
fn sound_that_cannot_be_played_or_never_comes_leaves_the_video_alone() {
    let least = Duration::from_secs(9);
    for (fault, sound, expected) in [
        (Fault::OtherSound, true, "an unknown type, 102"),
        (Fault::OtherSound, false, "an unknown type, 102"),
        (Fault::NoSound, false, "none has come"),
    ] {
        let options = Options {
            sound,
            most_bits: LEAST_BITS,
            ..Mode::HighPerformance(None).into()
        };
        let (session, events, mac) = connect_with(fault, options, (MAIN, None));
        wait_opened(&events);
        if sound {
            let (why, _) = silent_mac(&session, &events);
            assert!(why.contains(expected), "{why}");
        } else {
            watch(&session, 90);
            assert_eq!(events.try_iter().count(), 0, "it is not wanted yet");
            session.set_sound(true);
            let (why, took) = silent(&session, &events);
            assert!(why.contains(expected) && took > least, "{took:?}: {why}");
        }
        if sound {
            session.try_sound_again();
            let (why, took) = silent(&session, &events);
            assert!(why.contains(expected) && took > least, "{took:?}: {why}");
        }
        session.set_sound(false);
        // What came before the sound changed was played.
        session.meter.take(Instant::now());
        watch(&session, 30);
        assert_eq!(session.meter.take(Instant::now()).sound.units, 0);
        assert_eq!(events.try_iter().count(), 0);
        let seen = close(&session, mac);
        assert_eq!(seen.offers, 1, "the video was not asked for again");
    }
}

/// A new limit brings new streams, and the wait for the sound goes on across them.
#[test]
#[ignore = "needs FFmpeg"]
fn a_new_limit_does_not_put_off_the_word_on_missing_sound() {
    let options = Options {
        sound: false,
        ..Mode::HighPerformance(None).into()
    };
    let (session, events, mac) = connect_with(Fault::NoSound, options, (MAIN, None));
    wait_opened(&events);
    session.set_sound(true);
    let began = Instant::now();
    for (seconds, limit) in [(3, 10_000_000), (6, 5_000_000)] {
        while began.elapsed() < Duration::from_secs(seconds) {
            watch(&session, 10);
        }
        session.set_limit(limit);
    }
    let (why, _) = silent(&session, &events);
    let took = began.elapsed();
    assert!(why.contains("none has come"), "{why}");
    let right = Duration::from_secs(9)..Duration::from_secs(15);
    assert!(right.contains(&took), "{took:?}");
    let seen = close(&session, mac);
    // A slow PC lowers the limit by itself as well.
    assert!(seen.offers >= 3, "only {} offers", seen.offers);
}

/// A new limit waits already when the word on the sound comes. So the session ignores
/// that word, as it is about streams that it has just replaced.
#[test]
#[ignore = "needs FFmpeg"]
fn a_new_limit_does_not_lose_the_word_on_missing_sound() {
    let serve = Serve::new(Fault::NoSound, Mode::HighPerformance(None).into());
    let busy = Duration::from_secs(12);
    let (session, events, mac) = Serve { busy, ..serve }.start();
    wait_opened(&events);
    session.set_limit(10_000_000);
    let (why, _) = silent(&session, &events);
    assert!(why.contains("none has come"), "{why}");
    // It is told once, and once more for another try.
    watch(&session, 60);
    let again = |event| matches!(event, Event::Silent(_) | Event::Ended { .. });
    assert!(!events.try_iter().any(again));
    session.try_sound_again();
    let (why, _) = silent(&session, &events);
    assert!(why.contains("none has come"), "{why}");
    let seen = close(&session, mac);
    assert!(seen.offers >= 2, "only {} offers", seen.offers);
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_mac_that_shows_no_video_is_not_waited_for_forever() {
    use farpane_session::Fault::{Held, NoAnswer};
    // A dead stream after it ran is not a failure of the mode, so it has no kind.
    let cases = [
        (Fault::Busy, false, "allows only once", Some(Held)),
        (Fault::NoVideo, false, "No video arrived", Some(NoAnswer)),
        (
            Fault::StopsForGood,
            true,
            "No video arrived",
            Some(NoAnswer),
        ),
        (Fault::GoesSilent, true, "stopped sending", None),
    ];
    at_once(cases, |(fault, opens, reason, kind)| {
        let (_session, events, mac) = connect(fault);
        let (shown, why, found) = ending(&events);
        assert_eq!(shown, opens, "{fault:?}: {why}");
        assert!(why.contains(reason), "{fault:?}: {why}");
        assert!(why.contains("Standard"), "{fault:?}: {why}");
        assert_eq!(found, kind, "{fault:?}");
        mac.join().expect("the fake Mac's own checks");
    });
}

#[test]
#[ignore = "needs FFmpeg"]
fn the_desktop_opens_at_the_chosen_size() {
    for display in DISPLAYS {
        let (session, events, mac) = connect_to(Fault::None, display);
        let size = loop {
            match events.recv_timeout(PATIENCE).expect("a desktop") {
                Event::Opened { size, .. } => break size,
                Event::Ended { why, .. } => panic!("{why}"),
                _ => {}
            }
        };
        assert_eq!(size, display.pixels);
        let seen = close(&session, mac);
        assert_eq!(seen.display, Some((display.pixels, display.points)));
        assert_eq!(seen.offers, 2);
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_mac_that_keeps_its_size_is_noticed() {
    at_once(DISPLAYS, |display| {
        let (_session, events, mac) = connect_to(Fault::StuckDisplay, display);
        let (shown, why, kind) = ending(&events);
        assert!(!shown && why.contains("Choose 1920 x 1080"), "{why}");
        assert_eq!(kind, None);
        mac.join().expect("the fake Mac's own checks");
    });
}

#[test]
#[ignore = "needs FFmpeg"]
fn the_macs_own_monitor_is_shown_and_nothing_there_changes() {
    let small = (640, 400);
    // The lid of the test Mac. Together the two have more pixels than fit one
    // video picture, but only the shown one counts here. Whether a real Mac sees
    // it that way, this cannot tell.
    let lid = (3456, 2234);
    // With one monitor there is nothing to switch. One that is gone gives way to
    // the main one.
    for (second, monitor, size, switched) in [
        (None, None, MAIN, None),
        (Some(small), None, MAIN, Some(4)),
        (Some(lid), None, MAIN, Some(4)),
        (Some(lid), Some(1), lid, Some(1)),
        (Some(small), Some(1), small, Some(1)),
        (Some(small), Some(9), MAIN, Some(4)),
    ] {
        let options = Options {
            monitor,
            ..Mode::HighPerformance(None).into()
        };
        let (session, events, mac) = connect_with(Fault::None, options, (MAIN, second));
        let mut known = Vec::new();
        let opened = loop {
            match events.recv_timeout(PATIENCE).expect("a desktop") {
                Event::Opened { size, .. } => break size,
                Event::Monitors(monitors) => known = monitors,
                Event::Ended { why, .. } => panic!("{why}"),
                _ => {}
            }
        };
        assert_eq!(opened, size);
        let sizes: Vec<_> = known.iter().map(|one| (one.main, one.pixels)).collect();
        let all: Vec<_> = second.map(|size| (false, size)).into_iter().collect();
        // The Mac names the main one last, and they are told from the left to the right.
        assert_eq!(sizes, [vec![(true, MAIN)], all].concat());
        let seen = close(&session, mac);
        assert!(!seen.virtual_display);
        assert_eq!(seen.offers, 1);
        let switches: Vec<_> = switched.into_iter().map(Done::ShowDisplay).collect();
        assert_eq!(seen.done, switches);
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn watching_video_sends_nothing_and_does_not_lock_the_mac() {
    let options = Options {
        lock_after: true,
        ..Mode::HighPerformance(None).into()
    };
    let (session, events, mac) = connect_with(Fault::None, options, (MAIN, None));
    loop {
        match events.recv_timeout(PATIENCE).expect("a desktop") {
            Event::Opened { .. } => break,
            Event::Ended { why, .. } => panic!("{why}"),
            _ => {}
        }
    }
    let press = |key: &str| session.input(Input::KeyDown(key.into(), Modifiers::default()));
    press("a");
    session.set_view_only(true);
    press("b");
    let seen = close(&session, mac);
    assert_eq!(seen.done, [Done::Key(0x61, true), Done::Key(0x61, false)]);
}

/// A large screen comes as four strips. The recording's are 5120 x 720 pixels and
/// each has its own brightness. After the loss the last strip has another one, so an
/// old picture that stays there does not pass for a new one.
#[test]
#[ignore = "needs FFmpeg"]
fn the_strips_of_a_large_screen_are_joined_also_after_a_loss() {
    let options = Mode::HighPerformance(None).into();
    let mut recording = strips();
    let mut changed = Recording::new(include_bytes!("strips-changed.hevc"), &[]);
    changed.strips = 4;
    recording.after_loss = Some(changed.into());
    let (session, events, mac) = serve_large(Fault::LostPacket, options, recording);
    // From then on every picture has all of them.
    wait_opened(&events);
    let changed = Cell::new(false);
    let mut check = |picture: Picture| {
        let Picture::Video(video) = picture else {
            panic!("not video");
        };
        assert_eq!(video.size(), LARGE);
        let strips = video.strips(true).map(|(top, rows, strip)| {
            let middle = strip.rows(0).nth(360).expect("as many rows");
            (top, rows, middle[2560].div_ceil(40))
        });
        let strips: Vec<_> = strips.collect();
        let last = strips.last().map(|&(.., brightness)| brightness);
        changed.set(changed.get() || last == Some(5));
        let last = if changed.get() { 5 } else { 4 };
        let expected = [
            (0, 720, 1),
            (720, 720, 2),
            (1440, 720, 3),
            (2160, 720, last),
        ];
        assert_eq!(strips, expected);
    };
    // The packet gets lost in the 120th. A slow computer counts that later.
    let deadline = Instant::now() + PATIENCE;
    while session.meter.take(Instant::now()).lost == 0 {
        assert!(Instant::now() < deadline, "no packet was lost");
        watch_each(&session, 30, &mut check);
    }
    while !changed.get() {
        assert!(Instant::now() < deadline, "the last strip never changed");
        watch_each(&session, 10, &mut check);
    }
    watch_each(&session, 60, &mut check);
    close(&session, mac);
    let ended = |event| matches!(event, Event::Ended { .. });
    assert!(!events.try_iter().any(ended));
}

/// The rest of the screen is black until then, and nobody should click there.
#[test]
#[ignore = "needs FFmpeg"]
fn a_large_screen_opens_once_all_of_it_has_come() {
    let late = Duration::from_millis(700);
    for fault in [Fault::LateStrips(late), Fault::MissingStrips] {
        let options = Mode::HighPerformance(None).into();
        let (session, events, mac) = serve_large(fault, options, strips());
        wait_opened(&events);
        let mut came = 0;
        session.screen.take(true, |picture| {
            if let Picture::Video(video) = picture {
                came = video.strips(true).count();
            }
        });
        assert_eq!(came, 4, "{fault:?}");
        // A screenshot has all four, one below the other and each brighter.
        let still = session.screen.still().expect("a picture");
        assert_eq!(still.size(), (5120, 2880), "{fault:?}");
        if fault == Fault::MissingStrips {
            let rgb = still.rgb();
            assert_eq!(rgb.len(), 5120 * 2880 * 3);
            let shades = [360, 1080, 1800, 2520].map(|row| rgb[(row * 5120 + 2560) * 3]);
            assert!(shades.is_sorted_by(|a, b| a < b), "{shades:?}");
        }
        watch(&session, 30);
        close(&session, mac);
    }
}

/// Software works on several strips at a time, and nothing follows here that would
/// bring out the last ones.
#[test]
#[ignore = "needs FFmpeg"]
fn a_still_screen_is_shown_whole_by_the_chosen_decoder() {
    shows_a_whole_frame(Fault::StandsStill);
}

/// No picture follows that would show that the decoder needs a keyframe.
#[test]
#[ignore = "needs FFmpeg"]
fn a_still_screen_comes_back_after_its_decoder_failed() {
    shows_a_whole_frame(Fault::Undecodable);
}

fn shows_a_whole_frame(fault: Fault) {
    let options = Options {
        decoder: Some(Route::Software),
        ..Mode::HighPerformance(None).into()
    };
    let (session, events, mac) = serve_large(fault, options, strips());
    let deadline = Instant::now() + Duration::from_secs(8);
    let (mut shown, mut reported) = (0, Vec::new());
    while shown < 4 {
        reported.extend(events.try_iter());
        let ended = matches!(reported.last(), Some(Event::Ended { .. }));
        let on = !ended && Instant::now() < deadline;
        assert!(on, "{shown} strips of 4 after {reported:?}");
        session.screen.take(true, |picture| {
            if let Picture::Video(video) = picture {
                shown = video.strips(true).count();
            }
        });
        thread::sleep(Duration::from_millis(10));
    }
    let decoder = session.meter.take(Instant::now()).decoder;
    assert_eq!(decoder, Some(Route::Software));
    close(&session, mac);
}

/// Waits until the desktop is shown, which is the first picture of the session.
fn wait_opened(events: &Receiver<Event>) {
    opened_size(events);
}

/// Waits until the desktop opens, and returns its size, which is the chosen size.
fn opened_size(events: &Receiver<Event>) -> (u16, u16) {
    loop {
        match events.recv_timeout(PATIENCE).expect("a desktop") {
            Event::Opened { size, .. } => return size,
            Event::Ended { why, .. } => panic!("{why}"),
            _ => {}
        }
    }
}

/// Waits until the Mac shows a desktop of this size.
fn wait_for_size(events: &Receiver<Event>, size: (u16, u16)) {
    loop {
        match events.recv_timeout(PATIENCE).expect("the new size") {
            Event::Resized(shown) if shown == size => return,
            Event::Ended { why, .. } => panic!("{why}"),
            _ => {}
        }
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_window_that_changes_size_is_followed_one_change_at_a_time() {
    let (session, events, mac) = connect_to(Fault::None, VirtualDisplay::OPENING);
    wait_opened(&events);
    // Three sizes at once. The Mac takes them one after another, and the last is shown.
    for display in [DISPLAYS[2], DISPLAYS[1], DISPLAYS[0]] {
        session.set_virtual_display(display);
    }
    wait_for_size(&events, DISPLAYS[0].pixels);
    let seen = close(&session, mac);
    assert_eq!(
        seen.overlaps, 0,
        "a change came before the last one was shown"
    );
    assert!((1..=3).contains(&seen.changes), "{} changes", seen.changes);
    assert_eq!(seen.display, Some((DISPLAYS[0].pixels, DISPLAYS[0].points)));
}

/// Until then the old picture stays, and says nothing about the new desktop.
#[test]
#[ignore = "needs FFmpeg"]
fn another_size_takes_input_once_all_of_it_has_come() {
    let key = |session: &Session, key: &str| {
        session.input(Input::KeyDown(key.into(), Modifiers::default()));
        session.input(Input::KeyUp(key.into()));
    };
    let late = Duration::from_millis(700);
    // The last one asks for yet another size meanwhile.
    for (fault, again) in [
        (Fault::LateStrips(late), false),
        (Fault::MissingStrips, false),
        (Fault::LateStrips(late), true),
    ] {
        let (session, events, mac) = connect_to(fault, VirtualDisplay::OPENING);
        wait_opened(&events);
        session.input(Input::KeyDown("a".into(), Modifiers::default()));
        session.set_virtual_display(DISPLAYS[2]);
        loop {
            match events.recv_timeout(PATIENCE).expect("the change") {
                Event::Resizing => break,
                Event::Ended { why, .. } => panic!("{why}"),
                _ => {}
            }
        }
        let last = if again { DISPLAYS[0] } else { DISPLAYS[2] };
        if again {
            session.set_virtual_display(last);
        }
        assert!(!session.takes_input());
        // All the time until it is there, neither of the two is half shown.
        let (deadline, mut told) = (Instant::now() + PATIENCE, None);
        loop {
            assert!(
                Instant::now() < deadline,
                "{fault:?}: {:?} did not come. The last size was {told:?}",
                last.pixels
            );
            key(&session, "b");
            let mut shown = (0, 0, 0);
            session.screen.take(true, |picture| {
                if let Picture::Video(video) = picture {
                    let rows = video.strips(true).map(|(_, rows, _)| rows).sum::<u16>();
                    shown = (video.size().0, video.size().1, rows);
                }
            });
            assert_eq!(shown.1, shown.2, "{fault:?}: {shown:?}");
            match events.recv_timeout(Duration::from_millis(20)) {
                Ok(Event::Resized(size)) if size == last.pixels => break,
                Ok(Event::Resized(size)) => told = Some(size),
                Ok(Event::Ended { why, .. }) => panic!("{why}"),
                Err(RecvTimeoutError::Disconnected) => panic!("{fault:?}: the session is gone"),
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            }
        }
        // The recording of the smaller one is not as large as it says.
        if !again {
            assert_eq!(session.screen.size(), Some(last.pixels));
        }
        assert!(session.takes_input());
        key(&session, "c");
        let seen = close(&session, mac);
        let keys = [0x61, 0x63].map(|key| [Done::Key(key, true), Done::Key(key, false)]);
        assert_eq!(seen.done, keys.concat(), "{fault:?}");
    }
}

/// The Mac begins to listen while its desktop gets another size. What was typed
/// before goes once the new size is there.
#[test]
#[ignore = "needs FFmpeg"]
fn what_was_kept_for_the_mac_waits_for_another_size_too() {
    let options = Options {
        input_after: Duration::from_millis(2500),
        ..Mode::HighPerformance(Some(VirtualDisplay::OPENING)).into()
    };
    let slow = Fault::LateStrips(Duration::from_millis(1500));
    let (session, events, mac) = connect_with(slow, options, (MAIN, None));
    wait_opened(&events);
    session.input(Input::Text("a".into()));
    // The change then takes longer than the Mac ignores input.
    let left = session.ignored_for();
    assert!(!left.is_zero(), "it opened too late to try this");
    std::thread::sleep(left.saturating_sub(Duration::from_millis(400)));
    session.set_virtual_display(DISPLAYS[2]);
    let mut overlapped = false;
    loop {
        overlapped |= session.ignored_for().is_zero() && !session.takes_input();
        match events.recv_timeout(Duration::from_millis(20)) {
            Ok(Event::Resized(size)) if size == DISPLAYS[2].pixels => break,
            Ok(Event::Ended { why, .. }) => panic!("{why}"),
            Err(RecvTimeoutError::Disconnected) => panic!("the session is gone"),
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
        }
    }
    assert!(overlapped, "the Mac listened before or after the change");
    std::thread::sleep(Duration::from_millis(300));
    let seen = close(&session, mac);
    let typed = [true, false].map(|down| Done::Key(0x61, down));
    assert_eq!(seen.done, typed);
}

#[test]
#[ignore = "needs FFmpeg"]
fn another_size_that_never_comes_whole_ends_the_session() {
    let (session, events, mac) = connect_to(Fault::NeverWhole, VirtualDisplay::OPENING);
    wait_opened(&events);
    session.set_virtual_display(DISPLAYS[2]);
    loop {
        match events.recv_timeout(PATIENCE).expect("an ending") {
            Event::Resized(size) => panic!("{size:?} was never whole"),
            Event::Ended { why, .. } => {
                assert!(why.contains("only part of its screen"), "{why}");
                break;
            }
            _ => {}
        }
    }
    assert!(!session.takes_input());
    mac.join().expect("the fake Mac's own checks");
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_change_of_size_is_not_overlapped_by_a_restart_or_a_new_limit() {
    let (session, events, mac) = connect_to(Fault::Restarts, VirtualDisplay::OPENING);
    wait_opened(&events);
    // The Mac restarts its video after 60 pictures. Its own announcement of the new
    // ports is answered before the change, as a change that crosses it cannot be
    // told from an overlap by the fake Mac.
    watch(&session, 100);
    session.set_virtual_display(DISPLAYS[2]);
    session.set_limit(20_000_000);
    session.set_virtual_display(DISPLAYS[0]);
    wait_for_size(&events, DISPLAYS[0].pixels);
    let seen = close(&session, mac);
    assert_eq!(
        seen.overlaps, 0,
        "a change came before the last one was shown"
    );
    assert_eq!(seen.display, Some((DISPLAYS[0].pixels, DISPLAYS[0].points)));
    assert!(seen.offers >= 3, "{} offers", seen.offers);
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_change_of_size_asked_for_as_the_window_closes_does_not_overlap() {
    let (session, events, mac) = connect_to(Fault::None, VirtualDisplay::OPENING);
    wait_opened(&events);
    session.set_virtual_display(DISPLAYS[2]);
    session.set_virtual_display(DISPLAYS[0]);
    let seen = close(&session, mac);
    assert_eq!(
        seen.overlaps, 0,
        "a change came before the last one was shown"
    );
    // Nothing is shown after the close.
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::Ended { .. }))
    );
}

/// This one sends them only if it is asked once more after its video began, as the real
/// Mac was when it sent them.
#[test]
#[ignore = "needs FFmpeg"]
fn the_shapes_of_the_pointer_come_while_the_video_runs() {
    at_once([None, Some(VirtualDisplay::OPENING)], |display| {
        let lab = Lab {
            size: MAIN,
            ..Lab::new(Duration::ZERO, Shapes::OnceAskedAgain)
        };
        let serve = Serve::new(Fault::None, Mode::HighPerformance(display).into());
        let script = Script {
            lab: Some(Arc::new(lab)),
            ..Script::default()
        };
        let (session, events, mac) = Serve { script, ..serve }.start();
        watch(&session, 5);
        // To two of the places that have a shape of their own.
        for across in [0.41, 0.59] {
            let part = |of: u16, part: f32| (f32::from(of) * part) as u16;
            session.input(Input::Move(part(MAIN.0, across), part(MAIN.1, 0.704)));
            let deadline = Instant::now() + PATIENCE;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                match events.recv_timeout(left) {
                    Ok(Event::Cursor(Some(_))) => break,
                    Ok(Event::Ended { why, .. }) => panic!("{display:?}: it ended: {why}"),
                    Ok(_) => {}
                    Err(_) => panic!("{display:?}: no shape came"),
                }
            }
        }
        close(&session, mac);
    });
}
