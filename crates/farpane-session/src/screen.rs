//! The Mac's picture, between the thread that decodes it and the one that draws
//! it.
//!
//! The Mac does not say where one frame ends. A frame counts as complete when
//! the next update starts higher on the screen, or when nothing has changed for
//! a moment. A slow link shows progress before that.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use farpane_media::{Chroma, VideoFrame};
use farpane_protocol::frame::{Frame, Rect};

use crate::stats::Meter;
use crate::still::Still;

/// A frame is complete once nothing has come for this long. The bands of one
/// frame come 1 to 4 ms apart, and up to 7 ms before a large one, as OpenScreens
/// measured on an M4 Mac. So this grows as far as [`LONGEST_PAUSE`] when bands are
/// seen to pause longer.
const PAUSE: Duration = Duration::from_millis(3);
const LONGEST_PAUSE: Duration = Duration::from_millis(8);
/// How long a pause that was seen counts at least. It is forgotten within twice
/// that.
const REMEMBER: Duration = Duration::from_millis(250);
/// Changes are never held back longer than this, two frames at 60 Hz. The Mac can
/// need all the time between two frames to send one.
const LONGEST: Duration = Duration::from_millis(33);
/// A picture of a new size replaces the old one once it is complete, or after
/// this long.
const REPLACE: Duration = Duration::from_secs(2);
/// Beyond this many changed areas, one around them all is cheaper to draw.
const MAX_RECTS: usize = 32;

#[derive(Default)]
pub struct Screen {
    state: Mutex<State>,
    changed: Condvar,
}

/// What there is to draw.
pub enum Picture<'a> {
    /// The Mac's pixels, and which of them changed.
    Pixels(&'a Frame, &'a [Rect]),
    Video(&'a Video),
}

/// A picture of High Performance: one video picture, or four strips of a large
/// screen, one below the other.
pub struct Video {
    size: (u16, u16),
    chroma: Chroma,
    /// Each with whether it has still to be drawn.
    strips: Vec<Option<(VideoFrame, bool)>>,
}

impl Video {
    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Whether one sample of color stands for four pixels.
    pub fn half_color(&self) -> bool {
        self.chroma == Chroma::Half
    }

    /// The strips to draw, or `all` of them: the row each starts at, how many of
    /// its rows count, and its planes. The last strip can reach past the bottom.
    pub fn strips(&self, all: bool) -> impl Iterator<Item = (u16, u16, &VideoFrame)> {
        let strips = self.strips.iter().enumerate();
        strips.filter_map(move |(at, strip)| {
            let (frame, _) = strip.as_ref().filter(|(_, new)| all || *new)?;
            let height = frame.size().1;
            let top = height.checked_mul(at as u16)?;
            let rows = self.size.1.checked_sub(top)?.min(height);
            (rows > 0).then_some((top, rows, frame))
        })
    }
}

#[derive(Default)]
struct State {
    meter: Arc<Meter>,
    /// Where updates are painted. It can hold parts of two frames.
    frame: Option<Frame>,
    /// What there is to draw. It only changes when a frame is complete, so that
    /// the start of the next one never shows in it.
    front: Option<Frame>,
    /// The newest picture of High Performance, which has no other, and whether
    /// it has still to be drawn.
    video: Option<Video>,
    new_video: bool,
    /// One of another size that lacks strips. It takes the place of `video` once it is
    /// whole, so that no part of a picture is ever black.
    next_video: Option<Video>,
    /// Changes of the frame now arriving.
    arriving: Option<Arriving>,
    /// Since when a message has been arriving or decoding.
    reading: Option<Instant>,
    /// The top of the last update, and when it was painted.
    last: Option<(u16, Instant)>,
    pauses: Pauses,
    /// Changes to draw now.
    ready: Vec<Rect>,
    /// How long the decoder has waited for the picture since it was last drawn.
    held_up: Duration,
    /// Draw again even without changes.
    nudged: bool,
    closed: bool,
}

struct Arriving {
    rects: Vec<Rect>,
    /// The top of its last update.
    top: u16,
    first: Instant,
    last: Instant,
    /// Hold a resize until the framebuffer has received every pixel once.
    replacing: bool,
}

/// The longest pauses that a frame went on after, lately and before that.
#[derive(Default)]
struct Pauses {
    since: Option<Instant>,
    now: Duration,
    before: Duration,
}

