//! Gate G against a scripted Mac that shows its page. The runs with Smooth need
//! FFmpeg: `FARPANE_FFMPEG=<folder> cargo test -p farpane-probe --test gate_g -- --ignored`
//!
//! The scripted Mac's video is a recording, which does not show the page. So for
//! Smooth the test looks at the scripted Mac's screen instead.

use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

use fake_mac::lab::Shapes;
use fake_mac::{Lab, PASSWORD, Script, USER, media, serve_one};
use farpane_probe::gate_g::{self, Mac, Page, Picture, Plan, Report};
use farpane_protocol::media::Codec;
use farpane_session::{Event, Login, Mode, Options, Session, VirtualDisplay};
use zeroize::Zeroizing;

/// The scripted Mac's monitor in Smooth, as large as its recording.
const MONITOR: (u16, u16) = (3840, 2160);
/// Longer than the fake Mac ignores input, where it does.
const IGNORES: Duration = Duration::from_millis(520);

fn plan(smooth: bool) -> Plan {
    Plan {
        inputs: 20,
        every: Duration::from_millis(50),
        arrive: Duration::from_millis(400),
        empties: Duration::from_millis(1800),
        settle: Duration::from_millis(300),
        hold: Duration::from_millis(250),
        rounds: 1,
        open: Duration::from_secs(30),
        page: Duration::from_secs(3),
        put: Duration::from_secs(1),
        smooth,
        input_after: Duration::ZERO,
        again: Duration::from_millis(100),
    }
}

/// Run the gate against a Mac that shows this, for as many connections as it makes.
fn gate(lab: Lab, smooth: bool) -> (Report, Arc<Lab>) {
    gate_that_says(lab, smooth, |_, _| {})
}

fn gate_that_says(lab: Lab, smooth: bool, hears: fn(&str, &Lab)) -> (Report, Arc<Lab>) {
    gate_beside(0, lab, plan(smooth), hears)
}

/// The first few connections find that another viewer has Smooth.
fn gate_beside(held: usize, lab: Lab, plan: Plan, hears: fn(&str, &Lab)) -> (Report, Arc<Lab>) {
    let smooth = plan.smooth;
    let lab = Arc::new(Lab {
        empties: Duration::from_millis(1500),
        ..lab
    });
    let listener = TcpListener::bind("127.0.0.2:0").unwrap();
    let address = listener.local_addr().unwrap();
    let shown = Arc::clone(&lab);
    thread::spawn(move || {
        for connection in 0.. {
            let script = Script {
                lab: Some(Arc::clone(&shown)),
                ..Script::default()
            };
            // The gate connects for Smooth, Standard and Exact, and then only for Smooth.
            let script = match (smooth, connection) {
                (true, connection) if connection < held => with_video(script, media::Fault::Busy),
                (true, connection)
                    if connection == held || connection >= held.saturating_add(3) =>
                {
                    with_video(script, media::Fault::None)
                }
                _ => script,
            };
            if serve_one(&listener, &script).is_err() {
                return;
            }
        }
    });
    let mac = Mac {
        address: &address.to_string().parse().unwrap(),
        username: USER,
        password: &Zeroizing::new(PASSWORD.to_owned()),
    };
    let screen = Arc::clone(&lab);
    let look = move |session: &Session| match session.mode {
        Mode::HighPerformance(_) => {
            // The scripted Mac ignores input from the first picture that is shown.
            screen.showing();
            Some(Picture {
                size: (960, 540),
                bgra: screen.picture((960, 540)),
            })
        }
        _ => gate_g::decoded(session),
    };
    let report = gate_g::run(&mac, plan, &look, &mut |line| {
        println!("{line}");
        hears(line, &lab);
    });
    (report, lab)
}

fn with_video(script: Script, fault: media::Fault) -> Script {
    let sound = [0, 2, 0xff, 0xff].repeat(200);
    let video = include_bytes!("../../farpane-session/tests/pictures.hevc");
    Script {
        media: Some(media::Script {
            codec: Codec::Hevc,
            fault,
            recording: Some(media::Recording::new(video, &sound)),
            monitors: (MONITOR, None),
            shown: Arc::new(AtomicBool::new(true)),
            host: 2,
            ports: None,
        }),
        ..script
    }
}

