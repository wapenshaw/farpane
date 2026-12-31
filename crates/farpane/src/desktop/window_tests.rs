//! How one session follows another, tested with windows that nobody sees and a scripted Mac.
//! What decides it is tested by itself in `lifecycle.rs`.

#[cfg(target_os = "linux")]
mod grab;

use std::cell::{Cell, RefCell};

use fake_mac::{Answer, Busy, Done, Fault, Script, Seen, listen_for};
use farpane_session::{Files, NoSound, Text};
use gpui::{TestAppContext, VisualTestContext, WindowHandle, point};

use super::clipboard::counted::{Counted, Fake};
use super::clipboard::picture::{self, ForClipboard};
use super::clipboard::{Found, Reading};
use super::*;
use crate::macs;
use crate::running;
use crate::running::tests::{A, Farpane, PATIENCE, close_window, wait, wait_for};
use crate::settings::clipboard::Clipboard;

/// The window of `try-a`, which is connected in Exact.
struct Connected {
    farpane: Farpane,
    mac: Busy,
    window: WindowHandle<Desktop>,
    /// Whether the Mac was to be locked, each time a session was left.
    left: Rc<RefCell<Vec<bool>>>,
}

fn connected(
    scripts: Vec<Script>,
    set: impl FnOnce(&mut Mac),
    cx: &mut TestAppContext,
) -> Connected {
    cx.executor().allow_parking();
    let farpane = Farpane::start(cx);
    // The start window does this first.
    let empty = cx.add_window(|window, cx| {
        theme::start(macs::Look::System, window, cx);
        gpui::Empty
    });
    empty
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    let mac = listen_for(scripts);
    let access = Access {
        address: mac.address.to_string().parse().unwrap(),
        user: fake_mac::USER.into(),
        password: fake_mac::PASSWORD.to_owned().into(),
        decoder: None,
    };
    farpane.running.update(cx, |running, cx| {
        let change = |saved: &mut Mac| {
            saved.address = mac.address.to_string();
            saved.sound = false;
            saved.use_picture(macs::Picture::Full);
            set(saved);
        };
        running.change(A, change, cx);
    });
    let saved = farpane.known(A, cx).unwrap();
    let link = Rc::new(RefCell::new(None));
    let (into, by, like) = (Rc::clone(&link), access.clone(), saved.clone());
    cx.spawn(async move |_| {
        *into.borrow_mut() = Some(by.connect_chosen(&like, None, true, |_| {}).await);
    })
    .detach();
    wait_for(cx, |_| link.borrow().is_some());
    let link = link.take().unwrap();
    let link = link.unwrap_or_else(|failure| panic!("{}", failure.why));
    let left = Rc::new(RefCell::new(Vec::new()));
    let (heard, tell) = (
        Rc::clone(&left),
        cx.update(|cx| running::told(A.into(), cx)),
    );
    let feed = Feed {
        link,
        access,
        mac: saved,
        known: None,
        drawing: Drawing::Tiles,
        tell: Rc::new(move |told, cx| {
            if let Told::Left { locks, .. } = &told {
                heard.borrow_mut().push(*locks);
            }
            tell(told, cx);
        }),
    };
    cx.update(|cx| open(feed, cx)).detach();
    cx.run_until_parked();
    let window = farpane.running.read_with(cx, |it, _| it.window_of(A));
    let window = window.unwrap().downcast::<Desktop>().unwrap();
    let connected = Connected {
        farpane,
        mac,
        window,
        left,
    };
    // It may be over by then already.
    connected.until(cx, |this| {
        this.takes_input() || this.mac.view_only || this.is_between_sessions()
    });
    connected
}

fn down(keys: &'static str, is_held: bool) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: gpui::Keystroke::parse(keys).unwrap(),
        is_held,
        prefer_character_input: false,
    }
}

fn is_retrying(this: &Desktop) -> bool {
    matches!(this.life.phase(), Phase::Retrying { .. })
}

impl Connected {
    fn with<R>(
        &self,
        cx: &mut TestAppContext,
        work: impl FnOnce(&mut Desktop, &mut Window, &mut Context<Desktop>) -> R,
    ) -> R {
        let done = self.window.update(cx, work).unwrap();
        cx.run_until_parked();
        done
    }

    fn until(&self, cx: &mut TestAppContext, holds: impl Fn(&Desktop) -> bool) {
        wait_for(cx, |cx| {
            self.window
                .read_with(cx, |this, _| holds(this))
                .is_ok_and(|holds| holds)
        });
    }
}

/// Has the window say that a file is on its way to the Mac.
fn copy_begins(this: &mut Desktop, job: u32, cx: &mut Context<Desktop>) {
    let began = Files::Began {
        job,
        to_mac: true,
        name: Text("film.mov".into()),
        items: 1,
    };
    this.files_event(began, cx);
    cx.notify();
}

/// Goes to the button that stops, and presses it with the keyboard. A button does its
/// work as the key goes up.
fn tab_and_enter(there: &Connected, cx: &mut TestAppContext) {
    let mut visual = VisualTestContext::from_window(there.window.into(), cx);
    visual.simulate_keystrokes("tab enter");
    let keystroke = Keystroke::parse("enter").unwrap();
    visual.simulate_event(KeyUpEvent { keystroke });
}

#[gpui::test]
fn leaving_or_changing_while_files_are_copied_asks_first(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::None, Fault::None]), |_| {}, cx);
    there.with(cx, |this, _, cx| copy_begins(this, 1, cx));
    // None of these does anything yet, and Escape or keeping on leaves all as it was.
    let asks: [fn(&mut Desktop, &mut Window, &mut Context<Desktop>); 3] = [
        |this, window, cx| this.disconnect(window, cx),
        |this, window, cx| assert!(!this.close_asked(window, cx)),
        |this, window, cx| this.choose_quality(macs::Quality::ALL[0], window, cx),
    ];
    for asks in asks {
        there.with(cx, asks);
        there.with(cx, |this, window, _| {
            assert!(this.is_asking() && !this.takes_input());
            assert!(
                !this.focus.is_focused(window),
                "the keyboard is on a button"
            );
        });
        assert!(there.is_there(cx));
        VisualTestContext::from_window(there.window.into(), cx).simulate_keystrokes("escape");
        there.with(cx, |this, window, _| {
            assert!(!this.is_asking() && this.takes_input());
            assert!(this.focus.is_focused(window) && this.is_copying());
        });
    }
    assert_eq!(there.picture(cx), macs::Picture::Full);
    there.stays_at(1, cx);

    // The button that stops has the keyboard after Tab.
    there.with(cx, |this, window, cx| this.disconnect(window, cx));
    tab_and_enter(&there, cx);
    wait_for(cx, |cx| !there.is_there(cx));
    assert_eq!(there.left.borrow().len(), 1);
}