impl Pauses {
    /// A frame went on after this pause, so it was not its end.
    fn saw(&mut self, pause: Duration, now: Instant) {
        // Much longer was the Mac doing nothing, rather than one slow band.
        if !(PAUSE..=LONGEST_PAUSE * 2).contains(&pause) {
            return;
        }
        let age = self.age(now);
        if age.is_none_or(|age| age >= REMEMBER) {
            let lately = age.is_some_and(|age| age < REMEMBER * 2);
            self.before = if lately { self.now } else { Duration::ZERO };
            (self.since, self.now) = (Some(now), Duration::ZERO);
        }
        self.now = self.now.max(pause);
    }

    /// How long a pause has to be to end a frame.
    fn end(&self, now: Instant) -> Duration {
        let seen = match self.age(now) {
            Some(age) if age < REMEMBER => self.now.max(self.before),
            Some(age) if age < REMEMBER * 2 => self.now,
            _ => return PAUSE,
        };
        // The same pause is not as long twice.
        (seen + seen / 4 + Duration::from_millis(1)).clamp(PAUSE, LONGEST_PAUSE)
    }

    fn age(&self, now: Instant) -> Option<Duration> {
        Some(now.saturating_duration_since(self.since?))
    }
}

impl State {
    /// Whether to draw at `now`, or how long to wait before asking again.
    fn due(&mut self, now: Instant) -> Result<(), Option<Duration>> {
        let left = self.arriving.as_ref().map(|arriving| {
            let due = if arriving.replacing {
                arriving.first + REPLACE
            } else if self.reading.is_some() {
                // What takes long to arrive or to decode is no pause.
                arriving.first + LONGEST
            } else {
                (arriving.last + self.pauses.end(arriving.last)).min(arriving.first + LONGEST)
            };
            due.saturating_duration_since(now)
        });
        if left == Some(Duration::ZERO) {
            self.release();
        }
        if std::mem::take(&mut self.nudged) || self.new_video || !self.ready.is_empty() {
            Ok(())
        } else {
            Err(left)
        }
    }

    /// The frame that was arriving is complete, or has waited long enough.
    fn release(&mut self) {
        let Some(arriving) = self.arriving.take() else {
            return;
        };
        if let Some(frame) = &self.frame {
            let front = self.front.take_if(|front| front.size() == frame.size());
            let front = front.unwrap_or_else(|| Frame::new(frame.size()));
            let front = self.front.insert(front);
            for rect in &arriving.rects {
                front.copy(*rect, frame);
            }
        }
        if !arriving.rects.is_empty() {
            self.meter.published(arriving.first);
        }
        for rect in arriving.rects {
            add(&mut self.ready, rect);
        }
    }

    /// Before this is painted: whether it belongs to the next frame.
    fn arrives(&mut self, rect: Rect, starts_update: bool) {
        let next = |a: &Arriving| !a.replacing && rect.y < a.top;
        if starts_update && self.arriving.as_ref().is_some_and(next) {
            self.release();
        }
    }

    fn arrived(&mut self, rect: Rect, starts_update: bool, now: Instant) {
        let (mut top, last) = self.last.unwrap_or((rect.y, now));
        if starts_update {
            if rect.y > top {
                let came = self.reading.unwrap_or(now);
                self.pauses.saw(came.saturating_duration_since(last), now);
            }
            top = rect.y;
        }
        self.last = Some((top, now));
        let arriving = self
            .arriving
            .get_or_insert_with(|| Arriving::new(rect.y, false, now));
        if starts_update {
            arriving.top = rect.y;
        }
        arriving.last = now;
        add(&mut arriving.rects, rect);
    }
}

impl Arriving {
    fn new(top: u16, replacing: bool, now: Instant) -> Self {
        Self {
            rects: Vec::new(),
            top,
            first: now,
            last: now,
            replacing,
        }
    }
}

fn add(rects: &mut Vec<Rect>, rect: Rect) {
    let edges = |r: &Rect| {
        let (left, top) = (u32::from(r.x), u32::from(r.y));
        let (right, bottom) = (left + u32::from(r.width), top + u32::from(r.height));
        (left, top, right, bottom)
    };
    let covers = |outer: &Rect, inner: &Rect| {
        let (o, i) = (edges(outer), edges(inner));
        o.0 <= i.0 && o.1 <= i.1 && o.2 >= i.2 && o.3 >= i.3
    };
    if rect.byte_len() == 0 || rects.iter().any(|old| covers(old, &rect)) {
        return;
    }
    rects.retain(|old| !covers(&rect, old));
    rects.push(rect);
    if rects.len() > MAX_RECTS {
        let (left, top, right, bottom) = rects
            .iter()
            .map(edges)
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
            .expect("just added one");
        // Every edge was inside a frame, so they fit again.
        *rects = vec![Rect {
            x: left as u16,
            y: top as u16,
            width: (right - left) as u16,
            height: (bottom - top) as u16,
        }];
    }
}

