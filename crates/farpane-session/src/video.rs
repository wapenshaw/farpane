//! High Performance: receives the Mac's video and sound, and decodes them.

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use farpane_media::{FFmpeg, Plan, Route, Sound, Speaker, Video, VideoFrame};
use farpane_protocol::media::{
    self, Codec, Frames, Leg, Next, Offer, Packet, Picture, RateReports, Rejected, Reorder,
    ReportSealer, SrtpReceiver,
};

use crate::ending::{Fault, Lost, mode_fault};
use crate::hearing::Hearing;
use crate::limit::{Freezes, Heard};
use crate::observed::{SoundNote, SoundSeen, VideoSeen};
use crate::screen::Screen;
use crate::stats::Meter;
use crate::udp::{Every, Port};

const REPORT_EVERY: Duration = Duration::from_secs(1);
const RATE_REPORT_EVERY: Duration = Duration::from_millis(50);
/// The Mac ignores requests for a second after each keyframe, without saying so.
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(100);
/// With strips it answers at once, in about 25 ms.
const ASK_FOR_STRIPS_AFTER: Duration = Duration::from_millis(40);
/// How long to keep asking for a refresh before asking for a keyframe.
const REFRESH_PATIENCE: Duration = Duration::from_millis(1500);
/// Frames that may wait for the decoder, which is about a second of them.
const QUEUE: usize = 60;
/// Strips that may wait. The Mac sends up to 470 a second, so this is about 70 ms.
/// A decoder that falls further behind starts again from a keyframe, which comes
/// within about 25 ms when the Mac sends strips.
const STRIP_QUEUE: usize = 32;
/// When a graphics card falls behind, superseded whole pictures are not copied from it.
/// Limit the work between updates so sustained traffic cannot starve the window.
const CATCH_UP: usize = 3;
/// Strips of one frame that come further apart than this are shown one by one.
/// They come about 3 ms apart, and nearly always within 7.
const STRIP_PAUSE: Duration = Duration::from_millis(8);
/// How long the first frame may lack strips before a keyframe is asked for, and how
/// long until the session gives up.
const WHOLE_AFTER: Duration = Duration::from_secs(1);
const NEVER_WHOLE: Duration = Duration::from_secs(10);
/// Once nothing has come for so long, the screen stands still, and what the decoder
/// holds back is fetched. While it moves, pictures come at least every 17 ms.
const STILL_AFTER: Duration = Duration::from_millis(30);
/// Units of sound that may fail one after another, which is a second of them.
const SPOILED: u32 = 100;
/// Samples for each side in a unit, and how many lost units to stand in for.
const UNIT_SAMPLES: usize = 480;
const MOST_CONCEALED: u32 = 10;
/// How long a stream that had begun may bring nothing at all, and how long sound that
/// is wanted may take to come. The Mac sends sound even in silence, and reports on
/// both streams every second. A still screen brings no pictures, so those do not count.
const QUIET: Duration = Duration::from_secs(10);
/// How long to rest at a time while the port for the sound is closed.
const REST: Duration = Duration::from_millis(5);
/// How long the decoder may fail before the session ends.
const BROKEN_AFTER: Duration = Duration::from_secs(5);

/// What was found out about this PC's decoders, for each choice. It is kept until a
/// session sees a route fail, as the card may fail again later.
struct Known {
    plans: Vec<(Option<Route>, Plan)>,
}

static KNOWN: Mutex<Known> = Mutex::new(Known { plans: Vec::new() });

/// Counts the times that it was forgotten, so that a view can tell. Not under the
/// lock, which is held while everything is tried out.
static FORGOTTEN: AtomicU64 = AtomicU64::new(0);

impl Known {
    /// The plan for this choice, found by `find` unless it is known already.
    fn get(&mut self, wanted: Option<Route>, find: impl FnOnce() -> Plan) -> Plan {
        if let Some((_, plan)) = self.plans.iter().find(|(choice, _)| *choice == wanted) {
            return *plan;
        }
        let plan = find();
        self.plans.push((wanted, plan));
        plan
    }

    /// Nothing is known any more. Every choice is found out again, as one card can
    /// fail and another can go on to work.
    fn forget(&mut self) {
        self.plans.clear();
    }
}

/// Where to decode on this PC, and with it what kind of color to ask for: a graphics
/// card may only decode video with less, and that is better than decoding in
/// software. `wanted` is what the user chose, if anything. Trying it out takes about
/// 0.15 seconds, once for each choice.
pub fn plan(ffmpeg: &FFmpeg, wanted: Option<Route>) -> Plan {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.get(wanted, || {
        let plan = Plan::new(ffmpeg, wanted);
        log::info!("to decode video on this PC: {plan:?}, wanted: {wanted:?}");
        plan
    })
}

/// Counts up each time what decodes here is forgotten. A view that shows
/// [`decoders`] asks again once this has changed.
pub fn decoders_generation() -> u64 {
    FORGOTTEN.load(Ordering::Acquire)
}

/// Whether this PC can decode the Mac's video at all, which needs FFmpeg's
/// libraries. Unlike [`decoders`] it does not try the graphics cards. Elsewhere than on
/// Windows, software also has to decode the built-in samples, as some systems ship an
/// FFmpeg without HEVC.
pub fn decodes() -> bool {
    static SOFTWARE: OnceLock<bool> = OnceLock::new();
    let Ok(ffmpeg) = FFmpeg::load() else {
        return false;
    };
    cfg!(windows) || *SOFTWARE.get_or_init(|| Video::software_decodes(&ffmpeg))
}

/// What keeps the Mac's sound from being played here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoSound {
    /// FFmpeg's libraries do not load.
    FFmpeg,
    /// FFmpeg has no decoder for the Mac's sound.
    Decoder,
    /// There is nothing to play on.
    Output,
}

/// Whether the Mac's sound can be played here: FFmpeg loads, has the decoder, and an
/// output opens. Opening that can take seconds, so this is not for a window's thread.
pub fn sound_possible() -> Result<(), NoSound> {
    let ffmpeg = FFmpeg::load().map_err(|_| NoSound::FFmpeg)?;
    Sound::new(&ffmpeg, &media::SOUND_CONFIG).map_err(|_| NoSound::Decoder)?;
    Speaker::open().map(drop).map_err(|error| {
        log::info!("no sound output: {error:#}");
        NoSound::Output
    })
}

/// Which FFmpeg there is, or why there is none, for diagnostics.
pub fn ffmpeg() -> String {
    match FFmpeg::load() {
        Ok(ffmpeg) => ffmpeg.version().to_owned(),
        Err(error) => format!("{error:#}"),
    }
}

