//! With a screen saver service of the test's own.

use std::sync::mpsc;

use super::*;
use crate::test_bus::{Peer, pair};

/// Plays the service, which takes this long for each call and can refuse them all, and
/// tells what it was asked.
fn serve_calls(mut peer: Peer, refuses: bool, slow: Duration, asked: &mpsc::Sender<String>) {
    let mut cookie = 0_u32;
    while let Some(call) = peer.call() {
        let header = call.header();
        let member = header.member().expect("a method").as_str().to_owned();
        assert_eq!(header.destination().expect("a service").as_str(), SERVICE);
        thread::sleep(slow);
        let said = match member.as_str() {
            "Inhibit" => {
                let (app, _): (String, String) = call.body().deserialize().expect("two texts");
                cookie += 1;
                format!("{app} inhibits as {cookie}")
            }
            _ => {
                let cookie: u32 = call.body().deserialize().expect("a number");
                format!("{member} {cookie}")
            }
        };
        let _ = asked.send(said);
        match (refuses, member.as_str()) {
            (true, _) => peer.refuse(&call),
            (false, "Inhibit") => peer.reply(&call, &cookie),
            (false, _) => peer.reply(&call, &()),
        }
    }
}

/// What the service hears if these are asked for, one right after the other.
fn hears(requests: &[bool], refuses: bool) -> Vec<String> {
    let (bus, peer) = pair();
    let (ask, asked_for) = mpsc::channel();
    let (tell, asked) = mpsc::channel();
    for &request in requests {
        // None of it waits for the service, which takes a while.
        ask.send(request).expect("there is a receiver");
    }
    drop(ask);
    thread::scope(|scope| {
        let slow = Duration::from_millis(20);
        scope.spawn(move || serve_calls(peer, refuses, slow, &tell));
        serve(&asked_for, || Some(bus.clone()));
        drop(bus);
        asked.iter().collect()
    })
}

#[test]
fn requests_take_effect_in_the_order_in_which_they_were_made() {
    let heard = hears(&[true, false, true, false], false);
    let expected = [
        "Farpane inhibits as 1",
        "UnInhibit 1",
        "Farpane inhibits as 2",
        "UnInhibit 2",
    ];
    assert_eq!(heard, expected);
}

#[test]
fn nothing_is_asked_twice_or_taken_back_that_was_not_given() {
    let heard = hears(&[false, true, true, false, false], false);
    assert_eq!(heard, ["Farpane inhibits as 1", "UnInhibit 1"]);
}

#[test]
fn a_service_that_is_not_there_is_asked_again_the_next_time_and_harms_nothing() {
    let heard = hears(&[true, false, true], true);
    assert_eq!(heard, ["Farpane inhibits as 1", "Farpane inhibits as 2"]);
    // Nor does a missing bus.
    let (ask, asked_for) = mpsc::channel();
    for request in [true, false, true] {
        ask.send(request).expect("there is a receiver");
    }
    drop(ask);
    serve(&asked_for, || None);
}