#[gpui::test]
fn a_change_that_was_asked_about_stops_the_copies_first(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::None, Fault::None]), |_| {}, cx);
    there.with(cx, |this, window, cx| {
        copy_begins(this, 1, cx);
        this.use_standard(window, cx);
        assert!(this.is_asking() && this.mac.picture == macs::Picture::Full);
    });
    tab_and_enter(&there, cx);
    there.until(cx, |this| {
        this.takes_input() && this.mac.picture == macs::Picture::Standard
    });
    there.with(cx, |this, _, _| {
        assert!(!this.is_copying() && !this.is_asking())
    });
}

#[gpui::test]
fn the_question_goes_with_the_last_copy_and_nothing_else_happens(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::None]), |_| {}, cx);
    there.with(cx, |this, window, cx| {
        copy_begins(this, 1, cx);
        this.disconnect(window, cx);
    });
    there.with(cx, |this, _, cx| {
        let ended = Files::Ended {
            job: 1,
            stopped: false,
            place: None,
            why: None,
        };
        this.files_event(ended, cx);
        cx.notify();
    });
    there.with(cx, |this, window, _| {
        assert!(!this.is_asking() && this.takes_input());
        assert!(this.focus.is_focused(window));
    });
    assert!(there.is_there(cx) && there.left.borrow().is_empty());
}

/// Only watching stops the copies by itself, so there is nothing to ask.
#[gpui::test]
fn view_only_never_asks(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::None]), |_| {}, cx);
    there.with(cx, |this, window, cx| {
        copy_begins(this, 1, cx);
        this.toggle_view_only(window, cx);
        assert!(this.mac.view_only && !this.is_asking());
    });
}

#[gpui::test]
fn always_on_top_is_remembered_for_the_mac(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::None]), |_| {}, cx);
    let saved = |cx: &mut TestAppContext| there.farpane.known(A, cx).unwrap().on_top;
    for on_top in [true, false] {
        there.with(cx, |this, window, cx| this.toggle_on_top(window, cx));
        assert_eq!(saved(cx), on_top);
    }
}

/// The last session ends by itself just as the next one takes its place. That end came too
/// late to matter, so it must not start a countdown beside the session that opens.
#[gpui::test]
fn the_end_of_a_replaced_session_starts_nothing(cx: &mut TestAppContext) {
    let scripts = (0..4).map(|_| Script::default()).collect();
    let here = connected(scripts, |_| {}, cx);
    // As from Smooth to Smooth, which would need FFmpeg: a third connection holds the Mac
    // between the two.
    here.with(cx, |this, window, cx| {
        let made = Mode::HighPerformance(Some(VirtualDisplay::OPENING));
        let next = this.life.change("Exact", |_| {}, made, &mut this.mac);
        this.connect(next.unwrap(), window, cx);
    });
    here.until(cx, |this| this.holding.is_some());
    here.with(cx, |this, _, _| {
        let lost = Event::Ended {
            why: "The network was lost.".into(),
            again: true,
            by_mac: false,
            fault: None,
            cause: Cause::Other,
        };
        this.failures.try_send(lost).unwrap();
    });
    wait(MONITORS_AFTER, cx);
    wait_for(cx, |_| here.mac.taken() == 3);
    here.until(cx, Desktop::takes_input);
    // The countdown goes by the real clock.
    thread::sleep(Duration::from_millis(1200));
    wait(Duration::from_secs(1), cx);
    thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(here.mac.taken(), 3, "a session that works was replaced");
    assert!(here.with(cx, |this, _, _| this.takes_input()));
}

fn scripts<const N: usize>(faults: [Fault; N]) -> Vec<Script> {
    let script = |fault| Script {
        fault,
        ..Script::default()
    };
    faults.map(script).into()
}

/// Whether the Mac got the keys that lock it: Control, Command and Q.
fn was_locked(seen: &Seen) -> bool {
    seen.done.contains(&Done::Key(u32::from(b'q'), true))
}

impl Connected {
    /// Have the window change to Standard, as its menu does.
    fn change(&self, cx: &mut TestAppContext) {
        self.with(cx, |this, window, cx| {
            let standard = |mac: &mut Mac| mac.use_picture(macs::Picture::Standard);
            this.change("Standard", standard, window, cx);
        });
    }

    /// Close the window as the user does. False if it stays.
    fn leave(&self, cx: &mut TestAppContext) -> bool {
        let leaves = VisualTestContext::from_window(self.window.into(), cx).simulate_close();
        if leaves {
            close_window(self.window.into(), cx);
        }
        leaves
    }

    fn is_there(&self, cx: &TestAppContext) -> bool {
        self.window.read_with(cx, |_, _| ()).is_ok()
    }

    /// What this connection has seen, once it is over.
    fn seen<const N: usize>(&self) -> [Seen; N] {
        let mut all: Vec<_> = (0..N)
            .map(|_| self.mac.ended(PATIENCE).expect("the connection ended"))
            .collect();
        all.sort_by_key(|(number, _)| *number);
        let seen = all.into_iter().map(|(_, seen)| seen.unwrap_or_default());
        seen.collect::<Vec<_>>().try_into().unwrap()
    }

    /// Let the countdown go by, which follows the real clock, and see that nothing connects.
    fn stays_at(&self, count: usize, cx: &mut TestAppContext) {
        let until = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < until {
            wait(Duration::from_millis(250), cx);
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(self.mac.taken(), count, "connections");
    }

    fn picture(&self, cx: &mut TestAppContext) -> macs::Picture {
        self.with(cx, |this, _, _| this.mac.picture)
    }
}

/// The last session shows its picture and takes no input while the next one opens. Then that
/// one takes the input, once its picture is there. The Mac is locked only at the real end.
#[gpui::test]
fn another_quality_replaces_the_session(cx: &mut TestAppContext) {
    for locks in [true, false] {
        let there = connected(scripts([Fault::None; 2]), |mac| mac.lock_after = locks, cx);
        there.change(cx);
        there.with(cx, |this, _, _| {
            assert!(!this.takes_input() && !this.session.screen.is_closed());
            assert_eq!(this.session.mode, Mode::FullQuality);
        });
        there.until(cx, |this| this.session.mode == Mode::Standard);
        there.until(cx, Desktop::takes_input);
        assert_eq!(there.picture(cx), macs::Picture::Standard);
        assert!(there.leave(cx));
        let [first, second] = there.seen();
        assert!(!was_locked(&first), "another session followed it");
        assert_eq!(was_locked(&second), locks);
        assert_eq!((there.mac.taken(), there.left.take()), (2, vec![locks]));
    }
}

/// The session that there is goes on, and only what the change set is taken back.
#[gpui::test]
fn a_change_that_is_refused_leaves_the_session_as_it_was(cx: &mut TestAppContext) {
    let set = |mac: &mut Mac| mac.lock_after = true;
    let there = connected(scripts([Fault::None, Fault::RefusedResult]), set, cx);
    there.change(cx);
    there.with(cx, |this, _, _| this.mac.awake.keep ^= true);
    let was = there.farpane.known(A, cx).unwrap();
    there.until(cx, Desktop::takes_input);
    there.with(cx, |this, _, _| {
        assert_eq!(this.session.mode, Mode::FullQuality);
        assert_eq!(this.mac.picture, macs::Picture::Full);
        assert_ne!(this.mac.awake.keep, was.awake.keep);
        let why = this.silent.clone().unwrap().text;
        assert!(why.starts_with("Nothing was changed."), "{why}");
    });
    there.stays_at(2, cx);
    assert!(there.leave(cx));
    let [first, second] = there.seen();
    assert!(was_locked(&first) && !was_locked(&second));
}

/// Someone at the Mac ended the session, or refused to share. Nothing connects again, and
/// so nobody is asked again.
#[gpui::test]
fn what_someone_at_the_mac_decides_is_final(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::EndedThere]), |_| {}, cx);
    there.until(cx, |this| matches!(this.life.phase(), Phase::Ended { .. }));
    there.stays_at(1, cx);
    assert!(there.leave(cx));

    // A change does ask, and the answer is no.
    let refuses = Script {
        in_use: Some(vec![false]),
        ..Script::default()
    };
    let there = connected(vec![Script::default(), refuses], |_| {}, cx);
    there.change(cx);
    there.until(cx, Desktop::takes_input);
    there.stays_at(2, cx);
    assert_eq!(there.picture(cx), macs::Picture::Full);
    assert!(there.leave(cx));
    let [_, second] = there.seen();
    assert_eq!(second.requests.len(), 1, "they are asked once");
}

