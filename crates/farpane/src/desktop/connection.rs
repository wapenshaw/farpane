//! Trying again after a lost connection. The last picture stays, dimmed, while
//! the countdown runs, and each try keeps the settings the user made in this
//! window.

use std::time::{Duration, Instant};

use gpui::{App, Context, Task, Window};

use super::Desktop;
use super::lifecycle::Then;
use crate::link::Held;
use crate::running;

/// The waits before each try again. Then Farpane stops, and the user decides.
const WAITS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];
/// How often the countdown is drawn, and whether its time is up.
const TICK: Duration = Duration::from_millis(250);
/// The wait before the Mac is held again, if that failed.
const HOLD_AGAIN: Duration = Duration::from_secs(1);

/// How long a connection must have worked for the tries to start over. A Mac that
/// opens and fails again and again would be tried forever otherwise.
const WORKED: Duration = Duration::from_secs(60);

/// The tries after a lost connection, and how many are used up.
#[derive(Default)]
pub struct Retries {
    tried: usize,
    /// When the last connection opened.
    opened: Option<Instant>,
    /// Since when there was always one. A change of the picture does not end that.
    since: Option<Instant>,
}

impl Retries {
    /// For a connection that has just opened, before any try.
    pub fn first(now: Instant) -> Self {
        Self {
            tried: 0,
            opened: Some(now),
            since: Some(now),
        }
    }

    /// The user changed something, so all tries are there again. The connection that
    /// there is goes on.
    pub fn start_over(&mut self) {
        self.tried = 0;
    }

    /// The wait before the next try, or `None` once the tries are used up.
    pub fn next(&self) -> Option<Duration> {
        WAITS.get(self.tried).copied()
    }

    /// How many tries are used up.
    pub fn tried(&self) -> usize {
        self.tried
    }

    /// Counts a try, which is used up even if it opens a connection.
    pub fn tries(&mut self) {
        self.tried += 1;
    }

    pub fn opened(&mut self, now: Instant) {
        self.opened = Some(now);
        self.since.get_or_insert(now);
    }

    /// The last connection was lost, and none has opened since.
    pub fn is_lost(&self) -> bool {
        self.since.is_none()
    }

    /// How long there has been a connection.
    pub fn connected(&self, now: Instant) -> Option<Duration> {
        Some(now.saturating_duration_since(self.since?))
    }

    /// The connection was lost. If it had worked, all tries are there again.
    pub fn lost(&mut self, now: Instant) {
        let opened = self.opened.take();
        self.since = None;
        if opened.is_some_and(|opened| now.saturating_duration_since(opened) >= WORKED) {
            self.tried = 0;
        }
    }
}

impl Desktop {
    /// Do what has to be done now that a session ended or did not open.
    pub(super) fn then(&mut self, then: Then, window: &Window, cx: &mut Context<Self>) {
        match then {
            Then::Nothing => {}
            Then::GoBack(why) => self.go_back(&why, cx),
            Then::CountDown(number) => self.countdown(number, window, cx),
            Then::GiveUp => {
                // Even if it is just about to open, nobody takes it any more.
                self._connecting = Task::ready(());
                self.over();
            }
            Then::Stop => self.over(),
        }
        cx.notify();
    }

    /// There is no session, and nothing else holds the Mac either.
    fn over(&mut self) {
        self.holding = None;
        self.sound.stop();
    }

    /// Show the countdown to the next try, and make that try when its time is up.
    fn countdown(&mut self, number: u64, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let waiting = this.update_in(cx, |this, window, cx| {
                    // Another try, or a stop, has replaced this countdown.
                    let is_due = this.life.is_due(number, Instant::now())?;
                    if is_due {
                        this.attempt(window, cx);
                    }
                    cx.notify();
                    (!is_due).then_some(())
                });
                if !matches!(waiting, Ok(Some(()))) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The next connection takes the decoder that is chosen by now, not the one that was
    /// chosen as the window opened.
    pub(super) fn follow_decoder(&mut self, cx: &App) {
        self.access.decoder = running::here(cx).read(cx).store().decoder.route();
    }

    /// Hold the Mac until a session has it again, or there will be none.
    pub(super) fn keep_holding(&mut self, held: Held, window: &Window, cx: &mut Context<Self>) {
        let access = self.access.clone();
        self.holding = Some(cx.spawn_in(window, async move |this, cx| {
            let timer = cx.background_executor().clone();
            let wait = || timer.timer(HOLD_AGAIN);
            if let Some(why) = access.keep_holding(held, wait).await {
                let _ = this.update_in(cx, |this, window, cx| {
                    let then = this.life.give_up(&why, &this.mac, Instant::now());
                    this.then(then, window, cx);
                });
            }
        }));
    }

    /// Connect now, with the settings of this window, without waiting for the countdown.
    pub(super) fn attempt(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(next) = self.life.try_now() {
            self.connect(next, window, cx);
        }
    }

    /// Stop trying.
    pub(super) fn cancel(&mut self, window: &Window, cx: &mut Context<Self>) {
        let then = self.life.cancel(&self.mac, Instant::now());
        self.then(then, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tries_wait_one_two_four_eight_and_fifteen_seconds_then_stop() {
        let mut retries = Retries::default();
        let mut waits = Vec::new();
        while let Some(wait) = retries.next() {
            waits.push(wait.as_secs());
            retries.tries();
        }
        assert_eq!(waits, [1, 2, 4, 8, 15]);
    }

    #[test]
    fn a_mac_that_opens_and_fails_at_once_is_not_tried_forever() {
        // The Mac sends video and never confirms it, six times in a row.
        let mut now = Instant::now();
        let mut retries = Retries::first(now);
        let mut waits = Vec::new();
        for _ in 0..6 {
            now += Duration::from_secs(12);
            retries.lost(now);
            let Some(wait) = retries.next() else { break };
            waits.push(wait.as_secs());
            retries.tries();
            retries.opened(now);
        }
        assert_eq!(waits, [1, 2, 4, 8, 15]);
        assert_eq!(retries.next(), None);
    }

    #[test]
    fn the_time_connected_goes_on_through_a_change_and_not_through_a_loss() {
        let (now, minute) = (Instant::now(), Duration::from_secs(60));
        let mut retries = Retries::first(now);
        // Another picture opens a new connection before the old one goes. If it does
        // not, the old one stays.
        retries.start_over();
        assert_eq!(retries.connected(now + minute), Some(minute));
        retries.opened(now + minute);
        assert_eq!(retries.connected(now + minute * 2), Some(minute * 2));
        retries.lost(now + minute * 2);
        assert_eq!(retries.connected(now + minute * 3), None);
        retries.opened(now + minute * 3);
        assert_eq!(retries.connected(now + minute * 4), Some(minute));
    }

    #[test]
    fn a_connection_that_worked_gives_all_tries_back() {
        let now = Instant::now();
        let mut retries = Retries::first(now);
        retries.tries();
        retries.tries();
        retries.opened(now);
        retries.lost(now + WORKED);
        assert_eq!(retries.next(), Some(WAITS[0]));
        // A loss without a connection since then changes nothing.
        retries.tries();
        retries.lost(now + WORKED * 3);
        assert_eq!(retries.next(), Some(WAITS[1]));
    }
}
