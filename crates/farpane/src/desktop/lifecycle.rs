//! What goes on between a window and its Mac, and what has to happen next. `desktop.rs`
//! does it. Nothing here knows of a session, a window, a thread or the clock, so every order
//! of events can be tested.
//!
//! | What happens | While | Then it is | And has to be done |
//! |---|---|---|---|
//! | The user changes something | Connected | Changing, the last session kept | Connect, and ask someone there if need be |
//! | The same | anything else | as it was | Nothing |
//! | Someone there has to agree | Changing | Changing, and says so | |
//! | The Mac is held between two sessions | Changing | Changing, nothing kept | Close the last session |
//! | It cannot be held | Changing, one kept | Connected | Go back to what was set |
//! | Someone there decided that | Changing, nothing kept | Ended | Give up |
//! | The next session opens | Changing | Connected, without input | Take it, and close the last one |
//! | Its picture is painted | Connected | Connected, with input | |
//! | It does not open | Changing, one kept | Connected | Go back to what was set |
//! | The same | Changing, nothing kept | Retrying, or Ended once the tries are used up | Count down, or stop |
//! | The session is lost | Connected | Retrying, or Ended | Count down, or stop |
//! | The same | Changing, one kept | Changing, nothing kept | |
//! | Someone there ended it | Connected | Ended | Stop |
//! | The same | Changing, one kept | Ended | Give up |
//! | Any end of a session | anything else | as it was | Nothing: it was replaced or is over |
//! | The time is up, or the user does not wait for it | Retrying | Changing | Connect, and never ask |
//! | The user cancels | Retrying | Ended | Stop |
//! | The user tries again | Ended | Changing | Connect, and ask |
//! | The user leaves | a session runs, or nothing is to be locked | | Close the window |
//! | The same, and the Mac is to be locked | Changing with nothing kept, or Retrying | Changing, at once | Stay until the next session can lock it |
//! | The user leaves once more | the same | | Close the window |
//! | The user leaves or changes something, and files are copied | Connected | as it was | Ask first, and stop the copies before doing it |
//!
//! Each try to open a session has a number. What an earlier one brings changes nothing.

use std::time::{Duration, Instant};

use farpane_session::Mode;
use gpui::SharedString;

use super::MONITORS_AFTER;
use super::connection::Retries;
use crate::auto::may_be_smooth;
use crate::link::{Failure, NotHeld};
use crate::macs::Mac;

pub const LEAVING: &str =
    "Locking the Mac, then this closes. Disconnect again to leave it unlocked.";

/// How the next session follows the one there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// It opens while the last one still runs, if that does.
    AtOnce,
    /// The last one has to end first, and this long before. Something else holds
    /// the Mac meanwhile.
    Between(Duration),
}

/// How a session with these settings follows one in this mode. The Mac gives Smooth
/// to one viewer only, and its monitors come back only after a virtual screen ends.
fn follows(last: Mode, mac: &Mac) -> Next {
    match last {
        Mode::HighPerformance(Some(_)) => Next::Between(MONITORS_AFTER),
        Mode::HighPerformance(None) if may_be_smooth(mac) => Next::Between(Duration::ZERO),
        _ => Next::AtOnce,
    }
}

/// A session that has to be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Try {
    pub number: u64,
    pub next: Next,
    /// The person at the Mac may be asked, which only something that the user did may do.
    pub ask: bool,
}

/// What has to be done after a session ended or did not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Then {
    Nothing,
    /// The session that still runs goes on, and this is why.
    GoBack(String),
    /// Look every moment whether it is time for the next try, as long as this was the last.
    CountDown(u64),
    /// There is no session, and none comes by itself.
    Stop,
    /// The same, and one that is just about to open is not wanted either.
    GiveUp,
}

/// Whether the last session may end, now that the Mac is held or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// The last session may be closed, as something holds the Mac or nothing has to.
    Free,
    Not(Then),
}

/// Whether the window can go, now that the user leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaves {
    Now,
    /// The Mac is to be locked, and no session is there to do it. It stays until one is, and
    /// this one has to be opened if none is on its way yet.
    Later(Option<Try>),
}

/// What there is of a new session's picture. The session may accept input already while the
/// one before it is still on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstPicture {
    Waiting,
    /// The tiles are there and not painted yet.
    TilesReady,
    Shown,
}

/// The settings of a session that another is to replace.
#[cfg_attr(test, derive(Debug))]
struct Kept {
    mac: Mac,
    /// The change itself asked for control, or gave it up.
    control: bool,
}