/// The network was lost. The next session comes by itself after a second, unless someone
/// would have to agree to it.
#[gpui::test]
fn a_lost_connection_is_made_again_without_asking_anyone(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::ResetSoon, Fault::None]), |_| {}, cx);
    there.until(cx, is_retrying);
    there.with(cx, |this, _, _| assert!(!this.takes_input()));
    thread::sleep(Duration::from_secs(1));
    wait(Duration::from_secs(1), cx);
    there.until(cx, Desktop::takes_input);
    there.stays_at(2, cx);
    assert!(there.leave(cx));

    let in_use = Script {
        in_use: Some(vec![true]),
        ..Script::default()
    };
    let [lost, _] = [Fault::ResetSoon, Fault::None].map(|fault| Script {
        fault,
        ..Script::default()
    });
    let there = connected(vec![lost, in_use], |_| {}, cx);
    there.until(cx, is_retrying);
    thread::sleep(Duration::from_secs(1));
    wait(Duration::from_secs(1), cx);
    there.until(cx, |this| matches!(this.life.phase(), Phase::Ended { .. }));
    there.stays_at(2, cx);
    let [_, second] = there.seen();
    assert_eq!((second.requests.len(), second.started), (0, false));
    assert!(there.leave(cx));
}

/// A real Mac ignores keys and clicks for a while after signing in. They wait for it, and
/// the window says so once there are any.
#[gpui::test]
fn what_is_typed_before_the_mac_listens_arrives_once_it_does(cx: &mut TestAppContext) {
    let after = Duration::from_millis(1500);
    macs::INPUT_AFTER.set(after);
    let here = connected(scripts([Fault::None]), |_| {}, cx);
    let says = |cx: &mut TestAppContext| {
        here.with(cx, |this, _, _| {
            let mut all = this.says().into_iter();
            all.any(|(id, _)| id == "changing".into())
        })
    };
    let types = |key: &str, cx: &mut TestAppContext| {
        here.with(cx, |this, _, cx| {
            this.send(Input::Text(key.into()), cx);
            this.keeps_input()
        })
    };
    assert!(!says(cx));
    assert!(types("a", cx) && types("b", cx));
    assert!(says(cx));
    here.until(cx, |this| !this.keeps_input());
    // The clock of the tests stands still.
    wait(after, cx);
    assert!(!types("c", cx) && !says(cx));
    here.leave(cx);
    let [seen] = here.seen();
    let down = seen.done.iter().filter_map(|done| match done {
        Done::Key(key, true) => char::from_u32(*key),
        _ => None,
    });
    assert_eq!(down.collect::<String>(), "abc");
}

/// The user leaves while the next session opens and the last one still runs. That one locks
/// the Mac, or not, and the other never does.
#[gpui::test]
fn leaving_during_a_change_goes_by_the_session_there_is(cx: &mut TestAppContext) {
    for (lock_after, view_only) in [(true, false), (false, false), (true, true)] {
        let set = |mac: &mut Mac| (mac.lock_after, mac.view_only) = (lock_after, view_only);
        // The second signs in and never goes on.
        let there = connected(scripts([Fault::None, Fault::NoKey]), set, cx);
        there.change(cx);
        wait_for(cx, |_| there.mac.taken() == 2);
        assert!(there.leave(cx), "it does not have to wait");
        let [first, second] = there.seen();
        let locks = lock_after && !view_only;
        assert_eq!((was_locked(&first), was_locked(&second)), (locks, false));
        assert_eq!(there.left.take(), [locks]);
        assert_eq!(there.farpane.warning(cx), None);
    }
}

/// The user leaves while there is no session. To lock the Mac takes one more, for which the
/// window stays, unless they leave again.
#[gpui::test]
fn leaving_without_a_session_waits_for_one_that_locks(cx: &mut TestAppContext) {
    for (lock_after, view_only) in [(true, false), (false, false), (true, true)] {
        let set = |mac: &mut Mac| (mac.lock_after, mac.view_only) = (lock_after, view_only);
        let there = connected(scripts([Fault::ResetSoon, Fault::None]), set, cx);
        there.until(cx, is_retrying);
        let locks = lock_after && !view_only;
        assert_eq!(there.leave(cx), !locks);
        assert_eq!(there.is_there(cx), locks);
        if locks {
            // At once, without the rest of the countdown.
            wait(Duration::from_millis(250), cx);
            wait_for(cx, |cx| !there.is_there(cx));
            let [_, second] = there.seen();
            assert!(was_locked(&second));
        }
        there.stays_at(1 + usize::from(locks), cx);
        assert_eq!(there.left.take(), [locks]);
    }
    // Leaving once more does not wait, and the user hears that the Mac is not locked.
    let set = |mac: &mut Mac| mac.lock_after = true;
    let there = connected(scripts([Fault::ResetSoon, Fault::NoKey]), set, cx);
    there.until(cx, is_retrying);
    assert!(!there.leave(cx));
    wait(Duration::from_millis(250), cx);
    wait_for(cx, |_| there.mac.taken() == 2);
    assert!(there.leave(cx));
    wait_for(cx, |cx| there.farpane.warning(cx).is_some());
    let [_, second] = there.seen();
    assert!(!was_locked(&second));
}

