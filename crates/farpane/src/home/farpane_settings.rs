//! What is set for this PC and not for one Mac: the look, what decodes the video, which
//! Farpane this is, and a file for whoever helps.

use std::fs;

use anyhow::Context as _;
use gpui::{Context, Div, SharedString, Stateful, div, prelude::*, px};

use super::panel::dialog;
use super::update::RELEASES;
use super::{Decoders, Home, Problem};
use crate::diagnostics::{self, Names};
use crate::macs::{Decoder, Look};
use crate::parts::{Choice, TALL, button, choices, label, menu_item};
use crate::theme::{self, Palette};
use crate::words::{AS_SYSTEM, SYSTEM};
use crate::{folders, logbook, user_folders};

const LOOKS: [(Look, &str); 3] = [
    (Look::System, AS_SYSTEM),
    (Look::Light, "Light"),
    (Look::Dark, "Dark"),
];

impl Home {
    pub(super) fn farpane_settings(
        &self,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut looks = LOOKS.iter();
        let chosen = looks.position(|(look, _)| *look == self.running.read(cx).store().look);
        let choose = cx.listener(|this, index: &usize, _, cx| {
            let look = LOOKS[*index].0;
            theme::choose(look, cx);
            this.set(cx, |store| store.look = look);
        });
        let looks = choices(
            "look",
            LOOKS.map(|(_, label)| Choice::new(label)).into(),
            chosen.unwrap_or_default(),
            palette,
            choose,
        );
        let part = |title: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(label(title, palette))
        };
        // A session keeps the one it has.
        let decoder = "Video decoder for the next connection";
        dialog("farpane-settings", "Farpane settings", palette)
            .top(px(54.0))
            .right(px(138.0))
            .w(px(380.0))
            .p(px(20.0))
            .gap(px(20.0))
            .child(part("Look").child(looks))
            .child(part(decoder).child(self.decoders(decoder, palette, cx)))
            .child(self.about(palette, cx))
    }

    /// Lets the user say what decodes the video. Only what works here is offered.
    fn decoders(
        &self,
        title: &'static str,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let chosen = self.running.read(cx).store().decoder;
        let mut rows = vec![(
            Decoder::Auto,
            Decoder::Auto.label().to_owned(),
            match &self.decoders {
                Decoders::Known(Some(best), _) => format!("Uses {best}"),
                Decoders::Known(None, _) => "Uses the processor, as no graphics card can".into(),
                Decoders::Unknown | Decoders::Trying { .. } => "Trying what works here…".into(),
                Decoders::Failed(why) => why.to_string(),
            },
        )];
        if let Decoders::Known(_, cards) = &self.decoders {
            rows.extend(cards.iter().map(|card| {
                let does = match card.decoder {
                    _ if !card.full_color => "Small colored text is less sharp",
                    Decoder::Intel if cards.len() > 1 => {
                        "Spares the other card. May not keep up above 3840 × 2160"
                    }
                    _ => "Decodes in full color",
                };
                (card.decoder, card.name.clone(), does.to_owned())
            }));
            let is_card = chosen.route().is_some_and(|route| route.is_card());
            if is_card && !rows.iter().any(|(decoder, ..)| *decoder == chosen) {
                let why = "Not available here now, so Automatic is used";
                rows.push((chosen, chosen.label().to_owned(), why.to_owned()));
            }
        }
        rows.push((
            Decoder::Software,
            Decoder::Software.label().to_owned(),
            "Uses the processor, which is slower".into(),
        ));
        let rows = rows.into_iter().map(|(decoder, title, does)| {
            menu_item(decoder.label(), title, decoder == chosen, palette)
                .role(gpui::Role::RadioButton)
                .chosen(decoder == chosen)
                .hint(does, "")
                .beside()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set(cx, |store| store.decoder = decoder);
                }))
        });
        div()
            .id("decoders")
            .role(gpui::Role::RadioGroup)
            .aria_label(title)
            // The names align with what is above them.
            .mx(px(-12.0))
            .children(rows.collect::<Vec<_>>())
    }

    fn about(&self, palette: &Palette, cx: &mut Context<Self>) -> Div {
        let row = |what: SharedString| {
            div()
                .h(px(TALL))
                .flex()
                .items_center()
                .justify_between()
                .child(what)
        };
        let small = |id: &'static str, label: &'static str, does: &'static str| {
            button(id, label, palette)
                .filled(palette.bg, palette.ink)
                .hint(does, "")
        };
        // A build that was not given the address of a feed only opens the page.
        let (updates, more) = match self.update_settings(palette, cx) {
            Some((updates, more)) => (updates.into_any_element(), Some(more)),
            None if super::is_from_store() => {
                let says = label("Updated by the Microsoft Store", palette);
                (says.into_any_element(), None)
            }
            None => {
                let opens = small(
                    "updates",
                    "Check for updates",
                    "Opens the web page with the newest version",
                );
                let opens = opens.on_click(cx.listener(|_, _, _, cx| cx.open_url(RELEASES)));
                (opens.into_any_element(), None)
            }
        };
        let report = small(
            "report",
            "Save to a file…",
            "The log, without names and addresses",
        );
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(row(format!("Farpane {}", logbook::release()).into()).child(updates))
            .children(more)
            .child(
                row("Diagnostics".into())
                    .child(report.on_click(cx.listener(|this, _, _, cx| this.save_report(cx)))),
            )
    }

    /// Ask where to, and write the file there. Nothing is sent anywhere.
    fn save_report(&mut self, cx: &mut Context<Self>) {
        let decoder = match &self.decoders {
            Decoders::Known(best, _) => best.clone().unwrap_or_else(|| "the processor".into()),
            Decoders::Failed(why) => why.to_string(),
            Decoders::Unknown | Decoders::Trying { .. } => "not tried yet".into(),
        };
        let store = self.running.read(cx).store();
        let chosen = store.decoder.label();
        let mut facts = vec![
            ("Farpane", logbook::version()),
            (SYSTEM, diagnostics::system()),
            ("Decodes with", format!("{decoder} (chosen: {chosen})")),
            ("Saved Macs", store.macs.len().to_string()),
        ];
        let names = Names::of(&store.macs);
        let folder = user_folders::documents();
        let place = cx.prompt_for_new_path(&folder, Some("Farpane diagnostics.txt"));
        cx.spawn(async move |this, cx| {
            let path = match place.await {
                Ok(Ok(Some(path))) => path,
                // The dialog was closed.
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| this.saved_report(Err(error), cx));
                    return;
                }
            };
            let written = cx.background_spawn(async move {
                facts.push(("FFmpeg", farpane_session::ffmpeg()));
                let report = diagnostics::report(&facts, folders::here(), &names);
                fs::write(&path, report).with_context(|| path.display().to_string())
            });
            let written = written.await;
            let _ = this.update(cx, |this, cx| this.saved_report(written, cx));
        })
        .detach();
    }

    fn saved_report(&mut self, written: anyhow::Result<()>, cx: &mut Context<Self>) {
        match written {
            Ok(()) => {
                self.hint =
                    Some("The diagnostics are saved. Read them before you hand them on.".into());
            }
            Err(error) => {
                let why = format!("The diagnostics were not saved: {error:#}.");
                self.problem = Some(Problem::of(SharedString::from(why)));
            }
        }
        cx.notify();
    }
}
