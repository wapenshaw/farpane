//! Whole sessions against the scripted Mac.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use fake_mac::page::Page;
use fake_mac::{
    Answer, Board, Desktop, Done, Fault, PASSWORD, SETTLED, SIZE, Script, expected_bgra,
    expected_cursor, listen,
};
use farpane_session::input::{Button, Input, Modifiers};
use farpane_session::screen::Picture;
use farpane_session::{Cause, Cursor, Event, Mode, Monitor, Options, Session, Stage, Text};

mod common;

use common::{Connected, close, start};

const PATIENCE: Duration = Duration::from_secs(10);

fn connect(port: u16, password: &str) -> (Session, Receiver<Event>) {
    connect_in(Mode::FullQuality, port, password)
}

fn connect_in(mode: Mode, port: u16, password: &str) -> (Session, Receiver<Event>) {
    connect_with(mode.into(), port, password)
}

fn connect_with(options: Options, port: u16, password: &str) -> (Session, Receiver<Event>) {
    start(([127, 0, 0, 1], port).into(), password, options)
}

/// The reason the session ended, and the events before it.
fn ending(events: &Receiver<Event>) -> (Vec<Event>, String) {
    let mut before = Vec::new();
    loop {
        match events.recv_timeout(PATIENCE).expect("an ending") {
            Event::Ended { why, .. } => return (before, why),
            event => before.push(event),
        }
    }
}

/// A session on a Mac with this clipboard, opened and ready.
fn with_board(board: Board) -> Connected {
    let script = Script {
        board,
        ..Script::default()
    };
    let (address, mac) = listen(script);
    let (session, events) = connect(address.port(), PASSWORD);
    opened(&events);
    (session, events, mac)
}

fn text(words: &str) -> Board {
    Board {
        text: Some(words.into()),
        changed: true,
        answer: Answer::Finished,
        picture: None,
    }
}

#[test]
fn the_clipboard_is_off_until_it_is_allowed_and_nothing_is_sent() {
    let (session, events, mac) = with_board(text("from the mac"));
    session.set_focused(true);
    session.send_clipboard("from windows".into());
    let seen = quiet(&events, Duration::from_millis(1500));
    assert!(seen.iter().all(|event| clipboard_text(event).is_none()));
    let seen = close(&session, mac);
    assert!(seen.asks.is_empty() && seen.texts.is_empty() && seen.auto_updates.is_empty());
}

#[test]
fn text_comes_from_the_mac_only_when_it_is_allowed_and_focused() {
    let (session, events, mac) = with_board(text("from the mac"));
    session.share_clipboard(false, true);
    session.set_focused(true);
    assert!(until(&events, |event| clipboard_text(event)
        == Some("from the mac")));
    let seen = close(&session, mac);
    assert_eq!(seen.asks.len(), 1, "one request for one change");
    assert_eq!(seen.auto_updates.first(), Some(&true));
    assert!(seen.texts.is_empty());
}

#[test]
fn an_unfocused_session_or_one_that_only_watches_asks_for_nothing() {
    let (session, events, mac) = with_board(text("from the mac"));
    session.share_clipboard(false, true);
    let unfocused = quiet(&events, Duration::from_millis(1500));
    assert!(
        unfocused
            .iter()
            .all(|event| clipboard_text(event).is_none())
    );
    session.set_focused(true);
    session.set_view_only(true);
    let watching = quiet(&events, Duration::from_millis(1500));
    assert!(watching.iter().all(|event| clipboard_text(event).is_none()));
    let seen = close(&session, mac);
    assert!(seen.asks.is_empty());
}

#[test]
fn text_goes_to_the_mac_once_and_never_comes_back_as_an_echo() {
    let (session, events, mac) = with_board(text("token"));
    session.share_clipboard(true, true);
    session.set_focused(true);
    session.send_clipboard("token\r\nof two lines".into());
    // The Mac's own copy of the token comes back, marked as an echo.
    let echoed = until(
        &events,
        |event| matches!(event, Event::Clipboard { text: Text(text), echo: true } if text == "token\nof two lines"),
    );
    assert!(echoed, "the Mac's answer, marked as an echo");
    let seen = quiet(&events, Duration::from_millis(500));
    assert!(
        seen.iter().all(|event| clipboard_text(event).is_none()),
        "no text is taken back"
    );
    let seen = close(&session, mac);
    assert_eq!(seen.texts, ["token\nof two lines"]);
}

/// The copy that came from the Mac is on this PC's clipboard now. Keeping
/// Windows from sending it back is the desktop's job, as the session cannot
/// tell a copy by the user from one that Farpane made. So a copy of the same
/// text by the user still goes out.
#[test]
fn a_copy_of_the_same_text_by_the_user_still_goes_to_the_mac() {
    let (session, events, mac) = with_board(text("one\ntwo"));
    session.share_clipboard(true, true);
    session.set_focused(true);
    assert!(until(&events, |event| clipboard_text(event) == Some("one\ntwo")));
    session.send_clipboard("one\r\ntwo".into());
    session.send_clipboard("other".into());
    session.send_clipboard("one\r\ntwo".into());
    let _ = quiet(&events, Duration::from_millis(500));
    let seen = close(&session, mac);
    assert_eq!(seen.texts, ["one\ntwo", "other", "one\ntwo"]);
}

#[test]
fn text_to_the_mac_is_not_sent_when_it_is_not_allowed() {
    let (session, events, mac) = with_board(text("from the mac"));
    session.share_clipboard(false, true);
    session.set_focused(true);
    session.send_clipboard("from windows".into());
    let _ = quiet(&events, Duration::from_millis(500));
    let seen = close(&session, mac);
    assert!(seen.texts.is_empty());
}

#[test]
fn an_image_beside_the_text_is_passed_over_and_the_text_kept() {
    let board = Board {
        answer: Answer::WithImage,
        ..text("kept")
    };
    let (session, events, mac) = with_board(board);
    session.share_clipboard(false, true);
    session.set_focused(true);
    assert!(until(&events, |event| clipboard_text(event) == Some("kept")));
    close(&session, mac);
}

#[test]
fn a_synced_stream_and_a_text_too_large_are_handled() {
    let board = Board {
        answer: Answer::Synced,
        ..text("synced")
    };
    let (session, events, mac) = with_board(board);
    session.share_clipboard(false, true);
    session.set_focused(true);
    assert!(until(&events, |event| clipboard_text(event) == Some("synced")));
    close(&session, mac);

    let big = "x".repeat(farpane_protocol::pasteboard::MOST_TEXT as usize + 1);
    let (session, events, mac) = with_board(text(&big));
    session.share_clipboard(false, true);
    session.set_focused(true);
    assert!(until(&events, |event| matches!(
        event,
        Event::ClipboardTooLarge
    )));
    close(&session, mac);
}

