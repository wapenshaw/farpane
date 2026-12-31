//! Receives High Performance video and sound over UDP, tells the Mac how it goes,
//! and asks for a way on after a loss.

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Context;
use farpane_protocol::media::{
    self, Codec, Offer, Packet, Pictures, Pushed, RateReports, Rejected, Reorder, ReportSealer,
    SrtpReceiver,
};
use farpane_protocol::messages::VirtualDisplay;
use farpane_session::udp::{Every, Port};

use crate::loss::{Drill, Method, Phase};

pub struct PictureInfo {
    /// In ticks of [`media::VIDEO_CLOCK`].
    pub timestamp: u32,
    pub arrived: Instant,
    pub bytes: usize,
    pub keyframe: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// The first video packet.
    Started,
    /// Packets that never came, or were thrown away.
    Gap,
    /// This side asked for a keyframe or a refresh.
    Asked,
    /// A picture that could not be used.
    Dropped,
    /// A usable keyframe.
    Keyframe,
    /// A usable refresh.
    Refresh,
}

/// What it takes to see how the video went wrong, and recovered.
pub struct Incident {
    pub at: Instant,
    pub what: What,
    /// The first packet concerned.
    pub sequence: u16,
    /// Missing packets for a gap, received ones for a picture.
    pub packets: u64,
    pub bytes: usize,
    /// From the first packet of a picture to its last.
    pub took: Duration,
}

impl Incident {
    fn new(what: What, at: Instant, sequence: u16, packets: u64) -> Self {
        Self {
            at,
            what,
            sequence,
            packets,
            bytes: 0,
            took: Duration::ZERO,
        }
    }
}

/// What has come of the current picture.
struct Arriving {
    timestamp: u32,
    since: Instant,
    last: Instant,
    sequence: u16,
    packets: u64,
    bytes: usize,
}

impl Arriving {
    fn ended(&self, what: What) -> Incident {
        Incident {
            bytes: self.bytes,
            took: self.last - self.since,
            ..Incident::new(what, self.last, self.sequence, self.packets)
        }
    }
}

/// A time with nothing new to show, because of a loss.
pub struct Outage {
    /// When the last usable picture came.
    pub since: Instant,
    pub asked: u32,
    /// Pictures that came but could not be used.
    pub dropped: u32,
    /// `None` if nothing usable ever came.
    pub mended: Option<Mended>,
}

pub struct Mended {
    pub at: Instant,
    /// A keyframe rather than a refresh.
    pub keyframe: bool,
    pub bytes: usize,
}

#[derive(Default)]
pub struct Video {
    /// Every decodable picture, ready for a decoder.
    pub annex_b: Vec<u8>,
    pub pictures: Vec<PictureInfo>,
    /// In order, starting with the first packet.
    pub incidents: Vec<Incident>,
    pub outages: Vec<Outage>,
    pub packets: u64,
    /// Given up, whether they never came or were thrown away.
    pub missing: u64,
    /// Thrown away on purpose.
    pub thrown_away: u64,
    /// Arrived after a newer packet, but in time.
    pub out_of_order: u64,
    /// The longest that any of those was late.
    pub latest: Duration,
    /// Repeats, and packets that came after they were given up.
    pub too_late: u64,
    pub forged: u64,
    pub keyframe_requests: u64,
    pub refresh_requests: u64,
}

#[derive(Default)]
pub struct Sound {
    /// Timestamps in samples, and the data at each.
    pub units: Vec<(u32, Vec<u8>)>,
    pub missing: u64,
    pub forged: u64,
}

const REPORT_EVERY: Duration = Duration::from_secs(1);
const RATE_REPORT_EVERY: Duration = Duration::from_millis(50);
/// The Mac ignores requests for a second after each keyframe, without saying so.
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(100);
/// How long to keep asking for a refresh before asking for a keyframe.
const REFRESH_PATIENCE: Duration = Duration::from_millis(1500);

/// The threads that read the two streams.
pub struct Receivers {
    stop: Arc<AtomicBool>,
    /// Set when the first of each arrives.
    pub picture: Arc<OnceLock<()>>,
    pub sound: Arc<OnceLock<()>>,
    video_thread: JoinHandle<io::Result<Video>>,
    sound_thread: JoinHandle<io::Result<Sound>>,
}

impl Receivers {
    pub fn start(
        ends: (SocketAddr, SocketAddr),
        (sound_port, video_port): (u16, u16),
        offer: &Arc<Offer>,
        codec: Codec,
        phases: &'static [Phase],
    ) -> anyhow::Result<Self> {
        let sound_port = Port::open(ends, sound_port)?;
        let video_port = Port::open(ends, video_port)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (picture, sound) = (Arc::new(OnceLock::new()), Arc::new(OnceLock::new()));
        let video_thread = thread::spawn({
            let (offer, stop, first) = (Arc::clone(offer), Arc::clone(&stop), Arc::clone(&picture));
            let drill = Drill::new(phases);
            move || receive_video(&video_port, &offer.video, codec, drill, &stop, &first)
        });
        let sound_thread = thread::spawn({
            let (offer, stop, first) = (Arc::clone(offer), Arc::clone(&stop), Arc::clone(&sound));
            move || receive_sound(&sound_port, &offer.sound, &stop, &first)
        });
        Ok(Self {
            stop,
            picture,
            sound,
            video_thread,
            sound_thread,
        })
    }