/// What this PC decodes the Mac's video with if nothing is chosen, and every
/// graphics card that can. Takes up to a second.
pub fn decoders() -> anyhow::Result<(Plan, Vec<Plan>)> {
    let ffmpeg = FFmpeg::load()?;
    Ok(found_out(&ffmpeg))
}

fn found_out(ffmpeg: &FFmpeg) -> (Plan, Vec<Plan>) {
    // A session that wants another one gets something else as well.
    let works = |route| Some(plan(ffmpeg, Some(route))).filter(|plan| plan.route == route);
    let cards = Route::CARDS.into_iter().filter_map(works).collect();
    (plan(ffmpeg, None), cards)
}

/// A route failed in a session. Nothing that was found out is trusted any more, and
/// the choices are tried out again on a thread of their own, so that the next
/// session does not wait for them unless it starts sooner.
fn forget(ffmpeg: FFmpeg) {
    KNOWN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .forget();
    FORGOTTEN.fetch_add(1, Ordering::Release);
    log::info!("a decoder failed in a session, so what decodes here is found out again");
    thread::spawn(move || found_out(&ffmpeg));
}

/// What the streams tell the session's owner.
pub enum Report {
    /// The first picture can be drawn.
    Started,
    /// How the last second went. Comes even if nothing arrived.
    Heard(Heard),
    /// Sound does not play, at this try to have some. The video goes on.
    Silent(u32, anyhow::Error),
    /// Sound plays, for the first time or again.
    Audible,
    Failed(anyhow::Error),
}

pub type Tell = Arc<dyn Fn(Report) + Send + Sync>;

/// Where pictures and numbers go.
#[derive(Clone)]
pub struct Shared {
    /// The Mac's display in pixels.
    pub size: (u16, u16),
    /// Every packet from the Mac counts as a sign of life.
    pub hearing: Arc<Hearing>,
    pub screen: Arc<Screen>,
    pub meter: Arc<Meter>,
    pub tell: Tell,
    pub sound: Arc<Wanted>,
}

/// Whether to play the Mac's sound, which can change while it comes.
pub struct Wanted {
    on: AtomicBool,
    /// Counts each time the user wanted some. What failed at one is not tried again
    /// until the next.
    tries: AtomicU32,
    wait: Mutex<Wait>,
    seen: SoundNote,
}

/// How long there has been no sound. A new limit or size brings new streams, and does
/// not start this over.
#[derive(Default)]
struct Wait {
    /// The try that is on, and when it began.
    since: Option<(u32, Instant)>,
    /// When the Mac last sent some.
    last: Option<Instant>,
}

impl Wanted {
    pub fn new(on: bool) -> Self {
        Self {
            on: AtomicBool::new(on),
            tries: AtomicU32::new(0),
            wait: Mutex::default(),
            seen: SoundNote::default(),
        }
    }

    fn wait(&self) -> MutexGuard<'_, Wait> {
        self.wait.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The Mac has sent some.
    fn came(&self, now: Instant) {
        self.wait().last = Some(now);
    }

    pub fn set(&self, on: bool) {
        if on && !self.on.load(Ordering::Acquire) {
            self.try_again();
        }
        self.on.store(on, Ordering::Release);
    }

    pub fn try_again(&self) {
        self.tries.fetch_add(1, Ordering::AcqRel);
    }

    /// What came of the sound. `asked` once the session has asked the Mac for it.
    pub fn seen(&self, asked: bool) -> SoundSeen {
        match self.tried() {
            None => SoundSeen::Muted,
            Some(_) if !asked => SoundSeen::NotTested,
            Some(tried) => self.seen.get(tried),
        }
    }

    /// Which try this is, if any sound is wanted.
    fn tried(&self) -> Option<u32> {
        let on = self.on.load(Ordering::Acquire);
        on.then(|| self.tries.load(Ordering::Acquire))
    }
}

/// The two streams of one offer. Dropping this ends them and frees their ports.
pub struct Streams {
    alive: Option<Arc<()>>,
    threads: Vec<JoinHandle<()>>,
    /// Set once the decoder used another route than the one planned.
    fell_back: Arc<AtomicBool>,
    ffmpeg: FFmpeg,
}

impl Drop for Streams {
    fn drop(&mut self) {
        self.alive = None;
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        if self.fell_back.load(Ordering::Acquire) {
            forget(self.ffmpeg.clone());
        }
    }
}

impl Streams {
    /// Listen on the ports the Mac named, and let its packets through a firewall
    /// by sending first.
    pub fn start(
        (ffmpeg, route): (&FFmpeg, Route),
        ends: (SocketAddr, SocketAddr),
        (sound_number, video_number): (u16, u16),
        offer: &Arc<Offer>,
        shared: &Shared,
    ) -> anyhow::Result<Self> {
        let seen = &shared.meter.video;
        seen.set(VideoSeen::Negotiating);
        let failed = |_: &anyhow::Error| seen.set(VideoSeen::LocalPortFailed);
        let sound_port = Port::open(ends, sound_number).inspect_err(failed)?;
        let video_port = Port::open(ends, video_number).inspect_err(failed)?;
        let alive = Arc::new(());
        let strips = media::strips(shared.size);
        let (sender, pictures) = mpsc::sync_channel(if strips > 1 { STRIP_QUEUE } else { QUEUE });
        let lost_track = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();

        // Construct and drop the native codec on the thread that uses it.
        // Preserve synchronous startup errors before opening the receivers.
        let (started, starting) = mpsc::sync_channel(1);
        let decoder_library = ffmpeg.clone();
        let lost = Arc::clone(&lost_track);
        let output = shared.clone();
        let fell_back = Arc::new(AtomicBool::new(false));
        let fallen = Arc::clone(&fell_back);
        let reprobe = ffmpeg.clone();
        threads.push(thread::spawn(move || {
            let video = match Video::new(&decoder_library, route) {
                Ok(video) => video,
                Err(error) => {
                    let _ = started.send(Err(error));
                    return;
                }
            };
            if started.send(Ok(())).is_ok() {
                VideoThread {
                    video,
                    planned: route,
                    fell_back: fallen,
                    strips,
                    pictures,
                    lost_track: lost,
                    shared: output,
                    start: Start::default(),
                }
                .run();
            }
        }));
        starting
            .recv()?
            .inspect_err(|_| seen.set(VideoSeen::NotDecoded))?;

        let (keys, life) = (Arc::clone(offer), Arc::downgrade(&alive));
        let viewer = Viewer {
            frames: Frames::new(Codec::Hevc, strips),
            missing: 0,
            sender,
            lost_track,
            skipped: false,
            stuck: Freezes::default(),
            usable: None,
            meter: Arc::clone(&shared.meter),
        };
        let told = shared.clone();
        threads.push(thread::spawn(move || {
            if let Err(error) = receive_video(&video_port, &keys.video, viewer, &life, &told) {
                (told.tell)(Report::Failed(error));
            }
        }));

        let (keys, life) = (Arc::clone(offer), Arc::downgrade(&alive));
        let (ffmpeg, told) = (ffmpeg.clone(), shared.clone());
        threads.push(thread::spawn(move || {
            let meter = Arc::clone(&told.meter);
            let mut listener = Listener::new(told.sound, told.tell, move || {
                Player::new(&ffmpeg, Arc::clone(&meter))
            });
            let open = || Port::open(ends, sound_number);
            // The Mac needs its reports even if nothing plays.
            receive_sound(
                (sound_port, open),
                &keys.sound,
                &life,
                &told.hearing,
                &mut listener,
            );
        }));
        Ok(Self {
            alive: Some(alive),
            threads,
            fell_back,
            ffmpeg: reprobe,
        })
    }
}