#[test]
fn a_copy_that_the_mac_marks_as_secret_is_told_and_not_given() {
    let board = Board {
        answer: Answer::Secret,
        ..text("a password")
    };
    let (session, events, mac) = with_board(board);
    session.share_clipboard(false, true);
    session.set_focused(true);
    let mut given = false;
    assert!(until(&events, |event| {
        given |= clipboard_text(event).is_some();
        matches!(event, Event::ClipboardSecret)
    }));
    let after = quiet(&events, Duration::from_millis(300));
    given |= after.iter().any(|event| clipboard_text(event).is_some());
    assert!(!given, "the secret text was given to the window");
    close(&session, mac);
}

#[test]
fn a_picture_comes_and_goes_only_where_pictures_are_allowed() {
    let board = Board {
        picture: Some(("public.png", b"from the Mac".to_vec())),
        changed: true,
        ..Board::default()
    };
    let (session, events, mac) = with_board(board);
    let came = |event: &Event| matches!(event, Event::ClipboardPicture(_));
    session.share_clipboard(true, true);
    session.set_focused(true);
    let before = quiet(&events, Duration::from_millis(1500));
    assert!(!before.iter().any(came), "pictures were not allowed");
    session.send_picture(b"not allowed".to_vec());

    session.share_pictures(true);
    session.ask_for_clipboard();
    assert!(until(&events, |event| matches!(
        event,
        Event::ClipboardPicture(picture) if picture.data == b"from the Mac"
    )));
    session.send_picture(b"from this PC".to_vec());
    // The Mac holds it from now on, and it needs no copying back.
    let after = quiet(&events, Duration::from_millis(1500));
    assert!(!after.iter().any(came), "its own picture came back");

    // View only is kept in the session.
    session.set_view_only(true);
    session.send_picture(b"in view only".to_vec());
    let seen = close(&session, mac);
    assert_eq!(seen.pictures, [b"from this PC".to_vec()]);
}

#[test]
fn archives_that_cannot_be_read_do_not_end_the_session() {
    for answer in [Answer::Bomb, Answer::LyingLength, Answer::Cut] {
        let board = Board {
            answer,
            ..text("never shown")
        };
        let (session, events, mac) = with_board(board);
        session.share_clipboard(false, true);
        session.set_focused(true);
        let seen = quiet(&events, Duration::from_millis(1500));
        assert!(
            seen.iter().all(|event| clipboard_text(event).is_none()),
            "{answer:?}"
        );
        close(&session, mac);
    }
}

#[test]
fn the_pointer_shape_comes_then_is_hidden_and_is_named_again() {
    let script = Script {
        desktop: Desktop::Shapes,
        ..Script::default()
    };
    let (address, mac) = listen(script);
    let (session, events) = connect(address.port(), PASSWORD);
    let before = opened(&events);
    let mut shapes: Vec<Option<Cursor>> = before
        .into_iter()
        .filter_map(|event| match event {
            Event::Cursor(shape) => Some(shape),
            _ => None,
        })
        .collect();
    while shapes.len() < 3 {
        match events.recv_timeout(PATIENCE).expect("the pointer shapes") {
            Event::Cursor(shape) => shapes.push(shape),
            Event::Ended { why, .. } => panic!("the session ended: {why}"),
            _ => {}
        }
    }
    close(&session, mac);
    let shape = Cursor {
        hotspot: (1, 1),
        size: (2, 2),
        bgra: expected_cursor(),
    };
    assert_eq!(shapes, [Some(shape.clone()), None, Some(shape)]);
}

/// Whether an event comes within the patience, and the events before it.
fn until(events: &Receiver<Event>, mut found: impl FnMut(&Event) -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(event) if found(&event) => return true,
            Ok(Event::Ended { why, .. }) => panic!("the session ended: {why}"),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    false
}

/// The events of a while, which must not end the session.
fn quiet(events: &Receiver<Event>, for_how_long: Duration) -> Vec<Event> {
    let mut seen = Vec::new();
    let deadline = Instant::now() + for_how_long;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(Event::Ended { why, .. }) => panic!("the session ended: {why}"),
            Ok(event) => seen.push(event),
            Err(_) => break,
        }
    }
    seen
}

fn clipboard_text(event: &Event) -> Option<&str> {
    match event {
        Event::Clipboard {
            text: Text(text),
            echo: false,
        } => Some(text),
        _ => None,
    }
}

fn opened(events: &Receiver<Event>) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        let event = events.recv_timeout(PATIENCE).expect("a session");
        assert!(!matches!(event, Event::Ended { .. }), "{event:?}");
        let done = matches!(event, Event::Opened { .. });
        seen.push(event);
        if done {
            return seen;
        }
    }
}

/// Draw as a window would, until the picture is `expected`. Pictures of another
/// size may come first.
fn wait_for_picture(session: &Session, size: (u16, u16), expected: &[u8]) {
    let row = usize::from(size.0) * 4;
    let mut drawn = vec![0; expected.len()];
    let deadline = Instant::now() + PATIENCE;
    while drawn != expected {
        assert!(Instant::now() < deadline, "the picture never matched");
        assert!(session.screen.wait());
        session.screen.take(false, |picture| {
            let Picture::Pixels(frame, rects) = picture else {
                panic!("video")
            };
            let rects = if frame.size() == size { rects } else { &[] };
            for rect in rects {
                for y in rect.y..rect.y + rect.height {
                    let start = usize::from(y) * row + usize::from(rect.x) * 4;
                    let span = start..start + usize::from(rect.width) * 4;
                    drawn[span.clone()].copy_from_slice(&frame.bgra()[span]);
                }
            }
        });
    }
}

