//! What every drop-down shares: the line that shows the chosen one, the menu that it
//! opens, and where that goes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, Bounds, Div, ElementId, FontWeight, Pixels, SharedString, Stateful, Window, div,
    prelude::*, px,
};
use gpui_base::ElementExt as _;

use crate::parts::{Choice, From, OUT, Press, RING, TALL, menu_item, press, row, surface};
use crate::theme::{self, Palette};

/// How far a menu is from its button.
pub const AWAY: f32 = 8.0;
/// How wide a menu is.
const WIDE: f32 = 200.0;
/// Between its lines and its edge, and with that.
const INSIDE: f32 = 6.0;
pub const EDGE: f32 = INSIDE + 1.0;
/// How far it stays from the top and the bottom of the window.
const APART: f32 = 12.0;

/// Where each button is that opens a menu, by its ID.
#[derive(Clone, Default)]
pub struct Openers(Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>);

impl Openers {
    pub fn place(&self, id: &'static str) -> Bounds<Pixels> {
        self.0.borrow().get(id).copied().unwrap_or_default()
    }

    /// Notes where the button is. A menu that is open goes along.
    pub fn note(&self, id: &'static str, is_open: bool, button: impl IntoElement) -> Div {
        let places = Rc::clone(&self.0);
        div()
            .on_prepaint(move |bounds, window: &mut Window, _: &mut App| {
                let was = places.borrow_mut().insert(id, bounds);
                if is_open && was != Some(bounds) {
                    window.request_animation_frame();
                }
            })
            .child(button)
    }
}

/// The look of a line that opens a menu: its name, and the chosen one.
pub fn pick_row(button: Press, name: Div, value: Div, is_open: bool, palette: &Palette) -> Press {
    row(button)
        // Its arrow is less than its words.
        .ink(palette.dim)
        .gap(px(6.0))
        .child(name.flex_1().text_color(palette.ink))
        .child(
            value
                .text_color(palette.ink)
                .font_weight(FontWeight::MEDIUM),
        )
        .arrow(14.0, is_open)
}

/// What a menu looks like. Where it is has to be added.
pub fn menu(label: &'static str, items: Vec<Press>, palette: &Palette) -> Stateful<Div> {
    surface(theme::MAIN_RADIUS, palette)
        .id(ElementId::from(label))
        .absolute()
        .w(px(WIDE))
        .p(px(INSIDE))
        .role(gpui::Role::Menu)
        .aria_label(label)
        .children(items.into_iter().map(Press::beside))
}

/// How far a menu is from the right side of the window, if it ends where its line does.
/// The line's fill is wider than its words, whose place this is.
pub fn from_right(line: Bounds<Pixels>, window: f32) -> Pixels {
    px(window) - line.right() - px(OUT)
}

/// A line of a menu. It has a tick if it is the `chosen` one, and no room for that if
/// there is none, as it does something then.
pub fn line(choice: Choice, chosen: Option<bool>, palette: &Palette) -> Press {
    let name = choice.label;
    let line = match chosen {
        Some(chosen) => menu_item(name.clone(), name, chosen, palette),
        None => action(name.clone(), palette).child(name),
    };
    line.possible(choice.possible).hint(choice.does, "")
}

/// A line of a menu that does something, and is not one of a few to choose.
pub fn action(name: impl Into<SharedString>, palette: &Palette) -> Press {
    let name = name.into();
    press(name.clone(), name, palette)
        .role(gpui::Role::MenuItem)
        .justify_start()
        .h(px(TALL))
        .px(px(12.0 - RING))
        .gap(px(11.0))
        .font_weight(FontWeight::MEDIUM)
}

/// Where a menu goes that has room below its button in some windows only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub top: f32,
    /// Less than its lines take where the window is too low for them. They scroll then.
    pub high: f32,
    pub from: From,
}

/// Below the button, or above it if there is no room. Without room for either it is over
/// the button, as no part of it may be outside the window.
pub fn place(button: Bounds<Pixels>, lines: usize, window: f32) -> Place {
    let all = lines as f32 * TALL + 2.0 * EDGE;
    let high = all.min(window - 2.0 * APART).max(TALL);
    let lowest = window - APART - high;
    let below = f32::from(button.bottom()) + AWAY;
    if below <= lowest {
        return Place {
            top: below,
            high,
            from: From::Above,
        };
    }
    let above = f32::from(button.top()) - AWAY - high;
    Place {
        top: above.min(lowest).max(APART),
        high,
        from: From::Below,
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, size};

    use super::*;

    /// The line of a panel whose top is here.
    fn line(top: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(500.0), px(top)), size(px(300.0), px(TALL)))
    }

    #[test]
    fn a_menu_opens_downwards_where_it_has_room_and_else_upwards() {
        let down = place(line(200.0), 7, 828.0);
        assert_eq!((down.top, down.from), (252.0, From::Above));
        let up = place(line(500.0), 7, 600.0);
        assert_eq!((up.top + up.high, up.from), (492.0, From::Below));
    }

    #[test]
    fn no_part_of_a_menu_is_outside_the_window() {
        for window in [200.0, 320.0, 400.0, 600.0, 828.0, 1400.0] {
            for top in 0..(window as u16) {
                for lines in [2, 3, 4, 5, 7] {
                    let Place { top, high, .. } = place(line(top.into()), lines, window);
                    assert!(top >= APART, "{window} {lines}: {top}");
                    assert!(top + high <= window - APART, "{window} {lines}: {top}");
                }
            }
        }
    }

    #[test]
    fn only_a_menu_that_is_higher_than_the_window_scrolls() {
        assert_eq!(place(line(200.0), 7, 360.0).high, 7.0 * TALL + 2.0 * EDGE);
        assert_eq!(place(line(100.0), 7, 200.0).high, 176.0);
    }
}