/// A picture to decode, the strip it shows, its frame's timestamp, and since when it waits.
type Coded = (Picture, usize, u32, Instant);

/// Turns packets into pictures for the decoder.
struct Viewer {
    frames: Frames,
    /// Packets known to be lost.
    missing: u64,
    sender: SyncSender<Coded>,
    /// The decoder needs a keyframe, whatever has arrived.
    lost_track: Arc<AtomicBool>,
    /// A picture found no place in the queue, so only a keyframe may follow. The
    /// decoder cannot see that, as an older keyframe may still wait for it.
    skipped: bool,
    /// Nothing can be shown until the Mac sends a way on.
    stuck: Freezes,
    /// The newest usable picture, until it is acknowledged.
    usable: Option<u32>,
    meter: Arc<Meter>,
}

impl Viewer {
    /// Send on what can be decoded now.
    fn send_on(&mut self, now: Instant) {
        // On a still screen no picture follows that would bring it up.
        if self.lost_track.load(Ordering::Acquire) {
            self.stuck.begin(now);
        }
        loop {
            let next = self.frames.next(now);
            if std::mem::replace(&mut self.missing, self.frames.missing()) < self.missing {
                self.stuck.begin(now);
            }
            match next {
                Some(Next::Decode(picture, strip, timestamp)) => {
                    self.decode((picture, strip, timestamp, now));
                }
                Some(Next::Lost) => {
                    self.stuck.begin(now);
                }
                None => return,
            }
        }
    }

