//! How things move. Both windows take their springs, and what their icons do, from
//! here. So the same kind of thing always moves the same way.

use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use gpui::{App, ElementId, SpringConfig, Transformation, Window, point, px, radians, size};
use gpui_base::motion::Spring;

use crate::icons;

/// How something gets where it goes: a spring that takes about `ms` milliseconds.
/// Below a `damping` of 1 it goes a little too far first. It is there once it is
/// `near` enough.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    ms: f32,
    damping: f32,
    near: f32,
    travels: bool,
}

impl Pace {
    const fn new(ms: f32, damping: f32, near: f32) -> Self {
        Self {
            ms,
            damping,
            near,
            travels: true,
        }
    }

    /// Whether it goes there at all, or is there at once.
    pub const fn travels(self, travels: bool) -> Self {
        Self { travels, ..self }
    }

    /// The same for a place that is counted in pixels.
    pub const fn in_pixels(self) -> Self {
        Self { near: 0.05, ..self }
    }

    const fn config(self) -> SpringConfig {
        let speed = 2.0 * PI * 1e3 / self.ms;
        SpringConfig::new(speed * speed, 2.0 * self.damping * speed, 1.0)
    }
}

/// The screens on the stage. Their places are parts of the stage's width.
pub const GLIDE: Pace = Pace::new(390.0, 0.744, 0.0002);
/// What lights up and fades.
pub const FADE: Pace = Pace::new(280.0, 1.0, 0.002);
/// What answers to the pointer: every fill, edge and pressed button.
pub const TOUCH: Pace = Pace::new(200.0, 1.0, 0.004);
/// Switches, ticks and arrows.
pub const FLIP: Pace = Pace::new(240.0, 0.8, 0.002);
/// What marks the chosen one of a few, as a part of their width.
pub const SLIDE: Pace = Pace::new(320.0, 0.86, 0.0005);
/// Everything that opens over the window and closes again: drop-downs, notices,
/// questions and the bar.
pub const OPEN: Pace = Pace::new(360.0, 1.0, 0.002);
/// All settings of a Mac, with the stage above them.
pub const SHEET: Pace = Pace::new(460.0, 1.0, 0.0005);
/// The Mac's picture, as it is zoomed and comes in from another screen. A thread of its
/// own draws it, so it asks how far it is instead of having a spring.
const PICTURE: Duration = Duration::from_millis(450);
/// From light to dark.
pub const LOOK: SpringConfig = Pace::new(500.0, 1.0, 0.002).config();

/// How much longer everything takes. Only a debug build can be slowed down, to see
/// what happens on the way. With 0 nothing moves, as [`start`] makes it.
pub fn slow() -> f32 {
    #[cfg(debug_assertions)]
    {
        static SLOW: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
        *SLOW.get_or_init(|| {
            let asked = std::env::var("FARPANE_SLOW").ok();
            asked.and_then(|slow| slow.parse().ok()).unwrap_or(1.0)
        })
    }
    #[cfg(not(debug_assertions))]
    1.0
}

/// Windows' own setting turns all motion off. This tries that without changing it.
pub fn start(cx: &mut App) {
    if slow() == 0.0 {
        gpui_base::set_reduce_motion_preference(gpui_base::ReduceMotionPreference::Reduce, cx);
    }
}

/// How far the Mac's picture is if it set off then, or `None` once it is there. It goes
/// as a spring does.
pub fn picture(passed: Duration) -> Option<f32> {
    let part = passed.as_secs_f32() / (PICTURE.as_secs_f32() * slow());
    let spring = |part: f32| 1.0 - (1.0 + 8.0 * part) * (-8.0 * part).exp();
    (part < 1.0).then(|| spring(part) / spring(1.0))
}

pub fn on(yes: bool) -> f32 {
    f32::from(u8::from(yes))
}

pub fn lerp(from: f32, to: f32, part: f32) -> f32 {
    from + (to - from) * part
}

/// How far something is that only begins and ends within a longer way.
pub fn ramp(part: f32, from: f32, to: f32) -> f32 {
    ((part - from) / (to - from)).clamp(0.0, 1.0)
}

/// Fast at first, and slower towards the end.
fn out(part: f32) -> f32 {
    1.0 - (1.0 - part).powi(3)
}

/// An ID for something that belongs to another element.
pub fn under(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(id.clone().into(), name.into())
}

/// Where this value is now on its way to `to`. The first time, it is there.
pub fn spring(id: ElementId, to: f32, pace: Pace, window: &mut Window, cx: &mut App) -> f32 {
    let response = Duration::from_secs_f32(pace.ms * slow() / 1e3);
    let policy = Spring::new(response)
        .with_damping(pace.damping)
        .with_epsilon(pace.near)
        .with_travel(pace.travels);
    gpui_base::motion::spring(id, to, policy, window, cx)
}