#[test]
fn the_picture_arrives_and_closing_is_clean_and_silent() {
    let (address, mac) = listen(Script::default());
    let (session, events) = connect(address.port(), PASSWORD);
    let opening = [
        Event::Stage(Stage::Connecting),
        Event::Stage(Stage::SigningIn),
        Event::Stage(Stage::Securing),
        Event::Monitors(vec![Monitor {
            id: 0,
            main: true,
            origin: (0, 0),
            points: SIZE,
            pixels: SIZE,
        }]),
        Event::Opened {
            name: "Fake Mac".into(),
            size: SIZE,
            control: true,
        },
    ];
    assert_eq!(opened(&events), opening);
    wait_for_picture(&session, SIZE, &expected_bgra());

    session.close();
    assert!(!session.screen.wait(), "drawing stops");
    // The Mac sees it at once, and nobody is told about it.
    mac.join().expect("the fake Mac's own checks");
    assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
}

#[test]
fn a_large_moving_desktop_stays_correct() {
    let size = (1920, 1080);
    let (address, _mac) = listen(Script {
        desktop: Desktop::Page {
            size,
            rate: 30,
            last: 45,
        },
        ..Script::default()
    });
    let (session, events) = connect(address.port(), PASSWORD);
    opened(&events);
    let page = Page::new((1920, 1080));
    wait_for_picture(&session, size, page.frame(45));
}

/// The scripted Mac keeps two colours of each tile, which is nearly all there is
/// in text.
#[test]
fn standard_shows_the_macs_tiles() {
    // Neither side is a whole number of tiles.
    let size = (1003, 605);
    let (address, _mac) = listen(Script {
        desktop: Desktop::Page {
            size,
            rate: 30,
            last: 20,
        },
        ..Script::default()
    });
    let (session, events) = connect_in(Mode::Standard, address.port(), PASSWORD);
    opened(&events);
    let page = Page::new((1003, 605));
    let deadline = Instant::now() + PATIENCE;
    let mut apart = f64::MAX;
    while apart > 6.0 {
        assert!(Instant::now() < deadline, "still {apart:.1} apart");
        assert!(session.screen.wait());
        session.screen.take(true, |picture| {
            let Picture::Pixels(frame, _) = picture else {
                panic!("video")
            };
            let pairs = frame.bgra().iter().zip(page.frame(20));
            let total: u64 = pairs.map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
            apart = total as f64 / frame.bgra().len() as f64;
        });
    }
}

const MAIN: (u16, u16) = (800, 600);

fn two_displays(stubborn: bool) -> Script {
    Script {
        desktop: Desktop::TwoDisplays {
            size: MAIN,
            rate: 0,
            stubborn,
        },
        ..Script::default()
    }
}

fn opened_size(events: &Receiver<Event>) -> (u16, u16) {
    match opened(events).pop() {
        Some(Event::Opened { size, .. }) => size,
        _ => unreachable!("opened() ends with it"),
    }
}

fn page(size: (u16, u16)) -> Vec<u8> {
    let page = Page::new((size.0.into(), size.1.into()));
    page.frame(0).to_vec()
}

#[test]
fn only_the_main_display_is_shown() {
    let (address, mac) = listen(two_displays(false));
    let (session, events) = connect(address.port(), PASSWORD);
    assert_eq!(opened_size(&events), MAIN);
    wait_for_picture(&session, MAIN, &page(MAIN));
    assert_eq!(close(&session, mac).done, [Done::ShowDisplay(4)]);
}

#[test]
fn another_display_is_shown_if_the_user_chose_it() {
    let (address, mac) = listen(two_displays(false));
    let options = Options {
        monitor: Some(1),
        ..Mode::FullQuality.into()
    };
    let (session, events) = connect_with(options, address.port(), PASSWORD);
    assert_eq!(opened_size(&events), (640, 400));
    wait_for_picture(&session, (640, 400), &page((640, 400)));
    assert_eq!(close(&session, mac).done, [Done::ShowDisplay(1)]);
}

#[test]
fn a_mac_that_keeps_sending_every_display_is_still_shown() {
    let (address, mac) = listen(two_displays(true));
    let (session, events) = connect(address.port(), PASSWORD);
    let both = (MAIN.0 + 640, MAIN.1);
    assert_eq!(opened_size(&events), both);
    // Displays of different kinds side by side are not scaled.
    session.set_window((400, 300));
    wait_for_picture(&session, both, &page(both));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(close(&session, mac).done, [Done::ShowDisplay(4)]);
}

#[test]
fn the_mac_fits_its_picture_to_the_window_once_it_keeps_still() {
    let (address, mac) = listen(two_displays(false));
    let (session, events) = connect(address.port(), PASSWORD);
    assert_eq!(opened_size(&events), MAIN);
    for width in 300..=400 {
        session.set_window((width, 900));
        std::thread::sleep(Duration::from_millis(2));
    }
    let small = (400, 300);
    wait_for_picture(&session, small, &page(small));
    // Input still refers to the full size.
    session.input(Input::Move(799, 599));
    session.set_window((2000, 1500));
    wait_for_picture(&session, MAIN, &page(MAIN));
    assert!(events.try_recv().is_err(), "the desktop kept its size");
    let seen = close(&session, mac);
    let scaled = [Done::Scale(small), Done::Scale(MAIN)];
    assert_eq!(seen.done, [&[Done::ShowDisplay(4)][..], &scaled].concat());
    assert_eq!(seen.moves.last(), Some(&(799, 599)));
}

/// The lower half changes only while the pushes are off, so it shows up only if
/// the session asks for everything afterwards.
fn settles(session: &Session) {
    let deadline = Instant::now() + PATIENCE;
    let (half, mut shown) = (usize::from(SIZE.0) * usize::from(SIZE.1) * 2, [0, 0]);
    while shown != SETTLED {
        assert!(Instant::now() < deadline, "stale after a pause: {shown:x?}");
        std::thread::sleep(Duration::from_millis(5));
        // As the window draws: waiting is what notices that a frame has ended.
        session.screen.nudge();
        assert!(session.screen.wait());
        session.screen.take(true, |picture| {
            let Picture::Pixels(frame, _) = picture else {
                panic!("video")
            };
            shown = [0, half].map(|at| frame.bgra()[at])
        });
    }
}

#[test]
fn nothing_stays_stale_after_the_window_was_hidden() {
    let (address, mac) = listen(Script {
        desktop: Desktop::Pausing,
        ..Script::default()
    });
    let (session, events) = connect(address.port(), PASSWORD);
    opened(&events);
    session.set_visible(false);
    std::thread::sleep(Duration::from_millis(100));
    session.set_visible(true);
    settles(&session);
    assert_eq!(close(&session, mac).intervals, [0, u32::MAX, 0]);
}

