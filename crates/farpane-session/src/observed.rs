//! What a session has seen of its own video and sound over UDP, noted where it
//! happens. Nothing is sent or waited for to find it out, and it stays readable
//! after the session has ended. Standard with sound has a second session for the
//! sound, which knows about itself only.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

/// See [`Session::observed`](crate::Session::observed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observed {
    pub video: VideoSeen,
    pub sound: SoundSeen,
}

/// The video of the streams that are on, or that were last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoSeen {
    /// The session's picture comes over TCP.
    NotRequested,
    /// The session did not get as far as asking for it.
    NotTested,
    /// It was asked for, and no packet of it has come yet.
    Negotiating,
    /// A UDP port of this PC, for video or sound, could not be opened.
    LocalPortFailed,
    /// The session gave up waiting: none came in all its time, or it stopped. This
    /// does not say where packets are lost.
    NothingArrived,
    /// Packets came, but no whole picture yet.
    Incomplete,
    /// A whole picture was shown.
    Working,
    /// This PC's decoder failed.
    NotDecoded,
    /// The Mac refused to send it.
    Refused,
    /// The Mac refused, as another viewer has it.
    Held,
}

/// The sound. None of these says that anyone can hear it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundSeen {
    /// Only video over UDP brings sound.
    NotRequested,
    /// The session did not get as far as asking for it.
    NotTested,
    Muted,
    /// None has come yet, or none has been decoded yet.
    Waiting,
    /// None has come for longer than the session waits.
    NothingArrived,
    /// It came, and could not be decoded.
    NotDecoded,
    /// This computer gave nothing to play it on.
    NoDevice,
    /// Decoded sound is handed to the system.
    Playing,
}

const VIDEO: [VideoSeen; 10] = [
    VideoSeen::NotTested,
    VideoSeen::NotRequested,
    VideoSeen::Negotiating,
    VideoSeen::LocalPortFailed,
    VideoSeen::NothingArrived,
    VideoSeen::Incomplete,
    VideoSeen::Working,
    VideoSeen::NotDecoded,
    VideoSeen::Refused,
    VideoSeen::Held,
];

/// The video's state, shared by the session's threads.
#[derive(Debug, Default)]
pub(crate) struct VideoNote(AtomicU8);

impl VideoNote {
    pub fn get(&self) -> VideoSeen {
        VIDEO[usize::from(self.0.load(Ordering::Relaxed))]
    }

    /// From the session's own thread, which knows about new streams and answers.
    pub fn set(&self, seen: VideoSeen) {
        self.0.store(code(seen), Ordering::Relaxed);
    }

    /// From a thread of the streams. The Mac's refusal outlasts what they still do.
    pub fn saw(&self, seen: VideoSeen) {
        self.change(
            |now| !matches!(now, VideoSeen::Refused | VideoSeen::Held),
            seen,
        );
    }

    /// A packet of the video came. Cheap, as this is noted for each one.
    pub fn packet(&self) {
        if self.get() == VideoSeen::Negotiating {
            self.change(|now| now == VideoSeen::Negotiating, VideoSeen::Incomplete);
        }
    }

    fn change(&self, from: impl Fn(VideoSeen) -> bool, to: VideoSeen) {
        let change = |now: u8| from(VIDEO[usize::from(now)]).then_some(code(to));
        let _ = self
            .0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, change);
    }
}

fn code(seen: VideoSeen) -> u8 {
    VIDEO.iter().position(|one| *one == seen).unwrap_or(0) as u8
}

const SOUND: [SoundSeen; 5] = [
    SoundSeen::Waiting,
    SoundSeen::NothingArrived,
    SoundSeen::NotDecoded,
    SoundSeen::NoDevice,
    SoundSeen::Playing,
];

/// What came of one try to have sound. A new try starts over.
#[derive(Debug, Default)]
pub(crate) struct SoundNote(AtomicU64);

impl SoundNote {
    pub fn set(&self, tried: u32, seen: SoundSeen) {
        let code = SOUND.iter().position(|one| *one == seen).unwrap_or(0);
        self.0
            .store(u64::from(tried) << 8 | code as u64, Ordering::Relaxed);
    }

    pub fn get(&self, tried: u32) -> SoundSeen {
        let noted = self.0.load(Ordering::Relaxed);
        if noted >> 8 != u64::from(tried) {
            return SoundSeen::Waiting;
        }
        SOUND[(noted & 0xff) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_outlasts_what_the_streams_still_do() {
        let note = VideoNote::default();
        assert_eq!(note.get(), VideoSeen::NotTested);
        note.set(VideoSeen::Negotiating);
        note.packet();
        assert_eq!(note.get(), VideoSeen::Incomplete);
        note.saw(VideoSeen::Working);
        note.packet();
        assert_eq!(note.get(), VideoSeen::Working);
        note.set(VideoSeen::Held);
        note.saw(VideoSeen::Working);
        assert_eq!(note.get(), VideoSeen::Held);
        note.set(VideoSeen::Negotiating);
        assert_eq!(note.get(), VideoSeen::Negotiating, "another offer");
    }

    #[test]
    fn another_try_at_the_sound_starts_over() {
        let note = SoundNote::default();
        assert_eq!(note.get(0), SoundSeen::Waiting);
        note.set(0, SoundSeen::NoDevice);
        assert_eq!(note.get(0), SoundSeen::NoDevice);
        assert_eq!(note.get(1), SoundSeen::Waiting);
    }
}
