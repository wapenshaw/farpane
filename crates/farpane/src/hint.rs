//! What a button knows of the pointer, and the words that show when it rests there.
//! There is one pointer, so there is one hint. It glides from button to button.

use std::time::{Duration, Instant};

use gpui::{
    Anchor, App, Bounds, Context, Entity, EntityId, Global, IntoElement, Pixels, Point, RenderOnce,
    SharedString, Size, WeakEntity, Window, WindowId, anchored, deferred, div, point, prelude::*,
    px,
};

use crate::drop_down::EDGE;
use crate::motion::{self, Play, Pose, spring, stay};
use crate::parts::shadow;
use crate::theme::{self, Palette};

/// How long the pointer rests before the first hint, and before the next one.
const FIRST: Duration = Duration::from_millis(420);
const NEXT: Duration = Duration::from_millis(40);
/// How long it stays after that, so that it can go on to the next button.
const STAYS: Duration = Duration::from_millis(90);
/// Longer ones have more lines.
const WIDEST: f32 = 300.0;
/// How far it is from its button.
const AWAY: f32 = 10.0;
/// The same beside a line of a menu, whose edge is in between.
const BESIDE: f32 = AWAY + EDGE;
/// With less room than this beside a menu, it goes below the line after all.
const NARROWEST: f32 = 120.0;
/// How far it stays from the edges of the window.
const APART: f32 = 8.0;

/// What a button knows of the pointer.
#[derive(Default)]
pub struct Touch {
    pub over: bool,
    pub down: bool,
    /// Where it was drawn last.
    pub place: Bounds<Pixels>,
    icon: Option<&'static str>,
    plays: Option<(Play, Instant)>,
}

impl Touch {
    /// How to draw its icon now. Another icon than before comes in larger and larger.
    pub fn pose(
        &mut self,
        icon: Option<&'static str>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Pose {
        let now = cx.background_executor().now();
        let last = std::mem::replace(&mut self.icon, icon);
        if last.is_some() && last != icon {
            self.plays = Some((Play::Come, now));
        }
        let pose = self.plays.and_then(|(play, since)| play.at(since, now));
        match pose.filter(|_| !cx.reduce_motion()) {
            Some(pose) => {
                window.request_animation_frame();
                pose
            }
            None => {
                self.plays = None;
                Pose::REST
            }
        }
    }
}

#[derive(Default)]
struct Hints {
    /// The button whose hint shows.
    now: Option<Now>,
    /// The button that the pointer came to last.
    last: Option<WeakEntity<Touch>>,
    /// Counts what the pointer did, so that an old wait does nothing.
    count: u64,
}

impl Global for Hints {}

struct Now {
    of: WeakEntity<Touch>,
    window: WindowId,
    says: Option<Says>,
}

#[derive(Clone)]
pub struct Says {
    pub text: SharedString,
    /// The keys that do the same.
    pub keys: SharedString,
    /// It goes beside the button, as beneath that is the next one to choose.
    pub beside: bool,
}

/// On which side of its button a hint is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Above,
    Below,
    Left,
    Right,
}

/// Where a hint goes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    side: Side,
    /// The middle of its edge that is next to the button.
    at: Point<Pixels>,
    widest: f32,
}

impl Spot {
    fn of(button: Bounds<Pixels>, beside: bool, view: Size<Pixels>) -> Self {
        let middle = button.center();
        let left = f32::from(button.left()) - BESIDE - APART;
        let right = f32::from(view.width - button.right()) - BESIDE - APART;
        let widest = left.max(right).min(WIDEST);
        if beside && widest >= NARROWEST {
            let (side, x) = match right >= left {
                true => (Side::Right, button.right() + px(BESIDE)),
                false => (Side::Left, button.left() - px(BESIDE)),
            };
            let at = point(x, middle.y);
            return Self { side, at, widest };
        }
        let (side, y) = match button.bottom() + px(AWAY + 60.0) < view.height {
            true => (Side::Below, button.bottom() + px(AWAY)),
            false => (Side::Above, button.top() - px(AWAY)),
        };
        Self {
            side,
            at: point(middle.x, y),
            widest: WIDEST,
        }
    }
}

impl Side {
    fn anchor(self) -> Anchor {
        match self {
            Self::Above => Anchor::BottomCenter,
            Self::Below => Anchor::TopCenter,
            Self::Left => Anchor::RightCenter,
            Self::Right => Anchor::LeftCenter,
        }
    }

    /// So much further away from the button.
    fn away(self, by: f32) -> Point<Pixels> {
        match self {
            Self::Above => point(px(0.0), px(-by)),
            Self::Below => point(px(0.0), px(by)),
            Self::Left => point(px(-by), px(0.0)),
            Self::Right => point(px(by), px(0.0)),
        }
    }
}