fn typed(lab: &Lab) -> (usize, usize, usize) {
    let state = lab.state.lock().unwrap();
    (state.typed, state.clicked, state.moved)
}

fn without_secrets(report: &Report) -> String {
    let text = report.to_string();
    println!("{text}");
    for secret in [PASSWORD, USER, "127.0.0", "Fake Mac"] {
        assert!(!text.contains(secret), "{text}");
    }
    text
}

#[test]
fn input_that_the_mac_ignores_at_first_is_counted_as_lost() {
    let (report, lab) = gate(Lab::new(IGNORES, Shapes::Always), false);
    let text = without_secrets(&report);
    assert!(report.complete(), "{text}");
    for series in &report.series {
        for arrived in [&series.keys, &series.clicks] {
            let lost = arrived.iter().take_while(|arrived| !**arrived).count();
            // Sent every 50 ms, and ignored for about half a second.
            assert!((5..=15).contains(&lost), "{text}");
            assert!(arrived[lost..].iter().all(|&arrived| arrived), "{text}");
        }
    }
    assert!(
        text.contains("ignored input at the start in Standard, Exact"),
        "{text}"
    );
    assert!(lab.let_go());
    assert_eq!((typed(&lab).0, typed(&lab).1), (40, 40));
}

#[test]
fn input_that_is_kept_back_until_the_mac_listens_all_arrives() {
    let waits = Plan {
        input_after: IGNORES + Duration::from_millis(300),
        ..plan(false)
    };
    let (report, _) = gate_beside(0, Lab::new(IGNORES, Shapes::Always), waits, |_, _| {});
    let text = without_secrets(&report);
    assert!(report.complete(), "{text}");
    assert!(text.contains("no key or click was lost"), "{text}");
}

#[test]
fn a_mac_that_magnifies_its_screen_in_every_second_connection_is_measured() {
    let magnifies = Lab {
        magnifies: true,
        ..Lab::new(Duration::ZERO, Shapes::Always)
    };
    let (report, lab) = gate(magnifies, false);
    let text = without_secrets(&report);
    assert!(report.complete() && report.unread.is_empty(), "{text}");
    assert_eq!((typed(&lab).0, typed(&lab).1), (40, 40));
}

#[test]
fn a_mac_that_takes_input_at_once_loses_nothing() {
    // The fake counts from when it sends its picture, so none may be ignored.
    let (report, lab) = gate(Lab::new(Duration::ZERO, Shapes::Always), false);
    let text = without_secrets(&report);
    assert!(report.complete(), "{text}");
    assert!(text.contains("no key or click was lost"), "{text}");
    assert!(lab.let_go());
}

/// The Mac's screen as a browser shows the page on it: in a part of the screen, with
/// other things around it, and in the colors of the Mac's monitor.
fn in_a_browser(page: (f32, f32, f32, f32), monitor: Colors, around: bool) -> Picture {
    let size = (800, 450);
    let (width, height) = (usize::from(size.0), usize::from(size.1));
    let mut bgra = [230, 230, 230, 255].repeat(width * height);
    let mut paint = |left: usize, top: usize, wide: usize, pixels: &[u8]| {
        for (row, pixels) in pixels.chunks(wide * 4).enumerate() {
            let at = ((top + row) * width + left) * 4;
            bgra[at..at + pixels.len()].copy_from_slice(pixels);
        }
    };
    if around {
        // Icons of every kind in a toolbar, and something large below.
        for (i, color) in monitor.iter().chain(&SRGB).enumerate() {
            let icon = [color[2], color[1], color[0], 255];
            paint(20 + i * 40, 3, 5, &icon.repeat(25));
            paint(20 + i * 60, 443, 60, &icon.repeat(60 * 6));
        }
    }
    let part = |part: f32, all: usize| (part * all as f32) as usize;
    let (left, top) = (part(page.0, width), part(page.1, height));
    let (wide, high) = (part(page.2, width), part(page.3, height));
    let lab = Lab::new(Duration::ZERO, Shapes::Always);
    let mut shown = lab.picture((wide as u16, high as u16));
    for pixel in shown.as_chunks_mut::<4>().0 {
        let rgb = [pixel[2], pixel[1], pixel[0]];
        if let Some(at) = SRGB.iter().position(|&color| color == rgb) {
            let [r, g, b] = monitor[at];
            *pixel = [b, g, r, 255];
        }
    }
    paint(left, top, wide, &shown);
    Picture { size, bgra }
}

