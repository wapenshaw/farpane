//! Chooses how much data High Performance's video may take on a slow network.
//!
//! The Mac slows down by itself, but never below about 20 Mbit/s. On a network
//! that carries less, its packets queue or get lost. A lower limit in a new offer
//! helps, at the price of a short pause.

use std::time::{Duration, Instant};

/// The Mac adapts by itself from here up.
const MAC_ADAPTS: u32 = 20_000_000;
/// Below this, not even text gets sharp in a reasonable time.
const LEAST: u32 = 3_000_000;
/// A queue this long, or this share of packets lost, means that the network does
/// not carry what the Mac sends. Fewer losses have other reasons.
const QUEUED: Duration = Duration::from_millis(200);
const LOST: f64 = 0.05;
/// How many such seconds in a row it takes.
const BAD: u32 = 2;
/// What a network is still good for if a second looked like this.
const CALM_QUEUE: Duration = Duration::from_millis(50);
const CALM_LOST: f64 = 0.005;
/// Seconds after an offer in which its first large picture spoils the numbers.
const SETTLES: u32 = 3;
/// Calm seconds before more is tried. Doubled each time that was too much.
const PATIENCE: u32 = 15;
const MOST_PATIENCE: u32 = 240;
/// A higher limit that lasts this many seconds was right.
const PROVEN: u32 = 20;

/// How the video arrived for about a second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Heard {
    pub over: Duration,
    pub bytes: u64,
    pub packets: u64,
    pub lost: u64,
    /// How much later than at best the last picture came.
    pub queued: Duration,
    /// Nothing could be shown for this long, because of losses. See [`Freezes`].
    pub frozen: Duration,
}

impl Heard {
    pub fn lost_share(&self) -> f64 {
        self.lost as f64 / (self.packets + self.lost).max(1) as f64
    }

    fn bits(&self) -> f64 {
        self.bytes as f64 * 8.0 / self.over.as_secs_f64().max(0.001)
    }
}

/// Adds up how long nothing could be shown.
#[derive(Default)]
pub struct Freezes {
    since: Option<Instant>,
    /// Up to when the one going on has been added up.
    counted: Option<Instant>,
    total: Duration,
}

impl Freezes {
    /// Shorter ones hardly show. Mending a lost strip takes about 25 ms.
    const SHORT: Duration = Duration::from_millis(100);

    /// Since when nothing can be shown, if so.
    pub fn since(&self) -> Option<Instant> {
        self.since
    }

    pub fn begin(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    pub fn end(&mut self, now: Instant) {
        self.count(now);
        (self.since, self.counted) = (None, None);
    }

    fn count(&mut self, now: Instant) {
        if let Some(since) = self.since
            && now - since >= Self::SHORT
        {
            self.total += now - self.counted.replace(now).unwrap_or(since);
        }
    }

    /// The time since this was last asked, with one that still goes on.
    pub fn take(&mut self, now: Instant) -> Duration {
        self.count(now);
        std::mem::take(&mut self.total)
    }
}

pub struct Limit {
    /// What the user allows, and what is asked for now. Bits a second.
    most: u32,
    now: u32,
    /// Seconds since the last change, bad ones in a row, and calm ones in which
    /// the video wanted about all it may have.
    since: u32,
    bad: u32,
    calm: u32,
    patience: u32,
    /// The limit before it was raised, until the new one is proven.
    before: Option<u32>,
}

impl Limit {
    pub fn new(most: u32) -> Self {
        Self {
            most,
            now: most,
            since: 0,
            bad: 0,
            calm: 0,
            patience: PATIENCE,
            before: None,
        }
    }

    pub fn now(&self) -> u32 {
        self.now
    }

    /// The user chose another limit, which is tried first.
    pub fn choose(&mut self, most: u32) {
        *self = Self::new(most);
    }