impl Screen {
    pub(crate) fn meter(&self) -> Arc<Meter> {
        Arc::clone(&self.lock().meter)
    }

    /// Add pixels to a desktop of `size`. A new size starts a new picture.
    pub fn paint(
        &self,
        size: (u16, u16),
        rect: Rect,
        (bgrx, pitch): (&[u8], usize),
        starts_update: bool,
    ) -> farpane_protocol::Result<()> {
        let mut state = self.lock_to_change();
        if state.closed {
            return Ok(());
        }
        let now = Instant::now();
        if state.frame.as_ref().is_none_or(|old| old.size() != size) {
            let replaces = state.frame.replace(Frame::new(size)).is_some();
            // Meanwhile the old picture stays in the window.
            state.arriving = replaces.then(|| Arriving::new(rect.y, true, now));
            state.ready.clear();
            state.meter.discard_pending();
        }
        rect.check(size)?;
        state.arrives(rect, starts_update);
        let frame = state.frame.as_mut().expect("just made");
        frame.paint(rect, bgrx, pitch)?;
        let complete = frame.is_complete();
        // Painting takes a while too.
        state.arrived(rect, starts_update, Instant::now());
        // Overlapping bands count only once. A complete replacement or a
        // whole-screen rectangle cannot be waiting for another band.
        if complete
            && (state.arriving.as_ref().is_some_and(|a| a.replacing)
                || (rect.width, rect.height) == size)
        {
            state.release();
        }
        drop(state);
        self.changed.notify_all();
        Ok(())
    }

    /// Tell whether a message has begun to arrive and is not yet decoded. A frame
    /// does not end in the middle of one.
    pub(crate) fn reading(&self, reads: bool) {
        self.lock_to_change().reading = reads.then(Instant::now);
        if !reads {
            // What was waited for may have changed nothing.
            self.changed.notify_all();
        }
    }

    /// Replace the picture's strips with newer ones, drawn or not. It has `count` of
    /// them, and one that comes whole is a single strip. A picture of another size
    /// shows once all of its strips have come.
    pub fn show(&self, size: (u16, u16), count: usize, strips: Vec<(usize, VideoFrame)>) {
        let Some(chroma) = strips.first().map(|(_, frame)| frame.chroma()) else {
            return;
        };
        let mut state = self.lock_to_change();
        if state.closed {
            return;
        }
        let fits = |video: &Video| (video.size, video.chroma) == (size, chroma);
        // Freed once the lock is released.
        let mut old = Vec::new();
        let goes_on = state.video.as_ref().is_some_and(fits);
        if goes_on || !state.next_video.as_ref().is_some_and(fits) {
            let new = (!goes_on).then(|| Video {
                size,
                chroma,
                strips: (0..count).map(|_| None).collect(),
            });
            let last = std::mem::replace(&mut state.next_video, new);
            old.extend(last.into_iter().flat_map(|video| video.strips));
        }
        let video = if goes_on {
            state.video.as_mut()
        } else {
            state.next_video.as_mut()
        };
        let video = video.expect("one of them fits");
        for (at, frame) in strips {
            if let Some(strip) = video.strips.get_mut(at) {
                old.push(strip.replace((frame, true)));
            }
        }
        if !goes_on {
            if video.strips.iter().any(Option::is_none) {
                return;
            }
            let whole = state.next_video.take();
            let last = std::mem::replace(&mut state.video, whole);
            old.extend(last.into_iter().flat_map(|video| video.strips));
        }
        state.new_video = true;
        state.meter.published(Instant::now());
        drop(state);
        drop(old);
        self.changed.notify_all();
    }

    /// Wait until there is something to draw. False once closed.
    pub fn wait(&self) -> bool {
        let mut state = self.lock();
        loop {
            if state.closed {
                return false;
            }
            state = match state.due(Instant::now()) {
                Ok(()) => return true,
                Err(None) => self.changed.wait(state).expect("no holder panics"),
                Err(Some(left)) => {
                    let waited = self.changed.wait_timeout(state, left);
                    waited.expect("no holder panics").0
                }
            };
        }
    }

