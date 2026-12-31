//! What outlives the start window, tested with real start windows that nobody sees.

use std::cell::Cell;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use fake_mac::{Fault, Script, listen};
use gpui::{
    AnyWindowHandle, Focusable as _, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext,
};

use super::*;
use crate::desktop::Told;
use crate::message_box::{Answer, Asks};
use crate::running::tests::{
    A, B, Farpane, PATIENCE, Trouble, close_window, monitor, place, view, wait, wait_for,
};
use crate::settings::view::Zoom;

fn elsewhere() -> Place {
    Place {
        folder: None,
        listed: false,
    }
}

fn given(args: &[&str]) -> Given {
    Given::try_parse_from([&["farpane"], args].concat()).unwrap()
}

/// A Farpane whose start window is open.
fn start(cx: &mut TestAppContext) -> Farpane {
    let farpane = Farpane::start(cx);
    cx.update(|cx| follow_news(elsewhere(), cx));
    show(cx);
    farpane
}

fn show(cx: &mut TestAppContext) {
    cx.update(|cx| open(given(&[]), cx));
    cx.run_until_parked();
}

/// The start window, if there is one.
fn window(farpane: &Farpane, cx: &TestAppContext) -> Option<(Entity<Home>, AnyWindowHandle)> {
    farpane.running.read_with(cx, |running, _| {
        let Start::Open(home, window) = &running.start else {
            return None;
        };
        Some((home.upgrade()?, *window))
    })
}

/// Close the start window as the user does, and check that nothing keeps it.
fn close(farpane: &Farpane, cx: &mut TestAppContext) {
    let (home, handle) = window(farpane, cx).expect("the start window is open");
    let home = {
        let weak = home.downgrade();
        drop(home);
        weak
    };
    assert!(VisualTestContext::from_window(handle, cx).simulate_close());
    close_window(handle, cx);
    assert!(home.upgrade().is_none(), "something keeps the start window");
    assert!(window(farpane, cx).is_none());
}

fn active(cx: &mut TestAppContext) -> Option<AnyWindowHandle> {
    cx.update(|cx| cx.active_window())
}

#[gpui::test]
fn what_a_mac_told_without_a_start_window_is_there_in_the_next(cx: &mut TestAppContext) {
    let farpane = start(cx);
    let b = farpane.saved(B).unwrap();
    farpane.open(A, None, cx);
    close(&farpane, cx);
    farpane.tell(A, Told::Zoom(Zoom::Percent(150)), cx);
    farpane.tell(A, Told::Place(place(40.0)), cx);
    wait(running::SAVE_AFTER * 2, cx);
    let saved = farpane.saved(A).unwrap();
    assert_eq!((saved.view, saved.place), (view(150), Some(place(40.0))));
    assert_eq!(farpane.saved(B).unwrap(), b);

    show(cx);
    let (home, _) = window(&farpane, cx).unwrap();
    let shown = home.read_with(cx, |home, _| home.mac.clone());
    assert_eq!(shown.id, A);
    assert_eq!((shown.view, shown.place), (view(150), Some(place(40.0))));
}

/// The four ways it can go: the Mac was the last window or not, and it was locked, was not
/// known to be locked, or was only watched.
#[gpui::test]
fn last_desktop_reports_unconfirmed_lock_without_home(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.open(A, None, cx);
    close(&farpane, cx);
    let leaving = farpane.leave(A, true, cx);
    assert!(cx.windows().is_empty());
    assert!(!farpane.is_done(), "the Mac may still be unlocked");

    farpane.verdict(leaving, Some(false), cx);
    let (_, handle) = window(&farpane, cx).expect("a start window tells it");
    assert_eq!(cx.windows().len(), 1);
    assert!(farpane.warning(cx).unwrap().contains("may not be locked"));
    let unheard = farpane.running.read_with(cx, |it, _| it.is_unheard());
    assert!(!unheard, "the window has not drawn it");

    // It stays until the user closes it.
    wait(Duration::from_secs(600), cx);
    assert!(farpane.warning(cx).is_some() && !farpane.is_done());
    farpane.running.update(cx, Running::close_warning);
    assert_eq!(farpane.warning(cx), None);
    close_window(handle, cx);
    assert!(farpane.is_done());
}

#[gpui::test]
fn a_locked_or_watched_mac_is_not_warned_about_without_home(cx: &mut TestAppContext) {
    // A view-only session does not lock, and says that all is well.
    for locks in [true, false] {
        let farpane = start(cx);
        farpane.open(A, None, cx);
        close(&farpane, cx);
        let leaving = farpane.leave(A, locks, cx);
        assert!(!farpane.is_done());
        farpane.verdict(leaving, Some(true), cx);
        assert_eq!(farpane.warning(cx), None);
        assert!(cx.windows().is_empty(), "no window has to come");
        assert!(farpane.is_done());
    }
}

#[gpui::test]
fn a_warning_comes_while_another_mac_stays_open(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.open(A, None, cx);
    let b = farpane.open(B, None, cx);
    close(&farpane, cx);
    let leaving = farpane.leave(A, true, cx);
    farpane.verdict(leaving, Some(false), cx);
    assert!(window(&farpane, cx).is_some(), "a start window tells it");
    let warning = farpane.warning(cx).unwrap();
    assert!(warning.contains(A) && !warning.contains(B), "{warning}");
    assert!(cx.windows().contains(&b) && !farpane.is_done());
}

