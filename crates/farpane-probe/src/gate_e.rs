//! Gate E: lose video packets on purpose, and compare ways to get the picture
//! back without reconnecting.

use std::fmt;
use std::time::Duration;

use farpane_protocol::media::Codec;

use crate::gate_d::{Plan, Report};
use crate::loss::{Loss, Method, Phase, phase_at};
use crate::receive::{Mended, Outage};

/// Longer than the second for which the Mac ignores requests after a keyframe.
const EVERY: Duration = Duration::from_secs(3);

const fn phase(method: Method, loss: Loss, seconds: u64) -> Phase {
    Phase {
        method,
        loss,
        lasting: Duration::from_secs(seconds),
    }
}

const ONE: Loss = Loss::Packets {
    count: 1,
    every: EVERY,
};
const BLACKOUT: Loss = Loss::Blackout {
    lasting: Duration::from_millis(100),
    every: EVERY,
};
const RARE: Loss = Loss::Random(100);
const FREQUENT: Loss = Loss::Random(1000);

/// H.264 has no refreshes. A phase without loss follows, in which the picture
/// must come back.
const KEYFRAME: [Phase; 5] = [
    phase(Method::Keyframe, ONE, 12),
    phase(Method::Keyframe, BLACKOUT, 12),
    phase(Method::Keyframe, RARE, 8),
    phase(Method::Keyframe, FREQUENT, 8),
    phase(Method::Keyframe, Loss::None, 4),
];
const BOTH: [Phase; 10] = {
    let [a, b, c, d, e] = KEYFRAME;
    [
        a,
        b,
        c,
        d,
        e,
        phase(Method::Refresh, ONE, 12),
        phase(Method::Refresh, BLACKOUT, 12),
        phase(Method::Refresh, RARE, 8),
        phase(Method::Refresh, FREQUENT, 8),
        phase(Method::Refresh, Loss::None, 4),
    ]
};

pub fn plan(codec: Codec) -> Plan {
    let phases: &'static [Phase] = match codec {
        Codec::Hevc => &BOTH,
        Codec::H264 => &KEYFRAME,
    };
    Plan {
        record: phases.iter().map(|phase| phase.lasting).sum(),
        phases,
        ..Plan::default()
    }
}

/// What a session's losses did, phase by phase.
pub struct Judged<'a> {
    pub report: &'a Report,
    pub phases: &'static [Phase],
}

impl Judged<'_> {
    /// The phase in which each outage began.
    pub fn outages(&self) -> impl Iterator<Item = (usize, &Outage)> {
        let video = &self.report.video;
        let began = video.pictures.first().map(|first| first.arrived);
        video.outages.iter().filter_map(move |outage| {
            let into = outage.since.checked_duration_since(began?)?;
            Some((phase_at(self.phases, into)?.0, outage))
        })
    }

    /// Every planned loss happened, and the picture always came back. Random
    /// loss may miss, or stay in one outage from the phase before.
    pub fn passed(&self) -> bool {
        let lost_in = |number| self.outages().any(|(phase, _)| phase == number);
        let mended = |outage: &Outage| outage.mended.is_some();
        self.report.recorded()
            && self.report.video.outages.iter().all(mended)
            && self
                .phases
                .iter()
                .enumerate()
                .all(|(number, phase)| match phase.loss {
                    Loss::Packets { .. } | Loss::Blackout { .. } => lost_in(number),
                    Loss::None | Loss::Random(_) => true,
                })
    }

    fn shown_in(&self, number: usize) -> usize {
        let pictures = &self.report.video.pictures;
        let into = |at| phase_at(self.phases, at);
        pictures
            .iter()
            .filter(|picture| {
                into(picture.arrived - pictures[0].arrived).is_some_and(|(at, _)| at == number)
            })
            .count()
    }
}

impl fmt::Display for Judged<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.report)?;
        for (number, phase) in self.phases.iter().enumerate() {
            let method = match phase.method {
                Method::Keyframe => "keyframe",
                Method::Refresh => "refresh",
            };
            let loss = match phase.loss {
                Loss::None => "no loss".to_owned(),
                Loss::Packets { count, .. } => format!("{count} packet lost"),
                Loss::Blackout { lasting, .. } => format!("{} ms lost", lasting.as_millis()),
                Loss::Random(rate) => format!("{}% lost", f64::from(rate) / 1000.0),
            };
            let shown = self.shown_in(number) as f64 / phase.lasting.as_secs_f64();
            write!(f, "{method:<9} {loss:<14} {shown:>5.1} pictures a second")?;
            let mut frozen = Vec::new();
            let (mut keyframes, mut refreshes, mut never, mut largest) = (0, 0, 0, 0);
            for (_, outage) in self.outages().filter(|&(phase, _)| phase == number) {
                match &outage.mended {
                    None => never += 1,
                    Some(Mended {
                        at,
                        keyframe,
                        bytes,
                    }) => {
                        frozen.push((*at - outage.since).as_millis());
                        largest = largest.max(*bytes);
                        *(if *keyframe {
                            &mut keyframes
                        } else {
                            &mut refreshes
                        }) += 1;
                    }
                }
            }
            frozen.sort_unstable();
            if let Some(longest) = frozen.last() {
                write!(
                    f,
                    ", frozen {} times for {} ms (longest {longest}), mended by {keyframes} \
                     keyframes and {refreshes} refreshes up to {} KB",
                    frozen.len(),
                    frozen[frozen.len() / 2],
                    largest / 1000
                )?;
            }
            if never > 0 {
                write!(f, ", NEVER CAME BACK")?;
            }
            writeln!(f)?;
        }
        let verdict = if self.passed() {
            "PASSED  The picture came back after every loss without reconnecting"
        } else {
            "FAILED  A loss did not happen, or the picture did not come back"
        };
        writeln!(f, "{verdict}")
    }
}
