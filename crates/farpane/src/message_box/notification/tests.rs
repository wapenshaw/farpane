//! With a notification service of the test's own, which does what each test says.

use std::collections::VecDeque;
use std::sync::mpsc;

use zbus::OwnedVariant;

use super::*;
use crate::test_bus::{Peer, pair};

/// What the service does once it has shown a notification.
#[derive(Clone, Copy)]
enum Then {
    Press(&'static str),
    Close(u32),
    /// It presses a button of another program's notification, and closes that.
    Others,
    Leaves,
    /// The bus itself goes.
    BusEnds,
}

/// What it was asked to show.
struct Shown {
    body: String,
    buttons: Vec<String>,
    urgency: u8,
    expires: i32,
}

type Notify = (
    String,
    u32,
    String,
    String,
    String,
    Vec<String>,
    HashMap<String, OwnedVariant>,
    i32,
);

/// Plays the bus and a service that `can` this, which after each notification does the next
/// of `then`.
fn serve(mut peer: Peer, can: &[&str], then: &[&[Then]], shown: &mpsc::Sender<Shown>) {
    let mut then: VecDeque<&[Then]> = then.iter().copied().collect();
    let mut id = 40_u32;
    while let Some(call) = peer.call() {
        let header = call.header();
        match header.member().map(|member| member.as_str()) {
            Some("AddMatch") => peer.reply(&call, &()),
            Some("GetCapabilities") => peer.reply(&call, &can),
            Some("Notify") => {
                let (_, _, _, _, body, buttons, hints, expires): Notify = call
                    .body()
                    .deserialize()
                    .expect("as the specification says");
                let urgency = u8::try_from(&*hints["urgency"]).expect("a byte");
                let _ = shown.send(Shown {
                    body,
                    buttons,
                    urgency,
                    expires,
                });
                id += 1;
                peer.reply(&call, &id);
                for step in then.pop_front().expect("no more was to be shown") {
                    match *step {
                        Then::Press(button) => {
                            peer.signal(SERVICE, "ActionInvoked", &(id, button));
                        }
                        Then::Close(why) => {
                            peer.signal(SERVICE, "NotificationClosed", &(id, why));
                        }
                        Then::Others => {
                            peer.signal(SERVICE, "ActionInvoked", &(7_u32, "no"));
                            peer.signal(SERVICE, "NotificationClosed", &(7_u32, DISMISSED));
                        }
                        Then::Leaves => {
                            peer.signal(BUS, "NameOwnerChanged", &(SERVICE, ":1.5", ""));
                        }
                        Then::BusEnds => return,
                    }
                }
            }
            _ => peer.refuse(&call),
        }
    }
}

/// Shows `text`, and returns the answer with all that was shown for it.
fn shows(can: &[&str], then: &[&[Then]], text: &str, asks: Asks) -> (Option<Answer>, Vec<Shown>) {
    let (bus, peer) = pair();
    let (sender, shown) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(move || serve(peer, can, then, &sender));
        let answer = on(&bus, text, asks);
        drop(bus);
        (answer, shown.iter().collect())
    })
}

const CAN: &[&str] = &["body", "actions"];

#[test]
fn each_button_answers_the_question() {
    for (button, answer) in [("yes", Answer::Yes), ("no", Answer::No)] {
        // The press comes last, as the bus may be gone once it is heard.
        let (got, shown) = shows(CAN, &[&[Then::Press(button)]], "try-a?", Asks::YesOrNo);
        assert_eq!((got, shown.len()), (Some(answer), 1));
        assert_eq!(shown[0].buttons, BUTTONS);
        assert_eq!((shown[0].urgency, shown[0].expires), (2, 0));
    }
}

#[test]
fn a_dismissal_is_no_answer_and_it_is_asked_again() {
    let then: &[&[Then]] = &[
        &[Then::Close(DISMISSED)],
        &[Then::Press("default"), Then::Close(1)],
        &[Then::Others, Then::Press("yes")],
    ];
    let (got, shown) = shows(CAN, then, "try-a?", Asks::YesOrNo);
    assert_eq!((got, shown.len()), (Some(Answer::Yes), 3));
}

#[test]
fn a_question_that_is_dismissed_every_time_has_no_answer() {
    let dismissed: &[Then] = &[Then::Close(DISMISSED)];
    let (got, shown) = shows(CAN, &[dismissed; ASKS], "try-a?", Asks::YesOrNo);
    assert_eq!((got, shown.len()), (None, ASKS));
}

#[test]
fn a_message_is_read_only_once_the_user_closes_it() {
    for (why, answer) in [(DISMISSED, Some(Answer::Read)), (1, None), (4, None)] {
        let then: &[&[Then]] = &[&[Then::Others, Then::Close(why)]];
        let (got, shown) = shows(CAN, then, "try-a", Asks::Nothing);
        assert_eq!((got, shown.len()), (answer, 1), "{why}");
        assert!(shown[0].buttons.is_empty());
    }
}

#[test]
fn a_service_or_a_bus_that_goes_ends_the_wait() {
    for goes in [Then::Leaves, Then::BusEnds] {
        for asks in [Asks::Nothing, Asks::YesOrNo] {
            let (got, _) = shows(CAN, &[&[goes]], "try-a", asks);
            assert_eq!(got, None);
        }
    }
}

#[test]
fn without_buttons_nothing_is_asked_but_a_message_is_shown() {
    let (got, shown) = shows(&["body"], &[], "try-a?", Asks::YesOrNo);
    assert_eq!((got, shown.len()), (None, 0));
    let then: &[&[Then]] = &[&[Then::Close(DISMISSED)]];
    let (got, shown) = shows(&["body"], then, "try-a", Asks::Nothing);
    assert_eq!((got, shown.len()), (Some(Answer::Read), 1));
}

#[test]
fn text_is_escaped_only_for_a_service_that_reads_markup() {
    let text = "<try> & co";
    for (can, expected) in [
        (&["body"][..], text),
        (&["body", "body-markup"][..], "&lt;try&gt; &amp; co"),
    ] {
        let then: &[&[Then]] = &[&[Then::Close(DISMISSED)]];
        let (_, shown) = shows(can, then, text, Asks::Nothing);
        assert_eq!(shown[0].body, expected);
    }
}

#[test]
fn without_a_service_nothing_is_shown() {
    let (bus, mut peer) = pair();
    thread::scope(|scope| {
        scope.spawn(move || {
            while let Some(call) = peer.call() {
                match call.header().member().map(|member| member.as_str()) {
                    Some("AddMatch") => peer.reply(&call, &()),
                    _ => peer.refuse(&call),
                }
            }
        });
        assert_eq!(on(&bus, "try-a", Asks::Nothing), None);
        drop(bus);
    });
}

/// Shows a question on the session bus, for a look at it on a desktop. It runs only where
/// FARPANE_PRIVATE_NOTIFICATIONS repeats the address of that bus, which is meant for a
/// private one.
#[test]
#[ignore = "needs a notification service on a private bus, and someone to answer"]
fn a_real_service_shows_the_question_and_takes_the_answer() {
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let private = std::env::var("FARPANE_PRIVATE_NOTIFICATIONS").ok();
    assert!(
        bus.is_some() && bus == private,
        "set FARPANE_PRIVATE_NOTIFICATIONS to DBUS_SESSION_BUS_ADDRESS, on a private bus only"
    );
    let bus = connect().expect("a bus");
    let text = "Your changes could not be saved: the disk is full.\n\nDo you want to try again? \
                Otherwise Farpane closes without your last changes. <try> & co";
    println!("answered: {:?}", on(&bus, text, Asks::YesOrNo));
}