/// The pointer came to a button, or left it.
pub fn entered(touch: &Entity<Touch>, over: bool, view: EntityId, window: &Window, cx: &mut App) {
    touch.update(cx, |touch, cx| {
        touch.over = over;
        touch.down &= over;
        if let Some(icon) = touch.icon.filter(|_| over && touch.plays.is_none()) {
            touch.plays = Some((Play::of(icon), cx.background_executor().now()));
        }
        cx.notify();
    });
    let hints = cx.default_global::<Hints>();
    // GPUI tells the button that was drawn last first. So on the way down a menu, the
    // next line hears that the pointer came before the last one hears that it left.
    if over {
        hints.last = Some(touch.downgrade());
    } else if hints.last.as_ref().is_some_and(|last| *last != *touch) {
        return;
    }
    hints.count += 1;
    let count = hints.count;
    let wait = match (over, &hints.now) {
        (true, Some(_)) => NEXT,
        (true, None) => FIRST,
        (false, Some(_)) => STAYS,
        (false, None) => return,
    };
    let now = over.then(|| Now {
        of: touch.downgrade(),
        window: window.window_handle().window_id(),
        says: None,
    });
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            let hints = cx.default_global::<Hints>();
            if hints.count == count {
                hints.now = now;
                cx.notify(view);
            }
        });
    })
    .detach();
}

/// The button of the mouse went down on it, or up again. The hint has no more to say.
pub fn pressed(touch: &Entity<Touch>, down: bool, cx: &mut App) {
    touch.update(cx, |touch, cx| {
        touch.down = down;
        cx.notify();
    });
    if down {
        let hints = cx.default_global::<Hints>();
        hints.count += 1;
        hints.now = None;
    }
}

/// A button is drawn, and says what its hint would be now.
pub fn offer(touch: &Entity<Touch>, says: Says, window: &Window, cx: &mut App) {
    let this = touch.downgrade();
    let window = window.window_handle().window_id();
    if let Some(now) = &mut cx.default_global::<Hints>().now
        && now.of == this
        && now.window == window
    {
        now.says = Some(says);
    }
}

/// Where hints show. It has to be the last thing in a window, as only then it is known
/// whether the button is still there.
#[derive(IntoElement)]
pub struct Layer;

impl RenderOnce for Layer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let this = window.window_handle().window_id();
        let now = cx.default_global::<Hints>().now.as_mut();
        let now = now.filter(|now| now.window == this);
        let says = now.and_then(|now| Some((now.of.upgrade()?, now.says.take()?)));
        let says = says.map(|(touch, says)| (touch.read(cx).place, says));
        // It glides only while it shows on the same side, and otherwise starts where it
        // is needed.
        let shows = window.use_keyed_state("shows", cx, |_, _| None::<Side>);
        let hint = stay("hint", says, window, cx);
        if hint.is_none() {
            shows.update(cx, |shows, _| *shows = None);
        }
        let hint = hint.map(|hint| {
            let palette = Palette::of(cx);
            let (button, Says { text, keys, beside }) = hint.what;
            let Spot { side, at, widest } = Spot::of(button, beside, window.viewport_size());
            let last = shows.update(cx, |shows, _| shows.replace(side));
            let pace = motion::SLIDE.in_pixels().travels(last == Some(side));
            let x = spring("x".into(), at.x.into(), pace, window, cx);
            let y = spring("y".into(), at.y.into(), pace, window, cx);
            anchored()
                .anchor(side.anchor())
                .position(point(px(x), px(y)) + side.away(6.0 * (1.0 - hint.part)))
                .snap_to_window_with_margin(px(APART))
                .child(
                    div()
                        .flex()
                        .gap(px(10.0))
                        .max_w(px(widest))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(theme::BUTTON_RADIUS)
                        .border_1()
                        .border_color(palette.line)
                        .bg(palette.bg)
                        .shadow(shadow(gpui::rgba(0x0a122066).into(), 8.0, 20.0))
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .text_color(palette.ink)
                        .opacity(hint.part)
                        .child(div().min_w_0().child(text))
                        .when(!keys.is_empty(), |hint| {
                            hint.child(
                                div()
                                    .flex_none()
                                    .text_color(palette.dim)
                                    .whitespace_nowrap()
                                    .child(keys),
                            )
                        }),
                )
        });
        div().children(hint.map(|hint| deferred(hint).with_priority(9)))
    }
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    /// A line of a menu that is 200 wide, with this much window on both sides.
    fn beside(left: f32, right: f32) -> (Bounds<Pixels>, Spot) {
        let line = Bounds::new(
            point(px(left + EDGE), px(300.0)),
            size(px(200.0 - 2.0 * EDGE), px(44.0)),
        );
        let view = size(px(left + 200.0 + right), px(800.0));
        (line, Spot::of(line, true, view))
    }

    #[test]
    fn the_hint_of_a_menu_is_beside_it_where_there_is_more_room() {
        for (left, right, side) in [
            (600.0, 200.0, Side::Left),
            (200.0, 600.0, Side::Right),
            (150.0, 20.0, Side::Left),
            (20.0, 150.0, Side::Right),
        ] {
            let (line, spot) = beside(left, right);
            assert_eq!((spot.side, spot.at.y), (side, line.center().y));
            // Between the edge of the menu and that of the window.
            let x = f32::from(spot.at.x);
            let (from, to) = match side {
                Side::Left => (x - spot.widest, x),
                _ => (x, x + spot.widest),
            };
            assert!(from >= APART && to <= left + 200.0 + right - APART);
            assert!(to <= left - AWAY || from >= left + 200.0 + AWAY);
        }
    }

    #[test]
    fn a_hint_without_room_beside_the_menu_is_below_or_above() {
        let (line, spot) = beside(60.0, 60.0);
        assert_eq!((spot.side, spot.at.x), (Side::Below, line.center().x));
        let low = Spot::of(line, false, size(px(320.0), px(360.0)));
        assert_eq!((low.side, low.widest), (Side::Above, WIDEST));
    }
}