/// The Mac's display went to sleep before a change that did not work out.
#[gpui::test]
fn a_mac_that_sleeps_is_still_said_to_after_a_change_that_failed(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::None, Fault::RefusedResult]), |_| {}, cx);
    let asleep = |there: &Connected, asleep, cx: &mut TestAppContext| {
        there.with(cx, |this, _, _| {
            this.failures.try_send(Event::Asleep(asleep)).unwrap();
        });
        there.with(cx, |this, _, _| this.life.asleep)
    };
    assert!(asleep(&there, true, cx));
    there.change(cx);
    there.until(cx, |this| this.silent.is_some());
    assert!(there.with(cx, |this, _, _| this.life.asleep));
    assert!(!asleep(&there, false, cx));
    assert!(there.leave(cx));
}

/// The title bar and the margins of a window that draws its own frame take room from the
/// picture, and the pointer has to be read where the picture is now drawn.
#[gpui::test]
fn a_click_lands_on_the_pixel_that_is_drawn_there_below_a_title_bar_of_our_own(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_global(crate::frame::Framed(true)));
    // Large pixels of the Mac, so that no rounding decides which one is meant.
    let large = |mac: &mut Mac| mac.view.zoom = crate::settings::view::Zoom::Percent(400);
    let there = connected(scripts([Fault::None]), large, cx);
    there.until(cx, |this| {
        this.shown.lock().expect("no holder panics").picture.0 > 0
    });
    let (room, shown, scale) = there.with(cx, |this, window, _| {
        let shown = *this.shown.lock().expect("no holder panics");
        (this.room(window), shown, window.scale_factor())
    });
    assert!(room.origin.y >= px(frame::BAR) && room.origin.x > px(0.0));
    assert_eq!(
        shown.at.1,
        (f32::from(room.origin.y) * scale).round() as u32
    );
    let view = shown.view().expect("it is drawn");
    let target = (20_u16, 10_u16);
    // The middle of that pixel, where the window has it.
    let along = |at: u32, origin: f32, pixel: u16| {
        px((at as f32 + origin + (f32::from(pixel) + 0.5) * view.scale) / scale)
    };
    let spot = point(
        along(shown.at.0, view.origin.0, target.0),
        along(shown.at.1, view.origin.1, target.1),
    );
    let mut visual = VisualTestContext::from_window(there.window.into(), cx);
    visual.simulate_click(spot, gpui::Modifiers::none());
    // In the margin below the picture it is for the window.
    let margin = point(room.center().x, room.bottom() + px(2.0));
    visual.simulate_click(margin, gpui::Modifiers::none());
    assert!(there.leave(cx));
    let [seen] = there.seen();
    let presses = seen.done.iter().filter_map(|done| match done {
        Done::Buttons(1, _, at) => Some(*at),
        _ => None,
    });
    assert_eq!(presses.collect::<Vec<_>>(), [target]);
}

#[gpui::test]
fn no_connection_is_made_for_sound_that_nothing_could_play(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::None; 2]), |_| {}, cx);
    cx.update(|cx| cx.set_global(crate::speaker::Speaker(Err(NoSound::Output))));
    there.change(cx);
    there.until(cx, |this| this.session.mode == Mode::Standard);
    there.with(cx, |this, _, cx| {
        this.mac.sound = true;
        this.follow_sound(cx);
        assert!(this.sound.observed().is_none() && this.sound.missing().is_none());
        assert!(this.mac.sound, "it stays saved");
    });
    assert!(there.leave(cx));
}

/// It is chosen in the start window, while this one is open.
#[gpui::test]
fn the_decoder_that_is_chosen_counts_from_the_next_connection(cx: &mut TestAppContext) {
    use crate::macs::Decoder;
    use crate::running::Running;

    // One that is replaced, one after it, and one that only brings the sound.
    let there = connected(scripts([Fault::None; 3]), |_| {}, cx);
    let choose = |decoder: Decoder, cx: &mut TestAppContext| {
        let set = |running: &mut Running, cx: &mut Context<Running>| {
            running.set(|store| store.decoder = decoder, cx);
        };
        there.farpane.running.update(cx, set);
    };
    let decoder = |cx: &mut TestAppContext| there.with(cx, |this, _, _| this.access.decoder);
    choose(Decoder::Software, cx);
    assert_eq!(decoder(cx), None);
    there.change(cx);
    there.until(cx, |this| this.session.mode == Mode::Standard);
    assert_eq!(decoder(cx), Decoder::Software.route());

    choose(Decoder::Intel, cx);
    cx.update(|cx| cx.set_global(crate::speaker::Speaker(Ok(()))));
    there.with(cx, |this, _, cx| {
        this.mac.sound = true;
        this.follow_sound(cx);
    });
    assert_eq!(decoder(cx), Decoder::Intel.route());
    assert!(there.leave(cx));
}