    /// Hand over the picture and what changed since the last time, or all of it
    /// if `whole`. Without a picture nothing is called.
    pub fn take(&self, whole: bool, draw: impl FnOnce(Picture)) {
        let mut state = self.lock();
        let new_video = std::mem::take(&mut state.new_video);
        if whole || new_video {
            let state = &mut *state;
            if let Some(video) = &mut state.video {
                state.meter.begin_draw(std::mem::take(&mut state.held_up));
                draw(Picture::Video(video));
                for (_, new) in video.strips.iter_mut().flatten() {
                    *new = false;
                }
                return;
            }
        }
        let mut rects = std::mem::take(&mut state.ready);
        let Some(frame) = &state.front else { return };
        if whole {
            let (width, height) = frame.size();
            rects = vec![Rect {
                x: 0,
                y: 0,
                width,
                height,
            }];
        }
        if !rects.is_empty() {
            let held_up = std::mem::take(&mut state.held_up);
            state.meter.begin_draw(held_up);
            let frame = state.front.as_ref().expect("looked above");
            draw(Picture::Pixels(frame, &rects));
        }
    }

    /// The size of the picture, which the Mac may have shrunk.
    pub fn size(&self) -> Option<(u16, u16)> {
        let state = self.lock();
        let video = state.video.as_ref().map(Video::size);
        video.or(state.front.as_ref().map(Frame::size))
    }

    /// A copy of the picture, or `None` before there is one. What is still to be drawn
    /// stays so.
    pub fn still(&self) -> Option<Still> {
        let state = self.lock();
        match &state.video {
            Some(video) => Still::of_video(video),
            None => state.front.as_ref().map(Still::of_frame),
        }
    }

    /// Whether one sample of color stands for four pixels, if it is video.
    pub fn half_color(&self) -> Option<bool> {
        self.lock().video.as_ref().map(Video::half_color)
    }

    /// Have the picture drawn again, for example in a window of another size.
    pub fn nudge(&self) {
        self.lock().nudged = true;
        self.changed.notify_all();
    }

    /// Forget the picture and stop the drawing for good.
    pub fn close(&self) {
        let mut state = self.lock();
        state.meter.stop_drawing();
        *state = State {
            closed: true,
            meter: Arc::clone(&state.meter),
            ..State::default()
        };
        self.changed.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// For the decoder, which cannot go on while the picture is being drawn.
    fn lock_to_change(&self) -> MutexGuard<'_, State> {
        let asked = Instant::now();
        let mut state = self.lock();
        state.held_up += asked.elapsed();
        state
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no holder panics")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn band(y: u16) -> Rect {
        Rect {
            x: 0,
            y,
            width: 100,
            height: 10,
        }
    }

    fn arrive(state: &mut State, rect: Rect, starts_update: bool, now: Instant) {
        state.arrives(rect, starts_update);
        state.arrived(rect, starts_update, now);
    }

    #[test]
    fn drawing_acknowledges_only_the_picture_taken() {
        let screen = Screen::default();
        let meter = screen.meter();
        let publish = || {
            screen
                .paint((100, 10), band(0), (&[0; 4000], 400), true)
                .unwrap()
        };
        publish();
        screen.take(false, |_| {});
        // A second update lands while the first is going to the display.
        publish();
        meter.drew(MS);
        assert_eq!(meter.take(Instant::now()).drawn, 1);
        assert!(meter.take(Instant::now() + MS * 10).draw_wait >= MS * 10);
        screen.take(false, |_| {});
        meter.drew(MS);
        // Counting the enclosing RFB update late cannot restart Wait.
        meter.updated(1000, 4000, Instant::now());
        assert_eq!(meter.take(Instant::now()).drawn, 1);
        assert_eq!(
            meter.take(Instant::now() + MS * 20).draw_wait,
            Duration::ZERO
        );
    }

