//! What a session says it has seen of its video and sound. Most need FFmpeg's
//! libraries:
//! `FARPANE_FFMPEG=<folder> cargo test -p farpane-session --test observed -- --include-ignored`

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use fake_mac::media::{Fault, Recording, Script as Media};
use fake_mac::{PASSWORD, Script, listen};
use farpane_protocol::media::Codec;
use farpane_session::{
    Event, Mode, Observed, Options, Session, SoundSeen, VideoSeen, VirtualDisplay,
};

mod common;

use common::{Connected, close, start_with};

const PATIENCE: Duration = Duration::from_secs(40);

fn connect(script: Script, password: &str, options: Options) -> Connected {
    let shown = script.media.as_ref().map(|media| Arc::clone(&media.shown));
    let (address, mac) = listen(script);
    let (session, events) = start_with(address, password, options, move |event, events| {
        if let (Event::Opened { .. }, Some(shown)) = (&event, &shown) {
            shown.store(true, Ordering::Release);
        }
        let _ = events.send(event);
    });
    (session, events, mac)
}

/// A Mac that sends these pictures and 200 units of sound that no decoder takes.
fn media(fault: Fault, recording: Option<Recording>, ports: Option<(u16, u16)>) -> Script {
    Script {
        media: Some(Media {
            shown: Arc::new(AtomicBool::new(false)),
            codec: Codec::Hevc,
            fault,
            recording,
            monitors: ((3840, 2160), None),
            host: 3,
            ports,
        }),
        ..Script::default()
    }
}

fn recorded() -> Option<Recording> {
    let sound = [0, 2, 0xff, 0xff].repeat(200);
    Some(Recording::new(include_bytes!("pictures.hevc"), &sound))
}

fn high_performance(script: Script, sound: bool) -> Connected {
    let options = Options {
        sound,
        ..Mode::HighPerformance(None).into()
    };
    connect(script, PASSWORD, options)
}

fn wait_for(events: &Receiver<Event>, wanted: impl Fn(&Event) -> bool) -> Event {
    loop {
        let event = events.recv_timeout(PATIENCE).expect("an event");
        if wanted(&event) {
            return event;
        }
        assert!(!matches!(event, Event::Ended { .. }), "{event:?}");
    }
}

fn opened(events: &Receiver<Event>) {
    wait_for(events, |event| matches!(event, Event::Opened { .. }));
}

fn ended(events: &Receiver<Event>) {
    wait_for(events, |event| matches!(event, Event::Ended { .. }));
}