type Colors = [[u8; 3]; 5];
/// Magenta, cyan, yellow, green and red, as the page names them.
const SRGB: Colors = [
    [255, 0, 255],
    [0, 255, 255],
    [255, 255, 0],
    [0, 255, 0],
    [255, 0, 0],
];
/// The same on monitors that show more colors, which is how such a Mac sends them.
const DISPLAY_P3: Colors = [
    [234, 51, 247],
    [117, 251, 253],
    [255, 255, 84],
    [117, 251, 76],
    [234, 51, 35],
];
const ADOBE_RGB: Colors = [
    [220, 0, 250],
    [145, 255, 255],
    [255, 255, 57],
    [145, 255, 57],
    [220, 0, 0],
];
const REC_2020: Colors = [
    [214, 80, 245],
    [164, 247, 253],
    [250, 254, 91],
    [155, 246, 84],
    [208, 74, 34],
];

#[test]
fn the_page_is_found_under_a_toolbar_in_a_window_and_in_any_monitors_colors() {
    let full = (0.0, 0.0, 1.0, 1.0);
    let under_a_toolbar = (0.0, 0.05, 1.0, 0.93);
    let window = (0.3, 0.25, 0.4, 0.5);
    for (what, place, monitor, around) in [
        ("alone", full, SRGB, false),
        ("P3", full, DISPLAY_P3, false),
        ("Adobe RGB", full, ADOBE_RGB, false),
        ("Rec. 2020", full, REC_2020, false),
        ("under a toolbar", under_a_toolbar, SRGB, true),
        ("under a toolbar, P3", under_a_toolbar, DISPLAY_P3, true),
        ("in a window", window, SRGB, true),
        ("in a window, Rec. 2020", window, REC_2020, true),
    ] {
        let page = Page::find(&in_a_browser(place, monitor, around));
        let page = page.unwrap_or_else(|unseen| panic!("{what}: {unseen}"));
        assert!(page.focused && page.is_empty(), "{what}");
        // The first box for a click, on a desktop of another size.
        let (x, y) = page.click(0, (3840, 2160));
        let at = |from: f32, part: f32, board: f32, all: f32| (from + part * board) * all;
        let expected = (
            at(place.0, place.2, 0.1 + 0.8 * 0.095, 3840.0),
            at(place.1, place.3, 0.2 + 0.6 * 0.38, 2160.0),
        );
        let near = (f32::from(x) - expected.0).abs() < 12.0;
        assert!(
            near && (f32::from(y) - expected.1).abs() < 12.0,
            "{what}: {x}, {y} rather than {expected:?}"
        );
    }
}

#[test]
fn nothing_is_typed_or_clicked_unless_the_page_is_there_and_has_the_keys() {
    let gone = Lab {
        there: false.into(),
        ..Lab::new(Duration::ZERO, Shapes::Always)
    };
    let unfocused = Lab {
        focused: false,
        ..Lab::new(Duration::ZERO, Shapes::Always)
    };
    for (lab, why) in [
        (gone, "not in the Mac's picture"),
        (unfocused, "click it once"),
    ] {
        let (report, lab) = gate(lab, false);
        let text = without_secrets(&report);
        assert!(!report.complete());
        assert!(text.contains(why), "{text}");
        assert_eq!(typed(&lab), (0, 0, 0), "{text}");
    }
}

#[test]
fn a_page_that_comes_to_the_front_late_is_waited_for() {
    let behind = Lab {
        there: false.into(),
        ..Lab::new(Duration::ZERO, Shapes::Always)
    };
    let (report, lab) = gate_that_says(behind, false, |line, lab| {
        if line.starts_with("Waiting") {
            assert_eq!(typed(lab), (0, 0, 0));
            lab.put();
        }
    });
    let text = without_secrets(&report);
    assert!(report.complete(), "{text}");
    assert!(text.contains("no key or click was lost"), "{text}");
    // The wait is not taken for the Mac's.
    assert!(!text.contains("ms late"), "{text}");
    assert_eq!((typed(&lab).0, typed(&lab).1), (40, 40));
}