impl Kept {
    /// Takes back what the change set. What the user set since then stays.
    fn undo(self, mac: &mut Mac) {
        let was = self.mac;
        (mac.picture, mac.auto, mac.full_size) = (was.picture, was.auto, was.full_size);
        (mac.virtual_screen, mac.monitor) = (was.virtual_screen, was.monitor);
        if self.control {
            mac.view_only = was.view_only;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// There is a session, and it is the one to use.
    Connected,
    /// The next one is on its way.
    Changing(SharedString),
    /// The connection was lost, and the next try is counted down.
    Retrying { why: SharedString, at: Instant },
    Ended {
        why: SharedString,
        /// Connecting again failed, which can be tried once more.
        again: bool,
    },
}

pub struct Lifecycle {
    phase: Phase,
    /// Counts the tries. Only the last one matters, and so does a countdown only until the
    /// next one.
    number: u64,
    /// While the session still runs that the next one replaces: the settings it was opened
    /// with, to go back to if there will be no next one.
    kept: Option<Kept>,
    /// The user left while this was connecting again. It still does that, as only then can
    /// it lock the Mac.
    leaving: bool,
    pub retries: Retries,
    /// What it changed to, until the first picture of that is drawn.
    arrives: Option<SharedString>,
    first_picture: FirstPicture,
    /// The Mac lets this session control it.
    control: bool,
    /// The Mac has sent nothing for a while. Back by itself when it talks again.
    pub quiet: bool,
    /// The Mac's desktop gets another size, and the picture is still the old one.
    pub resizing: bool,
    /// The Mac's display is.
    pub asleep: bool,
}

/// Why there is no session, and that the Mac stays unlocked, if it should not.
fn not_locked(mut why: String, mac: &Mac) -> SharedString {
    if mac.lock_after {
        why.push_str(" The Mac was not locked.");
    }
    why.into()
}

/// Whether the Mac is to be locked when the user leaves. Whoever only watches cannot.
pub fn locks(mac: &Mac) -> bool {
    mac.lock_after && !mac.view_only
}

impl Lifecycle {
    /// For a session that has just opened.
    pub fn first(control: bool, now: Instant) -> Self {
        Self {
            phase: Phase::Connected,
            number: 0,
            kept: None,
            leaving: false,
            retries: Retries::first(now),
            arrives: None,
            first_picture: FirstPicture::Waiting,
            control,
            quiet: false,
            resizing: false,
            asleep: false,
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The Mac lets this session control it.
    pub fn control(&self) -> bool {
        self.control
    }

    /// The next session is on its way, and the last one still runs.
    pub fn keeps_last(&self) -> bool {
        self.kept.is_some()
    }

    /// There is a session that has not ended and was not closed.
    pub fn has_session(&self) -> bool {
        self.phase == Phase::Connected || self.kept.is_some()
    }

    /// There is no session, and the bar with all it opens is away. While it is tried again
    /// and again it stays so, and does not come and go.
    pub fn is_away(&self) -> bool {
        self.retries.is_lost()
    }

    /// Whether to ask the user before leaving or changing the session, as that cuts off
    /// the files that are `copying`. Not on the way to another session, which was asked
    /// about before it was set off, nor without one, where nothing is copied.
    pub fn asks_before_cutting(&self, copying: bool) -> bool {
        copying && self.phase == Phase::Connected
    }

    /// Whether there is no session, or another is about to replace it.
    pub fn is_between_sessions(&self) -> bool {
        self.phase != Phase::Connected
    }

    /// Whether the user may change anything on the Mac: the Mac gave control, and the user
    /// does not only watch.
    pub fn may_control(&self, mac: &Mac) -> bool {
        self.control && !mac.view_only
    }

    /// Whether the Mac takes anything of this PC now. Not while there is no session, another
    /// is about to replace it, its picture is not there yet, or the Mac is silent.
    pub fn listens(&self, mac: &Mac) -> bool {
        self.first_picture == FirstPicture::Shown
            && self.may_control(mac)
            && !self.is_between_sessions()
            && !self.quiet
    }

    /// Whether keys, clicks and text go to the Mac now. Not while its desktop gets another
    /// size either, as the picture is still the old one.
    pub fn takes_input(&self, mac: &Mac) -> bool {
        self.listens(mac) && !self.resizing
    }

    /// What it changes to while the last picture still shows. The next session may be there
    /// already, but not its first picture.
    pub fn coming(&self) -> Option<&SharedString> {
        match &self.phase {
            Phase::Changing(to) if self.kept.is_some() => Some(to),
            Phase::Connected => self.arrives.as_ref(),
            _ => None,
        }
    }

    /// The tiles of a new picture are there. They are painted a little later.
    pub fn tiles_ready(&mut self) {
        if self.first_picture == FirstPicture::Waiting {
            self.first_picture = FirstPicture::TilesReady;
        }
    }

    /// Those tiles still have to be painted for the first time.
    pub fn waits_for_tiles(&self) -> bool {
        self.first_picture == FirstPicture::TilesReady
    }

    /// The user sees the picture of the session there is.
    pub fn presented(&mut self) {
        self.arrives = None;
        self.first_picture = FirstPicture::Shown;
    }

    /// The user changed settings that take another session. Nothing if another one is on its
    /// way already, or there is none to replace.
    pub fn change(
        &mut self,
        to: &str,
        change: impl FnOnce(&mut Mac),
        last: Mode,
        mac: &mut Mac,
    ) -> Option<Try> {
        if self.is_between_sessions() {
            return None;
        }
        let was = mac.clone();
        change(mac);
        self.kept = Some(Kept {
            control: was.view_only != mac.view_only,
            mac: was,
        });
        self.retries.start_over();
        self.leaving = false;
        let next = follows(last, mac);
        Some(self.connect(format!("Changing to {to}…").into(), next, true))
    }

    /// The user wants another try after the end. The button for it can still be pressed on its
    /// way out, when there is a session again.
    pub fn try_again(&mut self) -> Option<Try> {
        if !matches!(self.phase, Phase::Ended { .. }) {
            return None;
        }
        self.retries = Retries::default();
        Some(self.connect("Connecting again…".into(), Next::AtOnce, true))
    }

    /// The time for the next try is up, or the user does not wait for it. It does not ask the
    /// person at the Mac, as nobody asked for this.
    pub fn try_now(&mut self) -> Option<Try> {
        if !matches!(self.phase, Phase::Retrying { .. }) {
            return None;
        }
        self.retries.tries();
        Some(self.connect("Connecting again…".into(), Next::AtOnce, false))
    }

    /// A user who is leaving goes on leaving.
    fn connect(&mut self, notice: SharedString, next: Next, ask: bool) -> Try {
        self.number += 1;
        self.phase = Phase::Changing(match self.leaving {
            true => LEAVING.into(),
            false => notice,
        });
        Try {
            number: self.number,
            next,
            ask,
        }
    }

    /// Whether this try is the one that is on its way.
    fn is_trying(&self, number: u64) -> bool {
        self.number == number && matches!(self.phase, Phase::Changing(_))
    }

    /// The person at the Mac is asked.
    pub fn waits_for_person(&mut self, number: u64) {
        if self.is_trying(number) {
            let why = "Waiting for the person at the Mac to agree…";
            self.phase = Phase::Changing(why.into());
        }
    }

    /// Something holds the Mac, so that the last session can end before the next one starts,
    /// or nothing can. The Mac would be without a viewer then, and could lock itself.
    /// `agreed` is set if someone there has agreed to the last session.
    pub fn may_give_way(
        &mut self,
        number: u64,
        held: Result<(), NotHeld>,
        agreed: bool,
        mac: &mut Mac,
        now: Instant,
    ) -> Way {
        if !self.is_trying(number) {
            return Way::Not(Then::Nothing);
        }
        match (held, self.kept.take()) {
            (Ok(()), _) => {}
            // They will be asked for the next one, but not for one in between.
            (Err(NotHeld::InUse), _) if agreed => {}
            (Err(why), Some(kept)) => {
                return Way::Not(self.go_back(kept, why.to_string(), mac));
            }
            // The session has ended by itself, so there is nothing to keep.
            (Err(NotHeld::Failed(end)), None) if end.by_mac => {
                return Way::Not(self.give_up(&end.why, mac, now));
            }
            (Err(why), None) => log::warn!("the Mac is not held: {why}"),
        }
        Way::Free
    }

    /// There is no next session, and the last one still runs.
    fn go_back(&mut self, kept: Kept, why: String, mac: &mut Mac) -> Then {
        kept.undo(mac);
        self.phase = Phase::Connected;
        Then::GoBack(why)
    }

    /// The next session is there. False if it is not the one that was asked for last, and
    /// must be dropped, which leaves the Mac as it is.
    pub fn opened(&mut self, number: u64, control: bool, now: Instant) -> bool {
        if !self.is_trying(number) {
            return false;
        }
        let was = std::mem::replace(&mut self.phase, Phase::Connected);
        self.arrives = match (was, self.kept.take()) {
            (Phase::Changing(to), Some(_)) => Some(to),
            _ => None,
        };
        self.retries.opened(now);
        self.first_picture = FirstPicture::Waiting;
        self.control = control;
        (self.quiet, self.resizing, self.asleep) = (false, false, false);
        true
    }

    /// The user wants to be gone as soon as the Mac can be locked.
    pub fn is_leaving(&self) -> bool {
        self.leaving
    }

    /// The next session did not open.
    pub fn not_opened(
        &mut self,
        number: u64,
        failure: Failure,
        mac: &mut Mac,
        now: Instant,
    ) -> Then {
        if !self.is_trying(number) {
            return Then::Nothing;
        }
        if let Some(kept) = self.kept.take() {
            return self.go_back(kept, failure.why, mac);
        }
        // Nothing is left of the one before either.
        self.retries.lost(now);
        let wait = self.retries.next();
        match wait.filter(|_| failure.again && !self.leaving) {
            Some(wait) => self.count_down(failure.why.into(), now + wait),
            None => self.stop(not_locked(failure.why, mac), true, now),
        }
    }

    /// The session ended. `again` if a new one may help, and `by_mac` if the Mac or someone
    /// at it decided so.
    pub fn ended(
        &mut self,
        why: String,
        again: bool,
        by_mac: bool,
        mac: &Mac,
        now: Instant,
    ) -> Then {
        // It was replaced, or is over already.
        if !self.has_session() {
            return Then::Nothing;
        }
        match self.kept.take() {
            // Someone at the Mac wants no session now.
            Some(_) if by_mac => self.give_up(&why, mac, now),
            // The next session is on its way already.
            Some(_) => Then::Nothing,
            None => {
                self.retries.lost(now);
                match self.retries.next() {
                    Some(wait) if again && !self.leaving => self.count_down(why.into(), now + wait),
                    _ => self.stop(why.into(), again, now),
                }
            }
        }
    }

    fn count_down(&mut self, why: SharedString, at: Instant) -> Then {
        self.phase = Phase::Retrying { why, at };
        Then::CountDown(self.number)
    }

    /// Whether the countdown after this try is over. `None` if it does not matter any more.
    pub fn is_due(&self, number: u64, now: Instant) -> Option<bool> {
        match self.phase {
            Phase::Retrying { at, .. } if self.number == number => Some(at <= now),
            _ => None,
        }
    }

    /// There will be no other try by itself. `again` offers one to the user.
    fn stop(&mut self, why: SharedString, again: bool, now: Instant) -> Then {
        self.leaving = false;
        self.retries.lost(now);
        self.phase = Phase::Ended { why, again };
        Then::Stop
    }

    /// The Mac, or someone at it, wants no session while the next one is on its way. So that
    /// one is not opened either, nor any other by itself.
    pub fn give_up(&mut self, why: &str, mac: &Mac, now: Instant) -> Then {
        if !matches!(self.phase, Phase::Changing(_) | Phase::Retrying { .. }) {
            return Then::Nothing;
        }
        log::info!("no other session is opened: {why}");
        self.kept = None;
        let text = not_locked(format!("{why} Farpane stopped connecting."), mac);
        self.stop(text, true, now);
        Then::GiveUp
    }

    /// The user does not want another try. The last picture stays, and the Mac is not locked.
    pub fn cancel(&mut self, mac: &Mac, now: Instant) -> Then {
        let Phase::Retrying { why, .. } = &self.phase else {
            return Then::Nothing;
        };
        let text = not_locked(format!("{why} Trying again was cancelled."), mac);
        self.stop(text, true, now)
    }

    /// The user leaves. If the window has to stay for that, leaving once more leaves the Mac
    /// unlocked.
    pub fn leaves(&mut self, mac: &Mac) -> Leaves {
        // A session that still runs can lock it.
        if self.leaving || !locks(mac) || self.kept.is_some() {
            return Leaves::Now;
        }
        match self.phase {
            Phase::Connected | Phase::Ended { .. } => return Leaves::Now,
            Phase::Changing(_) | Phase::Retrying { .. } => {}
        }
        log::info!("the user leaves, and the Mac is locked first");
        self.leaving = true;
        // Whoever leaves does not wait for the countdown.
        let next = self.try_now();
        self.phase = Phase::Changing(LEAVING.into());
        Leaves::Later(next)
    }
}

#[cfg(test)]
mod tests {
    use farpane_session::VirtualDisplay;

    use super::*;
    use crate::link::End;
    use crate::macs::Picture;

    /// A lost connection takes the copies with it, so there is nothing to ask about.
    #[test]
    fn only_a_session_that_is_there_has_copies_to_ask_about() {
        let (mac, now) = (Mac::default(), Instant::now());
        let mut life = Lifecycle::first(true, now);
        assert!(life.asks_before_cutting(true));
        assert!(!life.asks_before_cutting(false));
        life.ended("Lost.".into(), true, false, &mac, now);
        assert!(!life.asks_before_cutting(true));
    }

    /// The Mac locks itself when nobody is left, if it was locked at first. So a
    /// session ends before the next one opens only if there is no other way.
    #[test]
    fn the_next_session_opens_while_the_last_one_runs_unless_smooth_follows_smooth() {
        let mac = |picture, virtual_screen, auto| Mac {
            picture,
            virtual_screen,
            auto,
            ..Mac::default()
        };
        let standard = mac(Picture::Standard, false, false);
        let smooth = mac(Picture::High, false, false);
        let screen = mac(Picture::High, true, false);
        let own = Mode::HighPerformance(None);
        let made = Mode::HighPerformance(Some(VirtualDisplay::OPENING));
        for next in [&standard, &smooth, &screen] {
            assert_eq!(follows(Mode::Standard, next), Next::AtOnce);
            assert_eq!(follows(Mode::FullQuality, next), Next::AtOnce);
            assert_eq!(follows(made, next), Next::Between(MONITORS_AFTER));
        }
        assert_eq!(follows(own, &standard), Next::AtOnce);
        assert_eq!(follows(own, &smooth), Next::Between(Duration::ZERO));
        assert_eq!(follows(own, &screen), Next::Between(Duration::ZERO));
        // Auto takes Smooth, also without sound, unless that cannot show the monitor.
        let auto = |screen, monitor| Mac {
            sound: false,
            monitor,
            ..mac(Picture::Standard, screen, true)
        };
        let between = Next::Between(Duration::ZERO);
        assert_eq!(follows(own, &auto(false, None)), between);
        assert_eq!(follows(own, &auto(true, None)), between);
        assert_eq!(follows(own, &auto(false, Some(1))), Next::AtOnce);
    }

    #[test]
    fn a_change_that_fails_takes_back_only_what_it_set() {
        let was = Mac {
            virtual_screen: true,
            ..Mac::default()
        };
        assert!(was.auto);
        for (view_only, by_change) in [(false, false), (true, false), (false, true), (true, true)] {
            // The user turned View only on, or off, while the change was made.
            let mut mac = Mac {
                monitor: Some(7),
                sound: !was.sound,
                view_only,
                ..was.clone()
            };
            mac.use_picture(Picture::Standard);
            assert_eq!(mac.new_screen(), None);
            let kept = Kept {
                mac: was.clone(),
                control: by_change,
            };
            kept.undo(&mut mac);
            assert_eq!((mac.quality(), mac.monitor), (was.quality(), was.monitor));
            assert_eq!(mac.new_screen(), was.new_screen());
            assert_eq!(mac.sound, !was.sound, "that was set since");
            assert_eq!(mac.view_only, view_only && !by_change);
        }
    }

    /// Where a test begins.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum At {
        /// The picture of the session is not painted yet.
        Opened,
        Connected,
        /// The next session is on its way, and the last one still runs.
        Changing,
        /// The same, and nothing runs any more.
        Alone,
        Retrying,
        Ended,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Event {
        Changes,
        AsksThere,
        Held,
        InUse,
        /// Someone at the Mac ended what was to hold it.
        HeldNoMore,
        Opens,
        Paints,
        /// The next session does not open, and another try may help.
        Fails,
        /// The Mac refuses it.
        Refuses,
        Lost,
        /// The session ended, and trying again does not help.
        Breaks,
        EndedThere,
        Due,
        RetriesNow,
        Cancels,
        TriesAgain,
        Leaves,
    }

    /// What has to be done.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Does {
        Nothing,
        Connect {
            ask: bool,
        },
        CloseLast,
        Take,
        /// The session that opened is not wanted.
        Drop,
        GoBack,
        CountDown,
        Stop,
        GiveUp,
        CloseWindow,
        /// The window stays, as a session is on its way.
        Stay,
    }

    use self::{At::*, Event::*};

    impl From<Then> for Does {
        fn from(then: Then) -> Self {
            match then {
                Then::Nothing => Self::Nothing,
                Then::GoBack(_) => Self::GoBack,
                Then::CountDown(_) => Self::CountDown,
                Then::Stop => Self::Stop,
                Then::GiveUp => Self::GiveUp,
            }
        }
    }

    /// A window with its Mac, and a clock that only the test moves.
    struct Trial {
        life: Lifecycle,
        mac: Mac,
        now: Instant,
    }

    fn failure(again: bool) -> Failure {
        Failure {
            why: "It did not open.".into(),
            again,
            fault: None,
        }
    }

    impl Trial {
        fn new(at: At, lock_after: bool, view_only: bool) -> Self {
            let mac = Mac {
                picture: Picture::Full,
                auto: false,
                lock_after,
                view_only,
                ..Mac::default()
            };
            let now = Instant::now();
            let life = Lifecycle::first(true, now);
            let mut trial = Self { life, mac, now };
            let way: &[Event] = match at {
                Opened => &[],
                Connected => &[Paints],
                Changing => &[Paints, Changes],
                Alone => &[Paints, Changes, Held],
                Retrying => &[Paints, Lost],
                Ended => &[Paints, Breaks],
            };
            for event in way {
                trial.has(*event);
            }
            trial
        }

        /// This happens to the try that is on its way.
        fn has(&mut self, event: Event) -> Does {
            self.has_for(event, self.life.number)
        }

        fn has_for(&mut self, event: Event, number: u64) -> Does {
            let (life, mac, now) = (&mut self.life, &mut self.mac, self.now);
            let mut held = |held| match life.may_give_way(number, held, false, mac, now) {
                Way::Free => Does::CloseLast,
                Way::Not(then) => then.into(),
            };
            match event {
                Held => return held(Ok(())),
                InUse => return held(Err(NotHeld::InUse)),
                HeldNoMore => {
                    return held(Err(NotHeld::Failed(End {
                        why: "They said no.".into(),
                        again: false,
                        by_mac: true,
                    })));
                }
                _ => {}
            }
            let connects = |next: Option<Try>| match next {
                Some(next) => Does::Connect { ask: next.ask },
                None => Does::Nothing,
            };
            match event {
                Changes => {
                    let standard = |mac: &mut Mac| mac.picture = Picture::Standard;
                    connects(life.change("Standard", standard, Mode::FullQuality, mac))
                }
                AsksThere => {
                    life.waits_for_person(number);
                    Does::Nothing
                }
                Opens if life.opened(number, true, now) => Does::Take,
                Opens => Does::Drop,
                Paints => {
                    // The drawing of a session that is gone is not heard any more.
                    if life.has_session() {
                        life.presented();
                    }
                    Does::Nothing
                }
                Fails => life.not_opened(number, failure(true), mac, now).into(),
                Refuses => life.not_opened(number, failure(false), mac, now).into(),
                Lost => life.ended("Lost.".into(), true, false, mac, now).into(),
                Breaks => life.ended("Broke.".into(), false, false, mac, now).into(),
                EndedThere => life.ended("No.".into(), false, true, mac, now).into(),
                Due => {
                    self.now += Duration::from_secs(15);
                    match life.is_due(number, self.now) {
                        Some(true) => connects(life.try_now()),
                        Some(false) => panic!("no wait is longer"),
                        None => Does::Nothing,
                    }
                }
                Cancels => life.cancel(mac, now).into(),
                RetriesNow => connects(life.try_now()),
                TriesAgain => connects(life.try_again()),
                Leaves => match life.leaves(mac) {
                    super::Leaves::Now => Does::CloseWindow,
                    super::Leaves::Later(None) => Does::Stay,
                    super::Leaves::Later(next) => connects(next),
                },
                Held | InUse | HeldNoMore => unreachable!(),
            }
        }

        fn at(&self) -> At {
            match (&self.life.phase, self.life.kept.is_some()) {
                (Phase::Connected, false) if self.life.first_picture == FirstPicture::Shown => {
                    Connected
                }
                (Phase::Connected, false) => Opened,
                (Phase::Changing(_), true) => Changing,
                (Phase::Changing(_), false) => Alone,
                (Phase::Retrying { .. }, false) => Retrying,
                (Phase::Ended { .. }, false) => Ended,
                (phase, true) => panic!("a session is kept while {phase:?}"),
            }
        }

        /// All that decides what comes next.
        fn all(&self) -> impl PartialEq + std::fmt::Debug + use<> {
            let life = &self.life;
            let settings = (self.mac.picture, self.mac.view_only);
            let flags = (life.leaving, life.control, life.first_picture);
            let tried = life.retries.tried();
            (
                life.phase.clone(),
                life.number,
                self.at(),
                flags,
                settings,
                tried,
            )
        }
    }

    const EVENTS: [Event; 17] = [
        Changes, AsksThere, Held, InUse, HeldNoMore, Opens, Paints, Fails, Refuses, Lost, Breaks,
        EndedThere, Due, RetriesNow, Cancels, TriesAgain, Leaves,
    ];
    const STATES: [At; 6] = [Opened, Connected, Changing, Alone, Retrying, Ended];

    /// The table at the top of this file. The Mac is not to be locked.
    #[test]
    fn each_event_does_what_the_table_says() {
        let (ask, never) = (Does::Connect { ask: true }, Does::Connect { ask: false });
        let table = [
            (Opened, Changes, Changing, ask),
            (Connected, Changes, Changing, ask),
            (Changing, AsksThere, Changing, Does::Nothing),
            (Alone, AsksThere, Alone, Does::Nothing),
            (Changing, Held, Alone, Does::CloseLast),
            (Alone, Held, Alone, Does::CloseLast),
            (Changing, InUse, Connected, Does::GoBack),
            (Alone, InUse, Alone, Does::CloseLast),
            (Changing, HeldNoMore, Connected, Does::GoBack),
            (Alone, HeldNoMore, Ended, Does::GiveUp),
            (Changing, Opens, Opened, Does::Take),
            (Alone, Opens, Opened, Does::Take),
            (Opened, Paints, Connected, Does::Nothing),
            (Changing, Fails, Connected, Does::GoBack),
            (Changing, Refuses, Connected, Does::GoBack),
            (Alone, Fails, Retrying, Does::CountDown),
            (Alone, Refuses, Ended, Does::Stop),
            (Opened, Lost, Retrying, Does::CountDown),
            (Connected, Lost, Retrying, Does::CountDown),
            (Changing, Lost, Alone, Does::Nothing),
            (Opened, Breaks, Ended, Does::Stop),
            (Connected, Breaks, Ended, Does::Stop),
            (Changing, Breaks, Alone, Does::Nothing),
            (Opened, EndedThere, Ended, Does::Stop),
            (Connected, EndedThere, Ended, Does::Stop),
            (Changing, EndedThere, Ended, Does::GiveUp),
            (Retrying, Due, Alone, never),
            (Retrying, RetriesNow, Alone, never),
            (Retrying, Cancels, Ended, Does::Stop),
            (Ended, TriesAgain, Alone, ask),
        ];
        for at in STATES {
            for event in EVENTS {
                let mut trial = Trial::new(at, false, false);
                assert_eq!(trial.at(), at);
                let before = trial.all();
                let does = trial.has(event);
                let row = table.iter().find(|row| (row.0, row.1) == (at, event));
                let Some((.., then, expected)) = row else {
                    // What is not in the table changes nothing.
                    let expected = match event {
                        Opens => Does::Drop,
                        Leaves => Does::CloseWindow,
                        _ => Does::Nothing,
                    };
                    assert_eq!(does, expected, "{at:?}, {event:?}");
                    assert_eq!(trial.all(), before, "{at:?}, {event:?}");
                    continue;
                };
                assert_eq!((trial.at(), does), (*then, *expected), "{at:?}, {event:?}");
                // A session that goes on is as it was, and another is as the user wants it.
                let goes_back = does == Does::GoBack;
                assert!(!goes_back || trial.mac.picture == Picture::Full);
            }
        }
    }

    /// Whatever happens in whatever order, five events deep from every state.
    #[test]
    fn no_order_of_events_breaks_a_rule() {
        /// Goes on from what these events led to. `decided` is set while the last word is
        /// that of the Mac or someone at it.
        fn walk(at: At, events: &mut Vec<Event>, locks: bool, count: &mut usize) {
            let mut trial = Trial::new(at, locks, false);
            let mut decided = false;
            let mut away = matches!(at, Retrying | Ended);
            for (index, &event) in events.iter().enumerate() {
                let (from, had) = (trial.at(), trial.life.has_session());
                let does = trial.has(event);
                // The bar goes with the connection, and comes back only with the next one.
                away = match trial.life.phase {
                    Phase::Connected => false,
                    Phase::Changing(_) => away,
                    Phase::Retrying { .. } | Phase::Ended { .. } => true,
                };
                assert_eq!(trial.life.is_away(), away, "{at:?}, then {events:?}");
                if index + 1 < events.len() {
                    let ends = event == EndedThere && had || does == Does::GiveUp;
                    decided = (decided || ends) && event != TriesAgain;
                    continue;
                }
                *count += 1;
                let said = format!("{at:?}, then {events:?}, locks: {locks}");
                // Only the user has someone at the Mac asked.
                let asks = does == Does::Connect { ask: true };
                assert!(!asks || matches!(event, Changes | TriesAgain), "{said}");
                // What was decided at the Mac is final until the user wants something else.
                let goes_on = matches!(does, Does::Connect { .. } | Does::CountDown);
                assert!(!decided || !goes_on || event == TriesAgain, "{said}");
                // A new picture has to be painted first, and only the session there is counts.
                let takes = trial.life.takes_input(&trial.mac);
                assert_eq!(takes, trial.at() == Connected, "{said}");
                let watches = Mac {
                    view_only: true,
                    ..trial.mac.clone()
                };
                assert!(!trial.life.takes_input(&watches), "{said}");
                // The last session ends only for one that is on its way.
                assert!(does != Does::CloseLast || trial.at() == Alone, "{said}");
                assert!(does != Does::GoBack || from == Changing, "{said}");
                // The window waits only for a Mac that is to be locked, and only once.
                if event == Leaves && does != Does::CloseWindow {
                    assert!(locks && matches!(from, Alone | Retrying), "{said}");
                    assert!(trial.life.is_leaving(), "{said}");
                    assert_eq!(trial.has(Leaves), Does::CloseWindow, "{said}");
                    return;
                }
                // What an earlier try brings changes nothing.
                let before = trial.all();
                let number = trial.life.number.wrapping_sub(1);
                for late in [AsksThere, Held, HeldNoMore, Opens, Fails, Refuses, Due] {
                    let does = trial.has_for(late, number);
                    let none = if late == Opens {
                        Does::Drop
                    } else {
                        Does::Nothing
                    };
                    assert_eq!(does, none, "{said}, then a late {late:?}");
                    assert_eq!(trial.all(), before, "{said}, then a late {late:?}");
                }
            }
            // The window is gone.
            let left = events.last() == Some(&Leaves);
            if left || events.len() == 4 {
                return;
            }
            for event in EVENTS {
                events.push(event);
                walk(at, events, locks, count);
                events.pop();
            }
        }
        let mut count = 0;
        for at in STATES {
            for locks in [false, true] {
                walk(at, &mut Vec::new(), locks, &mut count);
            }
        }
        assert!(count > 100_000, "{count}");
    }

    /// The waits of 1, 2, 4, 8 and 15 seconds, by a clock that the test moves. Then the user
    /// decides. Nobody at the Mac is asked for any of these tries.
    #[test]
    fn a_mac_that_never_comes_back_is_tried_five_times() {
        let mut trial = Trial::new(Connected, true, false);
        trial.now += Duration::from_secs(10);
        let mut does = trial.has(Lost);
        let mut waits = Vec::new();
        while does == Does::CountDown {
            let (number, began) = (trial.life.number, trial.now);
            let step = Duration::from_millis(250);
            while trial.life.is_due(number, trial.now) == Some(false) {
                trial.now += step;
            }
            waits.push((trial.now - began).as_secs_f32());
            assert!(!trial.life.try_now().unwrap().ask);
            assert_eq!(trial.life.is_due(number, trial.now), None, "it is over");
            does = trial.has(Fails);
        }
        assert_eq!((waits, does), (vec![1.0, 2.0, 4.0, 8.0, 15.0], Does::Stop));
        let Phase::Ended { why, again: true } = trial.life.phase() else {
            panic!("the user can try again");
        };
        assert_eq!(*why, "It did not open. The Mac was not locked.");
        // All tries are there again once the user wants one.
        trial.has(TriesAgain);
        assert_eq!(trial.has(Fails), Does::CountDown);
        assert_eq!(trial.life.is_due(trial.life.number, trial.now), Some(false));
    }

    /// A second change before the picture of the first is there.
    #[test]
    fn only_the_last_of_several_changes_gets_the_input() {
        let mut trial = Trial::new(Connected, false, false);
        trial.has(Changes);
        let first = trial.life.number;
        assert_eq!(trial.has(Changes), Does::Nothing, "one at a time");
        assert_eq!(trial.has(Opens), Does::Take);
        assert_eq!(trial.life.coming().unwrap(), "Changing to Standard…");
        trial.life.tiles_ready();
        assert_eq!(trial.has(Changes), Does::Connect { ask: true });
        let second = trial.life.number;
        // Its tiles are painted after all, and it is about to be replaced.
        trial.has(Paints);
        assert!(!trial.life.takes_input(&trial.mac));
        assert_eq!(trial.has_for(Opens, first), Does::Drop);
        assert_eq!(trial.has_for(Refuses, first), Does::Nothing);
        assert_eq!(trial.at(), Changing);
        assert_eq!(trial.has_for(Opens, second), Does::Take);
        assert!(!trial.life.takes_input(&trial.mac));
        trial.life.tiles_ready();
        assert!(trial.life.waits_for_tiles() && !trial.life.takes_input(&trial.mac));
        trial.has(Paints);
        assert!(trial.life.takes_input(&trial.mac) && trial.life.coming().is_none());
    }

    /// Each of these alone keeps the input here, and what is left of them does not come back
    /// with another session.
    #[test]
    fn input_waits_for_a_mac_that_can_take_it() {
        let sets: [fn(&mut Trial); 4] = [
            |trial| trial.life.quiet = true,
            |trial| trial.life.resizing = true,
            |trial| trial.life.control = false,
            |trial| trial.mac.view_only = true,
        ];
        for (index, set) in sets.into_iter().enumerate() {
            let mut trial = Trial::new(Connected, false, false);
            set(&mut trial);
            assert!(!trial.life.takes_input(&trial.mac), "{index}");
            // The clipboard does not depend on where something is on the screen.
            assert_eq!(trial.life.listens(&trial.mac), index == 1);
            trial.has(Changes);
            trial.has(Opens);
            trial.has(Paints);
            // The user still only watches, though the new session was given control.
            assert_eq!(trial.life.takes_input(&trial.mac), index != 3);
        }
    }

    /// With the lock on, off, and on for someone who only watches.
    #[test]
    fn the_window_waits_only_to_have_the_mac_locked() {
        for (lock_after, view_only) in [(true, false), (false, false), (true, true)] {
            for at in STATES {
                let mut trial = Trial::new(at, lock_after, view_only);
                let expected = match (at, lock_after && !view_only) {
                    (Alone, true) => Does::Stay,
                    // Without the rest of the countdown.
                    (Retrying, true) => Does::Connect { ask: false },
                    _ => Does::CloseWindow,
                };
                let case = format!("{at:?}, locks: {lock_after}, watches: {view_only}");
                assert_eq!(trial.has(Leaves), expected, "{case}");
                if expected == Does::CloseWindow {
                    continue;
                }
                assert_eq!(*trial.life.phase(), Phase::Changing(LEAVING.into()));
                // It opens, and the window goes after all.
                assert_eq!(trial.has(Opens), Does::Take);
                assert!(trial.life.is_leaving() && trial.has(Leaves) == Does::CloseWindow);

                // It does not open. Then the user hears that, and nothing is tried again.
                let mut trial = Trial::new(at, lock_after, view_only);
                trial.has(Leaves);
                assert_eq!(trial.has(Fails), Does::Stop, "{case}");
                let Phase::Ended { why, again: true } = trial.life.phase() else {
                    panic!("{case}");
                };
                assert!(why.ends_with("The Mac was not locked."), "{case}");
                assert!(!trial.life.is_leaving());
            }
        }
    }

    /// The sleep of the Mac's display goes on through a change that does not work out, and a
    /// new session tells of it anew.
    #[test]
    fn a_sleeping_mac_is_not_forgotten() {
        for (event, sleeps) in [(Refuses, true), (Opens, false)] {
            let mut trial = Trial::new(Connected, false, false);
            trial.life.asleep = true;
            trial.has(Changes);
            trial.has(event);
            assert_eq!(trial.life.asleep, sleeps, "{event:?}");
        }
    }
}
