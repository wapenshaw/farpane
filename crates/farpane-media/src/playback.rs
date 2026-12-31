//! What every system's speaker shares: the sound that waits to be played, and the
//! thread that hands it to a device. `speaker.rs` and `linux_speaker.rs` are the
//! devices.

use std::collections::VecDeque;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;

pub(crate) const RATE: u32 = 48_000;
/// A sample for the left and one for the right.
pub(crate) type Frame = [f32; 2];
/// How much to collect before playing, which covers packets that come unevenly.
/// It grows each time that was not enough, and shrinks again.
const START: usize = frames(60);
const START_MOST: usize = frames(240);
const START_STEP: usize = frames(40);
/// More than this waits too long behind the picture.
const LONGEST: usize = frames(400);
/// Sound that begins or ends anywhere else than at zero makes a click.
const FADE: usize = frames(5);
/// Now and then the reserve is trimmed, since the Mac's clock and this one's
/// never run at quite the same speed: whatever was never needed for so long,
/// beyond a little to spare, and at most so much at once.
const TRIM_EVERY: usize = frames(10_000);
const SPARE: usize = frames(20);
const TRIM: usize = frames(20);
/// How long to wait before looking for an output again.
const RETRY: Duration = Duration::from_secs(1);

pub(crate) const fn frames(ms: usize) -> usize {
    RATE as usize / 1000 * ms
}

/// Dropping it stops the sound.
pub struct Speaker {
    waiting: Arc<Mutex<Waiting>>,
}

pub(crate) struct Waiting {
    frames: VecDeque<Frame>,
    /// Enough has been collected.
    playing: bool,
    start: usize,
    /// How many frames were played, and how many were added, since the last
    /// break. Both only matter up to [`FADE`].
    played: usize,
    added: usize,
    /// The least that waited, and the frames played, since the last trim.
    lowest: usize,
    since_trim: usize,
    /// How often nothing was left to play.
    gaps: u32,
}

impl Default for Waiting {
    fn default() -> Self {
        Self {
            frames: VecDeque::new(),
            playing: false,
            start: START,
            played: 0,
            added: FADE,
            lowest: usize::MAX,
            since_trim: 0,
            gaps: 0,
        }
    }
}

/// From 0 to 1 over the first [`FADE`] frames.
fn gain(frame: usize) -> f32 {
    (frame as f32 / FADE as f32).min(1.0)
}

impl Waiting {
    fn add(&mut self, samples: &[f32]) {
        for pair in samples.as_chunks().0 {
            let [left, right]: Frame = *pair;
            let gain = gain(self.added);
            self.frames.push_back([left * gain, right * gain]);
            self.added = (self.added + 1).min(FADE);
        }
        if self.frames.len() > LONGEST {
            self.trim(self.frames.len() - self.start);
        }
    }

    /// Stand in for lost sound, so that what follows stays in time.
    fn conceal(&mut self, missing: usize) {
        // Backwards from where it stopped joins without a jump.
        let end = self.frames.len();
        for i in 0..missing {
            let gain = 1.0 - gain(i);
            let mirrored = end.checked_sub(i + 1).filter(|_| gain > 0.0);
            let [left, right] = mirrored.map_or([0.0; 2], |at| self.frames[at]);
            self.frames.push_back([left * gain, right * gain]);
        }
        self.added = 0;
    }

    /// Fill `out`, with silence where there is nothing.
    fn take(&mut self, out: &mut [Frame]) {
        out.fill([0.0; 2]);
        if !self.playing {
            if self.frames.len() < self.start.max(out.len() + FADE) {
                return;
            }
            self.playing = true;
            self.played = 0;
            self.lowest = usize::MAX;
            self.since_trim = 0;
        }
        // Enough for a fade always stays behind, as this is only known now.
        let dry = self.frames.len() < out.len() + FADE;
        let len = self.frames.len().min(out.len());
        for (i, (out, frame)) in out.iter_mut().zip(self.frames.drain(..len)).enumerate() {
            let last = if dry { gain(len - 1 - i) } else { 1.0 };
            let gain = gain(self.played) * last;
            *out = frame.map(|sample| sample * gain);
            self.played = (self.played + 1).min(FADE);
        }
        if dry {
            self.frames.clear();
            self.playing = false;
            self.added = 0;
            self.gaps += 1;
            self.start = (self.start + START_STEP).min(START_MOST);
            return;
        }
        self.lowest = self.lowest.min(self.frames.len());
        self.since_trim += out.len();
        if self.since_trim >= TRIM_EVERY {
            let unused = self.lowest.saturating_sub(SPARE);
            if unused >= FADE {
                self.trim(unused.min(TRIM));
            }
            self.start = self.start.saturating_sub(START_STEP / 2).max(START);
            self.lowest = usize::MAX;
            self.since_trim = 0;
        }
    }