#[test]
fn a_moment_of_slow_drawing_does_not_pause_the_mac() {
    let (address, mac) = listen(Script {
        desktop: Desktop::Pausing,
        ..Script::default()
    });
    let (session, events) = connect(address.port(), PASSWORD);
    opened(&events);
    // The decoder cannot paint while the picture is being drawn.
    let deadline = Instant::now() + PATIENCE;
    let mut drawn = false;
    while !drawn {
        assert!(Instant::now() < deadline);
        session.screen.take(true, |_| {
            drawn = true;
            std::thread::sleep(Duration::from_millis(400));
        });
    }
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(close(&session, mac).intervals, [0]);
}

/// What the Mac receives for `inputs`, apart from pointer moves.
fn done(inputs: Vec<Input>) -> Vec<Done> {
    done_with(Mode::FullQuality.into(), inputs)
}

fn done_with(options: Options, inputs: Vec<Input>) -> Vec<Done> {
    let (address, mac) = listen(Script::default());
    let (session, events) = connect_with(options, address.port(), PASSWORD);
    opened(&events);
    for input in inputs {
        session.input(input);
    }
    close(&session, mac).done
}

fn key(name: &str, modifiers: Modifiers) -> [Input; 2] {
    [
        Input::KeyDown(name.into(), modifiers),
        Input::KeyUp(name.into()),
    ]
}

const NONE: Modifiers = Modifiers {
    shift: false,
    control: false,
    alt: false,
    windows: false,
};
const CTRL: Modifiers = Modifiers {
    control: true,
    ..NONE
};

fn tap(keysym: u32) -> [Done; 2] {
    [Done::Key(keysym, true), Done::Key(keysym, false)]
}

#[test]
fn clicks_use_apples_button_order_and_carry_their_count() {
    let at = (63, 47);
    let press = |button, click| Input::Press { button, click, at };
    let release = |button| Input::Release { button, at };
    let seen = done(vec![
        press(Button::Left, 1),
        release(Button::Left),
        press(Button::Left, 2),
        Input::Move(0, 0),
        release(Button::Left),
        press(Button::Right, 1),
        release(Button::Right),
        press(Button::Middle, 1),
        release(Button::Middle),
        // Pressed somewhere else.
        release(Button::Left),
    ]);
    let expected = [
        Done::Buttons(1, 1, at),
        Done::Buttons(0, 1, at),
        Done::Buttons(1, 2, at),
        Done::Drag(1, (0, 0)),
        Done::Buttons(0, 2, at),
        Done::Buttons(2, 1, at),
        Done::Buttons(0, 1, at),
        Done::Buttons(4, 1, at),
        Done::Buttons(0, 1, at),
    ];
    assert_eq!(seen, expected);
}

#[test]
fn ctrl_c_is_command_c_and_never_control() {
    let copy = [Input::Modifiers(CTRL)].into_iter().chain(key("c", CTRL));
    let seen = done(copy.chain([Input::Modifiers(NONE)]).collect());
    let expected = [
        Done::Key(0xffeb, true),
        Done::Key(0x63, true),
        Done::Key(0x63, false),
        Done::Key(0xffeb, false),
    ];
    assert_eq!(seen, expected);
}

#[test]
fn other_shortcuts_keep_their_modifiers() {
    let alt = Modifiers { alt: true, ..NONE };
    let option_left = [Input::Modifiers(alt)].into_iter().chain(key("left", alt));
    let seen = done(option_left.chain([Input::Modifiers(NONE)]).collect());
    // Alt is Option, which is Meta to the Mac.
    let expected = [&[Done::Key(0xffe7, true)][..], &tap(0xff51)];
    assert_eq!(
        seen,
        [&expected.concat()[..], &[Done::Key(0xffe7, false)]].concat()
    );

    // Ctrl+Y is Command+Shift+Z.
    let seen = done(key("y", CTRL).into());
    assert!(seen.contains(&Done::Key(0xffe1, true)) && seen.contains(&Done::Key(0x5a, true)));
    // Ctrl+R stays Control+R.
    let seen = done(key("r", CTRL).into());
    assert_eq!(seen[..2], [Done::Key(0xffe3, true), Done::Key(0x72, true)]);
}

#[test]
fn text_arrives_as_finished_characters() {
    let altgr = Modifiers {
        control: true,
        alt: true,
        ..NONE
    };
    let seen = done(vec![
        Input::Text("aé".into()),
        Input::Modifiers(altgr),
        Input::Text("€".into()),
        Input::Modifiers(NONE),
        Input::Text("😀\n".into()),
    ]);
    let expected = [tap(0x61), tap(0xe9), tap(0x0100_20ac), tap(0xff0d)];
    assert_eq!(seen, expected.concat());
}

#[test]
fn a_swipe_is_one_gesture_on_one_axis_and_a_wheel_is_none() {
    let at = (10, 20);
    let glide = |across, along, ended| Input::Glide {
        points: (across, along),
        ended,
        at,
    };
    let seen = done(vec![
        glide(0.5, 0.25, false),
        glide(8.0, 3.0, false),
        glide(2.5, 9.0, false),
        glide(0.0, 0.0, true),
        Input::Wheel {
            lines: (0.0, -3.0),
            at,
        },
    ]);
    let expected = [
        Done::Scroll((8, 0), 1, at),
        Done::Scroll((3, 0), 2, at),
        Done::Scroll((0, 0), 4, at),
        Done::Scroll((0, -48), 0, at),
    ];
    assert_eq!(seen, expected);
}

#[test]
fn everything_held_is_released_on_leaving() {
    let shift = Modifiers {
        shift: true,
        ..NONE
    };
    let at = (5, 6);
    // Closing is the only release here.
    let seen = done(vec![
        Input::KeyDown("left".into(), shift),
        Input::Press {
            button: Button::Left,
            click: 1,
            at,
        },
    ]);
    let expected = [
        Done::Key(0xffe1, true),
        Done::Key(0xff51, true),
        Done::Buttons(1, 1, at),
        Done::Key(0xff51, false),
        Done::Buttons(0, 1, at),
        Done::Key(0xffe1, false),
    ];
    assert_eq!(seen, expected);
}

#[test]
fn switching_to_view_only_releases_keys_and_suppresses_input_and_lock() {
    let (address, mac) = listen(Script::default());
    let options = Options {
        lock_after: true,
        ..Mode::FullQuality.into()
    };
    let (session, events) = connect_with(options, address.port(), PASSWORD);
    opened(&events);
    session.input(Input::KeyDown("a".into(), NONE));
    session.set_view_only(true);
    session.input(Input::KeyDown("b".into(), NONE));
    session.set_view_only(false);
    session.input(Input::KeyDown("c".into(), NONE));
    session.set_view_only(true);
    assert_eq!(close(&session, mac).done, [tap(0x61), tap(0x63)].concat());
}

