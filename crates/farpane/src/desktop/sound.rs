//! The Mac's sound, in every mode. Smooth brings it along. Beside Standard and Exact
//! a second connection does, whose video nobody sees.
//!
//! The Mac gives Smooth to one viewer only, so that connection ends before a session
//! that may be in Smooth opens. A new session waits for every one that still closes.

use std::sync::Arc;
use std::time::Instant;

use farpane_session::stats::Stats;
use farpane_session::{Event, Fault, Observed, Session, close_in_background};
use gpui::{Context, SharedString, Task};

use super::Desktop;
use super::connection::Retries;
use super::notices::{About, Told};
use crate::macs::Picture;
use crate::speaker;

/// How many more times a Mac is asked that gives Smooth to someone else. It can still
/// be a connection of this PC that the network lost.
const HELD_TRIES: usize = 2;

#[derive(Default)]
pub struct State {
    beside: Option<Beside>,
    /// Opens the next one after a while.
    again: Option<Task<()>>,
    /// Why there is no sound, until the user wants to try again.
    missing: Option<SharedString>,
    retries: Retries,
}

/// The connection for the sound. It closes when this is dropped.
struct Beside {
    session: Arc<Session>,
    _events: Task<()>,
}

impl Drop for Beside {
    fn drop(&mut self) {
        close_in_background(Arc::clone(&self.session), |_| {});
    }
}

impl State {
    /// End the connection for the sound, so that another can have Smooth.
    pub(super) fn stop(&mut self) {
        (self.beside, self.again) = (None, None);
    }

    /// What the connection for the sound has seen, if there is one.
    pub(super) fn observed(&self) -> Option<Observed> {
        Some(self.beside.as_ref()?.session.observed())
    }

    /// What was counted since the last look at the connection for the sound, if there
    /// is one. Only the statistics may ask.
    pub(super) fn counted(&self, now: Instant) -> Option<Stats> {
        let beside = self.beside.as_ref()?;
        Some(beside.session.meter.take(now))
    }

    /// Why no sound plays although it is wanted.
    pub(super) fn missing(&self) -> Option<&SharedString> {
        self.missing.as_ref()
    }
}

impl Desktop {
    /// A session has just opened, so whatever was in the way of the sound may be gone.
    pub(super) fn sound_starts_over(&mut self, cx: &mut Context<Self>) {
        self.sound = State {
            beside: self.sound.beside.take(),
            ..State::default()
        };
        let fell_back = self.pick.as_ref().filter(|pick| pick.fault.is_some());
        if let Some(pick) = fell_back {
            let without = if self.mac.sound {
                ", without sound"
            } else {
                ""
            };
            // What Smooth needs is what the sound needs.
            self.miss_sound(format!("{} This is Standard{without}.", pick.why));
        }
        self.follow_sound(cx);
    }

    /// Turn the sound off or on, whether it plays or is missing.
    pub(super) fn toggle_sound(&mut self, cx: &mut Context<Self>) {
        self.mac.sound = !self.mac.sound;
        self.sound_is_back();
        self.sound.retries = Retries::default();
        self.follow_sound(cx);
    }

    /// Try to play the sound that is missing.
    pub(super) fn retry_sound(&mut self, cx: &mut Context<Self>) {
        self.sound_is_back();
        self.session.try_sound_again();
        self.sound.retries = Retries::default();
        self.follow_sound(cx);
    }

    /// Whether what the user is told now is why the sound is missing.
    pub(super) fn tells_of_sound(&self) -> bool {
        self.mac.sound && self.silent.as_ref().is_some_and(Told::is_of_sound)
    }

    /// Have the sound play or not, as the user wants it now.
    pub(super) fn follow_sound(&mut self, cx: &mut Context<Self>) {
        // What is saved stays, for the computers that can play it.
        let wanted = self.mac.sound && speaker::there(cx);
        self.session.set_sound(wanted);
        let brings = Picture::from(self.session.mode) == Picture::High;
        if brings || !wanted {
            return self.sound.stop();
        }
        let runs = !self.is_between_sessions();
        let sound = &self.sound;
        if !runs || sound.beside.is_some() || sound.again.is_some() || sound.missing.is_some() {
            return;
        }
        self.follow_decoder(cx);
        let (session, events) = self.access.hear();
        let _events = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                match event {
                    Event::Opened { .. } => {
                        let opened = |this: &mut Self, _: &mut Context<Self>| {
                            this.sound.retries.opened(Instant::now());
                        };
                        let _ = this.update(cx, opened);
                    }
                    // This PC cannot play it, or none came. The user may try again.
                    Event::Silent(why) => {
                        let _ = this.update(cx, |this, cx| {
                            this.no_sound(format!("No sound: {why}."), cx);
                        });
                    }
                    Event::Ended {
                        why, again, fault, ..
                    } => {
                        let _ =
                            this.update(cx, |this, cx| this.sound_ended(&why, again, fault, cx));
                    }
                    _ => {}
                }
            }
        });
        let session = Arc::new(session);
        self.sound.beside = Some(Beside { session, _events });
    }

    /// The session brings the sound itself, and cannot play it. Nobody misses it
    /// while it is off, and turning it on tries again.
    pub(super) fn sound_failed(&mut self, why: &str) {
        if self.mac.sound {
            self.miss_sound(format!("No sound: {why}."));
        }
    }

    /// The user is told why there is none, until that is clicked away.
    fn miss_sound(&mut self, why: String) {
        let why = SharedString::from(why);
        self.sound.missing = Some(why.clone());
        self.silent = Some(Told::new(About::Sound, why));
    }

    /// It plays again after that, or is given another chance.
    pub(super) fn sound_is_back(&mut self) {
        self.sound.missing = None;
        // The user may be told something else by now.
        self.silent.take_if(|told| told.is_of_sound());
    }

    /// The connection for the sound has ended, and the picture goes on.
    fn sound_ended(
        &mut self,
        why: &str,
        again: bool,
        fault: Option<Fault>,
        cx: &mut Context<Self>,
    ) {
        let retries = &mut self.sound.retries;
        retries.lost(Instant::now());
        let held = fault == Some(Fault::Held) && retries.tried() < HELD_TRIES;
        let Some(wait) = retries.next().filter(|_| again || held) else {
            return self.no_sound(without_sound(why, fault), cx);
        };
        retries.tries();
        self.sound.beside = None;
        self.sound.again = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.sound.again = None;
                this.follow_sound(cx);
            });
        }));
    }

    fn no_sound(&mut self, why: String, cx: &mut Context<Self>) {
        log::warn!("{why}");
        self.miss_sound(why);
        self.sound.stop();
        cx.notify();
    }
}

/// What the user is told when the connection for the sound did not work.
fn without_sound(why: &str, fault: Option<Fault>) -> String {
    let why = match fault {
        Some(Fault::Held) => {
            "Someone else is connected in Smooth, and the Mac sends its sound to one viewer only."
        }
        Some(Fault::NoAnswer) => {
            "It comes over UDP, and this network or a firewall does not let that through."
        }
        Some(Fault::Unsupported) => "The Mac refused to send it.",
        Some(Fault::NoDecoder) => "This PC could not decode it.",
        None => why,
    };
    format!("No sound. {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_there_is_no_sound_is_told_without_offering_another_mode() {
        for fault in [
            Fault::Held,
            Fault::NoAnswer,
            Fault::Unsupported,
            Fault::NoDecoder,
        ] {
            let why = without_sound("Try Standard.", Some(fault));
            assert!(why.starts_with("No sound. ") && !why.contains("Standard"));
        }
        assert_eq!(without_sound("It is off.", None), "No sound. It is off.");
    }
}