#[gpui::test]
fn two_macs_that_close_at_once_are_both_told_about_once(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.open(A, None, cx);
    farpane.open(B, None, cx);
    close(&farpane, cx);
    let (a, b) = (farpane.leave(A, true, cx), farpane.leave(B, true, cx));
    farpane.running.update(cx, |running, cx| {
        running.closed(b, Some(false), cx);
        running.closed(a, Some(false), cx);
        // Each is told once, whoever says it again.
        running.closed(a, None, cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "one start window is enough");
    let warning = farpane.warning(cx).unwrap();
    assert!(warning.starts_with("try-b and try-a may not"), "{warning}");
    farpane.running.update(cx, Running::close_warning);
    assert_eq!(farpane.warning(cx), None);

    // One was locked and one was not.
    farpane.open(A, None, cx);
    farpane.open(B, None, cx);
    let (a, b) = (farpane.leave(A, true, cx), farpane.leave(B, true, cx));
    farpane.verdict(a, Some(true), cx);
    assert_eq!(farpane.warning(cx), None);
    farpane.verdict(b, Some(false), cx);
    assert!(farpane.warning(cx).unwrap().starts_with("try-b may not"));
}

#[gpui::test]
fn a_mac_that_is_open_keeps_its_window_whatever_the_start_window_does(cx: &mut TestAppContext) {
    let farpane = start(cx);
    let a = farpane.open(A, None, cx);
    let b = farpane.open(B, None, cx);
    let connect = |cx: &mut TestAppContext| {
        cx.update(|cx| take_now(given(&["--connect", A]), cx));
        cx.run_until_parked();
    };
    let of =
        |id: &str, cx: &TestAppContext| farpane.running.read_with(cx, |it, _| it.window_of(id));
    // With a start window, without one, and with another one.
    for step in 0..3 {
        match step {
            0 => {}
            1 => close(&farpane, cx),
            _ => show(cx),
        }
        let count = cx.windows().len();
        let _ = b.update(cx, |_, window, _| window.activate_window());
        assert_eq!(active(cx), Some(b));
        connect(cx);
        assert_eq!(active(cx), Some(a), "step {step}");
        assert_eq!(cx.windows().len(), count, "step {step}");
        assert_eq!((of(A, cx), of(B, cx)), (Some(a), Some(b)));
    }
    // Once its window is closed, the Mac is not open any more.
    let leaving = farpane.leave(A, false, cx);
    farpane.verdict(leaving, Some(true), cx);
    assert_eq!((of(A, cx), of(B, cx)), (None, Some(b)));
}

/// Two warnings in a row, or a warning and a later start, open one start window.
#[gpui::test]
fn there_is_never_more_than_one_start_window(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.open(A, None, cx);
    let b = farpane.open(B, None, cx);
    close(&farpane, cx);
    let a = farpane.leave(A, true, cx);
    let (ask, requests) = async_channel::unbounded();
    cx.update(|cx| take_requests(requests, elsewhere(), cx));
    let (taken, answer) = std::sync::mpsc::channel();
    let args = Vec::new();
    ask.try_send(Request { args, taken }).unwrap();
    farpane
        .running
        .update(cx, |running, cx| running.closed(a, Some(false), cx));
    cx.run_until_parked();
    wait(COMES_SOON * 2, cx);
    answer.try_recv().expect("the later start was taken");
    assert_eq!(cx.windows().len(), 2);
    assert!(window(&farpane, cx).is_some() && cx.windows().contains(&b));
}

#[track_caller]
fn until(farpane: &Farpane, cx: &mut TestAppContext, holds: impl Fn(&Running) -> bool) {
    wait_for(cx, |cx| {
        farpane.running.read_with(cx, |running, _| holds(running))
    });
}

fn access(address: String) -> Access {
    Access {
        address: address.parse().unwrap(),
        user: fake_mac::USER.into(),
        password: Zeroizing::new(fake_mac::PASSWORD.into()),
        decoder: None,
    }
}

fn move_to(farpane: &Farpane, address: String, cx: &mut TestAppContext) {
    farpane.running.update(cx, |running, cx| {
        running.change(A, |mac| mac.address = address, cx);
    });
}

/// How the monitors were is told by one session, and compared after its window is gone. No
/// start window has to live that long.
#[gpui::test]
fn monitors_are_compared_after_the_last_window(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let farpane = start(cx);
    let (address, mac) = listen(Script::default());
    move_to(&farpane, address.to_string(), cx);
    farpane.open(A, None, cx);
    close(&farpane, cx);
    // The first one counts, as the next session sees what the last one did.
    let access = access(address.to_string());
    let before = Told::Before(access.clone(), vec![monitor(1), monitor(2)]);
    farpane.tell(A, before, cx);
    farpane.tell(A, Told::Before(access, vec![monitor(1)]), cx);
    show(cx);
    close(&farpane, cx);

    let leaving = farpane.leave(A, false, cx);
    farpane.verdict(leaving, Some(true), cx);
    assert!(!farpane.is_done(), "the monitors are still to be compared");
    wait(Duration::from_secs(5), cx);
    until(&farpane, cx, |running| !running.is_comparing());
    let warning = farpane.warning(cx).expect("a monitor is missing");
    assert!(warning.contains("try-a's monitors"), "{warning}");
    assert_eq!(farpane.known(A, cx).unwrap().monitors.len(), 1);
    assert_eq!(mac.join().unwrap().done, [], "it was only looked at");
    // It is said once, and then Farpane ends.
    let (_, handle) = window(&farpane, cx).expect("a start window tells it");
    farpane.running.update(cx, Running::close_warning);
    close_window(handle, cx);
    assert!(farpane.is_done());
}

/// A Mac that takes the connection and never says a word must not keep Farpane.
#[gpui::test]
fn a_silent_mac_does_not_keep_farpane_from_ending(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let farpane = start(cx);
    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = silent.local_addr().unwrap().to_string();
    move_to(&farpane, address.clone(), cx);
    farpane.open(A, Some((access(address), vec![monitor(1)])), cx);
    close(&farpane, cx);
    let leaving = farpane.leave(A, false, cx);
    farpane.verdict(leaving, Some(true), cx);
    wait(Duration::from_secs(5), cx);
    assert!(!farpane.is_done());
    wait(Duration::from_secs(30), cx);
    assert!(farpane.is_done());
    assert_eq!(farpane.warning(cx), None);
}

/// Have the start window connect to this Mac, as if it had told its screens before.
fn connect(farpane: &Farpane, mac: Mac, cx: &mut TestAppContext) {
    let (home, handle) = window(farpane, cx).unwrap();
    let _ = handle.update(cx, |_, window, cx| {
        home.update(cx, |home, cx| {
            let id = mac.id.clone();
            home.show(mac, window, cx);
            let password = |field: &mut InputState, cx: &mut Context<InputState>| {
                field.set_value(fake_mac::PASSWORD, window, cx);
            };
            home.fields.password.update(cx, password);
            home.told_monitors(&id, vec![monitor(1)], cx);
            home.connect(window, cx);
            assert!(home.attempt.is_some());
        });
    });
}

/// A new Mac is saved once it has let the user in, and never one that they deleted.
#[gpui::test]
fn only_a_new_mac_joins_the_list_as_it_opens(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let farpane = start(cx);
    let known = |cx: &TestAppContext| farpane.running.read_with(cx, |it, _| it.store().macs.len());
    for (id, is_deleted) in [("try-new", false), (A, true)] {
        let (address, mac) = listen(Script::default());
        let new = Mac {
            id: id.into(),
            address: address.to_string(),
            user: fake_mac::USER.into(),
            picture: Picture::Full,
            auto: false,
            sound: false,
            ..Mac::default()
        };
        if is_deleted {
            let saves = |mac: &mut Mac| mac.clone_from(&new);
            let running = &farpane.running;
            running.update(cx, |running, cx| running.change(id, saves, cx));
        }
        connect(&farpane, new.clone(), cx);
        let count = known(cx);
        if is_deleted {
            farpane.delete(id, cx);
        }
        until(&farpane, cx, |running| running.is_open(id));
        let expected = if is_deleted { count - 1 } else { count + 1 };
        assert_eq!(known(cx), expected, "{id}");
        assert_eq!(farpane.known(id, cx).is_some(), !is_deleted);
        let desktop = farpane.running.read_with(cx, |it, _| it.window_of(id));
        let desktop = desktop.unwrap();
        assert!(VisualTestContext::from_window(desktop, cx).simulate_close());
        close_window(desktop, cx);
        until(&farpane, cx, |running| !running.is_closing());
        mac.join().expect("the scripted Mac's own checks");
    }
    let new = farpane.known("try-new", cx).unwrap();
    assert!(new.last_connected.is_some() && !new.name.is_empty());
}

/// The real window of a Mac, whose connection breaks just as it is to be locked. The start
/// window that opened it is closed by then.
#[gpui::test]
fn a_real_session_that_cannot_lock_is_told_about(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for (fault, warns) in [(Fault::ResetOnLock, true), (Fault::None, false)] {
        let farpane = start(cx);
        let deaf = Arc::new(AtomicBool::new(false));
        let (address, mac) = listen(Script {
            fault,
            deaf: Arc::clone(&deaf),
            ..Script::default()
        });
        move_to(&farpane, address.to_string(), cx);
        let saved = farpane.running.update(cx, |running, cx| {
            running.change(
                A,
                |mac| {
                    mac.use_picture(Picture::Full);
                    (mac.lock_after, mac.sound) = (true, false);
                },
                cx,
            );
            running.mac(A).unwrap().clone()
        });
        connect(&farpane, saved, cx);
        until(&farpane, cx, |running| running.is_open(A));
        close(&farpane, cx);
        let desktop = farpane
            .running
            .read_with(cx, |running, _| running.window_of(A));
        let desktop = desktop.unwrap();
        // Until the Mac reads again, the session cannot have closed.
        deaf.store(true, Ordering::Relaxed);
        assert!(VisualTestContext::from_window(desktop, cx).simulate_close());
        close_window(desktop, cx);
        assert!(!farpane.is_done(), "the session still closes");
        deaf.store(false, Ordering::Relaxed);
        until(&farpane, cx, |running| !running.is_closing());
        cx.run_until_parked();
        let warning = farpane.warning(cx);
        assert_eq!(warning.is_some(), warns, "{fault:?}: {warning:?}");
        assert_eq!(window(&farpane, cx).is_some(), warns);
        assert_eq!(farpane.is_done(), !warns);
        mac.join().expect("the scripted Mac's own checks");
        if let Some((_, handle)) = window(&farpane, cx) {
            close_window(handle, cx);
        }
    }
}

/// Do this in the start window.
fn with_home<T>(
    farpane: &Farpane,
    cx: &mut TestAppContext,
    act: impl FnOnce(&mut Home, &mut Window, &mut Context<Home>) -> T,
) -> T {
    let (home, handle) = window(farpane, cx).expect("the start window is open");
    let done = handle.update(cx, |_, window, cx| {
        home.update(cx, |home, cx| act(home, window, cx))
    });
    cx.run_until_parked();
    done.unwrap()
}

/// Type this into one of the fields for a Mac.
fn type_in(farpane: &Farpane, typed: Typed, text: &str, cx: &mut TestAppContext) {
    with_home(farpane, cx, |home, window, cx| {
        home.typed(typed, text.into(), window, cx)
    });
}

const NAME: Typed = |mac| &mut mac.name;
const ADDRESS: Typed = |mac| &mut mac.address;

/// A Mac's window and the start window both change the same Mac, in both orders and
/// whichever Mac is shown. Neither takes back what the other did, and the other Mac stays as
/// it is.
#[gpui::test]
fn rename_keeps_desktop_view_and_place(cx: &mut TestAppContext) {
    let farpane = start(cx);
    let b = farpane.saved(B).unwrap();
    farpane.open(A, None, cx);
    for (count, (renames_first, shown)) in
        [(false, A), (true, A), (false, B)].into_iter().enumerate()
    {
        let (percent, at) = (150 + count as u16, 40.0 + count as f32);
        let name = format!("Studio {count}");
        let go_to = |id: &str, cx: &mut TestAppContext| {
            with_home(&farpane, cx, |home, window, cx| {
                home.go_to(id, window, cx);
                assert_eq!(home.mac.id, id);
            });
        };
        go_to(A, cx);
        if renames_first {
            type_in(&farpane, NAME, &name, cx);
        }
        go_to(shown, cx);
        farpane.tell(A, Told::Zoom(Zoom::Percent(percent)), cx);
        farpane.tell(A, Told::Place(place(at)), cx);
        go_to(A, cx);
        if !renames_first {
            type_in(&farpane, NAME, &name, cx);
        }
        let now = with_home(&farpane, cx, |home, _, _| home.mac.clone());
        wait(running::SAVE_AFTER * 2, cx);
        let saved = farpane.saved(A).unwrap();
        assert_eq!(
            (&saved.name, &saved.view, saved.place),
            (&name, &view(percent), Some(place(at))),
            "after a restart"
        );
        assert_eq!(now, saved, "at once");
        assert_eq!(farpane.saved(B).unwrap(), b);
    }
}

/// Both windows have the switch for Ctrl with the wheel. The last one to be pressed counts,
/// and zooming says nothing about it.
#[gpui::test]
fn the_last_change_to_a_setting_counts_whichever_window_made_it(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.open(A, None, cx);
    let turn = |setting, cx: &mut TestAppContext| {
        with_home(&farpane, cx, |home, _, cx| home.turn(setting, cx));
    };
    let wheel = |cx: &TestAppContext| farpane.known(A, cx).unwrap().view.ctrl_wheel;
    turn(sheet::Setting::CtrlWheel, cx);
    assert!(wheel(cx));
    // The Mac's window opened before that.
    farpane.tell(A, Told::Zoom(Zoom::Percent(150)), cx);
    assert!(wheel(cx));
    farpane.tell(A, Told::CtrlWheel(false), cx);
    assert!(!wheel(cx));
    turn(sheet::Setting::FullScreen, cx);
    assert!(!wheel(cx));
    turn(sheet::Setting::CtrlWheel, cx);
    assert!(wheel(cx));
    wait(running::SAVE_AFTER * 2, cx);
    let saved = farpane.saved(A).unwrap();
    assert_eq!(saved.view.zoom, Zoom::Percent(150));
    assert!(saved.view.ctrl_wheel && saved.full_screen);
}

/// A Mac without a name gets the one that it tells, also while its address is typed.
#[gpui::test]
fn typing_in_one_field_leaves_the_others_alone(cx: &mut TestAppContext) {
    let farpane = start(cx);
    type_in(&farpane, NAME, "", cx);
    farpane.open(A, None, cx);
    assert_eq!(farpane.known(A, cx).unwrap().name, "Mac");
    let field = with_home(&farpane, cx, |home, _, cx| {
        home.fields.name.read(cx).value().to_string()
    });
    assert_eq!(field, "Mac");
    type_in(&farpane, ADDRESS, "127.0.0.1:9", cx);
    let mac = farpane.known(A, cx).unwrap();
    assert_eq!((&*mac.name, &*mac.address), ("Mac", "127.0.0.1:9"));
}

/// What was typed for one address or account is not sent to another.
#[gpui::test]
fn a_typed_password_does_not_go_to_another_address(cx: &mut TestAppContext) {
    let farpane = start(cx);
    let password = |cx: &mut TestAppContext| {
        with_home(&farpane, cx, |home, _, cx| {
            home.fields.password.read(cx).value().to_string()
        })
    };
    for (typed, text, stays) in [
        (NAME, "Studio", true),
        (ADDRESS, "127.0.0.1:2 ", true),
        (ADDRESS, "127.0.0.1:9", false),
    ] {
        with_home(&farpane, cx, |home, window, cx| {
            let made_up = |field: &mut InputState, cx: &mut Context<InputState>| {
                field.set_value("made up", window, cx);
            };
            home.fields.password.update(cx, made_up);
        });
        type_in(&farpane, typed, text, cx);
        assert_eq!(!password(cx).is_empty(), stays, "{text}");
    }
}

/// The user goes on setting the Mac while Farpane connects to it. The window starts with
/// what is saved by then, and what the session was made with stays with it.
#[gpui::test]
fn a_window_opens_with_the_latest_settings(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let farpane = start(cx);
    let (address, mac) = listen(Script::default());
    move_to(&farpane, address.to_string(), cx);
    farpane.running.update(cx, |running, cx| {
        let exact = |mac: &mut Mac| {
            mac.use_picture(Picture::Full);
            mac.sound = false;
        };
        running.change(A, exact, cx);
    });
    let saved = farpane.known(A, cx).unwrap();
    connect(&farpane, saved, cx);
    type_in(&farpane, NAME, "Studio", cx);
    farpane.tell(A, Told::Zoom(Zoom::Percent(150)), cx);
    with_home(&farpane, cx, |home, _, cx| {
        home.turn(sheet::Setting::ViewOnly, cx);
        home.set_quality(Quality::Only(Picture::Standard), cx);
    });
    until(&farpane, cx, |running| running.is_open(A));
    let desktop = farpane.running.read_with(cx, |it, _| it.window_of(A));
    let opened = desktop::mac_in(desktop.unwrap(), cx);
    assert_eq!(
        (&*opened.name, opened.view.zoom),
        ("Studio", Zoom::Percent(150))
    );
    assert!(opened.view_only, "the user has given up control");
    assert_eq!(opened.quality(), Quality::Only(Picture::Full));
    let saved = farpane.known(A, cx).unwrap();
    assert_eq!(saved.quality(), Quality::Only(Picture::Standard));
    // What its window changes goes to the same place, and the next one starts with that.
    desktop::zoom_in(desktop.unwrap(), Zoom::Percent(75), cx);
    type_in(&farpane, NAME, "Office", cx);
    let next = with_home(&farpane, cx, |home, _, _| home.mac.clone());
    assert_eq!((&*next.name, next.view.zoom), ("Office", Zoom::Percent(75)));
    close_window(desktop.unwrap(), cx);
    mac.join().expect("the scripted Mac's own checks");
}

/// What the start window asks now.
fn asks(farpane: &Farpane, cx: &mut TestAppContext) -> bool {
    with_home(farpane, cx, |home, _, _| {
        home.popover == Some(Popover::Unsaved)
    })
}

/// Close the start window as the user does. False if it stays.
fn may_close(farpane: &Farpane, cx: &mut TestAppContext) -> bool {
    let (_, handle) = window(farpane, cx).expect("the start window is open");
    let closes = VisualTestContext::from_window(handle, cx).simulate_close();
    if closes {
        close_window(handle, cx);
    }
    cx.run_until_parked();
    closes
}

#[gpui::test]
fn failed_save_retries_without_an_edit(cx: &mut TestAppContext) {
    for trouble in [Trouble::Write, Trouble::Replace] {
        let farpane = start(cx);
        farpane.disk.trouble.set(trouble);
        type_in(&farpane, NAME, "Studio", cx);
        wait(running::SAVE_AFTER * 2, cx);
        assert_eq!(farpane.saved(A).unwrap().name, A, "the old file is whole");
        assert_eq!(farpane.known(A, cx).unwrap().name, "Studio");
        assert!(farpane.is_unsaved(cx));
        let problem = |cx: &TestAppContext| {
            let problem = farpane.running.read_with(cx, |running, _| {
                let (why, can_retry) = running.save_problem()?;
                Some((why.to_string(), can_retry))
            });
            problem.unwrap_or_default()
        };
        let (why, can_retry) = problem(cx);
        assert!(why.starts_with("Your changes could not be saved: ") && can_retry);

        // Nothing goes on by itself, and trying again while it cannot work changes nothing.
        let writes = farpane.disk.writes.get();
        wait(Duration::from_secs(3600), cx);
        assert_eq!(farpane.disk.writes.get(), writes);
        with_home(&farpane, cx, |home, _, cx| home.save(cx));
        assert!(problem(cx).0.starts_with("Your changes still could not"));
        assert!(farpane.is_unsaved(cx));

        farpane.disk.trouble.set(Trouble::None);
        with_home(&farpane, cx, |home, _, cx| home.save(cx));
        assert_eq!(problem(cx), Default::default());
        assert!(!farpane.is_unsaved(cx));
        assert_eq!(farpane.saved(A).unwrap().name, "Studio");
        assert!(may_close(&farpane, cx) && farpane.is_done());
    }
}

/// Without a timer that waits, or while the disk is full, the start window can close as long
/// as Farpane goes on. What changed is saved then or later.
#[gpui::test]
fn closing_the_start_window_leaves_changes_with_farpane(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.open(A, None, cx);
    type_in(&farpane, NAME, "Studio", cx);
    assert!(may_close(&farpane, cx));
    assert_eq!(farpane.saved(A).unwrap().name, "Studio");

    show(cx);
    farpane.disk.trouble.set(Trouble::Write);
    type_in(&farpane, NAME, "Office", cx);
    assert!(may_close(&farpane, cx));
    assert!(farpane.is_unsaved(cx) && !farpane.is_done());
    farpane.disk.trouble.set(Trouble::None);
    let leaving = farpane.leave(A, false, cx);
    farpane.verdict(leaving, Some(true), cx);
    assert!(farpane.is_done(), "nothing has to be asked");
    assert_eq!(farpane.saved(A).unwrap().name, "Office");
}

/// The last window asks while something is not saved, whichever window it is.
#[gpui::test]
fn the_last_window_asks_before_it_loses_changes(cx: &mut TestAppContext) {
    for (starts_with_home, gives_up) in [(true, false), (true, true), (false, false), (false, true)]
    {
        let farpane = start(cx);
        farpane.disk.trouble.set(Trouble::Replace);
        if starts_with_home {
            type_in(&farpane, NAME, "Studio", cx);
            assert!(!may_close(&farpane, cx), "it has to ask first");
        } else {
            farpane.open(A, None, cx);
            assert!(may_close(&farpane, cx));
            farpane.running.update(cx, |running, cx| {
                running.change(A, |mac| mac.name = "Studio".into(), cx);
            });
            let leaving = farpane.leave(A, true, cx);
            farpane.verdict(leaving, Some(true), cx);
        }
        assert!(asks(&farpane, cx) && !farpane.is_done());
        assert_eq!(cx.windows().len(), 1);

        // It goes on asking, and tries only when it is told to.
        let writes = farpane.disk.writes.get();
        wait(Duration::from_secs(3600), cx);
        assert_eq!(farpane.disk.writes.get(), writes);
        with_home(&farpane, cx, Home::save_and_close);
        assert_eq!(farpane.disk.writes.get(), writes + 1);
        assert!(asks(&farpane, cx) && !farpane.is_done());
        // The user can go back to the window, and is asked again.
        with_home(&farpane, cx, |home, window, cx| {
            home.close_popover(window, cx)
        });
        assert!(!asks(&farpane, cx));
        assert!(!may_close(&farpane, cx) && asks(&farpane, cx));

        if gives_up {
            with_home(&farpane, cx, Home::close_unsaved);
            assert_eq!(farpane.saved(A).unwrap().name, A);
        } else {
            farpane.disk.trouble.set(Trouble::None);
            with_home(&farpane, cx, Home::save_and_close);
            assert_eq!(farpane.saved(A).unwrap().name, "Studio");
        }
        assert!(cx.windows().is_empty() && farpane.is_done());
    }
}

/// A Mac's window that still tells something can have it saved, which answers the question.
#[gpui::test]
fn the_question_goes_once_all_is_saved(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.disk.trouble.set(Trouble::Write);
    type_in(&farpane, NAME, "Studio", cx);
    assert!(!may_close(&farpane, cx) && asks(&farpane, cx));
    farpane.disk.trouble.set(Trouble::None);
    farpane.tell(B, Told::Zoom(Zoom::Percent(150)), cx);
    wait(running::SAVE_AFTER * 2, cx);
    assert!(!asks(&farpane, cx));
    assert_eq!(farpane.saved(A).unwrap().name, "Studio");
}

/// Makes start windows, and none while it is `broken`.
#[derive(Clone, Default)]
struct Maker {
    broken: Rc<Cell<bool>>,
    /// How often one was to open.
    tries: Rc<Cell<usize>>,
}

/// More than any test has a reason for. It would go on for ever otherwise.
const MOST_TRIES: usize = 20;

impl Maker {
    fn make(&self, given: Given, cx: &mut App) -> Opening {
        self.tries.set(self.tries.get() + 1);
        assert!(self.tries.get() < MOST_TRIES, "it tries for ever");
        match self.broken.get() {
            true => Task::ready(Err(anyhow::anyhow!("made up"))),
            false => new_window(given, cx),
        }
    }

    fn makes(&self) -> impl NewWindow {
        let maker = self.clone();
        move |given, cx| maker.make(given, cx)
    }

    /// A Farpane without a start window, which cannot open one. Everything between what
    /// `running.rs` wants to say and the window that does not come is the real thing.
    fn start_broken(cx: &mut TestAppContext) -> (Farpane, Self) {
        let (farpane, maker) = (Farpane::start(cx), Self::default());
        maker.broken.set(true);
        cx.update(|cx| follow_news_with(elsewhere(), maker.makes(), cx));
        (farpane, maker)
    }
}

fn answer(farpane: &Farpane, answer: Answer, cx: &mut TestAppContext) {
    farpane.messages.answer(answer);
    cx.run_until_parked();
}

/// The window of this Mac goes, and all went well.
fn leave_well(farpane: &Farpane, id: &str, cx: &mut TestAppContext) {
    let leaving = farpane.leave(id, false, cx);
    farpane.verdict(leaving, Some(true), cx);
}

/// The user leaves this Mac, and it does not say that it is locked.
fn leave_unlocked(farpane: &Farpane, id: &str, cx: &mut TestAppContext) {
    let leaving = farpane.leave(id, true, cx);
    farpane.verdict(leaving, Some(false), cx);
}

/// A start window that does not open says nothing about what to save.
#[gpui::test]
fn changes_are_saved_though_no_start_window_opens(cx: &mut TestAppContext) {
    for waits in [true, false] {
        let (farpane, maker) = Maker::start_broken(cx);
        farpane.open(A, None, cx);
        wait(running::SAVE_AFTER * 2, cx);
        farpane.rename(A, "Studio", cx);
        // The user wants a start window, while the change waits to be written.
        cx.update(|cx| open_with(&maker.makes(), given(&[]), cx));
        cx.run_until_parked();
        assert_eq!(maker.tries.get(), 1);
        assert!(farpane.is_unsaved(cx) && !farpane.is_done());
        if waits {
            wait(running::SAVE_AFTER * 2, cx);
            assert_eq!(farpane.saved(A).unwrap().name, "Studio");
        }
        leave_well(&farpane, A, cx);
        assert_eq!(farpane.saved(A).unwrap().name, "Studio");
        assert!(!farpane.is_unsaved(cx));
        assert_eq!((farpane.ends(), maker.tries.get()), (1, 1));
        assert!(farpane.messages.texts.borrow().is_empty());
    }
}

/// The same while the file cannot be written. With a Mac open there is nothing to decide
/// yet, and the change is kept until another try works.
#[gpui::test]
fn changes_wait_for_the_file_while_a_mac_is_open(cx: &mut TestAppContext) {
    let (farpane, maker) = Maker::start_broken(cx);
    farpane.open(A, None, cx);
    wait(running::SAVE_AFTER * 2, cx);
    farpane.disk.trouble.set(Trouble::Replace);
    farpane.rename(A, "Studio", cx);
    cx.update(|cx| open_with(&maker.makes(), given(&[]), cx));
    wait(running::SAVE_AFTER * 2, cx);
    assert!(farpane.is_unsaved(cx) && !farpane.is_done());
    assert_eq!(farpane.saved(A).unwrap().name, A);
    assert!(farpane.messages.texts.borrow().is_empty());

    farpane.disk.trouble.set(Trouble::None);
    farpane.running.update(cx, |running, _| running.save_now());
    assert_eq!(farpane.saved(A).unwrap().name, "Studio");
    assert!(!farpane.is_unsaved(cx));
    leave_well(&farpane, A, cx);
    assert_eq!((farpane.ends(), maker.tries.get()), (1, 1));
}

/// The file cannot be written either. The user decides in a message box, and only there.
#[gpui::test]
fn a_message_box_asks_about_changes_if_no_start_window_opens(cx: &mut TestAppContext) {
    for gives_up in [false, true] {
        let (farpane, maker) = Maker::start_broken(cx);
        farpane.open(A, None, cx);
        farpane.disk.trouble.set(Trouble::Replace);
        farpane.rename(A, "Studio", cx);
        leave_well(&farpane, A, cx);
        assert_eq!(farpane.messages.is_open(), Some(Asks::YesOrNo));
        let text = farpane.messages.texts.borrow()[0].clone();
        assert!(
            text.starts_with("Your changes could not be saved: "),
            "{text}"
        );

        // It waits for the user, and nothing tries by itself.
        let writes = farpane.disk.writes.get();
        wait(Duration::from_secs(3600), cx);
        assert_eq!((farpane.disk.writes.get(), maker.tries.get()), (writes, 1));
        assert_eq!(farpane.ends(), 0);
        answer(&farpane, Answer::Yes, cx);
        assert_eq!(farpane.disk.writes.get(), writes + 1);
        assert_eq!(farpane.messages.is_open(), Some(Asks::YesOrNo));
        assert_eq!(farpane.ends(), 0);

        if gives_up {
            answer(&farpane, Answer::No, cx);
        } else {
            farpane.disk.trouble.set(Trouble::None);
            answer(&farpane, Answer::Yes, cx);
        }
        let name = if gives_up { A } else { "Studio" };
        assert_eq!(farpane.saved(A).unwrap().name, name);
        assert_eq!((farpane.ends(), maker.tries.get()), (1, 2));
    }
}

/// Nothing at all can be shown, the changes cannot be written, and the last Mac is left.
fn leave_with_nothing_to_show(cx: &mut TestAppContext) -> (Farpane, Maker) {
    let (farpane, maker) = Maker::start_broken(cx);
    farpane.messages.cannot_show.set(true);
    farpane.open(A, None, cx);
    farpane.disk.trouble.set(Trouble::Write);
    farpane.rename(A, "Studio", cx);
    farpane.lost_monitors(B, cx);
    leave_unlocked(&farpane, A, cx);
    // Once for the lock, which brings the rest along, and once for the changes. Farpane
    // does not end over them at once.
    assert_eq!((farpane.ends(), maker.tries.get()), (0, 2));
    (farpane, maker)
}

/// Farpane still ends, and has tried to save until then.
#[gpui::test]
fn farpane_ends_if_nothing_can_be_shown(cx: &mut TestAppContext) {
    let (farpane, maker) = leave_with_nothing_to_show(cx);
    let writes = farpane.disk.writes.get();
    for tried in 1..running::TRIES {
        wait(running::TRY_EVERY, cx);
        assert_eq!(farpane.disk.writes.get(), writes + tried as usize);
        assert_eq!(farpane.ends(), 0);
    }
    wait(running::TRY_EVERY, cx);
    // The last of the tries, one more as for every end, and nothing after that.
    let writes = writes + running::TRIES as usize + 1;
    assert_eq!((farpane.disk.writes.get(), farpane.ends()), (writes, 1));
    wait(Duration::from_secs(3600), cx);
    assert_eq!((farpane.disk.writes.get(), farpane.ends()), (writes, 1));
    assert_eq!(maker.tries.get(), 2);
    // Nobody gave them up, so what Windows still allows at the end counts.
    farpane.disk.trouble.set(Trouble::None);
    cx.update(|cx| cx.shutdown());
    assert_eq!(farpane.saved(A).unwrap().name, "Studio");
}

/// What was in the way of the file passes while Farpane still tries.
#[gpui::test]
fn farpane_ends_as_soon_as_a_later_try_saves(cx: &mut TestAppContext) {
    let (farpane, maker) = leave_with_nothing_to_show(cx);
    wait(running::TRY_EVERY * 2, cx);
    farpane.disk.trouble.set(Trouble::None);
    assert_eq!(farpane.ends(), 0);
    wait(running::TRY_EVERY, cx);
    assert_eq!(farpane.ends(), 1);
    assert_eq!(farpane.saved(A).unwrap().name, "Studio");
    wait(Duration::from_secs(3600), cx);
    assert_eq!((farpane.ends(), maker.tries.get()), (1, 2));
}

/// The user starts Farpane once more while it still tries, and this time a window opens.
#[gpui::test]
fn a_window_that_opens_while_farpane_tries_takes_over(cx: &mut TestAppContext) {
    let (farpane, maker) = leave_with_nothing_to_show(cx);
    wait(running::TRY_EVERY, cx);
    maker.broken.set(false);
    show(cx);
    let writes = farpane.disk.writes.get();
    wait(running::TRY_EVERY * running::TRIES * 2, cx);
    assert_eq!((farpane.disk.writes.get(), farpane.ends()), (writes, 0));
    assert!(farpane.is_unsaved(cx));
    farpane.disk.trouble.set(Trouble::None);
    with_home(&farpane, cx, |home, _, cx| home.save(cx));
    assert!(may_close(&farpane, cx));
    wait(Duration::from_secs(3600), cx);
    assert_eq!(farpane.ends(), 1);
    assert_eq!(farpane.saved(A).unwrap().name, "Studio");
}

/// Two warnings of a different kind, and there is no window at all.
#[gpui::test]
fn a_message_box_tells_all_that_no_start_window_could(cx: &mut TestAppContext) {
    for is_unsaved in [false, true] {
        let (farpane, maker) = Maker::start_broken(cx);
        farpane.open(A, None, cx);
        farpane.lost_monitors(B, cx);
        assert_eq!(maker.tries.get(), 0, "it can wait while a Mac is open");
        wait(running::SAVE_AFTER * 2, cx);
        if is_unsaved {
            farpane.disk.trouble.set(Trouble::Replace);
            farpane.rename(B, "Office", cx);
        }
        leave_unlocked(&farpane, A, cx);
        assert_eq!(farpane.messages.is_open(), Some(Asks::Nothing));
        assert_eq!((farpane.ends(), maker.tries.get()), (0, 1));
        {
            let texts = farpane.messages.texts.borrow();
            let [text] = texts.as_slice() else {
                panic!("{} message boxes", texts.len());
            };
            assert!(text.starts_with("try-a may not be locked."), "{text}");
            assert!(
                text.contains("did not bring try-b's monitors back"),
                "{text}"
            );
        }
        wait(Duration::from_secs(3600), cx);
        assert_eq!((farpane.ends(), maker.tries.get()), (0, 1));

        answer(&farpane, Answer::Read, cx);
        assert_eq!(farpane.warning(cx), None);
        if is_unsaved {
            assert_eq!(farpane.messages.is_open(), Some(Asks::YesOrNo));
            assert_eq!((farpane.ends(), maker.tries.get()), (0, 2));
            farpane.disk.trouble.set(Trouble::None);
            answer(&farpane, Answer::Yes, cx);
            assert_eq!(farpane.saved(B).unwrap().name, "Office");
        }
        let tries = if is_unsaved { 2 } else { 1 };
        assert_eq!((farpane.ends(), maker.tries.get()), (1, tries));
        assert_eq!(farpane.messages.is_open(), None);
    }
}

/// Two Macs without their monitors and one that may not be locked, while a third is open.
#[gpui::test]
fn what_nothing_could_show_is_in_the_next_start_window(cx: &mut TestAppContext) {
    for shows in [false, true] {
        let (farpane, maker) = Maker::start_broken(cx);
        farpane.messages.cannot_show.set(!shows);
        let other = farpane.open("try-other", None, cx);
        farpane.open(A, None, cx);
        farpane.lost_monitors(A, cx);
        farpane.lost_monitors(B, cx);
        leave_unlocked(&farpane, A, cx);
        if shows {
            assert_eq!(farpane.messages.texts.borrow().len(), 1);
            answer(&farpane, Answer::Read, cx);
        }
        wait(Duration::from_secs(3600), cx);
        assert_eq!((farpane.ends(), maker.tries.get()), (0, 1));
        assert!(cx.windows().contains(&other));

        // Now one opens. It tells one after the other what the user has not read yet.
        maker.broken.set(false);
        show(cx);
        let read = "monitors back as they were";
        for expected in ["try-a may not be locked", read, read] {
            let warning = farpane.warning(cx);
            assert_eq!(warning.is_none(), shows);
            assert!(warning.is_none_or(|text| text.contains(expected)));
            farpane.running.update(cx, Running::close_warning);
            cx.run_until_parked();
        }
        assert_eq!(farpane.warning(cx), None);
        assert!(may_close(&farpane, cx));
        leave_well(&farpane, "try-other", cx);
        assert_eq!((farpane.ends(), maker.tries.get()), (1, 1));
    }
}

/// Another Mac says so while the user still reads about the first one.
#[gpui::test]
fn a_warning_that_comes_during_a_message_box_gets_the_next(cx: &mut TestAppContext) {
    let (farpane, maker) = Maker::start_broken(cx);
    for id in ["try-other", A, B] {
        farpane.open(id, None, cx);
    }
    leave_unlocked(&farpane, A, cx);
    leave_unlocked(&farpane, B, cx);
    assert_eq!(farpane.messages.texts.borrow().len(), 1);
    answer(&farpane, Answer::Read, cx);
    assert_eq!(farpane.messages.is_open(), Some(Asks::Nothing));
    answer(&farpane, Answer::Read, cx);
    let texts = farpane.messages.texts.take();
    assert!(texts[0].starts_with("try-a may") && texts[1].starts_with("try-b may"));
    assert_eq!((texts.len(), maker.tries.get(), farpane.ends()), (2, 2, 0));
}

/// The user starts Farpane once more while the message box is open, and that works.
#[gpui::test]
fn a_start_window_that_opens_after_all_takes_over(cx: &mut TestAppContext) {
    for given_up in [true, false] {
        let (farpane, maker) = Maker::start_broken(cx);
        farpane.open(A, None, cx);
        farpane.disk.trouble.set(Trouble::Replace);
        farpane.rename(A, "Studio", cx);
        leave_well(&farpane, A, cx);
        maker.broken.set(false);
        show(cx);
        assert_eq!(farpane.messages.is_open(), Some(Asks::YesOrNo));
        // Nothing ends any more, so nothing is given up.
        let which = if given_up { Answer::No } else { Answer::Yes };
        answer(&farpane, which, cx);
        assert!(farpane.is_unsaved(cx) && !farpane.is_done());
        farpane.disk.trouble.set(Trouble::None);
        with_home(&farpane, cx, |home, _, cx| home.save(cx));
        assert_eq!(farpane.saved(A).unwrap().name, "Studio");
        assert!(may_close(&farpane, cx));
        assert_eq!((farpane.ends(), maker.tries.get()), (1, 1));
    }
}

/// The same with start windows that do open. The user closes each of them, and never what
/// it tells.
#[gpui::test]
fn each_warning_brings_back_the_start_window_once(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.open(A, None, cx);
    close(&farpane, cx);
    farpane.lost_monitors(A, cx);
    farpane.lost_monitors(B, cx);
    leave_unlocked(&farpane, A, cx);
    for expected in ["try-a may not be locked", "bring try-a's", "bring try-b's"] {
        assert!(farpane.warning(cx).unwrap().contains(expected));
        assert!(!farpane.is_done());
        assert!(may_close(&farpane, cx));
    }
    assert!(cx.windows().is_empty());
    assert_eq!(farpane.ends(), 1);
}

/// The user gave up the last changes, and then a start window comes after all, as a Mac did
/// not say that it is locked. It has them still, and can save them.
#[gpui::test]
fn a_start_window_that_comes_back_can_save_again(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.open(A, None, cx);
    let leaving = farpane.leave(A, true, cx);
    farpane.disk.trouble.set(Trouble::Write);
    type_in(&farpane, NAME, "Studio", cx);
    assert!(!may_close(&farpane, cx) && asks(&farpane, cx));
    with_home(&farpane, cx, Home::close_unsaved);
    cx.run_until_parked();
    assert!(cx.windows().is_empty() && !farpane.is_done());
    farpane.verdict(leaving, Some(false), cx);
    farpane.disk.trouble.set(Trouble::None);
    with_home(&farpane, cx, |home, _, cx| home.save(cx));
    assert_eq!(farpane.saved(A).unwrap().name, "Studio");
    assert!(may_close(&farpane, cx));
    assert_eq!(farpane.ends(), 1);
}

/// A Mac opens while the start window still asks whether to close without the changes.
#[gpui::test]
fn changes_are_not_given_up_while_a_mac_is_open(cx: &mut TestAppContext) {
    let farpane = start(cx);
    farpane.disk.trouble.set(Trouble::Write);
    type_in(&farpane, NAME, "Studio", cx);
    assert!(!may_close(&farpane, cx) && asks(&farpane, cx));
    farpane.open(B, None, cx);
    with_home(&farpane, cx, Home::close_unsaved);
    cx.run_until_parked();
    farpane.disk.trouble.set(Trouble::None);
    leave_well(&farpane, B, cx);
    assert_eq!(farpane.saved(A).unwrap().name, "Studio");
    assert_eq!(farpane.ends(), 1);
}

fn type_password(farpane: &Farpane, password: &str, cx: &mut TestAppContext) {
    with_home(farpane, cx, |home, window, cx| {
        let fill = |field: &mut InputState, cx: &mut Context<InputState>| {
            field.set_value(password.to_owned(), window, cx);
        };
        home.fields.password.update(cx, fill);
    });
}

/// What is typed as the password, what the line has to tell about it, and whether one counts
/// as saved.
fn password_state(farpane: &Farpane, cx: &mut TestAppContext) -> (String, String, bool) {
    with_home(farpane, cx, |home, _, cx| {
        let typed = home.fields.password.read(cx).value().to_string();
        let problem = home
            .problem
            .as_ref()
            .map(|problem| problem.text.to_string());
        (typed, problem.unwrap_or_default(), home.has_password)
    })
}

/// What the start window signs in with now, once the keeper has said what it has to.
fn signing(farpane: &Farpane, cx: &mut TestAppContext) -> SignIn {
    let signing = with_home(farpane, cx, |home, window, cx| home.access(window, cx));
    let signing = signing.expect("there is something to sign in with");
    let Ok(sign_in) = gpui::block_on(signing) else {
        panic!("there is no password");
    };
    sign_in
}

/// The Mac lets the user in with that, also if it is only looked at.
fn sign_in_with(farpane: &Farpane, mac: &Mac, is_open: bool, cx: &mut TestAppContext) {
    let sign_in = signing(farpane, cx);
    with_home(farpane, cx, |home, window, cx| {
        home.accepted(mac, &sign_in, is_open, window, cx);
    });
}

/// The Mac let the user in, but the password cannot be kept. The user is told, and what was
/// typed stays as long as it is still needed.
#[gpui::test]
fn a_password_that_is_not_kept_is_told_about(cx: &mut TestAppContext) {
    for (file, is_open) in [(true, false), (true, true), (false, false), (false, true)] {
        let farpane = start(cx);
        with_home(&farpane, cx, |home, window, cx| {
            home.set_remember(true, window, cx)
        });
        type_password(&farpane, "made up", cx);
        let keeper = crate::vault::KEEPER_NAME;
        let refused = format!("The password could not be saved in {keeper}: made up");
        let expected = if file {
            farpane.disk.trouble.set(Trouble::Write);
            with_home(&farpane, cx, |home, _, cx| {
                home.change(cx, |mac| mac.sound ^= true)
            });
            "The password is not saved, as your changes could not be saved."
        } else {
            farpane.keeper.cannot_write.set(true);
            refused.as_str()
        };
        let mac = farpane.known(A, cx).unwrap();
        sign_in_with(&farpane, &mac, is_open, cx);
        let typed = if is_open { "" } else { "made up" };
        let state = password_state(&farpane, cx);
        assert_eq!(state, (typed.into(), expected.into(), false));
        assert!(farpane.keeper.all.borrow().is_empty());

        // Once all works again, the next sign-in is kept.
        farpane.disk.trouble.set(Trouble::None);
        farpane.keeper.cannot_write.set(false);
        type_password(&farpane, "made up", cx);
        with_home(&farpane, cx, |home, _, _| home.problem = None);
        sign_in_with(&farpane, &mac, is_open, cx);
        let state = password_state(&farpane, cx);
        assert_eq!(state, (String::new(), String::new(), true));
        assert_eq!(farpane.keeper.all.borrow().len(), 1);
    }
}

/// The user typed another login while the last one was tried.
#[gpui::test]
fn a_late_sign_in_leaves_the_new_login_alone(cx: &mut TestAppContext) {
    let farpane = start(cx);
    with_home(&farpane, cx, |home, window, cx| {
        home.set_remember(true, window, cx)
    });
    let asked = farpane.known(A, cx).unwrap();
    type_password(&farpane, "made up", cx);
    let sign_in = signing(&farpane, cx);
    type_in(&farpane, ADDRESS, "127.0.0.1:9", cx);
    // Also if the new password happens to be the same.
    for typed in ["another", "made up"] {
        type_password(&farpane, typed, cx);
        with_home(&farpane, cx, |home, window, cx| {
            home.accepted(&asked, &sign_in, false, window, cx);
        });
        let state = password_state(&farpane, cx);
        assert_eq!(state, (typed.into(), String::new(), false));
        assert!(farpane.keeper.all.borrow().is_empty());
    }
}

/// The user types something else while the Mac still answers. What is typed stays, and the
/// password from before is wrong by now, so nothing signs in with it again.
#[gpui::test]
fn an_old_password_is_gone_although_the_user_types_on(cx: &mut TestAppContext) {
    for (typed, is_gone, unreadable) in [
        ("", false, true),
        ("made up", false, true),
        ("another", true, true),
        ("another", true, false),
    ] {
        let farpane = start(cx);
        with_home(&farpane, cx, |home, window, cx| {
            home.set_remember(true, window, cx)
        });
        let mac = farpane.known(A, cx).unwrap();
        type_password(&farpane, "made up", cx);
        sign_in_with(&farpane, &mac, false, cx);
        type_password(&farpane, typed, cx);
        let sign_in = signing(&farpane, cx);
        type_password(&farpane, "not yet all", cx);
        farpane.keeper.cannot_read.set(unreadable);
        with_home(&farpane, cx, |home, window, cx| {
            home.accepted(&mac, &sign_in, false, window, cx);
        });
        farpane.keeper.cannot_read.set(false);
        let state = password_state(&farpane, cx);
        assert_eq!(state, ("not yet all".into(), String::new(), !is_gone));
        assert_eq!(farpane.keeper.all.borrow().is_empty(), is_gone);
    }
}

/// The line offers another try, and closing it does not make Farpane forget about it.
#[gpui::test]
fn a_password_that_is_still_there_is_told_about(cx: &mut TestAppContext) {
    let farpane = start(cx);
    with_home(&farpane, cx, |home, window, cx| {
        home.set_remember(true, window, cx)
    });
    let mac = farpane.known(A, cx).unwrap();
    type_password(&farpane, "made up", cx);
    sign_in_with(&farpane, &mac, false, cx);
    farpane.keeper.cannot_delete.set(true);
    with_home(&farpane, cx, |home, window, cx| home.delete(A, window, cx));
    let is_told = |cx: &TestAppContext| {
        let told = |running: &Running, _: &App| running.forget_problem().is_some();
        farpane.running.read_with(cx, told)
    };
    assert!(is_told(cx) && farpane.known(A, cx).is_none());
    with_home(&farpane, cx, |home, _, cx| {
        home.close_line(view::Closes::Forget, cx)
    });
    assert!(!is_told(cx));
    farpane.keeper.cannot_delete.set(false);
    farpane.running.update(cx, Running::forget_again);
    cx.run_until_parked();
    assert!(farpane.keeper.all.borrow().is_empty());
    wait(running::SAVE_AFTER * 2, cx);
    assert!(may_close(&farpane, cx) && farpane.is_done());
}

/// Which of the fields for a Mac has the keyboard.
fn field(farpane: &Farpane, cx: &mut TestAppContext) -> Option<&'static str> {
    with_home(farpane, cx, |home, window, cx| {
        let fields = [
            ("address", &home.fields.address),
            ("user", &home.fields.user),
            ("password", &home.fields.password),
        ];
        let mut fields = fields.into_iter();
        let found = fields.find(|(_, field)| field.focus_handle(cx).is_focused(window));
        found.map(|(name, _)| name)
    })
}

fn press(farpane: &Farpane, keys: &str, cx: &mut TestAppContext) {
    let (_, handle) = window(farpane, cx).expect("the start window is open");
    cx.simulate_keystrokes(handle, keys);
    cx.run_until_parked();
}

#[gpui::test]
fn a_new_mac_is_filled_in_by_keyboard_alone(cx: &mut TestAppContext) {
    let farpane = start(cx);
    with_home(&farpane, cx, |home, window, cx| home.add_new(window, cx));
    // Once around the window.
    let mut around = |keys: &str| {
        let mut way = vec![field(&farpane, cx)];
        while way.len() == 1 || way.last() != Some(&Some("address")) {
            assert!(way.len() < 40, "{keys} never comes back: {way:?}");
            press(&farpane, keys, cx);
            way.push(field(&farpane, cx));
        }
        way
    };
    let there = around("tab");
    let fields: Vec<_> = there.iter().flatten().copied().collect();
    assert_eq!(fields, ["address", "user", "password", "address"]);
    let mut back = around("shift-tab");
    back.reverse();
    assert_eq!(back, there);
}

/// A Farpane without a saved Mac, and its start window with what the command line says.
fn start_empty(args: &[&str], cx: &mut TestAppContext) -> Farpane {
    let farpane = Farpane::start(cx);
    farpane.running.update(cx, |running, cx| {
        running.delete(A, cx);
        running.delete(B, cx);
    });
    cx.update(|cx| open(given(args), cx));
    cx.run_until_parked();
    farpane
}

/// What the start window shows: the stage without a Mac, or the sign-in of a new one with
/// this address.
fn shows(farpane: &Farpane, cx: &mut TestAppContext) -> Option<String> {
    with_home(farpane, cx, |home, _, cx| {
        assert_eq!(home.adds(cx), !home.is_empty(cx));
        home.adds(cx).then(|| home.mac.address.clone())
    })
}

/// Press the button that has the keyboard, which takes the key once it comes up again.
fn press_button(farpane: &Farpane, cx: &mut TestAppContext) {
    press(farpane, "enter", cx);
    let (_, handle) = window(farpane, cx).unwrap();
    VisualTestContext::from_window(handle, cx).simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    cx.run_until_parked();
}

/// Go to this button by keyboard.
fn tab_to(farpane: &Farpane, button: fn(&Home) -> &FocusHandle, cx: &mut TestAppContext) {
    for _ in 0..30 {
        press(farpane, "tab", cx);
        if with_home(farpane, cx, |home, window, _| {
            button(home).is_focused(window)
        }) {
            return;
        }
    }
    panic!("the keyboard does not get to the button");
}

#[gpui::test]
fn all_settings_and_the_way_out_of_them_are_reached_by_keyboard(cx: &mut TestAppContext) {
    let farpane = start(cx);
    let is_open = |cx: &mut TestAppContext| with_home(&farpane, cx, |home, _, _| home.all);
    tab_to(&farpane, |home| &home.all_button, cx);
    press_button(&farpane, cx);
    assert!(is_open(cx));
    // The way out is where it begins, and around once.
    tab_to(&farpane, |home| &home.done_button, cx);
    press_button(&farpane, cx);
    assert!(!is_open(cx));

    with_home(&farpane, cx, |home, window, cx| {
        home.ask_to_delete(window, cx);
        window.blur(cx);
    });
    tab_to(&farpane, |home| &home.keep_button, cx);
    press_button(&farpane, cx);
    assert!(farpane.known(A, cx).is_some());
    with_home(&farpane, cx, |home, _, _| assert!(home.popover.is_none()));
}

#[gpui::test]
fn a_fresh_start_shows_the_stage_until_a_mac_is_added(cx: &mut TestAppContext) {
    let farpane = start_empty(&[], cx);
    assert_eq!(shows(&farpane, cx), None);
    assert_eq!(field(&farpane, cx), None);

    tab_to(&farpane, |home| &home.add_button, cx);
    press_button(&farpane, cx);
    assert_eq!(shows(&farpane, cx).as_deref(), Some(""));
    assert_eq!(field(&farpane, cx), Some("address"));

    // Nothing of it is left after going back.
    type_in(&farpane, ADDRESS, "127.0.0.1:9", cx);
    type_password(&farpane, "made up", cx);
    press(&farpane, "escape", cx);
    assert_eq!(shows(&farpane, cx), None);
    let is_at_add = |home: &mut Home, window: &mut Window, _: &mut Context<Home>| {
        home.add_button.is_focused(window)
    };
    assert!(with_home(&farpane, cx, is_at_add));
    assert_eq!(password_state(&farpane, cx).0, "");

    // One that was found nearby goes into the sign-in.
    with_home(&farpane, cx, |home, window, cx| {
        home.choose_nearby(("Studio".into(), "127.0.0.1:8".into()), window, cx);
    });
    assert_eq!(shows(&farpane, cx).as_deref(), Some("127.0.0.1:8"));
    assert_eq!(field(&farpane, cx), Some("user"));
    // It stays while its address is typed anew.
    type_in(&farpane, ADDRESS, "", cx);
    assert_eq!(shows(&farpane, cx).as_deref(), Some(""));
}

#[gpui::test]
fn a_mac_that_the_command_line_names_is_added_at_once(cx: &mut TestAppContext) {
    let farpane = start_empty(&["127.0.0.1:9"], cx);
    assert_eq!(shows(&farpane, cx).as_deref(), Some("127.0.0.1:9"));
    assert_eq!(field(&farpane, cx), Some("user"));
}

#[gpui::test]
fn the_stage_is_there_again_after_the_last_mac_was_deleted(cx: &mut TestAppContext) {
    let farpane = start(cx);
    // With another Mac to go to, Escape does not take away what is typed.
    with_home(&farpane, cx, |home, window, cx| home.add_new(window, cx));
    type_in(&farpane, ADDRESS, "127.0.0.1:9", cx);
    press(&farpane, "escape", cx);
    assert_eq!(shows(&farpane, cx).as_deref(), Some("127.0.0.1:9"));

    with_home(&farpane, cx, |home, window, cx| home.go_to(A, window, cx));
    for id in [A, B] {
        with_home(&farpane, cx, |home, window, cx| home.delete(id, window, cx));
    }
    assert_eq!(shows(&farpane, cx), None);
}

#[gpui::test]
fn escape_closes_what_a_button_opened_and_goes_back_to_that_button(cx: &mut TestAppContext) {
    // The check has a thread of its own.
    cx.executor().allow_parking();
    let farpane = start(cx);
    with_home(&farpane, cx, |home, window, cx| home.add_new(window, cx));
    type_in(&farpane, ADDRESS, "127.0.0.1:1", cx);
    let focused =
        |cx: &mut TestAppContext| with_home(&farpane, cx, |_, window, cx| window.focused(cx));
    let popover =
        |cx: &mut TestAppContext| with_home(&farpane, cx, |home, _, _| home.popover.clone());
    // From the address field, the first is Find Macs and the second Check connection.
    for opens in [Popover::Nearby, Popover::Check] {
        press(&farpane, "tab", cx);
        let button = focused(cx);
        assert!(button.is_some() && field(&farpane, cx).is_none());
        press_button(&farpane, cx);
        assert_eq!(popover(cx), Some(opens.clone()));
        // It does not leave what is open.
        for keys in ["tab", "tab", "tab", "shift-tab"] {
            press(&farpane, keys, cx);
            assert!(focused(cx) != button, "{opens:?}");
            assert_eq!(field(&farpane, cx), None, "{opens:?}");
        }
        press(&farpane, "escape", cx);
        assert_eq!(popover(cx), None, "{opens:?}");
        assert!(focused(cx) == button, "{opens:?}");
    }
}

/// Also with everything typed that a sign-in needs.
#[gpui::test]
fn a_check_sends_nothing_and_neither_saves_nor_signs_in(cx: &mut TestAppContext) {
    let farpane = start(cx);
    cx.executor().allow_parking();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let mac = thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        client.write_all(b"RFB 003.889\n").unwrap();
        let mut got = Vec::new();
        client.read_to_end(&mut got).unwrap();
        (listener, got)
    });
    with_home(&farpane, cx, |home, window, cx| home.add_new(window, cx));
    for (part, text) in [
        ("address", &*address),
        ("user", "alex"),
        ("password", "made up"),
    ] {
        for _ in 0..20 {
            if field(&farpane, cx) == Some(part) {
                break;
            }
            press(&farpane, "tab", cx);
        }
        assert_eq!(field(&farpane, cx), Some(part), "unreachable by Tab");
        let (_, handle) = window(&farpane, cx).unwrap();
        VisualTestContext::from_window(handle, cx).simulate_input(text);
    }
    with_home(&farpane, cx, |home, window, cx| {
        assert!(home.access(window, cx).is_some(), "it could sign in");
        home.open_check(window, cx);
    });
    // The check ends.
    wait_for(cx, |_| mac.is_finished());
    let (listener, got) = mac.join().unwrap();
    assert_eq!(got, b"");
    // Nor does it sign in afterwards, for which a session takes a second.
    listener.set_nonblocking(true).unwrap();
    for _ in 0..20 {
        wait(PATIENCE, cx);
        thread::sleep(Duration::from_millis(100));
        assert!(listener.accept().is_err(), "it connected again");
    }
    with_home(&farpane, cx, |home, _, cx| {
        assert!(!home.is_saved(cx) && home.attempt.is_none() && !home.is_looking());
        assert!(matches!(home.seen(), Screens::NotChecked));
    });
}