/// From 0 to 1 while something comes, also the first time it is there, and back
/// while it goes.
pub fn comes(id: &ElementId, is_there: bool, window: &mut Window, cx: &mut App) -> f32 {
    let seen = window.use_keyed_state(under(id, "seen"), cx, |_, _| false);
    let first = !seen.read(cx) && !cx.reduce_motion();
    if first {
        seen.update(cx, |seen, _| *seen = true);
        window.request_animation_frame();
    }
    let to = on(is_there && !first);
    spring(under(id, "comes"), to, OPEN, window, cx).clamp(0.0, 1.0)
}

/// Something that comes and goes, with what it last showed.
pub struct Stay<T> {
    pub what: T,
    /// How much of it is there.
    pub part: f32,
    /// It is on its way out, and no longer for pressing.
    pub leaves: bool,
}

/// Keeps what was there until it is gone.
pub fn stay<T: Clone + 'static>(
    id: impl Into<ElementId>,
    now: Option<T>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Stay<T>> {
    let id = id.into();
    let last = window.use_keyed_state(under(&id, "last"), cx, |_, _| None::<T>);
    let leaves = now.is_none();
    if now.is_some() {
        last.update(cx, |last, _| *last = now);
    }
    let part = comes(&id, !leaves, window, cx);
    if leaves && part == 0.0 {
        last.update(cx, |last, _| *last = None);
    }
    let what = last.read(cx).clone()?;
    Some(Stay { what, part, leaves })
}

/// The same for several, which come and go one by one. Those that leave keep their
/// place among the others.
pub fn stay_all<T: Clone + 'static>(
    id: impl Into<ElementId>,
    now: Vec<(ElementId, T)>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<(ElementId, Stay<T>)> {
    let last = window.use_keyed_state(id, cx, |_, _| Vec::<(ElementId, T)>::new());
    let there: Vec<ElementId> = now.iter().map(|(id, _)| id.clone()).collect();
    let mut all = last.read(cx).clone();
    for (id, what) in now {
        match all.iter_mut().find(|(other, _)| *other == id) {
            Some((_, last)) => *last = what,
            None => all.push((id, what)),
        }
    }
    let mut stays = Vec::with_capacity(all.len());
    all.retain(|(id, what)| {
        let leaves = !there.contains(id);
        let part = comes(id, !leaves, window, cx);
        let gone = leaves && part == 0.0;
        if !gone {
            let what = what.clone();
            stays.push((id.clone(), Stay { what, part, leaves }));
        }
        !gone
    });
    last.update(cx, |last, _| *last = all);
    stays
}

/// From 0 to 1 each time that this is something else than before.
pub fn anew<T: PartialEq + 'static>(
    id: impl Into<ElementId>,
    what: T,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let id = id.into();
    let last = window.use_keyed_state(under(&id, "what"), cx, |_, _| (None::<T>, 0.0_f32));
    let count = last.update(cx, |(last, count), _| {
        if last.as_ref() != Some(&what) {
            *count += on(last.is_some());
            *last = Some(what);
        }
        *count
    });
    let part = spring(under(&id, "count"), count, FADE, window, cx);
    1.0 - (count - part).clamp(0.0, 1.0)
}

/// What an icon does once when the pointer comes to its button. It always ends as it
/// was.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Play {
    /// Turns by this many degrees, after which it looks the same.
    Turn(f32),
    /// Shakes by up to this many degrees.
    Shake(f32),
    /// Goes this far and comes back, in pixels.
    Nudge(f32, f32),
    /// Grows by this part and shrinks again.
    Swell(f32),
    /// Closes and opens, like an eye.
    Blink,
    /// Takes the place of another icon.
    Come,
}

/// How an icon is drawn at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub scale: (f32, f32),
    /// In radians.
    pub turn: f32,
    pub shift: (f32, f32),
}

impl Pose {
    pub const REST: Self = Self {
        scale: (1.0, 1.0),
        turn: 0.0,
        shift: (0.0, 0.0),
    };

    /// The same, but smaller or larger.
    pub fn scaled(self, by: f32) -> Self {
        Self {
            scale: (self.scale.0 * by, self.scale.1 * by),
            ..self
        }
    }

    pub fn turned(self, by: f32) -> Self {
        Self {
            turn: self.turn + by,
            ..self
        }
    }

    pub fn into_transformation(self) -> Transformation {
        Transformation::scale(size(self.scale.0, self.scale.1))
            .with_rotation(radians(self.turn))
            .with_translation(point(px(self.shift.0), px(self.shift.1)))
    }
}