#[test]
fn clicks_and_keys_keep_their_place_among_more_moves_than_can_be_sent() {
    const MOVES: u16 = 300;
    let (address, mac) = listen(Script::default());
    let (session, events) = connect_with(Mode::FullQuality.into(), address.port(), PASSWORD);
    opened(&events);
    let moves = |x| (1..=MOVES).for_each(|y| session.input(Input::Move(x, y)));
    let button = Button::Left;
    let mut expected = Vec::new();
    for x in (0..150).step_by(3) {
        let (from, to) = ((x, MOVES), (x + 1, MOVES));
        moves(x);
        session.input(Input::Press {
            button,
            click: 1,
            at: from,
        });
        moves(x + 1);
        session.input(Input::Release { button, at: to });
        session.input(Input::KeyDown("a".into(), NONE));
        moves(x + 2);
        session.input(Input::KeyUp("a".into()));
        // The last move before each of them is never skipped.
        expected.extend([
            Done::Buttons(1, 1, from),
            Done::Drag(1, to),
            Done::Buttons(0, 1, to),
        ]);
        expected.extend(tap(0x61));
    }
    let seen = close(&session, mac);
    let last = |done: &Done| !matches!(done, Done::Drag(_, (_, y)) if *y < MOVES);
    let (done, skippable): (Vec<_>, Vec<_>) = seen.done.into_iter().partition(last);
    assert_eq!(done, expected);
    assert!(seen.moves.is_sorted(), "moves went back");
    let sent = seen.moves.len() + skippable.len();
    assert!(sent < 150 * usize::from(MOVES), "nothing had to wait");
}

/// A Mac that reads nothing while `deaf` is set, and its session.
fn deaf_mac(deaf: &Arc<AtomicBool>) -> Connected {
    let (address, mac) = listen(Script {
        desktop: Desktop::Page {
            size: (640, 400),
            rate: 1,
            last: 0,
        },
        deaf: Arc::clone(deaf),
        ..Script::default()
    });
    let (session, events) = connect_with(Mode::FullQuality.into(), address.port(), PASSWORD);
    opened(&events);
    (session, events, mac)
}

fn type_some(session: &Session) -> usize {
    const KEYS: usize = 500;
    let keys = (0..KEYS).flat_map(|_| key("a", NONE));
    keys.for_each(|input| session.input(input));
    KEYS
}

/// Type until neither the network nor the Mac takes more, and what is typed waits in the
/// session. Returns how many keys that took.
fn fill(session: &Session) -> usize {
    let deadline = Instant::now() + PATIENCE;
    let mut keys = 0;
    loop {
        assert!(Instant::now() < deadline, "the network took {keys} keys");
        keys += type_some(session);
        let waiting = session.queued_inputs();
        std::thread::sleep(Duration::from_millis(50));
        if waiting > 0 && session.queued_inputs() == waiting {
            return keys;
        }
    }
}

#[test]
fn keys_and_clicks_are_kept_for_a_mac_that_reads_nothing_for_a_while() {
    let deaf = Arc::new(AtomicBool::new(true));
    let (session, _events, mac) = deaf_mac(&deaf);
    let keys = fill(&session);
    let (button, at) = (Button::Left, (9, 7));
    session.input(Input::KeyDown("b".into(), NONE));
    session.input(Input::Press {
        button,
        click: 1,
        at,
    });
    session.input(Input::Move(3, 4));
    session.input(Input::Move(5, 6));
    session.input(Input::Release { button, at });
    session.input(Input::KeyUp("b".into()));
    deaf.store(false, Ordering::Relaxed);
    let deadline = Instant::now() + PATIENCE;
    while session.queued_inputs() > 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let done = close(&session, mac).done;
    let (before, after) = done.split_at(2 * keys);
    assert_eq!(before, tap(0x61).repeat(keys));
    let expected = [
        Done::Key(0x62, true),
        Done::Buttons(1, 1, at),
        Done::Drag(1, (5, 6)),
        Done::Buttons(0, 1, at),
        Done::Key(0x62, false),
    ];
    assert_eq!(after, expected);
}

/// So what waits for it cannot grow for ever.
#[test]
fn a_mac_that_never_reads_again_ends_the_session() {
    let deaf = Arc::new(AtomicBool::new(true));
    let (session, events, mac) = deaf_mac(&deaf);
    let mut keys = fill(&session);
    let began = Instant::now();
    let ended = loop {
        match events.recv_timeout(Duration::from_secs(1)) {
            Ok(Event::Ended { again, .. }) => break again,
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => panic!("it ended without a word"),
        }
        let waiting = session.queued_inputs();
        assert!(
            began.elapsed() < 6 * PATIENCE,
            "{waiting} inputs wait, after {keys} keys"
        );
        // The network can still take more after a while. Then nothing is stuck, and the
        // session is right to go on.
        if waiting == 0 {
            keys += type_some(&session);
        }
    };
    assert!(ended, "it may be tried again");
    assert!(began.elapsed() > Duration::from_secs(10));
    deaf.store(false, Ordering::Relaxed);
    session.close();
    mac.join().unwrap();
}

#[test]
fn dropping_a_pending_replacement_never_locks_the_mac() {
    let (address, mac) = listen(Script::default());
    let options = Options {
        watching: true,
        lock_after: true,
        ..Mode::FullQuality.into()
    };
    let (session, events) = connect_with(options, address.port(), PASSWORD);
    opened(&events);
    // Cancellation after the owner is up, before the window takes the link.
    // In particular, don't call keep_unlocked() before dropping it.
    drop(session);
    assert!(mac.join().unwrap().done.is_empty());
}

#[test]
fn a_session_can_begin_by_only_watching_and_take_control_later() {
    for watching in [true, false] {
        let (address, mac) = listen(Script::default());
        let options = Options {
            watching: true,
            lock_after: true,
            ..Mode::FullQuality.into()
        };
        let (session, events) = connect_with(options, address.port(), PASSWORD);
        opened(&events);
        session.input(Input::KeyDown("a".into(), NONE));
        session.set_view_only(watching);
        session.input(Input::KeyDown("b".into(), NONE));
        session.keep_unlocked();
        session.close();
        let expected = if watching { vec![] } else { tap(0x62).to_vec() };
        assert_eq!(mac.join().unwrap().done, expected);
    }
}

