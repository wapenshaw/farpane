//! What the start window shows of Farpane's own updates: a line in the settings, a mark
//! in the title bar once a newer version is known, and the sheet that it opens.
//! `running/updates.rs` does what is asked there.

use gpui::{Context, Div, Stateful, Window, div, prelude::*, px};

use super::panel::{panel, titled};
use super::{Home, Popover};
use crate::parts::{Press, RING, button, label, meter, switch_row};
use crate::running::{Last, Newer, Running, Step, Updates};
use crate::theme::Palette;
use crate::update::Version;

/// The page with every version, which opens in the browser.
pub(super) const RELEASES: &str = "https://github.com/wapenshaw/farpane/releases";

/// What the settings say about the last check, if there is something to say.
pub(super) fn says(updates: &Updates) -> Option<String> {
    if updates.is_checking() {
        return Some("Checking…".into());
    }
    if let Some(newer) = updates.newer() {
        return Some(format!("Farpane {} is available", newer.offer.version));
    }
    match updates.last() {
        Last::NeverAsked => None,
        Last::UpToDate(at) => Some(format!("Up to date at {:02}:{:02}", at.hour, at.minute)),
        Last::Nothing => Some("The newest version has no file for this system".into()),
        Last::Failed(problem) => Some(problem.says().into()),
    }
}

fn size(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024))
}

impl Home {
    /// The rows of the settings about updates. `None` in a build that only opens the page.
    pub(super) fn update_settings(
        &self,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<(Press, Div)> {
        let running = self.running.read(cx);
        let updates = running.updates()?;
        let says = says(updates).unwrap_or_default();
        let is_newer = updates.newer().is_some();
        let automatic = running.store().checks_updates;
        let ask = button(
            "updates",
            if is_newer {
                "Show update"
            } else {
                "Check for updates"
            },
            palette,
        )
        .filled(palette.bg, palette.ink)
        .possible(!updates.is_checking())
        .on_click(cx.listener(move |this, _, window, cx| {
            if is_newer {
                this.open_update(window, cx);
            } else {
                this.running.update(cx, Running::check_for_updates);
            }
        }));
        let automatic = switch_row(
            "update-check",
            "Check automatically",
            "Once a day, and nothing about you or this PC is sent",
            automatic,
            palette,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.set(cx, |store| store.checks_updates = !store.checks_updates);
        }));
        // Its room is kept, so that nothing moves when it has something to say.
        let says = label(says, palette)
            .id("update-says")
            .role(gpui::Role::Status)
            .h(px(18.0));
        Some((ask, div().flex().flex_col().child(says).child(automatic)))
    }

    /// In the title bar, while there is a newer version.
    pub(super) fn update_mark(&self, palette: &Palette, cx: &mut Context<Self>) -> Option<Press> {
        let running = self.running.read(cx);
        running.updates()?.newer()?;
        let mark = button("update-mark", "Update available", palette)
            .raised(palette)
            .h(px(30.0))
            .mr(px(8.0))
            .aria_expanded(self.popover == Some(Popover::Update))
            .on_click(cx.listener(|this, _, window, cx| this.open_update(window, cx)));
        Some(mark)
    }

    pub(super) fn open_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The settings may be open, which this takes the place of.
        self.close_popover(window, cx);
        self.open_popover(Popover::Update, window, cx);
    }

    pub(super) fn update_sheet(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let running = self.running.read(cx);
        let in_session = running.in_session();
        let newer = running.updates().and_then(Updates::newer).cloned();
        let Some(newer) = newer else {
            // It is gone while the sheet leaves, or another check found nothing.
            return panel("update", "Farpane is up to date", palette).child(
                div().flex().justify_end().child(self.close_button(
                    "update-close",
                    "Close",
                    palette,
                    cx,
                )),
            );
        };
        let version = newer.offer.version;
        let title = match newer.step {
            Step::Ready | Step::Installing => format!("Farpane {version} is ready"),
            Step::Offered | Step::Downloading { .. } => {
                format!("Farpane {version} is available")
            }
        };
        let fact = |name: &'static str, value: String| {
            div()
                .flex()
                .gap(px(12.0))
                .child(div().w(px(80.0)).text_color(palette.dim).child(name))
                .child(value)
        };
        let facts = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(fact(
                "Version",
                format!("{} → {version}", Version::running()),
            ))
            .children(newer.offer.date.clone().map(|date| fact("Released", date)))
            .child(fact("Download", size(newer.offer.size)));
        let notes = (!newer.offer.notes.is_empty()).then(|| {
            let notes = newer.offer.notes.iter();
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(notes.map(|note| div().child(note.clone())))
        });
        titled("update", "Farpane update", title, palette)
            .child(facts)
            .children(notes)
            .children(self.update_state(&newer, in_session, palette))
            .child(self.update_buttons(&newer, in_session, palette, cx))
    }

    /// How far it is, if there is something to say about that.
    fn update_state(
        &self,
        newer: &Newer,
        in_session: bool,
        palette: &Palette,
    ) -> Option<Stateful<Div>> {
        let state = div()
            .id("update-state")
            .role(gpui::Role::Status)
            .flex()
            .flex_col()
            .gap(px(6.0));
        let says = match newer.step {
            Step::Downloading { arrived } => {
                let part = arrived as f32 / newer.offer.size.max(1) as f32;
                let told = format!("{} of {}", size(arrived), size(newer.offer.size));
                return Some(
                    state
                        .child(meter(part, palette))
                        .child(label(told, palette)),
                );
            }
            Step::Ready if in_session => Some("Disconnect from your Macs to install it."),
            Step::Ready => newer.problem,
            Step::Installing => Some("Installing…"),
            Step::Offered => match (&newer.place, newer.problem) {
                (None, _) => Some("This copy of Farpane cannot update itself."),
                (Some(_), why) => why,
            },
        };
        says.map(|says| state.child(label(says.to_owned(), palette)))
    }

    fn update_buttons(
        &self,
        newer: &Newer,
        in_session: bool,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = button("release-page", "Release page", palette)
            .ink(palette.accent)
            // Its words align with what is above them.
            .ml(px(RING - 16.0))
            .mr_auto()
            .on_click(cx.listener(|_, _, _, cx| cx.open_url(RELEASES)));
        let later = button("update-later", "Later", palette)
            .on_click(cx.listener(|this, _, window, cx| this.close_popover(window, cx)));
        let main = match newer.step {
            Step::Offered if newer.place.is_some() => Some(
                button("update-download", "Download", palette)
                    .strong(palette)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.running.update(cx, Running::download_update);
                    })),
            ),
            Step::Downloading { .. } => Some(
                button("update-cancel", "Cancel download", palette)
                    .filled(palette.bg, palette.ink)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.running
                            .update(cx, |running, _| running.cancel_download());
                    })),
            ),
            Step::Ready if !in_session => Some(
                button("update-install", "Restart and update", palette)
                    .strong(palette)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.running.update(cx, Running::install_update);
                    })),
            ),
            Step::Offered | Step::Ready | Step::Installing => None,
        };
        div()
            .flex()
            .gap(px(8.0))
            .child(page)
            .child(later)
            .children(main)
    }
}