    fn decode(&mut self, coded: Coded) {
        let (keyframe, timestamp, now) = (coded.0.keyframe, coded.2, coded.3);
        if self.skipped || self.lost_track.load(Ordering::Acquire) {
            if !keyframe {
                self.stuck.begin(now);
                return;
            }
            self.lost_track.store(false, Ordering::Release);
        }
        match self.sender.try_send(coded) {
            Ok(()) => {
                self.stuck.end(now);
                self.skipped = false;
                self.usable = Some(timestamp);
            }
            // Decoding has fallen far behind. Start again from a keyframe.
            Err(TrySendError::Full(_)) => {
                if !std::mem::replace(&mut self.skipped, true) {
                    self.meter.paused();
                }
                // Has the decoder pass over what waits.
                self.lost_track.store(true, Ordering::Release);
                self.stuck.begin(now);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Whether to ask for a refresh rather than a keyframe.
    fn refresh_will_do(&self, since: Instant, now: Instant) -> bool {
        !self.skipped
            && !self.lost_track.load(Ordering::Acquire)
            && self.frames.refresh_is_enough()
            && now - since < REFRESH_PATIENCE
    }
}

fn receive_video(
    port: &Port,
    leg: &Leg,
    mut viewer: Viewer,
    alive: &Weak<()>,
    shared: &Shared,
) -> anyhow::Result<()> {
    let meter = &shared.meter;
    let mut srtp = SrtpReceiver::new(&leg.from_mac);
    let mut sealer = ReportSealer::new(&leg.to_mac);
    let mut rate = RateReports::new(Instant::now());
    let mut report_due = Every::new(REPORT_EVERY);
    let mut rate_due = Every::new(RATE_REPORT_EVERY);
    let mut ask_due = Every::new(match media::strips(shared.size) {
        1 => ASK_AGAIN_AFTER,
        _ => ASK_FOR_STRIPS_AFTER,
    });
    let (mut heard, mut since) = (Heard::default(), Instant::now());
    // The last packet of the kind that never pauses, once there was one.
    let mut reported: Option<Instant> = None;
    let mut send = |report: &[u8]| port.send(&sealer.seal(report));
    while alive.strong_count() > 0 {
        let now = Instant::now();
        let over = now - since;
        if over >= REPORT_EVERY {
            (shared.tell)(Report::Heard(Heard {
                over,
                queued: rate.queued(),
                frozen: viewer.stuck.take(now),
                ..std::mem::take(&mut heard)
            }));
            since = now;
        }
        if report_due.due(now) {
            send(&media::receiver_report(leg.ssrc));
        }
        if rate_due.due(now)
            && let Some(report) = rate.report(leg.ssrc, now)
        {
            send(&report);
        }
        if let Some(timestamp) = viewer.usable.take() {
            send(&media::acknowledgement(leg.ssrc, timestamp));
        }
        if let (Some(since), Some(mac_ssrc)) = (viewer.stuck.since(), viewer.frames.sender())
            && ask_due.due(now)
        {
            if viewer.refresh_will_do(since, now) {
                send(&media::refresh_request(leg.ssrc, mac_ssrc, shared.size));
            } else {
                send(&media::keyframe_request(leg.ssrc, mac_ssrc));
            }
        }

        let missing = viewer.missing;
        if let Some(mut data) = port.receive().context("receiving the Mac's video")? {
            shared.hearing.touch();
            let arrived = Instant::now();
            let opened = srtp.open(&mut data);
            // A picture shows life as well, but only reports are sure to go on.
            if matches!(opened, Err(Rejected::Report)) || reported.is_some() && opened.is_ok() {
                reported = Some(arrived);
            }
            // Anything else is forged, repeated or too late.
            if let Ok(packet) = opened {
                if packet.payload_type != Codec::Hevc.payload_type() {
                    let kind = packet.payload_type;
                    return Err(io::Error::other(format!("the Mac sent video type {kind}")).into());
                }
                shared.meter.video.packet();
                heard.packets += 1;
                heard.bytes += packet.payload.len() as u64;
                let timestamp = packet.timestamp;
                viewer.frames.take(packet, arrived);
                let sender = viewer.frames.sender().unwrap_or_default();
                rate.received(sender, timestamp, arrived);
            }
        }
        let now = Instant::now();
        if reported.is_some_and(|last| now - last > QUIET) {
            meter.video.saw(VideoSeen::NothingArrived);
            return Err(Lost(
                "the Mac stopped sending its video. Connect again, or try Standard".into(),
            )
            .into());
        }
        viewer.send_on(now);
        let lost = viewer.missing - missing;
        if lost > 0 {
            meter.lost(lost);
            rate.lost(lost);
            heard.lost += lost;
        }
    }
    Ok(())
}

struct VideoThread {
    video: Video,
    /// The route that was planned for this session.
    planned: Route,
    /// Set when the decoder has moved to another route, which means one failed.
    fell_back: Arc<AtomicBool>,
    /// How many strips a frame has at most.
    strips: usize,
    pictures: Receiver<Coded>,
    lost_track: Arc<AtomicBool>,
    shared: Shared,
    start: Start,
}

/// Until every strip has shown its first picture, part of the screen is black. The
/// video counts as started only then, so that nobody clicks on what is not there.
#[derive(Default)]
struct Start {
    /// The strips that have come, one bit for each.
    came: u8,
    done: bool,
    /// When the first came, and when the rest was last waited for.
    since: Option<(Instant, Instant)>,
}

/// What to do about strips that are still missing.
#[derive(Debug, PartialEq, Eq)]
enum Missing {
    Wait,
    AskForKeyframe,
    GiveUp,
}

impl Start {
    /// This strip of `strips` is shown. True once, when that was the last one.
    fn shows(&mut self, strip: usize, strips: usize, now: Instant) -> bool {
        self.came |= 1 << strip;
        self.since.get_or_insert((now, now));
        let whole = self.came.count_ones() as usize >= strips;
        whole && !std::mem::replace(&mut self.done, true)
    }

    /// How long to wait for the rest, if only some have come.
    fn waits(&self, now: Instant) -> Option<Duration> {
        let (_, asked) = self.since.filter(|_| !self.done)?;
        Some((asked + WHOLE_AFTER).saturating_duration_since(now))
    }

    /// Nothing more has come by `now`.
    fn missing(&mut self, now: Instant) -> Missing {
        let Some((first, asked)) = self.since.as_mut().filter(|_| !self.done) else {
            return Missing::Wait;
        };
        if now - *first >= NEVER_WHOLE {
            return Missing::GiveUp;
        }
        if now - *asked < WHOLE_AFTER {
            return Missing::Wait;
        }
        *asked = now;
        Missing::AskForKeyframe
    }
}

impl VideoThread {
    /// Notes when the decoder has moved to another route than the planned one. A
    /// route that fails is not trusted again before the next session.
    fn note_route(&self) {
        if self.video.route() != self.planned {
            self.fell_back.store(true, Ordering::Release);
        }
    }

    /// Decode until the receiving side is gone.
    fn run(mut self) {
        self.note_route();
        let (mut broken, mut route) = (None, None);
        // The strips of one frame are shown together.
        let mut frame = Decoded::default();
        loop {
            let coded = if !frame.strips.is_empty() {
                self.pictures.recv_timeout(STRIP_PAUSE)
            } else if self.video.holds_back() {
                self.pictures.recv_timeout(STILL_AFTER)
            } else if let Some(wait) = self.start.waits(Instant::now()) {
                self.pictures.recv_timeout(wait)
            } else {
                self.pictures.recv().map_err(Into::into)
            };
            let skips = matches!(
                self.video.route(),
                Route::Intel | Route::Nvidia | Route::Vaapi
            );
            let catch_up = self.strips == 1 && skips;
            let limit = if catch_up { CATCH_UP } else { self.strips };
            let Some(mut waiting) = gather(coded, &self.pictures, limit) else {
                return;
            };
            let still = waiting.is_empty();
            if still && !frame.strips.is_empty() {
                self.show(&mut frame);
                continue;
            }
            if still {
                match self.start.missing(Instant::now()) {
                    Missing::Wait => {}
                    // The receiving side asks for it.
                    Missing::AskForKeyframe => {
                        log::info!("only part of the first frame came");
                        self.lost_track.store(true, Ordering::Release);
                    }
                    Missing::GiveUp => {
                        let why = "the Mac sent only part of its screen. Try Standard";
                        (self.shared.tell)(Report::Failed(mode_fault(Fault::NoAnswer, why)));
                        return;
                    }
                }
                if !self.video.holds_back() {
                    continue;
                }
            }
            let keyframe = waiting.iter().rposition(|(picture, ..)| picture.keyframe);
            if !still && self.lost_track.load(Ordering::Acquire) {
                // What comes before it is left over from before the loss.
                let Some(keyframe) = keyframe else { continue };
                waiting.drain(..keyframe);
            }
            let began = Instant::now();
            if let Some((.., since)) = waiting.first() {
                self.shared.meter.waited(began - *since);
            }
            // Pictures can come out later than they go in.
            let coded: Vec<(&[u8], i64)> = waiting
                .iter()
                .map(|(picture, strip, timestamp, _)| {
                    let tag = i64::from(*timestamp) << 8 | *strip as i64;
                    (&picture.annex_b[..], tag)
                })
                .collect();
            let decoded = if still {
                self.video.push_out()
            } else if catch_up && coded.len() > 1 {
                self.video.decode_latest(&coded)
            } else {
                self.video.decode_waiting(&coded)
            };
            let now = Instant::now();
            self.shared.meter.decoded(Duration::ZERO, now - began);
            self.note_route();
            match decoded {
                Ok(pictures) => {
                    broken = None;
                    let now_on = Some(self.video.route());
                    if !pictures.is_empty() && std::mem::replace(&mut route, now_on) != now_on {
                        log::info!("the video is decoded by: {:?}", self.video.route());
                        self.shared.meter.decoder(self.video.route());
                    }
                    if keyframe.is_some() {
                        self.lost_track.store(false, Ordering::Release);
                    }
                    frame.bytes += coded.iter().map(|(bytes, _)| bytes.len()).sum::<usize>();
                    for (tag, picture) in pictures {
                        let (timestamp, strip) = (tag >> 8, (tag & 0xff) as usize);
                        if frame.timestamp != timestamp {
                            self.show(&mut frame);
                            frame.timestamp = timestamp;
                        }
                        if let Err(error) = self.check(&picture) {
                            self.shared.meter.video.saw(VideoSeen::NotDecoded);
                            let why = format!(
                                "this PC's decoder gave the wrong pictures: {error:#}. Standard \
                                 does not need it"
                            );
                            (self.shared.tell)(Report::Failed(mode_fault(Fault::NoDecoder, why)));
                            return;
                        }
                        frame.strips.push((strip, picture));
                        if strip + 1 == self.strips {
                            self.show(&mut frame);
                        }
                    }
                }
                Err(error) => {
                    self.shared.meter.video.saw(VideoSeen::NotDecoded);
                    self.lost_track.store(true, Ordering::Release);
                    if now - *broken.get_or_insert(now) > BROKEN_AFTER {
                        let why = format!(
                            "this PC could not decode the Mac's video: {error:#}. Standard does \
                             not need it"
                        );
                        (self.shared.tell)(Report::Failed(mode_fault(Fault::NoDecoder, why)));
                        return;
                    }
                }
            }
        }
    }

    /// Strips only fit together if each has a quarter of the screen. They can be a
    /// little higher, as video comes in blocks.
    fn check(&self, strip: &VideoFrame) -> anyhow::Result<()> {
        let ((width, height), size) = (strip.size(), self.shared.size);
        let (rows, all) = (usize::from(height), usize::from(size.1));
        let fits =
            width == size.0 && (rows * (self.strips - 1)..=rows * self.strips).contains(&all);
        anyhow::ensure!(
            self.strips == 1 || fits,
            "the Mac sent strips of {width} x {height} pixels for a screen of {} x {}. Choose \
             Standard for this one",
            size.0,
            size.1
        );
        Ok(())
    }

    /// Hand over what has been decoded of a frame, if anything.
    fn show(&mut self, frame: &mut Decoded) {
        let Some((_, first)) = frame.strips.first() else {
            return;
        };
        // One that comes whole says its size itself.
        let size = if self.strips > 1 {
            self.shared.size
        } else {
            first.size()
        };
        let pixels = |(_, strip): &(usize, VideoFrame)| {
            let (width, height) = strip.size();
            usize::from(width) * usize::from(height)
        };
        let pixels = frame.strips.iter().map(pixels).sum();
        let bytes = std::mem::take(&mut frame.bytes);
        self.shared.meter.updated(pixels, bytes, Instant::now());
        let strips = std::mem::take(&mut frame.strips);
        let now = Instant::now();
        let mut starts = false;
        for (strip, _) in &strips {
            starts |= self.start.shows(*strip, self.strips, now);
        }
        self.shared.screen.show(size, self.strips, strips);
        if self.start.done {
            self.shared.meter.video.saw(VideoSeen::Working);
        }
        if starts {
            (self.shared.tell)(Report::Started);
        }
    }
}

/// The picture that `came`, with up to the limit in all if already waiting.
/// Empty if none came in time. Any that came since then stay in the queue
/// for the next time. `None` once the receiving side is gone.
fn gather<T>(
    came: Result<T, RecvTimeoutError>,
    queue: &Receiver<T>,
    limit: usize,
) -> Option<Vec<T>> {
    match came {
        Ok(first) => Some(
            [first]
                .into_iter()
                .chain(queue.try_iter())
                .take(limit)
                .collect(),
        ),
        Err(RecvTimeoutError::Timeout) => Some(Vec::new()),
        Err(RecvTimeoutError::Disconnected) => None,
    }
}

/// What has been decoded of a frame and is not shown yet.
#[derive(Default)]
struct Decoded {
    timestamp: i64,
    strips: Vec<(usize, VideoFrame)>,
    bytes: usize,
}

/// Said when Windows has no device to play on, or gives none.
const NO_OUTPUT: &str = if cfg!(windows) {
    "Windows gave no sound output"
} else {
    "Linux gave no sound output"
};

/// Marks the failure to open an output, to tell it from the decoder's.
#[derive(Debug)]
struct NoOutput;

impl std::fmt::Display for NoOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(NO_OUTPUT)
    }
}

/// What plays the sound.
trait Output {
    /// Play a unit that comes after `lost` missing ones. False if this one could not
    /// be decoded, which a few in a row may.
    fn play(&mut self, unit: &[u8], lost: u32) -> anyhow::Result<bool>;
}

/// Has the sound played while the user wants it, and tells when it does not play or
/// does again. The picture goes on in any case.
struct Listener<P, F> {
    wanted: Arc<Wanted>,
    tell: Tell,
    open: F,
    output: Option<P>,
    /// The try at which the output failed.
    failed: Option<u32>,
    /// It was told that the sound plays, and still does.
    plays: bool,
    /// It was told that nothing comes. The next streams tell it again, as the session
    /// ignores what comes from streams that it has replaced by then.
    missed: bool,
}

impl<P: Output, F: FnMut() -> anyhow::Result<P>> Listener<P, F> {
    fn new(wanted: Arc<Wanted>, tell: Tell, open: F) -> Self {
        Self {
            wanted,
            tell,
            open,
            output: None,
            failed: None,
            plays: false,
            missed: false,
        }
    }