#[test]
fn the_mac_is_locked_on_leaving_unless_the_user_only_watches() {
    for control in [true, false] {
        let options = Options {
            control,
            lock_after: true,
            ..Mode::FullQuality.into()
        };
        let mut expected = Vec::new();
        if control {
            expected.extend(tap(0x61));
            let (control, command, q) = (0xffe3, 0xffeb, 0x71);
            expected.extend([control, command, q].map(|key| Done::Key(key, true)));
            expected.extend([q, control, command].map(|key| Done::Key(key, false)));
        }
        let seen = done_with(options, key("a", NONE).into());
        assert_eq!(seen, expected, "control: {control}");
    }
}

/// A session that takes this PC's copies, on a Mac that ignores input for `after`.
fn sending(after: Duration) -> Connected {
    let (address, mac) = listen(Script::default());
    let options = Options {
        input_after: after,
        ..Mode::FullQuality.into()
    };
    let (session, events) = connect_with(options, address.port(), PASSWORD);
    opened(&events);
    session.share_clipboard(true, false);
    session.share_pictures(true);
    session.set_focused(true);
    (session, events, mac)
}

fn press(session: &Session, name: &str) {
    for input in key(name, CTRL) {
        session.input(input);
    }
}

/// Where in `done` the key went down, each time.
fn downs(seen: &fake_mac::Seen, key: char) -> Vec<usize> {
    let down = Done::Key(u32::from(key), true);
    let all = seen.done.iter().enumerate();
    all.filter(|(_, done)| **done == down)
        .map(|(at, _)| at)
        .collect()
}

/// Right after signing in the Mac ignores keys, but not copies. A paste must still get the
/// copy that was made before it, and no later one.
#[test]
fn early_copies_and_pastes_reach_the_mac_in_their_order() {
    let after = Duration::from_millis(800);
    let (session, events, mac) = sending(after);
    session.send_clipboard("first".into());
    press(&session, "v");
    session.send_picture(b"second".to_vec());
    press(&session, "v");
    session.input(Input::Text("x".into()));
    session.send_clipboard("overtaken".into());
    session.send_clipboard("third".into());
    // It was handed over with the focus.
    session.set_focused(false);
    let _ = quiet(&events, after);
    session.set_focused(true);
    press(&session, "v");
    let _ = quiet(&events, Duration::from_millis(300));
    let seen = close(&session, mac);
    assert_eq!(seen.texts, ["first", "third"]);
    assert_eq!(seen.pictures, [b"second".to_vec()]);
    let (v, x) = (downs(&seen, 'v'), downs(&seen, 'x'));
    let (texts, pictures) = (&seen.texts_after, &seen.pictures_after);
    assert_eq!((v.len(), x.len()), (3, 1), "{:?}", seen.done);
    let order = [texts[0], v[0], pictures[0], v[1], x[0], texts[1], v[2]];
    assert!(order.is_sorted(), "{order:?}");
    assert!(v[0] < pictures[0] && x[0] < texts[1], "{order:?}");
}

/// What the user no longer allows does not go later, and nor does the paste of it, which
/// would take what the Mac had before.
#[test]
fn an_early_copy_does_not_outlive_what_allowed_it() {
    type Change = fn(&Session);
    let changes: [(&str, Change); 5] = [
        ("nothing", |_| {}),
        ("not shared", |session| {
            session.share_clipboard(false, false);
            session.share_clipboard(true, false);
        }),
        ("no pictures", |session| {
            session.share_pictures(false);
            session.share_pictures(true);
        }),
        ("view only", |session| {
            session.set_view_only(true);
            session.set_view_only(false);
        }),
        ("closed", |session| {
            session.close();
        }),
    ];
    for (what, change) in changes {
        let after = Duration::from_millis(800);
        let (session, events, mac) = sending(after);
        session.input(Input::Text("a".into()));
        session.input(Input::KeyDown("b".into(), CTRL));
        session.send_picture(b"a picture".to_vec());
        press(&session, "v");
        session.input(Input::Text("\n".into()));
        change(&session);
        if what != "closed" {
            let _ = quiet(&events, after + Duration::from_millis(300));
        }
        let seen = close(&session, mac);
        let goes = what == "nothing";
        assert_eq!(seen.pictures.len(), usize::from(goes), "{what}");
        assert_eq!(downs(&seen, 'v').len(), usize::from(goes), "{what}");
        // What was typed before the copy has nothing to do with it.
        let typed = !matches!(what, "view only" | "closed");
        assert_eq!(downs(&seen, 'a').len(), usize::from(typed), "{what}");
        for key in [0x62, 0xffeb] {
            let last = seen.done.iter().rev().find_map(|done| match done {
                Done::Key(one, down) if *one == key => Some(*down),
                _ => None,
            });
            assert_ne!(last, Some(true), "{what}: {key:x} stays pressed");
        }
    }
}

/// A Mac ignores keys right after signing in, also those that lock it.
#[test]
fn the_keys_that_lock_the_mac_wait_until_it_no_longer_ignores_them() {
    let after = Duration::from_millis(1200);
    for lock_after in [true, false] {
        let options = Options {
            lock_after,
            input_after: after,
            ..Mode::FullQuality.into()
        };
        let began = Instant::now();
        let seen = done_with(options, key("a", NONE).into());
        let took = began.elapsed();
        // What was typed too early goes nowhere, and only the lock is waited for.
        assert!(!seen.contains(&Done::Key(0x61, true)), "{seen:?}");
        assert_eq!(seen.contains(&Done::Key(0x71, true)), lock_after);
        assert_eq!(took >= after, lock_after, "{took:?}");
    }
}

/// A Mac that reads nothing while it sends a whole picture was cut off before it
/// got the keys that lock it.
#[test]
fn a_busy_mac_gets_the_time_to_be_locked_and_the_user_hears_if_it_was_not() {
    // Six key messages lock it, so it needs 0.6 s or far more than it gets.
    for (slow_keys, in_time) in [(100, true), (1500, false)] {
        let (address, mac) = listen(Script {
            desktop: Desktop::Page {
                size: (320, 200),
                rate: 1,
                last: 0,
            },
            slow_keys: Duration::from_millis(slow_keys),
            ..Script::default()
        });
        let options = Options {
            lock_after: true,
            ..Mode::Standard.into()
        };
        let (session, events) = connect_with(options, address.port(), PASSWORD);
        opened(&events);
        assert_eq!(session.close(), in_time, "{slow_keys} ms for a key");
        assert_eq!(session.close(), in_time, "asked again");
        if in_time {
            let locked = Done::Key(0x71, true);
            assert!(mac.join().unwrap().done.contains(&locked));
        }
    }
}