    /// Take in another second. True if there is a new limit to offer.
    pub fn hear(&mut self, heard: &Heard) -> bool {
        self.since += 1;
        if self.since <= SETTLES || heard.packets + heard.lost == 0 {
            return false;
        }
        if self.since > PROVEN && self.before.take().is_some() {
            self.patience = PATIENCE;
        }
        let bits = heard.bits();
        let (lost, queued) = (heard.lost_share(), heard.queued);
        // Above that the Mac is still slowing down by itself.
        if (queued > QUEUED || lost > LOST) && bits < f64::from(MAC_ADAPTS) * 1.1 {
            self.calm = 0;
            self.bad += 1;
            if self.bad < BAD || self.now <= LEAST {
                return false;
            }
            let carried = match self.before {
                Some(before) => {
                    self.patience = (self.patience * 2).min(MOST_PATIENCE);
                    before
                }
                None => (bits * 0.8) as u32,
            };
            let below = (f64::from(self.now.min(MAC_ADAPTS)) * 0.8) as u32;
            return self.change(carried.min(below), None);
        }
        self.bad = 0;
        if queued > CALM_QUEUE || lost > CALM_LOST {
            self.calm = 0;
            return false;
        }
        // A still screen says nothing about the network, and needs no more.
        self.calm += u32::from(bits > f64::from(self.now) * 0.6);
        if self.now == self.most || self.calm < self.patience {
            return false;
        }
        let more = self.now.saturating_mul(3) / 2;
        let more = if more < MAC_ADAPTS { more } else { u32::MAX };
        self.change(more, Some(self.now))
    }

    fn change(&mut self, to: u32, before: Option<u32>) -> bool {
        let to = to.max(LEAST).min(self.most);
        (self.since, self.bad, self.calm) = (0, 0, 0);
        self.before = before;
        std::mem::replace(&mut self.now, to) != to
    }
}

/// Notices when a lower limit does not help either.
#[derive(Default)]
pub struct Trouble {
    window: Heard,
    lossy: u32,
}

impl Trouble {
    const WINDOW: Duration = Duration::from_secs(5);