/// The keeper answers late, when the user has clicked or gone elsewhere: nothing is typed
/// then. Without that, the password is typed.
#[gpui::test]
fn a_late_password_is_only_typed_if_nothing_stopped_it(cx: &mut TestAppContext) {
    for stopped in [true, false] {
        let set = |mac: &mut Mac| (mac.remember, mac.lock_after) = (true, false);
        let there = connected(scripts([Fault::None]), set, cx);
        let saved = there.farpane.known(A, cx).unwrap();
        let kept = there.farpane.running.update(cx, |running, cx| {
            running.keep_password(&saved, "zzz", true, cx)
        });
        cx.run_until_parked();
        assert_eq!(kept.try_recv(), Ok(Ok(())));
        let running = &there.farpane.running;
        let hold = running.read_with(cx, |it, _| it.hold_passwords());
        hold.hold();
        there.with(cx, |this, window, cx| {
            window.activate_window();
            this.ask_password();
            this.type_saved_password(window, cx);
        });
        assert_eq!(hold.waiting(), 1);
        if stopped {
            there.with(cx, |this, _, _| this.stop_typing());
        }
        while hold.waiting() > 0 {
            hold.release();
            cx.run_until_parked();
        }
        for _ in 0..20 {
            wait(Duration::from_millis(100), cx);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(there.leave(cx));
        let [seen] = there.seen();
        let typed = seen.done.contains(&Done::Key(u32::from(b'z'), true));
        assert_eq!(typed, !stopped);
    }
}

/// The whole policy against the scripted Mac, with a clipboard that tells of no copy.
#[gpui::test]
fn text_goes_both_ways_and_only_as_it_may(cx: &mut TestAppContext) {
    let mut script = Script::default();
    script.board.text = Some("from the Mac".into());
    script.board.changed = true;
    let there = connected(vec![script], |_| {}, cx);
    let board = Fake::default();
    board.copy("there before the user allowed it");
    let own = board.clone();
    there.with(cx, move |this, _, cx| {
        this.clipboard.system = clipboard::Here(Box::new(Counted::new(own)));
        this.clipboard_focus(true, cx);
        this.clipboard_share(&Clipboard::shares(true, true), cx);
    });
    wait_for(cx, |_| board.has_from_mac("from the Mac"));

    // A moment passes before what was copied elsewhere can be read.
    let back = |cx: &mut TestAppContext| {
        there.with(cx, |this, _, cx| this.clipboard_focus(true, cx));
        wait(clipboard::SETTLES, cx);
    };
    let away_and_back = |cx: &mut TestAppContext, copy: &str| {
        there.with(cx, |this, _, cx| this.clipboard_focus(false, cx));
        board.copy(copy);
        back(cx);
    };
    let paste = |cx: &mut TestAppContext| {
        there.with(cx, |this, window, cx| {
            this.focus.focus(window, cx);
            this.key_down(&down("ctrl-v", false), window, cx);
        });
    };
    // Coming back with the Mac's own text sends nothing.
    back(cx);
    away_and_back(cx, "copied elsewhere");
    board.copy("copied while the window had the focus");
    paste(cx);

    // A gap without the focus: what was copied by its end stays here.
    there.with(cx, |this, _, cx| this.clipboard_focus(false, cx));
    board.copy("copied in the gap");
    there.with(cx, |this, _, cx| this.clipboard_start_over(cx));
    back(cx);
    away_and_back(cx, "copied after the gap");

    there.with(cx, |this, _, cx| {
        this.clipboard_share(&Clipboard::shares(false, false), cx);
    });
    away_and_back(cx, "not shared");
    paste(cx);

    there.with(cx, |this, _, cx| {
        this.clipboard_share(&Clipboard::shares(true, false), cx);
    });
    away_and_back(cx, "the last one");

    assert!(there.leave(cx));
    let [seen] = there.seen();
    let sent: Vec<&str> = seen.texts.iter().map(String::as_str).collect();
    // The texts are the test's own, so they may be shown.
    assert_eq!(
        sent,
        [
            "copied elsewhere",
            "copied while the window had the focus",
            "copied after the gap",
            "the last one",
        ]
    );
}

/// Where no copy is told of, a screenshot goes with the paste after it. The Mac's
/// picture cannot be put on such a clipboard, and the panel says so.
#[gpui::test]
fn without_a_way_to_write_a_picture_one_still_goes_to_the_mac(cx: &mut TestAppContext) {
    let mut script = Script::default();
    script.board.picture = Some(("public.png", picture::sample()));
    script.board.changed = true;
    let there = connected(vec![script], |_| {}, cx);
    let board = Fake::default();
    board.copy("there before");
    let own = board.clone();
    there.with(cx, move |this, window, cx| {
        this.clipboard.system = clipboard::Here(Box::new(Counted::new(own)));
        this.clipboard_focus(true, cx);
        this.clipboard_share_pictures(true, cx);
        this.clipboard_share(&Clipboard::shares(true, true), cx);
        this.focus.focus(window, cx);
    });
    wait(clipboard::SETTLES, cx);
    wait_for(cx, |cx| {
        there.with(cx, |this, _, _| this.clipboard_left_out().0)
    });
    assert!(board.has_own("there before"));

    let screenshot = [picture::sample(), vec![0]].concat();
    board.copy_picture(screenshot.clone());
    there.press("ctrl-v", cx);
    cx.run_until_parked();
    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert!(seen.pictures == [screenshot]);
    assert!(seen.pictures_after[0] <= downs(&seen, V)[0]);
}

/// Also below a note of two lines. Smooth has one line more, which is why the lowest window
/// here is lower by one line than the start window can be.
#[gpui::test]
fn no_setting_has_to_be_scrolled_to_in_a_low_window(cx: &mut TestAppContext) {
    let there = connected(scripts([Fault::None]), |_| {}, cx);
    there.with(cx, |this, _, cx| {
        this.turn_panel(cx);
        this.clipboard_leave_out(clipboard::BAD_PICTURE, cx);
    });
    let mut lines = Vec::new();
    for high in [900.0, 661.0, 521.0, 489.0] {
        VisualTestContext::from_window(there.window.into(), cx)
            .simulate_resize(size(px(1064.0), px(high)));
        // What was measured in one frame counts in the next.
        for _ in 0..3 {
            there.with(cx, |_, window, _| window.refresh());
        }
        let (first, last) = there.with(cx, |this, _, _| this.panel.first_and_last());
        assert!(f32::from(last.bottom()) <= high - 16.0, "{high}: {last:?}");
        assert!(first.top() > BAR_TOP + BAR_HEIGHT, "{high}: {first:?}");
        lines.push(f32::from(last.size.height));
    }
    assert_eq!(lines[0], crate::parts::TALL);
    assert!(
        lines.is_sorted_by(|a, b| a >= b) && lines[3] >= 32.0,
        "{lines:?}"
    );
}

/// A copy that the Mac marks as secret leaves this PC's clipboard as it was, and the
/// panel says so until another copy is used.
#[gpui::test]
fn a_secret_copy_of_the_mac_is_thrown_away_and_the_panel_says_so(cx: &mut TestAppContext) {
    let mut script = Script::default();
    script.board.text = Some("a password".into());
    script.board.changed = true;
    script.board.answer = Answer::Secret;
    let there = connected(vec![script], |_| {}, cx);
    let board = Fake::default();
    board.copy("copied here before");
    let own = board.clone();
    there.with(cx, move |this, _, cx| {
        this.clipboard.system = clipboard::Here(Box::new(Counted::new(own)));
        this.clipboard_focus(true, cx);
        this.clipboard_share(&Clipboard::shares(true, true), cx);
    });
    wait_for(cx, |cx| {
        there.with(cx, |this, _, _| this.clipboard_left_out()) == (true, clipboard::SECRET)
    });
    assert!(board.has_own("copied here before"));

    there.with(cx, |this, _, cx| this.clipboard_focus(false, cx));
    board.copy("copied here afterwards");
    there.with(cx, |this, _, cx| this.clipboard_focus(true, cx));
    wait(clipboard::SETTLES, cx);
    assert!(!there.with(cx, |this, _, _| this.clipboard_left_out().0));
    assert!(there.leave(cx));
}

/// A clipboard like Windows': it numbers its copies and is read in the background,
/// and each read waits until the test answers it.
#[derive(Clone, Default)]
struct Slow {
    number: Rc<Cell<u32>>,
    asked: Rc<RefCell<Vec<Sender<Found>>>>,
    /// The pictures that were put there.
    written: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl clipboard::System for Slow {
    fn sequence(&mut self, _: &mut App) -> u32 {
        self.number.get()
    }

    fn read(&mut self, _: bool, cx: &mut App) -> Reading {
        let (answer, answered) = async_channel::bounded(1);
        self.asked.borrow_mut().push(answer);
        let found = async move { answered.recv().await.unwrap_or(Found::Nothing) };
        Reading::Later(cx.background_spawn(found))
    }

    fn write(&mut self, _: &str, _: Option<u32>, _: &mut App) -> Option<u32> {
        None
    }

    fn write_picture(
        &mut self,
        picture: &ForClipboard,
        expected: Option<u32>,
        _: &mut App,
    ) -> Option<u32> {
        if expected != Some(self.number.get()) {
            return None;
        }
        self.written.borrow_mut().push(picture.png.clone());
        self.copy();
        Some(self.number.get())
    }

    fn takes_pictures(&self) -> bool {
        true
    }

    fn sees_unfocused(&self) -> bool {
        true
    }
}

impl Slow {
    /// The user copies something, which Farpane has not been told of yet.
    fn copy(&self) {
        self.number.set(self.number.get() + 1);
    }

    /// The oldest read that waits is done.
    fn answer(&self, found: Found, cx: &mut TestAppContext) {
        self.answer_at(0, found, cx);
    }

    fn answer_at(&self, index: usize, found: Found, cx: &mut TestAppContext) {
        self.asked
            .borrow_mut()
            .remove(index)
            .try_send(found)
            .unwrap();
        cx.run_until_parked();
    }

    fn waiting(&self) -> usize {
        self.asked.borrow().len()
    }
}

const COMMAND: u32 = 0xffeb;
const CONTROL: u32 = 0xffe3;
const RETURN: u32 = 0xff0d;
const V: u32 = b'v' as u32;

/// A connected window with the focus, whose text may go to the Mac from a slow clipboard.
fn pasting(cx: &mut TestAppContext) -> (Connected, Slow) {
    let there = connected(vec![Script::default()], |_| {}, cx);
    let slow = Slow::default();
    let own = slow.clone();
    there.with(cx, move |this, window, cx| {
        this.clipboard.system = clipboard::Here(Box::new(own));
        this.clipboard_focus(true, cx);
        this.clipboard_share(&Clipboard::shares(true, false), cx);
        this.focus.focus(window, cx);
    });
    (there, slow)
}

impl Connected {
    /// Press a shortcut and let go of all of it.
    fn press(&self, keys: &'static str, cx: &mut TestAppContext) {
        self.with(cx, |this, window, cx| {
            let down = down(keys, false);
            this.key_down(&down, window, cx);
            let keystroke = down.keystroke;
            this.key_up(&KeyUpEvent { keystroke }, cx);
            this.send(Input::Modifiers(Default::default()), cx);
        });
    }

    fn says(&self, cx: &mut TestAppContext) -> Option<SharedString> {
        self.with(cx, |this, _, _| Some(this.silent.clone()?.text))
    }
}

/// The keys that went down on the Mac, apart from those held with others, and whether
/// each thing that went down came up again.
fn pressed(seen: &Seen) -> Vec<u32> {
    let mut held = Vec::new();
    let mut pressed = Vec::new();
    for done in &seen.done {
        match *done {
            Done::Key(key, true) => {
                held.push(key);
                if key == V || key == RETURN {
                    pressed.push(key);
                }
            }
            Done::Key(key, false) => held.retain(|&one| one != key),
            _ => {}
        }
    }
    assert!(held.is_empty(), "keys stay pressed: {held:x?}");
    pressed
}

/// Where in `done` the key went down, each time.
fn downs(seen: &Seen, key: u32) -> Vec<usize> {
    let all = seen.done.iter().enumerate();
    all.filter(|(_, done)| **done == Done::Key(key, true))
        .map(|(at, _)| at)
        .collect()
}

#[gpui::test]
fn a_paste_waits_for_its_text_and_what_follows_waits_behind_it(cx: &mut TestAppContext) {
    let (there, slow) = pasting(cx);
    slow.copy();
    there.press("ctrl-v", cx);
    there.press("enter", cx);
    assert_eq!(
        slow.waiting(),
        1,
        "the paste read it, without word of the copy"
    );
    slow.answer(Found::Text("new".into()), cx);

    // Nothing new to send, so these go without a wait.
    there.press("ctrl-v", cx);
    assert_eq!(slow.waiting(), 0);

    // A terminal's Ctrl+V does not paste on the Mac, and does not wait either. The
    // Windows key with V does.
    there.with(cx, |this, _, _| {
        this.mac.keys.preset = crate::settings::keys::Preset::Mac;
        this.send_ctrl_through();
    });
    slow.copy();
    there.press("ctrl-v", cx);
    there.press("cmd-v", cx);
    slow.answer(Found::Text("newer".into()), cx);

    // Not shared: nothing is read, and nothing waits.
    there.with(cx, |this, _, cx| {
        this.clipboard_share(&Clipboard::shares(false, false), cx);
    });
    slow.copy();
    there.press("cmd-v", cx);
    assert_eq!(slow.waiting(), 0);

    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert_eq!(pressed(&seen), [V, RETURN, V, V, V, V]);
    assert_eq!(seen.texts, ["new", "newer"]);
    let v = downs(&seen, V);
    assert!(seen.texts_after[0] <= v[0], "the text came after the paste");
    // Control+V of the terminal went before the text, Command+V after it.
    assert!(v[2] < seen.texts_after[1] && seen.texts_after[1] <= v[3]);
    assert!(downs(&seen, CONTROL)[0] < v[2]);
    assert!(downs(&seen, COMMAND).len() >= 3);
}

#[gpui::test]
fn a_paste_whose_text_does_not_come_pastes_nothing_and_says_so(cx: &mut TestAppContext) {
    let (there, slow) = pasting(cx);
    slow.copy();
    there.press("ctrl-v", cx);
    there.press("enter", cx);
    wait(clipboard::PASTE_WAITS, cx);
    assert_eq!(there.says(cx).as_deref(), Some(clipboard::LATE));
    // It comes after all, and the next paste goes at once.
    slow.answer(Found::Text("late".into()), cx);
    there.press("ctrl-v", cx);

    // Another program holds the clipboard, so it is read again for the next paste.
    there.with(cx, |this, _, _| this.silent = None);
    slow.copy();
    there.press("ctrl-v", cx);
    slow.answer(Found::Unread, cx);
    assert_eq!(there.says(cx).as_deref(), Some(clipboard::LATE));
    there.press("ctrl-v", cx);
    slow.answer(Found::Text("at last".into()), cx);

    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert_eq!(pressed(&seen), [V, V]);
    assert_eq!(seen.texts, ["late", "at last"]);
    assert!(seen.texts_after[1] <= downs(&seen, V)[1]);
}

/// The second shortcut sees a new copy before the first read finishes. Only the
/// second paste may go, whichever read finishes first.
#[gpui::test]
fn a_new_copy_cancels_only_the_paste_of_the_old_one(cx: &mut TestAppContext) {
    let (there, slow) = pasting(cx);
    there.with(cx, |this, _, cx| this.clipboard_share_pictures(true, cx));
    let picture = picture::sample();
    for newer_first in [false, true] {
        slow.copy();
        there.press("ctrl-v", cx);
        there.press("enter", cx);
        slow.copy();
        there.press("ctrl-v", cx);
        assert_eq!(slow.waiting(), 2);
        if newer_first {
            slow.answer_at(1, Found::Picture(picture.clone()), cx);
            slow.answer(Found::Picture([picture.clone(), vec![0]].concat()), cx);
        } else {
            slow.answer(Found::Text("first".into()), cx);
            slow.answer(Found::Text("second".into()), cx);
        }
        // The first was dropped, also if the second has gone.
        assert_eq!(there.says(cx).as_deref(), Some(clipboard::CHANGED));
    }
    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert_eq!(pressed(&seen), [V, V]);
    assert_eq!(seen.texts, ["second"]);
    assert_eq!(seen.pictures, [picture]);
    let v = downs(&seen, V);
    assert!(seen.texts_after[0] <= v[0]);
    assert!(v[0] < seen.pictures_after[0] && seen.pictures_after[0] <= v[1]);
}

/// A new copy can be noticed by the listener or only when the old read finishes.
/// Neither case gives the new text the paste and Return meant for a password.
#[gpui::test]
fn a_copy_that_replaces_a_secret_is_never_pasted_by_the_old_shortcut(cx: &mut TestAppContext) {
    let (there, slow) = pasting(cx);
    for notified in [true, false] {
        slow.copy();
        there.press("ctrl-v", cx);
        there.press("enter", cx);
        slow.copy();
        if notified {
            there.with(cx, |this, _, cx| this.clipboard_look(cx));
        }
        slow.answer(Found::Secret, cx);
        assert_eq!(slow.waiting(), 1);
        slow.answer(Found::Text("another copy".into()), cx);
        assert_eq!(there.says(cx).as_deref(), Some(clipboard::CHANGED));
        there.with(cx, |this, _, cx| {
            assert!(!this.clipboard_before_paste(true, true, cx), "held V");
        });
    }
    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert!(pressed(&seen).is_empty());
    assert_eq!(seen.texts, ["another copy", "another copy"]);
}

/// Each time, what waited is never sent, also when the text comes later.
#[gpui::test]
fn a_paste_is_dropped_with_the_focus_or_the_session(cx: &mut TestAppContext) {
    let (there, slow) = pasting(cx);
    slow.copy();
    there.press("ctrl-v", cx);
    // As the window does when it loses the focus.
    there.with(cx, |this, _, cx| {
        this.let_go();
        this.clipboard_focus(false, cx);
    });
    slow.answer(Found::Text("first".into()), cx);
    // The copy was not sent, so it is read again with the focus.
    there.with(cx, |this, _, cx| this.clipboard_focus(true, cx));
    assert_eq!(slow.waiting(), 1);
    slow.answer(Found::Text("first".into()), cx);

    slow.copy();
    there.press("ctrl-v", cx);
    // As when another session takes over.
    there.with(cx, |this, _, cx| this.clipboard_adopt(cx));
    slow.answer(Found::Text("second".into()), cx);
    wait(clipboard::PASTE_WAITS, cx);
    assert_eq!(there.says(cx), None);

    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert_eq!(pressed(&seen), Vec::<u32>::new());
    assert_eq!(seen.texts, ["first"]);
}

/// The Mac's screenshot comes to this PC and one of this PC goes to the Mac, only
/// once the switch is on. A paste waits for the picture as for text.
#[gpui::test]
fn pictures_go_both_ways_once_they_are_switched_on(cx: &mut TestAppContext) {
    let mac_has = picture::sample();
    let mut script = Script::default();
    script.board.picture = Some(("public.png", mac_has.clone()));
    script.board.changed = true;
    let there = connected(vec![script], |_| {}, cx);
    let slow = Slow::default();
    let own = slow.clone();
    there.with(cx, move |this, window, cx| {
        this.clipboard.system = clipboard::Here(Box::new(own));
        this.clipboard_focus(true, cx);
        this.clipboard_share(&Clipboard::shares(true, true), cx);
        this.focus.focus(window, cx);
    });
    // The Mac's change comes after a moment, and with the switch off its picture
    // goes nowhere.
    thread::sleep(Duration::from_millis(1500));
    cx.run_until_parked();
    assert!(slow.written.borrow().is_empty());

    there.with(cx, |this, _, cx| this.clipboard_share_pictures(true, cx));
    // Switching it on starts over, so nothing is expected until a change is told.
    there.with(cx, |this, _, cx| {
        this.clipboard_changed(cx);
        this.session.ask_for_clipboard();
    });
    wait_for(cx, |_| !slow.written.borrow().is_empty());
    assert!(slow.written.borrow()[0] == mac_has);

    let screenshot = [picture::sample(), vec![0]].concat();
    slow.copy();
    there.press("ctrl-v", cx);
    slow.answer(Found::Picture(screenshot.clone()), cx);

    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert_eq!(pressed(&seen), [V]);
    assert_eq!(seen.pictures.len(), 1);
    assert!(seen.pictures[0] == screenshot);
    assert!(seen.pictures_after[0] <= downs(&seen, V)[0]);
    assert!(seen.texts.is_empty());
}

/// A picture of the Mac is made ready in the background. It is not written if what is
/// shared, or the session, changed meanwhile. The focus does not matter: who copies there
/// and goes on in another window here wants it.
#[gpui::test]
fn a_picture_that_is_made_ready_is_written_only_if_it_may_still_come(cx: &mut TestAppContext) {
    type Change = fn(&mut Desktop, &mut Context<Desktop>);
    fn share(this: &mut Desktop, from_mac: bool, cx: &mut Context<Desktop>) {
        this.clipboard_share(&Clipboard::shares(true, from_mac), cx);
    }
    let cases: [(&str, Change, bool); 7] = [
        ("nothing changed", |_, _| {}, true),
        (
            "the focus was lost",
            |this, cx| {
                this.let_go();
                this.clipboard_focus(false, cx);
            },
            true,
        ),
        (
            "not shared any more",
            |this, cx| share(this, false, cx),
            false,
        ),
        (
            "not shared for a moment",
            |this, cx| {
                share(this, false, cx);
                share(this, true, cx);
            },
            false,
        ),
        (
            "no pictures any more",
            |this, cx| this.clipboard_share_pictures(false, cx),
            false,
        ),
        ("view only", |this, cx| this.clipboard_start_over(cx), false),
        (
            "another session",
            |this, cx| this.clipboard_adopt(cx),
            false,
        ),
    ];
    let (there, slow) = pasting(cx);
    for (what, change, written) in cases {
        slow.written.borrow_mut().clear();
        // What is made ready goes on only after this.
        there.with(cx, |this, _, cx| {
            this.clipboard_focus(true, cx);
            share(this, true, cx);
            this.clipboard_share_pictures(true, cx);
            this.clipboard_changed(cx);
            let picture = farpane_session::Picture {
                is_png: true,
                data: picture::sample(),
            };
            this.clipboard_picture_from_mac(picture, cx);
            change(this, cx);
        });
        assert_eq!(!slow.written.borrow().is_empty(), written, "{what}");
    }
    assert!(there.leave(cx));
}

/// Each paste gets the copy that was made before it, also while the Mac still ignores keys.
#[gpui::test]
fn two_early_pastes_each_get_their_own_copy(cx: &mut TestAppContext) {
    macs::INPUT_AFTER.set(Duration::from_millis(1500));
    let (there, slow) = pasting(cx);
    for copy in ["first", "second"] {
        slow.copy();
        there.press("ctrl-v", cx);
        slow.answer(Found::Text(copy.into()), cx);
    }
    // The copy counts as sent, so it must still go although the focus is lost.
    slow.copy();
    there.with(cx, |this, _, cx| this.clipboard_look(cx));
    slow.answer(Found::Text("third".into()), cx);
    there.with(cx, |this, _, cx| {
        assert!(this.keeps_input(), "the test was too slow");
        this.let_go();
        this.clipboard_focus(false, cx);
    });
    there.until(cx, |this| !this.keeps_input());
    there.with(cx, |this, _, cx| this.clipboard_focus(true, cx));
    there.press("ctrl-v", cx);
    assert_eq!(slow.waiting(), 0, "nothing new to read");
    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert_eq!(pressed(&seen), [V, V, V]);
    assert_eq!(seen.texts, ["first", "second", "third"]);
    let v = downs(&seen, V);
    let after = &seen.texts_after;
    assert!(after[0] <= v[0] && v[0] < after[1] && after[1] <= v[1]);
    assert!(v[1] < after[2] && after[2] <= v[2]);
}

/// A copy that cannot go must not have the Mac paste what it had before, whenever it was
/// read: with the shortcut or before it, at once or in the background.
#[gpui::test]
fn a_copy_that_cannot_go_pastes_nothing_whenever_it_was_read(cx: &mut TestAppContext) {
    let (there, slow) = pasting(cx);
    let silent =
        |cx: &mut TestAppContext| there.with(cx, |this, _, _| Some(this.silent.take()?.text));
    // In the background, and before the shortcut.
    let read = |found: Found, cx: &mut TestAppContext| {
        slow.copy();
        there.with(cx, |this, _, cx| this.clipboard_look(cx));
        slow.answer(found, cx);
    };
    for (found, why) in [
        (Found::TooLarge, clipboard::TOO_LARGE_TO_PASTE),
        (Found::BadPicture, clipboard::BAD_PICTURE_TO_PASTE),
        (Found::Secret, clipboard::SECRET_TO_PASTE),
    ] {
        read(found, cx);
        assert!(there.with(cx, |this, _, _| this.clipboard_left_out().0));
        assert_eq!(silent(cx), None, "nobody pasted yet");
        there.press("ctrl-v", cx);
        assert_eq!(silent(cx).as_deref(), Some(why));
    }
    // One that could not be read is read again.
    read(Found::Unread, cx);
    there.press("ctrl-v", cx);
    slow.answer(Found::Unread, cx);
    assert_eq!(silent(cx).as_deref(), Some(clipboard::LATE));
    // A copy that can go takes its place.
    read(Found::TooLarge, cx);
    read(Found::Text("small".into()), cx);
    there.press("ctrl-v", cx);
    assert_eq!(silent(cx), None);

    // At once, with the shortcut.
    let board = Fake::default();
    let own = board.clone();
    there.with(cx, move |this, _, _| {
        this.clipboard.system = clipboard::Here(Box::new(Counted::new(own)));
    });
    let large = "x".repeat(farpane_session::MOST_TEXT as usize + 1);
    board.copy(&large);
    let hold = |is_held: bool, cx: &mut TestAppContext| {
        there.with(cx, |this, window, cx| {
            this.key_down(&down("ctrl-v", is_held), window, cx);
        });
    };
    hold(false, cx);
    assert_eq!(silent(cx).as_deref(), Some(clipboard::TOO_LARGE_TO_PASTE));
    hold(true, cx);
    assert_eq!(
        there.says(cx).as_deref(),
        Some(clipboard::TOO_LARGE_TO_PASTE),
        "the keyboard repeats it"
    );
    // The user knows now, so this pastes what the Mac has, and nothing says otherwise.
    there.press("ctrl-v", cx);
    assert_eq!(there.says(cx), None);

    // What the user copies on the Mac is newer.
    board.copy(&format!("{large}, another"));
    there.with(cx, |this, _, cx| this.clipboard_look(cx));
    there.press("ctrl-c", cx);
    there.press("ctrl-v", cx);
    assert_eq!(silent(cx), None);

    // Before the look that comes a moment after the focus.
    there.with(cx, |this, _, cx| this.clipboard_focus(false, cx));
    board.copy(&large);
    there.with(cx, |this, _, cx| this.clipboard_focus(true, cx));
    there.press("ctrl-v", cx);
    there.press("enter", cx);
    wait(clipboard::SETTLES, cx);
    assert_eq!(silent(cx).as_deref(), Some(clipboard::TOO_LARGE_TO_PASTE));

    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert_eq!(pressed(&seen), [V, V, V]);
    assert_eq!(seen.texts, ["small"]);
}

/// Wayland can show what it holds only a moment after the window got the focus.
#[gpui::test]
fn a_paste_right_after_the_focus_waits_for_the_look(cx: &mut TestAppContext) {
    let there = connected(vec![Script::default()], |_| {}, cx);
    let board = Fake::default();
    let own = board.clone();
    there.with(cx, move |this, window, cx| {
        this.clipboard.system = clipboard::Here(Box::new(Counted::new(own)));
        this.clipboard_share(&Clipboard::shares(true, false), cx);
        this.clipboard_focus(true, cx);
        this.focus.focus(window, cx);
    });
    wait(clipboard::SETTLES, cx);
    there.with(cx, |this, _, cx| {
        this.clipboard_focus(false, cx);
        this.clipboard_focus(true, cx);
    });
    there.press("ctrl-v", cx);
    board.copy("taken in late");
    wait(clipboard::SETTLES, cx);
    assert!(there.leave(cx));
    let [seen] = there.seen();
    assert_eq!(pressed(&seen), [V]);
    assert_eq!(seen.texts, ["taken in late"]);
    assert!(seen.texts_after[0] <= downs(&seen, V)[0]);
}

/// What types text goes to the Mac as the text. Anything else goes as the key.
#[test]
fn a_key_that_types_text_is_told_from_one_that_does_something() {
    let types = |key: &str, text: Option<&str>| {
        super::types_text(&gpui::Keystroke {
            key: key.into(),
            key_char: text.map(Into::into),
            ..Default::default()
        })
    };
    for (key, text) in [
        ("e", Some("e")),
        ("ü", Some("ü")),
        // As Linux names a letter after its accent, and the keys of the number pad.
        ("eacute", Some("é")),
        ("dead_acute", Some("´")),
        ("add", Some("+")),
        ("decimal", Some(",")),
        // Space after an accent, which gives the accent alone.
        ("space", Some("´")),
    ] {
        assert!(types(key, text), "{key}");
    }
    for (key, text) in [
        ("space", Some(" ")),
        ("enter", Some("\r")),
        ("enter", None),
        ("tab", Some("\t")),
        ("escape", Some("\u{1b}")),
        ("backspace", Some("\u{8}")),
        ("delete", Some("\u{7f}")),
        ("left", None),
        ("f5", None),
        ("f5", Some("")),
        // An accent that waits for its letter.
        ("dead_acute", None),
    ] {
        assert!(!types(key, text), "{key}");
    }
}