/// A window that is still being fitted, when the session closes and the Mac is
/// slow to read the lock keys, must not keep the closing waiting on a deadline
/// that has passed. The lock is then in time.
#[test]
fn a_close_during_a_fit_still_locks_the_mac_in_time() {
    let (address, mac) = listen(Script {
        desktop: Desktop::Page {
            size: (320, 200),
            rate: 1,
            last: 0,
        },
        slow_keys: Duration::from_millis(100),
        ..Script::default()
    });
    let options = Options {
        lock_after: true,
        ..Mode::Standard.into()
    };
    let (session, events) = connect_with(options, address.port(), PASSWORD);
    opened(&events);
    session.set_window((640, 400));
    let began = Instant::now();
    assert!(session.close(), "the Mac was not locked");
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "{:?}",
        began.elapsed()
    );
    assert!(mac.join().unwrap().done.contains(&Done::Key(0x71, true)));
}

#[test]
fn a_mac_that_hung_up_may_not_be_locked() {
    for lock_after in [true, false] {
        let (address, _mac) = listen(Script {
            fault: Fault::EndedThere,
            ..Script::default()
        });
        let options = Options {
            lock_after,
            ..Mode::FullQuality.into()
        };
        let (session, events) = connect_with(options, address.port(), PASSWORD);
        ending(&events);
        assert_eq!(session.close(), !lock_after);
    }
}

#[test]
fn a_wrong_password_says_what_to_check_and_shows_nothing() {
    let (address, _mac) = listen(Script::default());
    let (session, events) = connect(address.port(), "wrong");
    let (before, why) = ending(&events);
    assert!(why.contains("Check the user name and password"), "{why}");
    assert_eq!(before.last(), Some(&Event::Stage(Stage::SigningIn)));
    session
        .screen
        .take(true, |_| panic!("no picture may be kept"));
}

#[test]
fn the_person_at_the_mac_decides() {
    for shares in [true, false] {
        let (address, mac) = listen(Script {
            in_use: Some(vec![shares]),
            ..Script::default()
        });
        let (session, events) = connect(address.port(), PASSWORD);
        if shares {
            let seen = opened(&events);
            assert!(seen.contains(&Event::Stage(Stage::WaitingForPerson)));
            drop(session);
        } else {
            let (_, why) = ending(&events);
            assert!(why.contains("Agent did not agree"), "{why}");
        }
        let seen = mac.join().expect("the fake Mac's own checks");
        assert_eq!(seen.requests, ["Farpane on TEST"]);
        assert_eq!((seen.started, seen.after_fault), (shares, 0));
    }
}

#[test]
fn a_look_never_asks_the_person_at_the_mac() {
    let (address, mac) = listen(Script {
        in_use: Some(vec![true]),
        ..Script::default()
    });
    let options = Options {
        ask: false,
        ..Mode::Standard.into()
    };
    let (_session, events) = connect_with(options, address.port(), PASSWORD);
    let (before, _) = ending(&events);
    assert!(before.contains(&Event::Stage(Stage::WaitingForPerson)));
    // It may not like that nobody asked, but it must not have been asked.
    if let Ok(seen) = mac.join() {
        assert!(seen.requests.is_empty());
    }
}

#[test]
fn the_macs_own_ending_is_reported() {
    let (address, _mac) = listen(Script {
        fault: Fault::EndedThere,
        ..Script::default()
    });
    let (_session, events) = connect(address.port(), PASSWORD);
    let end = loop {
        if let Event::Ended {
            why, again, by_mac, ..
        } = events.recv_timeout(PATIENCE).expect("an ending")
        {
            break (why, again, by_mac);
        }
    };
    let why = "Someone at the Mac ended the session.".to_owned();
    assert_eq!(end, (why, false, true));
}

#[test]
fn a_mac_without_the_protected_sign_in_is_explained() {
    // Weaker ones are on offer, and are not taken.
    let script = Script {
        offered: vec![30, 33, 31, 32, 2, 35],
        ..Script::default()
    };
    let (address, _mac) = listen(script);
    let options = Mode::Standard.into();
    let (_session, events) = connect_with(options, address.port(), PASSWORD);
    let (cause, why) = loop {
        if let Event::Ended { cause, why, .. } = events.recv_timeout(PATIENCE).expect("an ending") {
            break (cause, why);
        }
    };
    assert_eq!(cause, Cause::NoSrp);
    assert!(why.contains("protected sign-in"), "{why}");
    assert!(why.contains("password was not used"), "{why}");
}

#[test]
fn a_closed_port_is_explained() {
    use socket2::{Domain, Socket, Type};

    // Reserve the port without listening. Dropping a temporary listener lets
    // a parallel fake Mac claim this port and accept the wrong test client.
    let reserved = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
    let local = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
    reserved.bind(&local.into()).unwrap();
    let port = reserved.local_addr().unwrap().as_socket().unwrap().port();
    let (_session, events) = connect(port, PASSWORD);
    let (before, why) = ending(&events);
    assert_eq!(before, [Event::Stage(Stage::Connecting)]);
    assert!(why.contains("Screen Sharing is on"), "{why}");
}

/// The window goes at once. The Mac is still locked, or the verdict says not.
#[test]
fn closing_in_the_background_returns_at_once_and_reports_later() {
    let (address, mac) = listen(Script {
        desktop: Desktop::Page {
            size: (320, 200),
            rate: 1,
            last: 0,
        },
        slow_keys: Duration::from_millis(1500),
        ..Script::default()
    });
    let options = Options {
        lock_after: true,
        ..Mode::Standard.into()
    };
    let (session, events) = connect_with(options, address.port(), PASSWORD);
    opened(&events);
    let session = std::sync::Arc::new(session);
    let (sender, verdict) = mpsc::channel();
    let began = Instant::now();
    farpane_session::close_in_background(std::sync::Arc::clone(&session), move |locked| {
        let _ = sender.send(locked);
    });
    assert!(
        began.elapsed() < Duration::from_millis(200),
        "the window waits"
    );
    // Six key messages need 1.5 s each to be read, so the Mac is not locked in time.
    assert_eq!(verdict.recv_timeout(Duration::from_secs(10)), Ok(false));
    drop(session);
    mac.join().expect("the fake Mac's own checks");
}