fn wait_until(session: &Session, wanted: impl Fn(Observed) -> bool) -> Observed {
    let end = Instant::now() + PATIENCE;
    loop {
        let seen = session.observed();
        if wanted(seen) {
            return seen;
        }
        assert!(Instant::now() < end, "{seen:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

const NOTHING: Observed = Observed {
    video: VideoSeen::NotRequested,
    sound: SoundSeen::NotRequested,
};

fn finish((session, _, mac): Connected) -> Observed {
    close(&session, mac);
    session.observed()
}

#[test]
fn a_session_over_tcp_alone_asked_for_neither() {
    let connected = connect(Script::default(), PASSWORD, Mode::Standard.into());
    assert_eq!(connected.0.observed(), NOTHING);
    opened(&connected.1);
    assert_eq!(connected.0.observed(), NOTHING);
    assert_eq!(finish(connected), NOTHING);
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_sign_in_that_fails_leaves_both_untested() {
    let script = media(Fault::None, recorded(), None);
    let connected = connect(script, "wrong", Mode::HighPerformance(None).into());
    ended(&connected.1);
    let expected = Observed {
        video: VideoSeen::NotTested,
        sound: SoundSeen::NotTested,
    };
    assert_eq!(finish(connected), expected);
}

#[test]
#[ignore = "needs FFmpeg"]
fn video_that_shows_works_and_stays_so_after_the_session() {
    let connected = high_performance(media(Fault::None, recorded(), None), false);
    opened(&connected.1);
    let expected = Observed {
        video: VideoSeen::Working,
        sound: SoundSeen::Muted,
    };
    assert_eq!(connected.0.observed(), expected);
    assert_eq!(finish(connected), expected);
}

/// The video's success says nothing about the sound.
#[test]
#[ignore = "needs FFmpeg"]
fn sound_that_cannot_be_decoded_is_told_apart_from_the_video() {
    let connected = high_performance(media(Fault::None, recorded(), None), true);
    opened(&connected.1);
    let (session, events, _) = &connected;
    wait_for(events, |event| matches!(event, Event::Silent(_)));
    let seen = session.observed();
    assert_eq!(seen.video, VideoSeen::Working);
    // A PC without a sound device, as a server, never gets as far as decoding.
    assert!(
        matches!(seen.sound, SoundSeen::NotDecoded | SoundSeen::NoDevice),
        "{seen:?}"
    );
    session.set_sound(false);
    assert_eq!(session.observed().sound, SoundSeen::Muted);
    session.set_sound(true);
    assert_ne!(session.observed().sound, SoundSeen::Muted);
    finish(connected);
}

#[test]
#[ignore = "needs FFmpeg"]
fn sound_of_another_kind_is_not_decoded() {
    let connected = high_performance(media(Fault::OtherSound, recorded(), None), true);
    opened(&connected.1);
    wait_until(&connected.0, |seen| {
        matches!(seen.sound, SoundSeen::NotDecoded | SoundSeen::NoDevice)
    });
    finish(connected);
}

#[test]
#[ignore = "needs FFmpeg"]
fn sound_that_never_comes_is_waited_for_and_then_missed() {
    // A slow PC cannot lower this limit, which would ask for the video again.
    let options = Options {
        most_bits: 3_000_000,
        ..Mode::HighPerformance(None).into()
    };
    let script = media(Fault::NoSound, recorded(), None);
    let connected = connect(script, PASSWORD, options);
    opened(&connected.1);
    assert_eq!(connected.0.observed().sound, SoundSeen::Waiting);
    wait_for(&connected.1, |event| matches!(event, Event::Silent(_)));
    let expected = Observed {
        video: VideoSeen::Working,
        sound: SoundSeen::NothingArrived,
    };
    assert_eq!(connected.0.observed(), expected);
    finish(connected);
}

/// As where a firewall drops the video, although the connection works.
#[test]
#[ignore = "needs FFmpeg"]
fn video_of_which_nothing_comes_says_so_also_after_the_fault() {
    let connected = high_performance(media(Fault::NoVideo, recorded(), None), false);
    // While the session still waits, nothing is claimed about the network.
    thread::sleep(Duration::from_secs(5));
    assert_eq!(connected.0.observed().video, VideoSeen::Negotiating);
    ended(&connected.1);
    assert_eq!(finish(connected).video, VideoSeen::NothingArrived);
}

/// A new limit brings new streams, which are not missing anything yet.
#[test]
#[ignore = "needs FFmpeg"]
fn a_healthy_video_is_never_said_to_be_missing() {
    let connected = high_performance(media(Fault::None, recorded(), None), false);
    let mut seen = Vec::new();
    let mut watch = |time: Duration| {
        let end = Instant::now() + time;
        while Instant::now() < end {
            seen.push(connected.0.observed().video);
            thread::sleep(Duration::from_millis(1));
        }
    };
    watch(Duration::from_secs(2));
    opened(&connected.1);
    connected.0.set_limit(10_000_000);
    watch(Duration::from_secs(3));
    assert!(!seen.contains(&VideoSeen::NothingArrived), "{seen:?}");
    assert_eq!(seen.last(), Some(&VideoSeen::Working));
    let mac = close(&connected.0, connected.2);
    assert!(mac.offers >= 2, "only {} offers", mac.offers);
}

/// Only the first of the four strips of a large screen comes.
#[test]
#[ignore = "needs FFmpeg"]
fn a_picture_that_never_gets_whole_is_incomplete() {
    let mut strips = Recording::new(include_bytes!("strips.hevc"), &[]);
    strips.strips = 4;
    let recording = recorded().map(|mut recording| {
        recording.large = Some(strips.into());
        recording
    });
    let display = VirtualDisplay {
        pixels: (5120, 2880),
        points: (2560, 1440),
    };
    let options = Options {
        sound: false,
        ..Mode::HighPerformance(Some(display)).into()
    };
    let script = media(Fault::NeverWhole, recording, None);
    let connected = connect(script, PASSWORD, options);
    wait_until(&connected.0, |seen| seen.video == VideoSeen::Incomplete);
    ended(&connected.1);
    assert_eq!(finish(connected).video, VideoSeen::Incomplete);
}

/// The Mac sends a picture without its settings, and then a whole one if asked.
#[test]
#[ignore = "needs FFmpeg"]
fn a_picture_the_decoder_fails_at_is_said_until_one_works() {
    let connected = high_performance(media(Fault::Undecodable, recorded(), None), false);
    let mut seen = vec![connected.0.observed().video];
    let end = Instant::now() + PATIENCE;
    while seen.last() != Some(&VideoSeen::Working) {
        assert!(Instant::now() < end, "{seen:?}");
        let now = connected.0.observed().video;
        if seen.last() != Some(&now) {
            seen.push(now);
        }
    }
    assert!(seen.contains(&VideoSeen::NotDecoded), "{seen:?}");
    finish(connected);
}

/// The Mac sends made-up data, which no decoder takes.
#[test]
#[ignore = "needs FFmpeg"]
fn packets_that_no_decoder_takes_are_not_working_video() {
    let connected = high_performance(media(Fault::None, None, None), false);
    wait_until(&connected.0, |seen| seen.video == VideoSeen::NotDecoded);
    ended(&connected.1);
    assert_eq!(finish(connected).video, VideoSeen::NotDecoded);
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_refusal_and_another_viewer_are_told_apart() {
    for (fault, expected) in [
        (Fault::Busy, VideoSeen::Held),
        (Fault::Refused, VideoSeen::Refused),
    ] {
        let connected = high_performance(media(fault, recorded(), None), false);
        ended(&connected.1);
        assert_eq!(finish(connected).video, expected);
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_port_of_this_pc_that_is_taken_is_told() {
    // Where the session would listen for the video.
    let taken = UdpSocket::bind("127.0.0.1:0").unwrap();
    let free = UdpSocket::bind("127.0.0.1:0").unwrap();
    let video = taken.local_addr().unwrap().port();
    let sound = free.local_addr().unwrap().port();
    drop(free);
    let script = media(Fault::None, recorded(), Some((sound, video)));
    let connected = high_performance(script, false);
    ended(&connected.1);
    assert_eq!(finish(connected).video, VideoSeen::LocalPortFailed);
}

/// The sound comes from a second session, which answers for itself.
#[test]
#[ignore = "needs FFmpeg"]
fn standard_with_sound_keeps_each_session_to_itself() {
    let main = connect(Script::default(), PASSWORD, Mode::Standard.into());
    let options = Options {
        control: false,
        ask: false,
        most_bits: 1_000_000,
        ..Mode::HighPerformance(None).into()
    };
    let hidden = connect(media(Fault::NoSound, recorded(), None), PASSWORD, options);
    opened(&main.1);
    opened(&hidden.1);
    assert_eq!(main.0.observed(), NOTHING);
    assert_eq!(hidden.0.observed().video, VideoSeen::Working);
    assert_eq!(hidden.0.observed().sound, SoundSeen::Waiting);
    finish(hidden);
    assert_eq!(finish(main), NOTHING);
}
