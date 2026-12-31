//! Counts what a session does, to show where its time goes. It holds nothing of
//! what is on the Mac's screen.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use farpane_media::Route;

use crate::observed::VideoNote;

/// What happened since the last look.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    pub over: Duration,
    /// Updates of the picture from the Mac, their compressed bytes, and the
    /// pixels they changed.
    pub updates: u32,
    pub bytes: u64,
    pub pixels: u64,
    /// The longest time without an update, up to now if it still lasts.
    pub longest_gap: Duration,
    /// Waiting for the rest of a message that had begun to arrive.
    pub receiving: Duration,
    pub decoding: Duration,
    /// The longest that a picture of the video waited for the decoder.
    pub decode_wait: Duration,
    /// Times decoding fell so far behind that the Mac was asked to stop, or that video
    /// was passed over up to its next whole picture.
    pub pauses: u32,
    /// Video packets that never came.
    pub lost: u64,
    /// The most the video may take now, in bits a second. 0 if it is no video.
    pub limit: u32,
    /// What decodes the video, once some was.
    pub decoder: Option<Route>,
    pub sound: SoundStats,
    /// Pictures drawn in the window, and the time that took.
    pub drawn: u32,
    pub drawing: Duration,
    /// The longest a change waited until it was drawn, up to now if it still does.
    pub draw_wait: Duration,
    /// How long the decoder waited while the picture was being drawn.
    pub held_up: Duration,
}

/// How the Mac's sound arrives and plays.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SoundStats {
    /// Units that arrived, 10 ms each, and those that never came.
    pub units: u32,
    pub lost: u32,
    /// Times nothing was left to play.
    pub gaps: u32,
    /// The loudest sample, from 0 to 1.
    pub peak: f32,
    /// How long it waits before it is played, most recently.
    pub waiting: Duration,
}

pub struct Meter {
    state: Mutex<State>,
    /// What has come of the video, which a look does not reset.
    pub(crate) video: VideoNote,
}

struct State {
    stats: Stats,
    since: Instant,
    updated: Instant,
    /// Oldest change in the next picture, and in the one the single drawing
    /// thread has already taken. They may both be waiting at the same time.
    pending: Option<Instant>,
    drawing: Option<Instant>,
}

impl Default for Meter {
    fn default() -> Self {
        let now = Instant::now();
        let state = Mutex::new(State {
            stats: Stats::default(),
            since: now,
            updated: now,
            pending: None,
            drawing: None,
        });
        Self {
            state,
            video: VideoNote::default(),
        }
    }
}

impl Meter {
    pub(crate) fn decoded(&self, receiving: Duration, decoding: Duration) {
        let stats = &mut self.lock().stats;
        stats.receiving += receiving;
        stats.decoding += decoding;
    }

    /// A picture of the video waited so long for the decoder, which has it now.
    pub(crate) fn waited(&self, time: Duration) {
        let stats = &mut self.lock().stats;
        stats.decode_wait = stats.decode_wait.max(time);
    }

    pub(crate) fn updated(&self, pixels: usize, bytes: usize, now: Instant) {
        let mut state = self.lock();
        let gap = now - std::mem::replace(&mut state.updated, now);
        let stats = &mut state.stats;
        stats.updates += 1;
        stats.pixels += pixels as u64;
        stats.bytes += bytes as u64;
        stats.longest_gap = stats.longest_gap.max(gap);
    }

    pub(crate) fn limited(&self, bits: u32) {
        self.lock().stats.limit = bits;
    }

    pub(crate) fn decoder(&self, route: Route) {
        self.lock().stats.decoder = Some(route);
    }

    pub(crate) fn lost(&self, packets: u64) {
        self.lock().stats.lost += packets;
    }

    /// Take in a unit of sound, and how many were missing before it.
    pub(crate) fn heard(&self, lost: u32, gaps: u32, peak: f32, waiting: Duration) {
        let sound = &mut self.lock().stats.sound;
        sound.units += 1;
        sound.lost += lost;
        sound.gaps += gaps;
        sound.peak = sound.peak.max(peak);
        sound.waiting = waiting;
    }