    pub fn finish(self) -> anyhow::Result<(Video, Sound)> {
        self.stop.store(true, Ordering::Relaxed);
        let video = self.video_thread.join().expect("the video thread");
        let sound = self.sound_thread.join().expect("the sound thread");
        Ok((
            video.context("receiving video")?,
            sound.context("receiving sound")?,
        ))
    }
}

/// Turns packets, in order, into pictures and a record of what went wrong.
struct Viewer {
    pictures: Pictures,
    arriving: Option<Arriving>,
    /// Nothing can be shown until the Mac sends a way on.
    stuck: bool,
    /// The newest usable picture, until it is acknowledged.
    usable: Option<u32>,
    video: Video,
}

impl Viewer {
    fn take(&mut self, packet: &Packet<'_>, at: Instant) {
        let video = &mut self.video;
        // Its last packet never came.
        if let Some(cut) = self
            .arriving
            .take_if(|picture| picture.timestamp != packet.timestamp)
        {
            video.incidents.push(cut.ended(What::Dropped));
        }
        let missing = self.pictures.missing;
        let pushed = self.pictures.push(packet);
        let gap = self.pictures.missing - missing;
        if gap > 0 {
            let sequence = packet.sequence.wrapping_sub(gap as u16);
            video
                .incidents
                .push(Incident::new(What::Gap, at, sequence, gap));
        }
        if gap > 0 || pushed == Pushed::NeedsKeyframe {
            if !self.stuck
                && let Some(last) = video.pictures.last()
            {
                video.outages.push(Outage {
                    since: last.arrived,
                    asked: 0,
                    dropped: 0,
                    mended: None,
                });
            }
            self.stuck = true;
        }
        let arriving = self.arriving.get_or_insert(Arriving {
            timestamp: packet.timestamp,
            since: at,
            last: at,
            sequence: packet.sequence,
            packets: 0,
            bytes: 0,
        });
        arriving.last = at;
        arriving.packets += 1;
        arriving.bytes += packet.payload.len();
        match pushed {
            Pushed::Partial => {}
            Pushed::NeedsKeyframe => {
                let dropped = self.arriving.take();
                video
                    .incidents
                    .extend(dropped.map(|picture| picture.ended(What::Dropped)));
                if let Some(outage) = video.outages.last_mut() {
                    outage.dropped += 1;
                }
            }
            Pushed::Picture(picture) => {
                let what = match (picture.keyframe, picture.refresh) {
                    (true, _) => Some(What::Keyframe),
                    (false, true) => Some(What::Refresh),
                    (false, false) => None,
                };
                if let (Some(what), Some(whole)) = (what, self.arriving.take()) {
                    video.incidents.push(whole.ended(what));
                }
                if std::mem::take(&mut self.stuck)
                    && let Some(outage) = video.outages.last_mut()
                {
                    outage.mended = Some(Mended {
                        at,
                        keyframe: picture.keyframe,
                        bytes: picture.annex_b.len(),
                    });
                }
                self.usable = Some(packet.timestamp);
                video.pictures.push(PictureInfo {
                    timestamp: packet.timestamp,
                    arrived: at,
                    bytes: picture.annex_b.len(),
                    keyframe: picture.keyframe,
                });
                video.annex_b.extend_from_slice(&picture.annex_b);
            }
        }
    }

    /// Whether to ask for a refresh rather than a keyframe.
    fn asks_for_refresh(&self, method: Method, now: Instant) -> bool {
        let recent = |outage: &Outage| now.duration_since(outage.since) < REFRESH_PATIENCE;
        method == Method::Refresh
            && self.pictures.refresh_is_enough()
            && self.video.outages.last().is_some_and(recent)
    }

    fn asked(&mut self, refresh: bool, now: Instant) {
        let video = &mut self.video;
        video.keyframe_requests += u64::from(!refresh);
        video.refresh_requests += u64::from(refresh);
        video.incidents.push(Incident::new(What::Asked, now, 0, 0));
        if let Some(outage) = video.outages.last_mut() {
            outage.asked += 1;
        }
    }
}