    /// True when 1% or more got lost in two windows of 5 s in a row, or when the
    /// picture stood still for most of that time.
    pub fn hear(&mut self, heard: &Heard) -> bool {
        let window = &mut self.window;
        window.over += heard.over;
        window.packets += heard.packets;
        window.lost += heard.lost;
        window.frozen += heard.frozen;
        if window.over < Self::WINDOW {
            return false;
        }
        let window = std::mem::take(window);
        // A handful of packets makes no rate.
        let lossy = window.packets + window.lost >= 200 && window.lost_share() >= 0.01;
        if lossy || window.frozen > window.over / 2 {
            self.lossy += 1;
        } else {
            self.lossy = 0;
        }
        self.lossy == 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MBIT: u32 = 1_000_000;

    /// A network that carries `carries` bits a second and can queue `depth`
    /// seconds of that, behind a Mac whose screen `wants` so much.
    struct Network {
        carries: f64,
        depth: f64,
        queue: f64,
    }

    impl Network {
        fn new(carries: u32, depth: f64) -> Self {
            Self {
                carries: carries.into(),
                depth,
                queue: 0.0,
            }
        }

        fn second(&mut self, wants: u32, limit: u32) -> Heard {
            // The Mac goes down to its floor, or below that to the limit.
            let floor = f64::from(MAC_ADAPTS).max(self.carries);
            let sent = f64::from(wants.min(limit)).min(floor);
            let queue = self.queue + sent - self.carries;
            self.queue = queue.clamp(0.0, self.carries * self.depth);
            let lost = (queue - self.queue).max(0.0);
            let packet = 8.0 * 1200.0;
            Heard {
                over: Duration::from_secs(1),
                bytes: ((sent - lost).min(self.carries) / 8.0) as u64,
                packets: ((sent - lost) / packet) as u64,
                lost: (lost / packet) as u64,
                queued: Duration::from_secs_f64(self.queue / self.carries),
                frozen: Duration::ZERO,
            }
        }
    }

    /// The limits asked for in this many seconds of movement.
    fn run(limit: &mut Limit, network: &mut Network, wants: u32, seconds: u32) -> Vec<u32> {
        let mut asked = Vec::new();
        for _ in 0..seconds {
            if limit.hear(&network.second(wants, limit.now())) {
                asked.push(limit.now());
                // The old streams and what they had queued are gone.
                network.queue = 0.0;
            }
        }
        asked
    }

    #[test]
    fn a_good_network_is_left_to_the_mac() {
        for carries in [25, 40, 1000] {
            let mut network = Network::new(carries * MBIT, 0.5);
            let mut limit = Limit::new(60 * MBIT);
            assert!(run(&mut limit, &mut network, 60 * MBIT, 600).is_empty());
        }
    }

    #[test]
    fn a_slow_network_gets_a_limit_it_carries_within_seconds() {
        // One that queues for long, and one that drops packets at once.
        for depth in [2.0, 0.05] {
            for carries in [5, 10, 15] {
                let mut network = Network::new(carries * MBIT, depth);
                let mut limit = Limit::new(60 * MBIT);
                run(&mut limit, &mut network, 60 * MBIT, 12);
                let now = limit.now();
                assert!(now <= carries * MBIT, "{now} of {carries}, {depth}");
                assert!(now >= carries * MBIT / 2, "{now} of {carries}, {depth}");
                // It does not swing: it tries more ever less often.
                let asked = run(&mut limit, &mut network, 60 * MBIT, 1200);
                assert!(
                    asked.len() <= 24,
                    "{} for {carries}: {asked:?}",
                    asked.len()
                );
            }
        }
    }

    #[test]
    fn a_network_that_recovers_gets_everything_back() {
        let mut limit = Limit::new(60 * MBIT);
        let mut network = Network::new(6 * MBIT, 1.0);
        run(&mut limit, &mut network, 60 * MBIT, 15);
        assert!(limit.now() < 6 * MBIT);
        network = Network::new(100 * MBIT, 1.0);
        run(&mut limit, &mut network, 60 * MBIT, 150);
        assert_eq!(limit.now(), 60 * MBIT);
    }

    #[test]
    fn a_still_screen_and_single_losses_change_nothing() {
        let mut limit = Limit::new(60 * MBIT);
        let heard = Heard {
            over: Duration::from_secs(1),
            bytes: 100_000,
            packets: 97,
            lost: 3,
            ..Heard::default()
        };
        assert!((0..100).all(|_| !limit.hear(&heard)));
        assert!((0..100).all(|_| !limit.hear(&Heard::default())));
        // A lower limit stays while nothing needs more.
        let mut network = Network::new(8 * MBIT, 1.0);
        run(&mut limit, &mut network, 60 * MBIT, 12);
        assert!(limit.now() < 10 * MBIT);
        assert!(run(&mut limit, &mut network, MBIT, 600).is_empty());
    }

    #[test]
    fn the_users_limit_is_never_exceeded() {
        let mut limit = Limit::new(10 * MBIT);
        let mut network = Network::new(5 * MBIT, 1.0);
        run(&mut limit, &mut network, 60 * MBIT, 12);
        network = Network::new(100 * MBIT, 1.0);
        let asked = run(&mut limit, &mut network, 60 * MBIT, 600);
        assert!(asked.iter().all(|&limit| limit <= 10 * MBIT));
        assert_eq!(limit.now(), 10 * MBIT);
        limit.choose(30 * MBIT);
        assert_eq!(limit.now(), 30 * MBIT);
    }

    #[test]
    fn freezes_count_also_once_they_are_over() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let ms = |ms| Duration::from_millis(ms);
        let mut freezes = Freezes::default();
        // 800 ms of every second, over just before anyone asks.
        for second in 0..3 {
            freezes.begin(at(second * 1000 + 100));
            freezes.begin(at(second * 1000 + 500));
            freezes.end(at(second * 1000 + 900));
            assert_eq!(freezes.take(at(second * 1000 + 1000)), ms(800));
        }
        // One across two questions counts in both, and never twice.
        freezes.begin(at(3700));
        assert_eq!(freezes.take(at(4000)), ms(300));
        assert_eq!(freezes.take(at(5000)), ms(1000));
        freezes.end(at(5200));
        assert_eq!(freezes.take(at(6000)), ms(200));
        // 20 lost strips, each mended soon.
        for strip in 0..20 {
            freezes.begin(at(6000 + strip * 50));
            freezes.end(at(6030 + strip * 50));
        }
        assert_eq!(freezes.take(at(7000)), Duration::ZERO);
    }

    #[test]
    fn trouble_is_reported_once_and_only_if_it_lasts() {
        let second = |lost, frozen| Heard {
            over: Duration::from_secs(1),
            packets: 1000 - lost,
            lost,
            frozen: Duration::from_millis(frozen),
            ..Heard::default()
        };
        let count = |heard: Heard, seconds| {
            let mut trouble = Trouble::default();
            (0..seconds).filter(|_| trouble.hear(&heard)).count()
        };
        assert_eq!(count(second(9, 100), 60), 0);
        assert_eq!(count(second(10, 0), 9), 0, "not yet");
        assert_eq!(count(second(10, 0), 60), 1);
        assert_eq!(count(second(0, 600), 60), 1);
        assert_eq!(
            count(
                Heard {
                    over: Duration::from_secs(1),
                    ..Heard::default()
                },
                60
            ),
            0
        );
    }
}