/// A Mac whose password is saved, shown in a start window that comes as the keeper is held.
fn shown_while_the_keeper_waits(cx: &mut TestAppContext) -> (Farpane, crate::vault::Hold) {
    let farpane = start(cx);
    with_home(&farpane, cx, |home, window, cx| {
        home.set_remember(true, window, cx)
    });
    let mac = farpane.known(A, cx).unwrap();
    type_password(&farpane, "made up", cx);
    sign_in_with(&farpane, &mac, false, cx);
    // Another Mac is open, so Farpane goes on.
    farpane.open(B, None, cx);
    // Still the one that the next start window shows.
    farpane.running.update(cx, |running, cx| {
        running.change(A, |mac| mac.last_connected = Some(u64::MAX), cx);
    });
    close(&farpane, cx);
    let hold = farpane.running.read_with(cx, |it, _| it.hold_passwords());
    hold.hold();
    show(cx);
    (farpane, hold)
}

fn release_all(hold: &crate::vault::Hold, cx: &mut TestAppContext) {
    while hold.waiting() > 0 {
        hold.release();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn the_window_shows_the_saved_password_once_the_keeper_says(cx: &mut TestAppContext) {
    let (farpane, hold) = shown_while_the_keeper_waits(cx);
    assert_eq!(hold.waiting(), 1);
    assert_eq!(password_state(&farpane, cx), ("".into(), "".into(), false));
    // With the password, it would go and look at a Mac that is not there, on a thread
    // of its own.
    with_home(&farpane, cx, |home, _, _| {
        assert!(std::mem::take(&mut home.look_when_found));
    });
    release_all(&hold, cx);
    assert_eq!(password_state(&farpane, cx), ("".into(), "".into(), true));
}

#[gpui::test]
fn the_window_takes_a_typed_password_while_the_keeper_waits(cx: &mut TestAppContext) {
    let (farpane, hold) = shown_while_the_keeper_waits(cx);
    let mac = farpane.known(A, cx).unwrap();
    // The rest of the window goes on.
    type_in(&farpane, NAME, "Studio", cx);
    assert_eq!(farpane.known(A, cx).unwrap().name, "Studio");
    type_password(&farpane, "another", cx);
    let sign_in = signing(&farpane, cx);
    assert_eq!(hold.waiting(), 1, "nothing was asked for beside the read");
    let mac = Mac {
        name: "Studio".into(),
        ..mac
    };
    with_home(&farpane, cx, |home, window, cx| {
        home.accepted(&mac, &sign_in, false, window, cx);
    });
    // Nothing is known yet, so what was typed stays.
    assert_eq!(password_state(&farpane, cx).0, "another");
    release_all(&hold, cx);
    assert_eq!(password_state(&farpane, cx), ("".into(), "".into(), true));
    let kept = farpane.keeper.all.borrow();
    assert!(
        kept.values()
            .any(|(_, secret)| secret.ends_with(b"another"))
    );
}

#[gpui::test]
fn a_late_answer_leaves_what_was_typed_since(cx: &mut TestAppContext) {
    let (farpane, hold) = shown_while_the_keeper_waits(cx);
    let mac = farpane.known(A, cx).unwrap();
    type_password(&farpane, "another", cx);
    let sign_in = signing(&farpane, cx);
    with_home(&farpane, cx, |home, window, cx| {
        home.accepted(&mac, &sign_in, false, window, cx);
    });
    type_password(&farpane, "typed since", cx);
    release_all(&hold, cx);
    assert_eq!(password_state(&farpane, cx).0, "typed since");
}

/// The attempt waits for the saved password, and the user types one instead.
#[gpui::test]
fn typing_a_password_gives_up_the_wait_for_the_saved_one(cx: &mut TestAppContext) {
    let (farpane, hold) = shown_while_the_keeper_waits(cx);
    with_home(&farpane, cx, |home, window, cx| {
        home.look_for_screens(window, cx);
        assert!(home.is_looking() && home.awaits_password);
    });
    with_home(&farpane, cx, |home, window, cx| {
        let password = home.fields.password.clone();
        password.update(cx, |field, cx| field.insert("made", window, cx));
    });
    with_home(&farpane, cx, |home, _, _| {
        assert!(!home.is_looking() && !home.awaits_password);
    });
    release_all(&hold, cx);
    with_home(&farpane, cx, |home, _, _| {
        assert!(!home.is_looking() && home.attempt.is_none());
    });
    assert_eq!(password_state(&farpane, cx).0, "made");
}