/// A connection cut just as the lock keys go is not read as a locked Mac.
#[test]
fn a_connection_cut_as_the_lock_keys_go_is_not_read_as_locked() {
    let (address, mac) = listen(Script {
        fault: Fault::ResetOnLock,
        ..Script::default()
    });
    let options = Options {
        lock_after: true,
        ..Mode::FullQuality.into()
    };
    let (session, events) = connect_with(options, address.port(), PASSWORD);
    opened(&events);
    assert!(!session.close(), "a reset may have cut off the lock");
    mac.join().expect("the fake Mac's own checks");
}

/// The first event that matches, within the patience.
fn next_matching(events: &Receiver<Event>, matches: impl Fn(&Event) -> bool) -> Event {
    loop {
        let event = events.recv_timeout(PATIENCE).expect("an event");
        if matches(&event) {
            return event;
        }
    }
}

/// An idle Mac is never silent. A silent one holds input back, input typed
/// meanwhile is never sent later, and the session comes back by itself.
#[test]
fn a_silent_mac_holds_input_back_and_comes_back_by_itself() {
    let silence = Arc::new(AtomicBool::new(false));
    let (address, mac) = listen(Script {
        silence: Arc::clone(&silence),
        ..Script::default()
    });
    let (session, events) = connect(address.port(), PASSWORD);
    opened(&events);
    session.share_clipboard(true, false);
    session.set_focused(true);

    // Its heartbeat keeps coming, so no silence is reported.
    let idle_until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < idle_until {
        if let Ok(event) = events.recv_timeout(Duration::from_millis(100)) {
            panic!("an idle Mac was taken as silent: {event:?}");
        }
    }

    silence.store(true, Ordering::Relaxed);
    let began = Instant::now();
    let quiet = next_matching(&events, |event| matches!(event, Event::Quiet(_)));
    assert_eq!(quiet, Event::Quiet(true));
    let after = began.elapsed();
    assert!(
        after > Duration::from_secs(6),
        "reported too soon: {after:?}"
    );
    assert!(
        after < Duration::from_secs(10),
        "reported too late: {after:?}"
    );

    // Typed while the Mac is silent: never sent, not even later.
    session.input(Input::KeyDown("a".into(), NONE));
    session.input(Input::KeyUp("a".into()));
    session.send_clipboard("copied while the Mac is silent".into());

    silence.store(false, Ordering::Relaxed);
    let back = next_matching(&events, |event| matches!(event, Event::Quiet(_)));
    assert_eq!(back, Event::Quiet(false));

    session.input(Input::KeyDown("b".into(), NONE));
    session.input(Input::KeyUp("b".into()));
    session.send_clipboard("copied afterwards".into());
    let seen = close(&session, mac);
    assert_eq!(seen.done, tap(0x62));
    assert_eq!(seen.texts, ["copied afterwards"]);
}

/// Why the session ended, and whether a new connection may be tried.
fn ended_again(events: &Receiver<Event>) -> (String, bool) {
    loop {
        if let Event::Ended { why, again, .. } = events.recv_timeout(PATIENCE).expect("an ending") {
            return (why, again);
        }
    }
}

/// The kind of the video mode's failure that ended the session, if it was one.
fn ended_fault(events: &Receiver<Event>) -> Option<farpane_session::Fault> {
    loop {
        if let Event::Ended { fault, .. } = events.recv_timeout(PATIENCE).expect("an ending") {
            return fault;
        }
    }
}

/// Refused and ambiguous sign-ins, a person's refusal, a session ended at the
/// Mac and a lost connection are never a failure of a video mode: Auto must not
/// move on from them.
#[test]
fn only_the_video_mode_itself_gives_a_fault() {
    let (address, _mac) = listen(Script::default());
    let (_session, events) = connect(address.port(), "wrong");
    assert_eq!(ended_fault(&events), None, "a wrong password");

    let (address, mac) = listen(Script {
        in_use: Some(vec![false]),
        ..Script::default()
    });
    let (_session, events) = connect(address.port(), PASSWORD);
    assert_eq!(ended_fault(&events), None, "a person declined");
    mac.join().expect("the fake Mac's own checks");

    let (address, _mac) = listen(Script {
        fault: Fault::EndedThere,
        ..Script::default()
    });
    let (_session, events) = connect(address.port(), PASSWORD);
    assert_eq!(ended_fault(&events), None, "ended at the Mac");

    let (address, mac) = listen(Script {
        fault: Fault::ResetAfterKey,
        ..Script::default()
    });
    let (session, events) = connect(address.port(), PASSWORD);
    opened(&events);
    session.input(Input::KeyDown("a".into(), NONE));
    session.input(Input::KeyUp("a".into()));
    assert_eq!(ended_fault(&events), None, "a lost connection");
    drop(session);
    mac.join().expect("the fake Mac's own checks");
}

/// A connection the Mac resets may be tried again.
#[test]
fn a_reset_connection_may_be_tried_again() {
    let (address, mac) = listen(Script {
        fault: Fault::ResetAfterKey,
        ..Script::default()
    });
    let (session, events) = connect(address.port(), PASSWORD);
    opened(&events);
    session.input(Input::KeyDown("a".into(), NONE));
    session.input(Input::KeyUp("a".into()));
    let (_, again) = ended_again(&events);
    assert!(again);
    drop(session);
    mac.join().expect("the fake Mac's own checks");
}

/// A refused sign-in is never tried again.
#[test]
fn a_refused_sign_in_is_never_tried_again() {
    let (address, _mac) = listen(Script::default());
    let (_session, events) = connect(address.port(), "wrong");
    let (_, again) = ended_again(&events);
    assert!(!again);
}

/// A Mac that closes the connection in order may have logged out, so it is not
/// tried again.
#[test]
fn a_close_in_order_is_not_tried_again() {
    let (address, mac) = listen(Script {
        fault: Fault::CloseAfterKey,
        ..Script::default()
    });
    let (session, events) = connect(address.port(), PASSWORD);
    opened(&events);
    session.input(Input::KeyDown("a".into(), NONE));
    session.input(Input::KeyUp("a".into()));
    let (_, again) = ended_again(&events);
    assert!(!again);
    drop(session);
    mac.join().expect("the fake Mac's own checks");
}
