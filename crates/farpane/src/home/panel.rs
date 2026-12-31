//! What opens over the window about a Mac's address, such as a check or a link.

use gpui::{Context, Div, FontWeight, Stateful, div, prelude::*, px};

use super::Home;
use crate::parts::{Press, button, surface};
use crate::theme::{self, Palette};

/// How wide it is.
pub(super) const WIDE: f32 = 480.0;

impl Home {
    pub(super) fn close_button(
        &self,
        id: &'static str,
        text: &'static str,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Press {
        button(id, text, palette)
            .strong(palette)
            .px(px(22.0))
            .on_click(cx.listener(|this, _, window, cx| this.close_popover(window, cx)))
    }
}

/// What opens over the window, with one thing under the other. Where it is has to be
/// added.
pub(super) fn dialog(id: &'static str, title: &'static str, palette: &Palette) -> Stateful<Div> {
    surface(theme::PANEL_RADIUS, palette)
        .id(id)
        .role(gpui::Role::Dialog)
        .aria_label(title)
        .absolute()
        .flex()
        .flex_col()
}

/// One that says what it is about. Where it is has to be added.
pub(super) fn panel(id: &'static str, title: &'static str, palette: &Palette) -> Stateful<Div> {
    titled(id, title, title, palette)
}

/// The same with a title that is made as it runs. A screen reader calls it by its `name`.
pub(super) fn titled(
    id: &'static str,
    name: &'static str,
    title: impl IntoElement,
    palette: &Palette,
) -> Stateful<Div> {
    dialog(id, name, palette)
        .w(px(WIDE))
        .p(px(20.0))
        .gap(px(16.0))
        .child(
            div()
                .text_size(px(18.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}