fn receive_video(
    port: &Port,
    leg: &media::Leg,
    codec: Codec,
    mut drill: Drill,
    stop: &AtomicBool,
    first: &OnceLock<()>,
) -> io::Result<Video> {
    let mut viewer = Viewer {
        pictures: Pictures::new(codec),
        arriving: None,
        stuck: false,
        usable: None,
        video: Video::default(),
    };
    let mut srtp = SrtpReceiver::new(&leg.from_mac);
    let mut reorder = Reorder::default();
    let mut sealer = ReportSealer::new(&leg.to_mac);
    let mut rate = RateReports::new(Instant::now());
    let mut report_due = Every::new(REPORT_EVERY);
    let mut rate_due = Every::new(RATE_REPORT_EVERY);
    let mut ask_due = Every::new(ASK_AGAIN_AFTER);
    let mut mac_ssrc = None;
    let mut send = |report: &[u8]| port.send(&sealer.seal(report));
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if report_due.due(now) {
            send(&media::receiver_report(leg.ssrc));
        }
        if rate_due.due(now)
            && let Some(report) = rate.report(leg.ssrc, now)
        {
            send(&report);
        }
        if let Some(timestamp) = viewer.usable.take()
            && codec == Codec::Hevc
            && drill.method(now) == Method::Refresh
        {
            send(&media::acknowledgement(leg.ssrc, timestamp));
        }
        if viewer.stuck
            && let Some(mac_ssrc) = mac_ssrc
            && ask_due.due(now)
        {
            let refresh = viewer.asks_for_refresh(drill.method(now), now);
            if refresh {
                send(&media::refresh_request(
                    leg.ssrc,
                    mac_ssrc,
                    VirtualDisplay::OPENING.pixels,
                ));
            } else {
                send(&media::keyframe_request(leg.ssrc, mac_ssrc));
            }
            viewer.asked(refresh, now);
        }

        if let Some(mut data) = port.receive()? {
            let arrived = Instant::now();
            match srtp.open(&mut data) {
                // Still authentic and new, so only the picture notices.
                Ok(_) if drill.loses(arrived) => viewer.video.thrown_away += 1,
                Ok(packet) if packet.payload_type == codec.payload_type() => {
                    if viewer.video.packets == 0 {
                        let started = Incident::new(What::Started, arrived, packet.sequence, 1);
                        viewer.video.incidents.push(started);
                    }
                    viewer.video.packets += 1;
                    mac_ssrc = Some(packet.ssrc);
                    rate.received(packet.ssrc, packet.timestamp, arrived);
                    if let Some(packet) = reorder.take(packet, arrived) {
                        viewer.take(&packet, arrived);
                    }
                }
                Ok(packet) => {
                    let kind = packet.payload_type;
                    return Err(io::Error::other(format!(
                        "the Mac sent video type {kind} instead of {}",
                        codec.payload_type()
                    )));
                }
                Err(Rejected::Stale) => viewer.video.too_late += 1,
                Err(rejected) => viewer.video.forged += u64::from(rejected == Rejected::Forged),
            }
        }
        let now = Instant::now();
        while let Some(held) = reorder.release(now) {
            viewer.take(&held.packet(), now);
        }
        if let Some(picture) = viewer.video.pictures.first()
            && first.set(()).is_ok()
        {
            drill.begin(picture.arrived);
        }
    }
    let mut video = viewer.video;
    video.missing = viewer.pictures.missing;
    video.out_of_order = reorder.out_of_order;
    video.latest = reorder.longest_wait;
    video.too_late += reorder.too_late;
    Ok(video)
}

fn receive_sound(
    port: &Port,
    leg: &media::Leg,
    stop: &AtomicBool,
    first: &OnceLock<()>,
) -> io::Result<Sound> {
    let mut sound = Sound::default();
    let mut srtp = SrtpReceiver::new(&leg.from_mac);
    let mut reorder = Reorder::default();
    let mut sealer = ReportSealer::new(&leg.to_mac);
    let mut report_due = Every::new(REPORT_EVERY);
    let mut next = None;
    let mut keep = |packet: &Packet<'_>| {
        let expected = next.unwrap_or(packet.sequence);
        sound.missing += u64::from(packet.sequence.wrapping_sub(expected));
        next = Some(packet.sequence.wrapping_add(1));
        sound
            .units
            .push((packet.timestamp, packet.payload.to_vec()));
        let _ = first.set(());
    };
    let mut forged = 0;
    while !stop.load(Ordering::Relaxed) {
        if report_due.due(Instant::now()) {
            port.send(&sealer.seal(&media::receiver_report(leg.ssrc)));
        }
        if let Some(mut data) = port.receive()? {
            match srtp.open(&mut data) {
                Ok(packet) if packet.payload_type == media::SOUND_PAYLOAD_TYPE => {
                    if let Some(packet) = reorder.take(packet, Instant::now()) {
                        keep(&packet);
                    }
                }
                Ok(packet) => {
                    let kind = packet.payload_type;
                    return Err(io::Error::other(format!(
                        "the Mac sent sound type {kind} instead of AAC-ELD"
                    )));
                }
                Err(rejected) => forged += u64::from(rejected == Rejected::Forged),
            }
        }
        while let Some(held) = reorder.release(Instant::now()) {
            keep(&held.packet());
        }
    }
    sound.forged = forged;
    Ok(sound)
}