impl Play {
    /// What suits this icon.
    pub fn of(icon: &str) -> Self {
        match icon {
            // It has six equal sides, and the others four.
            icons::SETTINGS => Self::Turn(60.0),
            icons::PLUS | icons::CLOSE => Self::Turn(90.0),
            icons::VIEW_ONLY => Self::Blink,
            icons::CHEVRON | icons::MINIMIZE => Self::Nudge(0.0, 1.5),
            icons::STATISTICS => Self::Nudge(0.0, -1.5),
            icons::FULL_SCREEN | icons::SCREENSHOT => Self::Swell(0.12),
            icons::LEAVE_FULL_SCREEN => Self::Swell(-0.12),
            _ => Self::Shake(9.0),
        }
    }

    fn lasts(self) -> f32 {
        match self {
            Self::Turn(_) => 0.42,
            Self::Shake(_) => 0.45,
            Self::Nudge(..) | Self::Swell(_) => 0.38,
            Self::Blink | Self::Come => 0.24,
        }
    }

    /// The icon this long after the pointer came, or `None` once it rests.
    pub fn at(self, since: Instant, now: Instant) -> Option<Pose> {
        let passed = now.saturating_duration_since(since).as_secs_f32();
        let part = passed / (self.lasts() * slow());
        (part < 1.0).then(|| self.pose(part))
    }

    fn pose(self, part: f32) -> Pose {
        let there_and_back = (PI * out(part)).sin();
        match self {
            Self::Turn(by) => Pose::REST.turned(by.to_radians() * out(part)),
            Self::Shake(by) => {
                let fades = (1.0 - part) * (1.0 - part);
                Pose::REST.turned(by.to_radians() * (part * 1.5 * TAU).sin() * fades)
            }
            Self::Nudge(x, y) => Pose {
                shift: (x * there_and_back, y * there_and_back),
                ..Pose::REST
            },
            Self::Swell(by) => Pose::REST.scaled(1.0 + by * there_and_back),
            Self::Blink => Pose {
                scale: (1.0, 1.0 - 0.85 * (PI * part).sin()),
                ..Pose::REST
            },
            Self::Come => Pose::REST.scaled(lerp(0.6, 1.0, out(part))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Play; 6] = [
        Play::Turn(60.0),
        Play::Shake(9.0),
        Play::Nudge(0.0, 1.5),
        Play::Swell(0.12),
        Play::Swell(-0.12),
        Play::Blink,
    ];

    #[test]
    fn an_icon_starts_and_ends_as_it_rests() {
        for play in ALL {
            for part in [0.0, 0.999] {
                let pose = play.pose(part);
                let turned = match play {
                    // It looks the same after that turn.
                    Play::Turn(by) if part > 0.5 => pose.turn - by.to_radians(),
                    _ => pose.turn,
                };
                let far = [
                    pose.scale.0 - 1.0,
                    pose.scale.1 - 1.0,
                    turned,
                    pose.shift.0,
                    pose.shift.1,
                ];
                let largest = far.iter().fold(0.0_f32, |most, one| most.max(one.abs()));
                assert!(largest < 0.02, "{play:?} at {part}: {pose:?}");
            }
        }
    }

    #[test]
    fn an_icon_moves_only_a_little_and_once() {
        let began = Instant::now();
        for play in ALL {
            assert!(play.at(began, began + Duration::from_millis(500)).is_none());
            for step in 0..100 {
                let pose = play.pose(step as f32 / 100.0);
                assert!((0.14..1.13).contains(&pose.scale.1), "{play:?}");
                assert!(pose.shift.0.abs() <= 2.0 && pose.shift.1.abs() <= 2.0);
                if let Play::Shake(by) = play {
                    assert!(pose.turn.abs() <= by.to_radians());
                }
            }
        }
    }

    #[test]
    fn the_picture_goes_all_the_way_without_a_jump() {
        let mut last = picture(Duration::ZERO).unwrap();
        assert_eq!(last, 0.0);
        for ms in 1..450 {
            let next = picture(Duration::from_millis(ms)).unwrap();
            assert!(next >= last && next - last < 0.01, "{ms}: {last} {next}");
            last = next;
        }
        assert!(last > 0.999);
        assert_eq!(picture(Duration::from_millis(450)), None);
    }

    #[test]
    fn a_ramp_is_only_on_its_way_between_its_ends() {
        assert_eq!(ramp(0.1, 0.2, 0.6), 0.0);
        assert!((ramp(0.4, 0.2, 0.6) - 0.5).abs() < 1e-6);
        assert_eq!(ramp(0.9, 0.2, 0.6), 1.0);
    }
}