    /// Leave out about this many frames, where what comes after them continues
    /// best, and blend the two.
    fn trim(&mut self, frames: usize) {
        let last = frames.min(self.frames.len().saturating_sub(FADE));
        let first = last.saturating_sub(TRIM / 2);
        let likeness = |skip: usize| -> f32 {
            let pairs = self.frames.iter().zip(self.frames.range(skip..));
            let pairs = pairs.take(FADE);
            let (mut product, mut energy) = (0.0, f32::EPSILON);
            for (a, b) in pairs {
                product += a[0] * b[0] + a[1] * b[1];
                energy += b[0] * b[0] + b[1] * b[1];
            }
            product / energy.sqrt()
        };
        let best = (first..=last)
            .map(|skip| (skip, likeness(skip)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let Some((skip, _)) = best.filter(|&(skip, _)| skip > 0) else {
            return;
        };
        for i in 0..FADE {
            let (from, to) = (self.frames[i], self.frames[skip + i]);
            let share = gain(i);
            let blend = |side: usize| from[side] * (1.0 - share) + to[side] * share;
            self.frames[skip + i] = [blend(0), blend(1)];
        }
        self.frames.drain(..skip);
    }
}

/// Where the sound goes, on the thread that hands it over.
pub(crate) trait Device {
    type Error: Clone;

    /// Wait until the device wants more, then have `fill` write it. An error means
    /// that the device is of no more use.
    fn play(&mut self, fill: impl FnOnce(&mut [Frame])) -> Result<(), Self::Error>;
}

/// Play what waits for as long as its [`Speaker`] lives, opening a device again
/// after it goes away or changes. `opened` hears how the first try went, and there
/// is no second one if that failed.
pub(crate) fn run<D: Device>(
    shared: &Weak<Mutex<Waiting>>,
    opened: mpsc::Sender<Result<(), D::Error>>,
    open: impl Fn() -> Result<D, D::Error>,
) {
    let mut opened = Some(opened);
    while let Some(waiting) = shared.upgrade() {
        drop(waiting);
        let output = open();
        let failed = output.is_err();
        if let Some(opened) = opened.take() {
            let _ = opened.send(output.as_ref().map(drop).map_err(Clone::clone));
            if failed {
                break;
            }
        }
        if let Ok(mut output) = output {
            // It ends with an error when the output goes away or changes.
            while let Some(waiting) = shared.upgrade() {
                let fill = |out: &mut [Frame]| {
                    waiting.lock().expect("no holder panics").take(out);
                };
                if output.play(fill).is_err() {
                    break;
                }
            }
        }
        if failed {
            thread::sleep(RETRY);
        }
    }
}

impl Speaker {
    /// One with nothing that plays it yet, and what [`run`] takes to do that.
    pub(crate) fn unplayed() -> (Self, Weak<Mutex<Waiting>>) {
        let waiting = Arc::new(Mutex::new(Waiting::default()));
        let shared = Arc::downgrade(&waiting);
        (Self { waiting }, shared)
    }

    /// Play these after what is waiting: left and right in turn, 48,000 of each
    /// a second.
    pub fn play(&self, samples: &[f32]) {
        self.waiting.lock().expect("no holder panics").add(samples);
    }

    /// Stand in for this many lost samples of each side.
    pub fn conceal(&self, samples: usize) {
        self.waiting
            .lock()
            .expect("no holder panics")
            .conceal(samples);
    }

    /// How long the sound waits before it is played, and how often it ran out.
    pub fn state(&self) -> (Duration, u32) {
        let waiting = self.waiting.lock().expect("no holder panics");
        let ms = waiting.frames.len() / frames(1);
        (Duration::from_millis(ms as u64), waiting.gaps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PITCH: f32 = 440.0;
    const LOUD: f32 = 0.1;

    /// What is played of a steady tone that arrives in units of 10 ms.
    /// `arrives` gives the time in ms at which a unit comes, if it does.
    fn play(seconds: usize, arrives: impl Fn(usize) -> Option<f64>) -> (Vec<f32>, Waiting) {
        let mut waiting = Waiting::default();
        let (mut unit, mut played) = (0, Vec::new());
        for tick in 0..seconds * 100 {
            loop {
                match arrives(unit) {
                    Some(at) if at > tick as f64 * 10.0 => break,
                    Some(_) => {
                        let tone = |i: usize| {
                            let turns = f64::from(PITCH) * i as f64 / f64::from(RATE);
                            (turns.fract() * std::f64::consts::TAU).sin() as f32 * LOUD
                        };
                        let first = unit * 480;
                        let samples: Vec<f32> = (first..first + 480)
                            .flat_map(|i| [tone(i), tone(i)])
                            .collect();
                        waiting.add(&samples);
                    }
                    None => waiting.conceal(480),
                }
                unit += 1;
            }
            let mut out = [[9.0; 2]; 480];
            waiting.take(&mut out);
            played.extend(out.iter().map(|frame| frame[0]));
        }
        (played, waiting)
    }

    /// The largest step from one sample to the next. A click is a large one.
    fn roughest(played: &[f32]) -> f32 {
        let steps = played.windows(2).map(|pair| (pair[1] - pair[0]).abs());
        steps.fold(0.0, f32::max)
    }

    /// The tone's own steps, and a little for the blends.
    const SMOOTH: f32 = LOUD * std::f32::consts::TAU * PITCH / RATE as f32 * 1.25;

    #[test]
    fn an_even_stream_is_played_whole() {
        let (played, waiting) = play(30, |unit| Some(unit as f64 * 10.0));
        assert!(roughest(&played) < SMOOTH, "{}", roughest(&played));
        assert_eq!(waiting.gaps, 0);
        let loud = played.iter().filter(|sample| sample.abs() > LOUD / 100.0);
        assert!(loud.count() > 29 * RATE as usize);
    }

    #[test]
    fn lost_units_do_not_click() {
        let (played, waiting) = play(20, |unit| {
            (unit % 37 != 5 && unit % 211 > 2).then_some(unit as f64 * 10.0)
        });
        assert!(roughest(&played) < SMOOTH, "{}", roughest(&played));
        assert_eq!(waiting.gaps, 0);
    }

    #[test]
    fn it_learns_to_bridge_a_network_that_stops() {
        // Every 3 s nothing comes for 120 ms, and then everything at once.
        let stalls = |unit: usize| {
            let at = unit as f64 * 10.0;
            let into = at % 3000.0;
            Some(if into < 120.0 { at - into + 120.0 } else { at })
        };
        let (played, waiting) = play(60, stalls);
        assert!(roughest(&played) < SMOOTH, "{}", roughest(&played));
        assert!(waiting.gaps <= 2, "{} gaps", waiting.gaps);
    }

    #[test]
    fn different_clocks_neither_click_nor_pile_up() {
        for speed in [0.999, 1.001] {
            let (played, waiting) = play(300, |unit| Some(unit as f64 * 10.0 * speed));
            assert!(roughest(&played) < SMOOTH, "{}", roughest(&played));
            assert!(waiting.frames.len() < frames(150), "at {speed}");
            assert!(waiting.gaps <= 6, "{} gaps at {speed}", waiting.gaps);
        }
    }

    #[test]
    fn a_long_wait_is_cut_short() {
        let mut waiting = Waiting::default();
        waiting.add(&vec![0.5; LONGEST * 2 + 2]);
        assert!(waiting.frames.len() <= START + TRIM);
    }
}