    #[test]
    fn what_the_decoder_waits_for_a_slow_drawing_is_counted_once() {
        let screen = Screen::default();
        let whole = Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        };
        let paint = || screen.paint((2, 2), whole, (&[1; 16], 8), true).unwrap();
        let held_up = || screen.meter().take(Instant::now()).held_up;
        paint();
        std::thread::scope(|threads| {
            screen.take(false, |_| {
                let (begins, began) = std::sync::mpsc::channel();
                threads.spawn(move || {
                    begins.send(()).unwrap();
                    paint();
                });
                began.recv().unwrap();
                std::thread::sleep(MS * 200);
            });
        });
        assert!(held_up() < MS * 100, "nothing waited before the first");
        screen.take(false, |_| {});
        assert!(held_up() >= MS * 100);
        paint();
        screen.take(false, |_| {});
        assert!(held_up() < MS * 100);
    }

    #[test]
    fn a_still_takes_nothing_from_the_drawing() {
        let screen = Screen::default();
        assert!(screen.still().is_none());
        screen
            .paint((100, 10), band(0), (&[7; 4000], 400), true)
            .unwrap();
        let still = screen.still().unwrap();
        assert_eq!((still.size(), still.rgb()), ((100, 10), vec![7; 3000]));
        let mut drawn = Vec::new();
        screen.take(false, |picture| {
            let Picture::Pixels(_, rects) = picture else {
                panic!()
            };
            drawn = rects.to_vec();
        });
        assert_eq!(drawn, [band(0)]);
        screen.close();
        assert!(screen.still().is_none());
    }

    #[test]
    fn the_next_frame_never_shows_in_the_one_before() {
        let screen = Screen::default();
        let paint = |y, shade| {
            let pixels = [shade; 4000];
            screen
                .paint((100, 20), band(y), (&pixels, 400), true)
                .unwrap();
        };
        let shades = || {
            let mut shades = Vec::new();
            screen.take(true, |picture| {
                let Picture::Pixels(frame, _) = picture else {
                    panic!()
                };
                shades = vec![frame.bgra()[0], frame.bgra()[4000]];
            });
            shades
        };
        for (y, shade) in [(0, 1), (10, 1), (0, 2)] {
            paint(y, shade);
        }
        assert_eq!(shades(), [1, 1]);
        paint(10, 2);
        assert_eq!(shades(), [1, 1], "it may go on");
        paint(0, 3);
        assert_eq!(shades(), [2, 2]);
    }

    #[test]
    fn a_frame_ends_when_the_next_starts_higher() {
        let (mut state, now) = (State::default(), Instant::now());
        for y in [0, 10, 20] {
            arrive(&mut state, band(y), true, now);
        }
        assert_eq!(state.due(now), Err(Some(PAUSE)));
        arrive(&mut state, band(0), true, now);
        assert_eq!(state.due(now), Ok(()));
        assert_eq!(state.ready, [band(0), band(10), band(20)]);
        // The new frame's own change stays back.
        assert_eq!(state.arriving.unwrap().rects, [band(0)]);
    }

    #[test]
    fn areas_within_one_update_may_come_in_any_order() {
        let (mut state, now) = (State::default(), Instant::now());
        arrive(&mut state, band(50), true, now);
        arrive(&mut state, band(10), false, now);
        assert_eq!(state.due(now), Err(Some(PAUSE)));
    }

    #[test]
    fn a_pause_ends_a_frame_and_a_steady_trickle_still_shows() {
        let (mut state, start) = (State::default(), Instant::now());
        arrive(&mut state, band(0), true, start);
        assert_eq!(state.due(start + PAUSE - MS), Err(Some(MS)));
        assert_eq!(state.due(start + PAUSE), Ok(()));

        let (mut state, mut now, mut y) = (State::default(), start, 0);
        while state.due(now).is_err() {
            arrive(&mut state, band(y), true, now);
            (now, y) = (now + MS, y + 10);
        }
        assert_eq!(now - start, LONGEST);
    }

    #[test]
    fn scrolling_in_the_same_region_does_not_wait_for_a_vertical_wrap() {
        let (mut state, start) = (State::default(), Instant::now());
        let mut times = Vec::new();
        for ms in 0..=100 {
            let now = start + MS * ms;
            if ms % 2 == 0 {
                arrive(&mut state, band(0), true, now);
            }
            if state.due(now).is_ok() {
                times.push(ms);
                assert_eq!(std::mem::take(&mut state.ready), [band(0)]);
            }
        }
        assert_eq!(times, [33, 67]);
    }

    #[test]
    fn decoding_is_no_pause() {
        let (mut state, start) = (State::default(), Instant::now());
        arrive(&mut state, band(0), true, start);
        state.reading = Some(start + MS);
        assert_eq!(state.due(start + MS * 10), Err(Some(MS * 23)));
        arrive(&mut state, band(10), true, start + MS * 12);
        state.reading = None;
        let left = Err(Some(PAUSE));
        assert_eq!(state.due(start + MS * 12), left, "it came after only 1 ms");
        assert_eq!(state.due(start + MS * 15), Ok(()));
        assert_eq!(state.ready, [band(0), band(10)]);

        // It never holds back what is there for long.
        let mut state = State::default();
        arrive(&mut state, band(0), true, start);
        state.reading = Some(start);
        assert_eq!(state.due(start + LONGEST), Ok(()));
    }

    #[test]
    fn a_mac_that_is_slower_between_bands_is_given_longer() {
        let (mut state, start) = (State::default(), Instant::now());
        // The first time the frame is cut, as nothing is known yet.
        arrive(&mut state, band(0), true, start);
        assert_eq!(state.due(start + MS * 5), Ok(()));
        state.ready.clear();
        arrive(&mut state, band(10), true, start + MS * 5);
        assert_eq!(
            state.due(start + MS * 5),
            Err(Some(Duration::from_micros(7250)))
        );

        // The next frame, with the same pause, is whole.
        let next = start + MS * 16;
        arrive(&mut state, band(0), true, next);
        state.release();
        state.ready.clear();
        arrive(&mut state, band(0), true, next);
        assert!(state.due(next + MS * 5).is_err());
        arrive(&mut state, band(10), true, next + MS * 5);
        assert_eq!(state.due(next + MS * 13), Ok(()));
        assert_eq!(state.ready, [band(0), band(10)]);

        // That is forgotten, so a typed letter shows at once again.
        state.ready.clear();
        let later = next + REMEMBER * 2 + MS * 5;
        arrive(&mut state, band(50), true, later);
        assert_eq!(state.due(later), Err(Some(PAUSE)));
    }

    #[test]
    fn doing_nothing_is_no_slow_band() {
        let mut pauses = Pauses::default();
        let now = Instant::now();
        pauses.saw(MS * 17, now);
        pauses.saw(MS * 2, now);
        assert_eq!(pauses.end(now), PAUSE);
        pauses.saw(MS * 12, now);
        assert_eq!(pauses.end(now), LONGEST_PAUSE);
        // The one before still counts beside a newer, shorter one.
        pauses.saw(MS * 3, now + REMEMBER);
        assert_eq!(pauses.end(now + REMEMBER), LONGEST_PAUSE);
        assert_eq!(pauses.end(now + REMEMBER * 2), MS * 3 * 5 / 4 + MS);
    }

    #[test]
    fn repeated_bands_do_not_expose_a_half_resized_frame() {
        let screen = Screen::default();
        let paint = |height, y| {
            screen
                .paint((100, height), band(y), (&[0; 4000], 400), true)
                .unwrap()
        };
        paint(10, 0);
        assert_eq!(screen.lock().ready, [band(0)]);
        paint(20, 0);
        paint(20, 0);
        assert!(screen.lock().due(Instant::now() + LONGEST).is_err());
        paint(20, 10);
        assert_eq!(screen.lock().ready, [band(0), band(10)]);
        screen.take(false, |picture| {
            let Picture::Pixels(frame, _) = picture else {
                panic!()
            };
            assert!(frame.is_complete());
        });
        assert!(screen.lock().ready.is_empty());
    }

    #[test]
    fn a_stalled_resize_still_shows_progress() {
        let start = Instant::now();
        let mut state = State {
            arriving: Some(Arriving::new(0, true, start)),
            ..State::default()
        };
        arrive(&mut state, band(0), true, start);
        assert_eq!(state.due(start + REPLACE - MS), Err(Some(MS)));
        assert_eq!(state.due(start + REPLACE), Ok(()));
    }

    #[test]
    fn many_small_changes_become_one_that_holds_them() {
        let mut rects = Vec::new();
        for y in (0..990).step_by(20) {
            add(&mut rects, band(y));
        }
        assert!(rects.len() <= MAX_RECTS);
        let height = |rect: &Rect| rect.y + rect.height;
        assert_eq!(rects[0].y, 0);
        assert_eq!(rects.iter().map(height).max(), Some(990));
        add(&mut rects, band(0));
        let before = rects.clone();
        add(&mut rects, band(0));
        assert_eq!(rects, before);
    }
}