#[test]
#[ignore = "needs FFmpeg"]
fn shapes_that_come_only_for_the_whole_screen_are_found_there() {
    let (report, lab) = gate(Lab::new(IGNORES, Shapes::WholeScreen), true);
    let text = without_secrets(&report);
    assert!(report.complete(), "{text}");
    for watch in &report.watches {
        let expected = if watch.whole { watch.moves } else { 0 };
        assert_eq!(watch.after.len(), expected, "{text}");
        assert!(
            watch.pictures_a_second > 1.0 && watch.bytes_a_second > 0.0,
            "{text}"
        );
    }
    assert!(
        text.contains("\"whole screen, once a second\" brings"),
        "{text}"
    );
    assert!(
        text.contains("ignored input at the start in Smooth, Standard, Exact"),
        "{text}"
    );
    // Each way went out as it is named, pushes off and all.
    let watched = lab.state.lock().unwrap().watched.clone();
    for way in [
        (false, gate_g::SHORT),
        (true, gate_g::TODAY),
        (true, gate_g::OFF),
    ] {
        assert!(watched.contains(&way), "{watched:?}");
    }
    assert!(lab.let_go());
}

#[test]
#[ignore = "needs FFmpeg"]
fn another_viewer_may_let_go_of_smooth_meanwhile() {
    let shows = || Lab::new(Duration::ZERO, Shapes::Always);
    let (report, _) = gate_beside(1, shows(), plan(true), |_, _| {});
    let text = without_secrets(&report);
    assert!(report.complete(), "{text}");
    // One that never does ends the gate before anything is measured beside it.
    let (report, lab) = gate_beside(usize::MAX, shows(), plan(true), |_, _| {});
    let text = without_secrets(&report);
    assert!(report.series.is_empty(), "{text}");
    assert!(text.contains("another viewer has Smooth"), "{text}");
    assert_eq!(typed(&lab), (0, 0, 0));
}

#[test]
#[ignore = "needs FFmpeg"]
fn shapes_that_come_for_one_pixel_too_blame_something_else() {
    let (report, _) = gate(Lab::new(Duration::ZERO, Shapes::OnceAskedAgain), true);
    let text = without_secrets(&report);
    assert!(report.complete(), "{text}");
    assert!(text.contains("another cause"), "{text}");
    assert!(text.contains("no key or click was lost"), "{text}");
}

/// A virtual display must have one pixel watched when it changes size, so a
/// session with one does not follow.
#[test]
#[ignore = "needs FFmpeg"]
fn a_virtual_display_is_never_watched_whole() {
    let lab = Arc::new(Lab::new(Duration::ZERO, Shapes::Always));
    let listener = TcpListener::bind("127.0.0.2:0").unwrap();
    let address = listener.local_addr().unwrap();
    let script = Script {
        lab: Some(Arc::clone(&lab)),
        ..Script::default()
    };
    let script = with_video(script, media::Fault::None);
    let mac = thread::spawn(move || serve_one(&listener, &script).unwrap());
    let login = Login {
        username: USER.into(),
        password: Zeroizing::new(PASSWORD.into()),
        viewer: "test".into(),
    };
    let options: Options = Mode::HighPerformance(Some(VirtualDisplay::OPENING)).into();
    let (opened, events) = std::sync::mpsc::channel();
    let session = Session::start(address.to_string().parse().unwrap(), login, options, {
        move |event| {
            if matches!(event, Event::Opened { .. }) {
                let _ = opened.send(());
            }
        }
    });
    events
        .recv_timeout(Duration::from_secs(30))
        .expect("opened");
    session.watch_screen(true, gate_g::OFF);
    thread::sleep(Duration::from_millis(500));
    session.close();
    mac.join().unwrap();
    let watched = lab.state.lock().unwrap().watched.clone();
    // Only ever the one pixel once a second.
    let usual = |&watched: &(bool, u32)| watched == (false, gate_g::TODAY);
    assert!(watched.iter().all(usual), "{watched:?}");
}