    /// A unit came, after `lost` missing ones.
    fn hear(&mut self, unit: &[u8], lost: u32) {
        let tried = self.wanted.tried();
        let Some(tried) = tried.filter(|tried| self.failed != Some(*tried)) else {
            (self.output, self.plays) = (None, false);
            return;
        };
        let output = match &mut self.output {
            Some(output) => Ok(output),
            None => (self.open)().map(|new| self.output.insert(new)),
        };
        match output.and_then(|output| output.play(unit, lost)) {
            Ok(decoded) => {
                if decoded {
                    self.wanted.seen.set(tried, SoundSeen::Playing);
                }
                if decoded && !self.plays {
                    self.plays = true;
                    (self.tell)(Report::Audible);
                }
            }
            Err(error) => {
                (self.output, self.plays) = (None, false);
                self.failed = Some(tried);
                let seen = match error.downcast_ref::<NoOutput>() {
                    Some(_) => SoundSeen::NoDevice,
                    None => SoundSeen::NotDecoded,
                };
                self.wanted.seen.set(tried, seen);
                (self.tell)(Report::Silent(tried, error));
            }
        }
    }

    /// Tell it once if no sound has come for a while. `trouble` is what is known to be
    /// in its way. Each try has the whole time again.
    fn check(&mut self, now: Instant, trouble: Option<&str>) {
        let mut wait = self.wanted.wait();
        let Some(tried) = self.wanted.tried() else {
            wait.since = None;
            (self.output, self.plays) = (None, false);
            return;
        };
        let began = match wait.since {
            Some((of, began)) if of == tried => began,
            _ => now,
        };
        wait.since = Some((tried, began));
        let last_sign = wait.last.map_or(began, |last| last.max(began));
        if now - last_sign <= QUIET {
            self.missed = false;
        } else if !std::mem::replace(&mut self.missed, true) {
            self.plays = false;
            // What came and could not be played says more than that none comes now.
            let seen = self.wanted.seen.get(tried);
            if !matches!(seen, SoundSeen::NotDecoded | SoundSeen::NoDevice) {
                self.wanted.seen.set(tried, SoundSeen::NothingArrived);
            }
            let why = trouble.unwrap_or(match wait.last {
                Some(_) => "the Mac stopped sending its sound",
                None => "none has come from the Mac",
            });
            (self.tell)(Report::Silent(tried, anyhow::anyhow!("{why}")));
        }
    }
}

/// Plays the Mac's sound on this PC.
struct Player {
    sound: Sound,
    speaker: Speaker,
    meter: Arc<Meter>,
    /// Units in a row that could not be decoded. A lost packet can spoil a few.
    spoiled: u32,
    /// How often the speaker had run out by the last unit.
    gaps: u32,
}

impl Player {
    fn new(ffmpeg: &FFmpeg, meter: Arc<Meter>) -> anyhow::Result<Self> {
        Ok(Self {
            sound: Sound::new(ffmpeg, &media::SOUND_CONFIG)?,
            speaker: Speaker::open().context(NoOutput)?,
            meter,
            spoiled: 0,
            gaps: 0,
        })
    }
}

impl Output for Player {
    fn play(&mut self, unit: &[u8], lost: u32) -> anyhow::Result<bool> {
        // After a longer loss the speaker has long run out.
        if (1..=MOST_CONCEALED).contains(&lost) {
            self.speaker.conceal(lost as usize * UNIT_SAMPLES);
        }
        let mut peak = 0.0;
        match self.sound.decode(unit) {
            Ok(samples) => {
                self.spoiled = 0;
                peak = samples
                    .iter()
                    .fold(0.0, |peak, sample| sample.abs().max(peak));
                self.speaker.play(&samples);
            }
            Err(error) if self.spoiled >= SPOILED => return Err(error),
            Err(_) => {
                self.spoiled += 1;
                self.speaker.conceal(UNIT_SAMPLES);
            }
        }
        let (waiting, gaps) = self.speaker.state();
        let new_gaps = gaps - std::mem::replace(&mut self.gaps, gaps);
        self.meter.heard(lost, new_gaps, peak, waiting);
        Ok(self.spoiled == 0)
    }
}

/// Takes the sound as it comes, until the session ends. Nothing that goes wrong here
/// ends it, as the picture goes on without sound.
fn receive_sound<P: Output, F: FnMut() -> anyhow::Result<P>>(
    (port, open): (Port, impl Fn() -> anyhow::Result<Port>),
    leg: &Leg,
    alive: &Weak<()>,
    hearing: &Hearing,
    listener: &mut Listener<P, F>,
) {
    let mut port = Some(port);
    let mut srtp = SrtpReceiver::new(&leg.from_mac);
    let mut reorder = Reorder::default();
    let mut sealer = ReportSealer::new(&leg.to_mac);
    let mut report_due = Every::new(REPORT_EVERY);
    let mut trouble = None;
    // The packet that should come next.
    let mut expected = None;
    let mut next = |listener: &mut Listener<P, F>, packet: &Packet<'_>| {
        let due = expected.replace(packet.index + 1).unwrap_or(packet.index);
        listener.hear(packet.payload, packet.index.saturating_sub(due) as u32);
    };
    while alive.strong_count() > 0 {
        listener.check(Instant::now(), trouble.as_deref());
        if report_due.due(Instant::now()) {
            if port.is_none() {
                match open() {
                    Ok(new) => port = Some(new),
                    Err(error) => trouble = Some(format!("{error:#}")),
                }
            }
            if let Some(port) = &port {
                port.send(&sealer.seal(&media::receiver_report(leg.ssrc)));
            }
        }
        let came = match &port {
            Some(port) => port.receive(),
            None => {
                thread::sleep(REST);
                Ok(None)
            }
        };
        match came {
            Ok(None) => {}
            Ok(Some(mut data)) => {
                hearing.touch();
                match srtp.open(&mut data) {
                    Ok(packet) if packet.payload_type == media::SOUND_PAYLOAD_TYPE => {
                        let now = Instant::now();
                        listener.wanted.came(now);
                        trouble = None;
                        if let Some(packet) = reorder.take(packet, now) {
                            next(listener, &packet);
                        }
                    }
                    // The decoder is made for the one kind.
                    Ok(packet) => {
                        let kind = packet.payload_type;
                        trouble = Some(format!("the Mac sends sound of an unknown type, {kind}"));
                        if let Some(tried) = listener.wanted.tried() {
                            listener.wanted.seen.set(tried, SoundSeen::NotDecoded);
                        }
                    }
                    Err(_) => {}
                }
            }
            // Its socket has stopped. It is opened again with the next report.
            Err(error) => (port, trouble) = (None, Some(error.to_string())),
        }
        while let Some(held) = reorder.release(Instant::now()) {
            next(listener, &held.packet());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cannot decode a unit of 0, and breaks at one of 9.
    struct Stand;

    impl Output for Stand {
        fn play(&mut self, unit: &[u8], _: u32) -> anyhow::Result<bool> {
            anyhow::ensure!(unit != [9], "broken");
            Ok(unit != [0])
        }
    }

    /// Takes what a listener tells, and gives what it told since the last look.
    fn telling() -> (Tell, impl Fn() -> Vec<String>) {
        let (told, reports) = mpsc::channel();
        let told = Mutex::new(told);
        let tell: Tell = Arc::new(move |report| {
            let what = match report {
                Report::Silent(tried, why) => format!("{tried}: {why}"),
                Report::Audible => "plays".into(),
                _ => unreachable!(),
            };
            told.lock().unwrap().send(what).unwrap();
        });
        (tell, move || reports.try_iter().collect())
    }

    #[test]
    fn sound_that_failed_is_tried_again_only_when_the_user_wants_that() {
        let (tell, said) = telling();
        let (wanted, opened) = (Arc::new(Wanted::new(false)), AtomicU32::new(0));
        // There is no sound device at first.
        let mut listener = Listener::new(Arc::clone(&wanted), tell, || {
            let devices = opened.fetch_add(1, Ordering::Relaxed);
            anyhow::ensure!(devices > 0, "no device");
            Ok(Stand)
        });
        // While it is off, nothing is opened, and nothing is told.
        listener.hear(&[1], 0);
        assert_eq!((said().len(), opened.load(Ordering::Relaxed)), (0, 0));

        wanted.set(true);
        for _ in 0..3 {
            listener.hear(&[1], 0);
        }
        assert_eq!(said(), ["1: no device"]);
        // It is on already.
        wanted.set(true);
        listener.hear(&[1], 0);
        assert_eq!((said().len(), opened.load(Ordering::Relaxed)), (0, 1));

        wanted.try_again();
        listener.hear(&[0], 0);
        assert!(said().is_empty(), "it does not play yet");
        listener.hear(&[1], 0);
        listener.hear(&[1], 0);
        assert_eq!(said(), ["plays"]);

        // Off and on is another try as well.
        listener.hear(&[9], 0);
        listener.hear(&[1], 0);
        assert_eq!(said(), ["2: broken"]);
        wanted.set(false);
        listener.hear(&[1], 0);
        wanted.set(true);
        listener.hear(&[1], 0);
        assert_eq!(said(), ["plays"]);

        // Turned off after it failed, it stays off although units come.
        listener.hear(&[9], 0);
        assert_eq!(said(), ["3: broken"]);
        wanted.set(false);
        let devices = opened.load(Ordering::Relaxed);
        listener.hear(&[1], 0);
        assert_eq!((said().len(), opened.load(Ordering::Relaxed)), (0, devices));
    }

    #[test]
    fn sound_that_does_not_come_is_told_after_a_while_at_each_try() {
        let (tell, said) = telling();
        let wanted = Arc::new(Wanted::new(false));
        let mut listener = Listener::new(Arc::clone(&wanted), tell, || Ok(Stand));
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        // Nobody misses it while it is off.
        listener.check(at(0), None);
        listener.check(at(60), None);
        assert!(said().is_empty());

        // None has ever come.
        wanted.set(true);
        listener.check(at(60), None);
        listener.check(at(70), None);
        assert!(said().is_empty(), "it may still come");
        listener.check(at(71), None);
        listener.check(at(90), None);
        assert_eq!(said(), ["1: none has come from the Mac"]);

        // Another try waits as long again, and what is in the way is told.
        wanted.try_again();
        listener.check(at(100), None);
        listener.check(at(110), Some("in the way"));
        assert!(said().is_empty());
        listener.check(at(111), Some("in the way"));
        assert_eq!(said(), ["2: in the way"]);

        // It comes late, and then stops.
        listener.hear(&[1], 0);
        wanted.came(at(120));
        listener.check(at(120), None);
        assert_eq!(said(), ["plays"]);
        listener.check(at(131), None);
        assert_eq!(said(), ["2: the Mac stopped sending its sound"]);
        wanted.try_again();
        listener.check(at(132), None);
        assert!(said().is_empty(), "the old silence does not count");

        // Off and on is another try as well, even within the same wait.
        wanted.set(false);
        listener.check(at(141), None);
        wanted.set(true);
        listener.check(at(143), None);
        assert!(said().is_empty());
        listener.check(at(154), None);
        assert_eq!(said(), ["4: the Mac stopped sending its sound"]);
    }

    /// What the session is asked about the sound, without a device or a decoder.
    #[test]
    fn what_came_of_the_sound_is_noted() {
        let tell: Tell = Arc::new(|_| {});
        let wanted = Arc::new(Wanted::new(true));
        assert_eq!(wanted.seen(false), SoundSeen::NotTested);
        assert_eq!(wanted.seen(true), SoundSeen::Waiting);
        let failure = AtomicU32::new(0);
        let mut listener = Listener::new(Arc::clone(&wanted), tell, || {
            match failure.load(Ordering::Relaxed) {
                1 => Err(anyhow::anyhow!("closed").context(NoOutput)),
                _ => Ok(Stand),
            }
        });
        // One that cannot be decoded is not yet a failure.
        listener.hear(&[0], 0);
        assert_eq!(wanted.seen(true), SoundSeen::Waiting);
        listener.hear(&[1], 0);
        assert_eq!(wanted.seen(true), SoundSeen::Playing);
        let start = Instant::now();
        listener.check(start, None);
        listener.check(start + QUIET * 2, None);
        assert_eq!(wanted.seen(true), SoundSeen::NothingArrived);
        listener.hear(&[9], 0);
        assert_eq!(wanted.seen(true), SoundSeen::NotDecoded);
        wanted.set(false);
        assert_eq!(wanted.seen(true), SoundSeen::Muted);

        failure.store(1, Ordering::Relaxed);
        wanted.set(true);
        assert_eq!(wanted.seen(true), SoundSeen::Waiting);
        listener.hear(&[1], 0);
        assert_eq!(wanted.seen(true), SoundSeen::NoDevice);
        // Silence afterwards does not take the place of what is known.
        listener.check(start + QUIET * 4, None);
        listener.check(start + QUIET * 6, None);
        assert_eq!(wanted.seen(true), SoundSeen::NoDevice);
    }

    /// A new limit or size makes a new listener, for the same sound.
    #[test]
    fn new_streams_do_not_start_the_wait_for_sound_over() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let (tell, said) = telling();
        let wanted = Arc::new(Wanted::new(true));
        let next = || Listener::new(Arc::clone(&wanted), Arc::clone(&tell), || Ok(Stand));
        for seconds in [0, 6] {
            next().check(at(seconds), None);
        }
        let mut third = next();
        third.check(at(10), None);
        assert!(said().is_empty());
        third.check(at(11), None);
        third.check(at(12), None);
        let missing = ["0: none has come from the Mac"];
        assert_eq!(said(), missing, "and only once");
        // The session may have replaced the third before it heard that.
        next().check(at(12), None);
        assert_eq!(said(), missing);

        // Sound that played until the change has not been missing since the start.
        wanted.try_again();
        next().check(at(20), None);
        wanted.came(at(50));
        let mut after = next();
        after.check(at(51), None);
        after.check(at(60), None);
        assert!(said().is_empty());
        after.check(at(61), None);
        assert_eq!(said(), ["1: the Mac stopped sending its sound"]);
    }

    /// The Mac goes on sending only while it gets reports.
    #[test]
    fn the_port_for_the_sound_is_opened_again_if_it_stops() {
        let on = |last| SocketAddr::from(([127, 0, 0, last], 0));
        let mac = std::net::UdpSocket::bind(on(6)).unwrap();
        let patience = Duration::from_secs(5);
        mac.set_read_timeout(Some(patience)).unwrap();
        let number = mac.local_addr().unwrap().port();
        let open = move || Port::open((on(1), on(6)), number);
        let port = open().unwrap();
        // This one is broken already.
        port.give_up();
        let alive = Arc::new(());
        let life = Arc::downgrade(&alive);
        let receiving = thread::spawn(move || {
            let wanted = Arc::new(Wanted::new(true));
            let tell: Tell = Arc::new(|_| panic!("nothing to tell yet"));
            let mut listener = Listener::new(wanted, tell, || Ok(Stand));
            let (offer, hearing) = (Offer::new(), Hearing::default());
            receive_sound((port, open), &offer.sound, &life, &hearing, &mut listener);
        });
        for _ in 0..3 {
            mac.recv(&mut [0; 2048]).expect("a report");
        }
        drop(alive);
        receiving.join().unwrap();
    }

    /// What was found out is kept, until a route fails and it is forgotten.
    #[test]
    fn what_was_found_out_is_kept_until_a_route_fails() {
        let mut known = Known { plans: Vec::new() };
        let probes = std::cell::Cell::new(0);
        let nvidia = Plan {
            route: Route::Nvidia,
            chroma: farpane_media::Chroma::Full,
        };
        let get = |known: &mut Known, wanted| {
            known.get(wanted, || {
                probes.set(probes.get() + 1);
                nvidia
            })
        };
        assert_eq!(get(&mut known, None), nvidia);
        assert_eq!(get(&mut known, None), nvidia);
        assert_eq!(get(&mut known, Some(Route::Nvidia)), nvidia);
        assert_eq!(probes.get(), 2, "one for each choice");
        known.forget();
        assert_eq!(get(&mut known, None), nvidia);
        assert_eq!(probes.get(), 3, "the choice is found out again");
    }

    #[test]
    fn the_video_starts_once_every_strip_has_come() {
        let now = Instant::now();
        let mut start = Start::default();
        assert_eq!(start.waits(now), None, "nothing has come at all");
        assert!(!start.shows(0, 4, now));
        assert!(!start.shows(3, 4, now));
        assert!(!start.shows(0, 4, now), "the same one again");
        assert!(!start.shows(1, 4, now));
        assert_eq!(start.waits(now), Some(WHOLE_AFTER));
        assert!(start.shows(2, 4, now));
        assert!(!start.shows(2, 4, now), "only once");
        assert_eq!(start.waits(now), None);
        assert_eq!(start.missing(now + NEVER_WHOLE), Missing::Wait);
        assert!(Start::default().shows(0, 1, now), "one that comes whole");
    }

    #[test]
    fn strips_that_do_not_come_are_asked_for_and_not_for_ever() {
        let (began, second) = (Instant::now(), WHOLE_AFTER);
        let mut start = Start::default();
        start.shows(0, 4, began);
        assert_eq!(start.missing(began + second / 2), Missing::Wait);
        assert_eq!(start.missing(began + second), Missing::AskForKeyframe);
        assert_eq!(start.missing(began + second * 3 / 2), Missing::Wait);
        assert_eq!(start.missing(began + second * 2), Missing::AskForKeyframe);
        assert_eq!(start.missing(began + NEVER_WHOLE), Missing::GiveUp);
    }

    #[test]
    fn catch_up_takes_only_whole_pictures_already_waiting_and_limits_the_batch() {
        let (sender, queue) = mpsc::channel();
        assert_eq!(gather(Ok(0), &queue, CATCH_UP), Some(vec![0]));
        for i in 2..=CATCH_UP + 1 {
            sender.send(i).unwrap();
        }
        assert_eq!(
            gather(Ok(1), &queue, CATCH_UP),
            Some((1..=CATCH_UP).collect())
        );
        assert_eq!(queue.try_recv(), Ok(CATCH_UP + 1));
    }

    /// They were once taken out of the queue and never decoded.
    #[test]
    fn strips_that_come_just_after_a_pause_stay_in_the_queue() {
        let (sender, queue) = mpsc::channel();
        for strip in 1..=6 {
            sender.send(strip).unwrap();
        }
        let paused = Err(RecvTimeoutError::Timeout);
        assert_eq!(gather(paused, &queue, 4), Some(vec![]));
        assert_eq!(gather(Ok(0), &queue, 4), Some(vec![0, 1, 2, 3]));
        assert_eq!(
            gather(queue.recv().map_err(Into::into), &queue, 1),
            Some(vec![4])
        );
        assert_eq!(gather(Ok(5), &queue, 4), Some(vec![5, 5, 6]));
        drop(sender);
        assert_eq!(gather(queue.recv().map_err(Into::into), &queue, 4), None);
    }

    fn viewer(waiting: usize) -> (Viewer, Receiver<Coded>) {
        let (sender, pictures) = mpsc::sync_channel(waiting);
        let viewer = Viewer {
            frames: Frames::new(Codec::Hevc, 1),
            missing: 0,
            sender,
            lost_track: Arc::default(),
            skipped: false,
            stuck: Freezes::default(),
            usable: None,
            meter: Arc::default(),
        };
        (viewer, pictures)
    }

    #[test]
    fn pictures_for_a_slow_decoder_do_not_pile_up_and_go_on_from_a_keyframe() {
        let (mut viewer, pictures) = viewer(2);
        let now = Instant::now();
        let comes = |viewer: &mut Viewer, keyframe, timestamp| {
            let picture = Picture {
                annex_b: vec![0],
                keyframe,
                refresh: false,
            };
            viewer.decode((picture, 0, timestamp, now));
        };
        let waiting = || pictures.try_iter().map(|coded| coded.2).collect::<Vec<_>>();
        comes(&mut viewer, true, 1);
        comes(&mut viewer, false, 2);
        assert_eq!(viewer.stuck.since(), None);
        comes(&mut viewer, false, 3);
        assert_eq!(viewer.meter.take(now).pauses, 1);
        assert_eq!(viewer.stuck.since(), Some(now));
        assert!(!viewer.refresh_will_do(now, now), "only a keyframe helps");
        // The decoder passes over those that waited.
        assert!(viewer.lost_track.load(Ordering::Acquire));
        assert_eq!(waiting(), [1, 2]);
        // There is room again, but this one builds on the one that was left out.
        comes(&mut viewer, false, 4);
        assert_eq!(waiting(), []);
        comes(&mut viewer, true, 5);
        assert_eq!(waiting(), [5]);
        assert!(!viewer.lost_track.load(Ordering::Acquire));
        assert_eq!((viewer.stuck.since(), viewer.usable), (None, Some(5)));
    }

    /// On a still screen no picture would come and bring it up.
    #[test]
    fn a_decoder_that_lost_track_gets_a_keyframe_without_another_picture() {
        let (mut viewer, _pictures) = viewer(1);
        let now = Instant::now();
        viewer.send_on(now);
        assert_eq!(viewer.stuck.since(), None);
        // As the decoder's thread does.
        viewer.lost_track.store(true, Ordering::Release);
        viewer.send_on(now);
        assert_eq!(viewer.stuck.since(), Some(now));
        assert!(!viewer.refresh_will_do(now, now));
    }
}
