//! Loses packets on purpose, on this computer. Nothing changes on the network or
//! the Mac.

use std::time::{Duration, Instant};

/// How to go on after a loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Ask for a keyframe.
    Keyframe,
    /// Acknowledge every picture, and ask for one made from the newest of those.
    /// Falls back to a keyframe.
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loss {
    None,
    /// This many packets in a row, once every `every`.
    Packets {
        count: u32,
        every: Duration,
    },
    /// Everything for a while, once every `every`.
    Blackout {
        lasting: Duration,
        every: Duration,
    },
    /// Each packet alone, this many in 100,000.
    Random(u32),
}

#[derive(Debug, Clone, Copy)]
pub struct Phase {
    pub method: Method,
    pub loss: Loss,
    pub lasting: Duration,
}

/// Runs the phases one after another, from the first picture on.
pub struct Drill {
    phases: &'static [Phase],
    began: Option<Instant>,
    /// The phase and the number of its last deliberate loss.
    hit: (usize, u32),
    left: u32,
    until: Option<Instant>,
    random: u32,
}

impl Drill {
    pub fn new(phases: &'static [Phase]) -> Self {
        Self {
            phases,
            began: None,
            hit: (0, 0),
            left: 0,
            until: None,
            // Any number but zero. Always the same, so that runs compare.
            random: 0x9e37_79b9,
        }
    }

    pub fn begin(&mut self, now: Instant) {
        self.began.get_or_insert(now);
    }

    /// The current phase and the time spent in it.
    fn phase(&self, now: Instant) -> Option<(usize, Phase, Duration)> {
        let into = now.checked_duration_since(self.began?)?;
        let (number, into) = phase_at(self.phases, into)?;
        Some((number, self.phases[number], into))
    }

    pub fn method(&self, now: Instant) -> Method {
        self.phase(now)
            .map_or(Method::Keyframe, |(_, phase, _)| phase.method)
    }

    /// Whether to throw away a packet that arrives now.
    pub fn loses(&mut self, now: Instant) -> bool {
        let Some((number, phase, into)) = self.phase(now) else {
            return false;
        };
        let every = match phase.loss {
            Loss::None => return false,
            Loss::Random(rate) => {
                // Xorshift.
                self.random ^= self.random << 13;
                self.random ^= self.random >> 17;
                self.random ^= self.random << 5;
                return self.random % 100_000 < rate;
            }
            Loss::Packets { every, .. } | Loss::Blackout { every, .. } => every,
        };
        // Early in each interval, which leaves the rest of it to recover in.
        let turn = (into + every * 7 / 8).as_nanos() / every.as_nanos();
        if turn > 0 && self.hit != (number, turn as u32) {
            self.hit = (number, turn as u32);
            match phase.loss {
                Loss::Packets { count, .. } => self.left = count,
                Loss::Blackout { lasting, .. } => self.until = Some(now + lasting),
                Loss::None | Loss::Random(_) => {}
            }
        }
        if self.until.is_some_and(|until| now < until) {
            return true;
        }
        let lose = self.left > 0;
        self.left -= u32::from(lose);
        lose
    }
}

/// Which phase a time from the start falls in, and how far into it.
pub fn phase_at(phases: &[Phase], mut into: Duration) -> Option<(usize, Duration)> {
    for (number, phase) in phases.iter().enumerate() {
        if into < phase.lasting {
            return Some((number, into));
        }
        into -= phase.lasting;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const PHASES: [Phase; 4] = [
        Phase {
            method: Method::Keyframe,
            loss: Loss::Packets {
                count: 2,
                every: Duration::from_millis(400),
            },
            lasting: Duration::from_millis(800),
        },
        Phase {
            method: Method::Refresh,
            loss: Loss::Blackout {
                lasting: Duration::from_millis(30),
                every: Duration::from_millis(400),
            },
            lasting: Duration::from_millis(400),
        },
        Phase {
            method: Method::Refresh,
            loss: Loss::Random(10_000),
            lasting: Duration::from_millis(10_000),
        },
        Phase {
            method: Method::Refresh,
            loss: Loss::None,
            lasting: Duration::from_millis(100),
        },
    ];

    #[test]
    fn each_phase_loses_what_it_says() {
        let mut drill = Drill::new(&PHASES);
        let start = Instant::now();
        assert!(!drill.loses(start), "nothing before the first picture");
        drill.begin(start);
        // A packet every millisecond.
        let lost: Vec<u32> = (0..11_400)
            .filter(|&ms| drill.loses(start + MS * ms))
            .collect();
        let (planned, random) = lost.split_at(lost.partition_point(|&ms| ms < 1200));
        let blackout = 850..880;
        let expected: Vec<u32> = [50, 51, 450, 451].into_iter().chain(blackout).collect();
        assert_eq!(planned, expected);
        assert!((800..1200).contains(&random.len()), "{}", random.len());
        assert!(random.iter().all(|&ms| ms < 11_200), "none in the last");
        assert_eq!(drill.method(start), Method::Keyframe);
        assert_eq!(drill.method(start + MS * 900), Method::Refresh);
    }
}