    pub(crate) fn paused(&self) {
        self.lock().stats.pauses += 1;
    }

    /// These two transitions run under the screen lock. An RFB update can
    /// finish being counted later than its pixels are shown.
    pub(crate) fn published(&self, since: Instant) {
        self.lock().pending.get_or_insert(since);
    }

    pub(crate) fn begin_draw(&self, held_up: Duration) {
        let mut state = self.lock();
        state.stats.held_up += held_up;
        // A failed upload can be retried with the whole picture.
        let pending = state.pending.take();
        state.drawing = state.drawing.or(pending);
    }

    pub(crate) fn discard_pending(&self) {
        self.lock().pending = None;
    }

    pub(crate) fn stop_drawing(&self) {
        let mut state = self.lock();
        state.pending = None;
        state.drawing = None;
    }

    /// The drawing thread presented its snapshot. A window-only redraw
    /// with no new picture does not count.
    pub fn drew(&self, drawing: Duration) {
        self.drew_at(drawing, Instant::now());
    }

    fn drew_at(&self, drawing: Duration, now: Instant) {
        let mut state = self.lock();
        let Some(since) = state.drawing.take() else {
            return;
        };
        let stats = &mut state.stats;
        stats.draw_wait = stats.draw_wait.max(now - since);
        stats.drawn += 1;
        stats.drawing += drawing;
    }

    /// Everything since the last call. Only one place may ask.
    pub fn take(&self, now: Instant) -> Stats {
        let mut state = self.lock();
        let mut stats = std::mem::take(&mut state.stats);
        (state.stats.limit, state.stats.decoder) = (stats.limit, stats.decoder);
        stats.over = now - std::mem::replace(&mut state.since, now);
        stats.longest_gap = stats.longest_gap.max(now - state.updated);
        if let Some(since) = state.drawing.or(state.pending) {
            stats.draw_wait = stats.draw_wait.max(now - since);
        }
        stats
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no holder panics")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_wait_to_be_drawn() {
        let meter = Meter::default();
        let ms = Duration::from_millis;
        let start = Instant::now();
        meter.published(start);
        meter.begin_draw(ms(0));
        meter.drew_at(ms(1), start + ms(4));
        // The decoder can finish counting the message after presentation.
        meter.updated(1, 1, start + ms(5));
        assert_eq!(meter.take(start + ms(5)).draw_wait, ms(4));
        assert_eq!(meter.take(start + ms(900)).draw_wait, ms(0), "still");

        for t in [910, 920, 930] {
            meter.published(start + ms(t));
        }
        assert_eq!(meter.take(start + ms(930)).draw_wait, ms(20), "a stall");
        // The last change came too late for this drawing.
        meter.begin_draw(ms(0));
        meter.published(start + ms(939));
        meter.drew_at(ms(2), start + ms(940));
        assert_eq!(meter.take(start + ms(941)).draw_wait, ms(30));
        assert_eq!(meter.take(start + ms(1031)).draw_wait, ms(92));
        meter.begin_draw(ms(0));
        meter.drew_at(ms(1), start + ms(1032));
        assert_eq!(meter.take(start + ms(1033)).draw_wait, ms(93));
        assert_eq!(meter.take(start + ms(2000)).draw_wait, ms(0));
    }

    #[test]
    fn a_gap_counts_while_it_lasts_and_across_looks() {
        let meter = Meter::default();
        let ms = Duration::from_millis;
        let start = Instant::now();
        meter.updated(10, 5, start);
        meter.take(start);
        meter.updated(10, 5, start + ms(300));
        meter.updated(20, 6, start + ms(400));
        let first = meter.take(start + ms(500));
        assert_eq!((first.updates, first.pixels, first.bytes), (2, 30, 11));
        assert_eq!((first.over, first.longest_gap), (ms(500), ms(300)));
        // Nothing came at all.
        let second = meter.take(start + ms(1500));
        assert_eq!((second.updates, second.longest_gap), (0, ms(1100)));
        meter.updated(1, 1, start + ms(1600));
        assert_eq!(meter.take(start + ms(1600)).longest_gap, ms(1200));
    }
}
