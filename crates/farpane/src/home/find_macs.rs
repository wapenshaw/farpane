//! The Macs that are found nearby, to fill in an address. What is found is not trusted,
//! and choosing one only types its address.

use std::time::Duration;

use gpui::{Context, FontWeight, SharedString, Stateful, Task, Window, div, prelude::*, px};

use super::panel::panel;
use super::{Home, Popover, Typed};
use crate::nearby::tailscale::{self, Asking, NoPeers, Peers};
use crate::nearby::{Browse, Candidate, Nearby, Trouble};
use crate::parts::{Choice, Press, button, choices, label, press};
use crate::theme::Palette;

/// How long nothing is found before the window says so.
const PATIENCE: Duration = Duration::from_secs(5);
const ROW: f32 = 52.0;
/// How many rows show without scrolling.
const ROWS: f32 = 5.0;

const NOT_FOUND: &str = "Turn on Screen Sharing on the Mac, in System Settings under General, \
                         Sharing. Some networks keep computers apart, and a VPN rarely passes \
                         this on. You can type the name or IP address instead.";

const NO_PEERS: &str = "Tailscale knows of no Mac here. You can type its name or IP address \
                        instead.";

/// A search that is under way. Dropping it ends it.
#[derive(Default)]
struct Runs {
    _browse: Option<Browse>,
    _asking: Option<Asking>,
    _news: Vec<Task<()>>,
}

/// What the user sees of a search. It goes on for as long as the list is open.
#[derive(Default)]
pub(super) struct Search {
    runs: Option<Runs>,
    /// Ask Tailscale, and not the network.
    tailscale: bool,
    /// What Tailscale said, once it has.
    peers: Option<Result<Peers, NoPeers>>,
    nearby: Nearby,
    /// It has run for long enough to say that there is nothing.
    late: bool,
}

impl Search {
    /// What was found stays for as long as the list fades.
    pub fn stop(&mut self) {
        self.runs = None;
    }
}

impl Home {
    pub(super) fn open_nearby(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = Search::default();
        self.look_nearby(cx);
        self.open_popover(Popover::Nearby, window, cx);
    }

    /// Begin a search, and forget what the one before found.
    fn look_nearby(&mut self, cx: &mut Context<Self>) {
        // The one before ends here.
        let tailscale = std::mem::take(&mut self.search).tailscale;
        self.search = Search {
            runs: Some(match tailscale {
                true => Self::ask_tailscale(cx),
                false => Self::browse(cx),
            }),
            tailscale,
            ..Search::default()
        };
        cx.notify();
    }

    fn ask_tailscale(cx: &mut Context<Self>) -> Runs {
        let (asking, answer) = tailscale::ask();
        let news = cx.spawn(async move |this, cx| {
            if let Ok(peers) = answer.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.search.peers = Some(peers);
                    cx.notify();
                });
            }
        });
        Runs {
            _asking: Some(asking),
            _news: vec![news],
            ..Runs::default()
        }
    }

    fn browse(cx: &mut Context<Self>) -> Runs {
        let (browse, found) = Browse::start();
        let news = cx.spawn(async move |this, cx| {
            while let Ok(nearby) = found.recv().await {
                let told = this.update(cx, |this, cx| {
                    this.search.nearby = nearby;
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
        });
        let late = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update(cx, |this, cx| {
                this.search.late = true;
                cx.notify();
            });
        });
        Runs {
            _browse: Some(browse),
            _news: vec![news, late],
            ..Runs::default()
        }
    }

    /// Type its address, for the user to go on with.
    pub(super) fn choose_nearby(
        &mut self,
        (name, address): (SharedString, SharedString),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popover(window, cx);
        // Another Mac may be shown since, whose address is not to change.
        if self.is_saved(cx) {
            return;
        }
        self.adding = true;
        let has_name = !self.fields.name.read(cx).value().trim().is_empty();
        let fields = &self.fields;
        let typed: [(_, Typed, _); 2] = [
            (&fields.address, |mac| &mut mac.address, Some(address)),
            (
                &fields.name,
                |mac| &mut mac.name,
                (!has_name).then_some(name),
            ),
        ];
        for (field, part, text) in typed.map(|(field, part, text)| (field.clone(), part, text)) {
            let Some(text) = text else {
                continue;
            };
            field.update(cx, |field, cx| field.set_value(text.clone(), window, cx));
            self.typed(part, text.to_string(), window, cx);
        }
        self.focus_missing(window, cx);
    }

    /// The Macs nearby, as they are found.
    pub(super) fn nearby(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let Search { nearby, late, .. } = &self.search;
        if self.search.tailscale {
            return self.tailnet(palette, cx);
        }
        let mut rows = Vec::new();
        for (at, found) in nearby.found.iter().enumerate() {
            let address = found.address.typed();
            rows.push(self.nearby_row(("nearby", at), found, address, "", palette, cx));
        }
        let status = match (nearby.trouble, rows.is_empty(), late) {
            (Some(Trouble::Denied), true, _) => "Windows does not let Farpane look for them.",
            (Some(Trouble::Failed), true, _) => "Windows could not look for them.",
            (None, true, false) => "Looking for Macs nearby…",
            (None, true, true) => "No nearby Macs found",
            (_, false, _) => "Other computers may be listed too. Farpane checks when you sign in.",
        };
        let help = rows.is_empty() && (*late || nearby.trouble.is_some());
        let help = help.then_some(NOT_FOUND);
        self.found_panel(rows, status, help, nearby.left_out, palette, cx)
    }

    /// The Macs that Tailscale knows of.
    fn tailnet(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let mut rows = Vec::new();
        let peers = self.search.peers.as_ref();
        let known = peers.and_then(|peers| peers.as_ref().ok());
        for (at, peer) in known.iter().flat_map(|peers| &peers.found).enumerate() {
            let state = if peer.online { "" } else { "Offline" };
            let named = &peer.candidate.address;
            let name = self.nearby_row(
                ("tailscale", at),
                &peer.candidate,
                named.typed(),
                state,
                palette,
                cx,
            );
            // The name needs Tailscale's DNS on this PC.
            let ip = peer.ip.as_ref().filter(|ip| *ip != named).map(|ip| {
                let chosen = (
                    SharedString::from(peer.candidate.label.clone()),
                    SharedString::from(ip.typed()),
                );
                button(("tailscale-ip", at), "Use IP", palette)
                    .flex_none()
                    .hint(chosen.1.clone(), "")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_nearby(chosen.clone(), window, cx);
                    }))
            });
            let both = div().flex().flex_none().items_center().gap(px(4.0));
            rows.push(both.child(name.flex_1().min_w_0()).children(ip));
        }
        let (status, help) = match peers {
            None => ("Asking Tailscale…", None),
            Some(Err(why)) => (why.why(), None),
            Some(Ok(_)) if rows.is_empty() => ("No Macs found", Some(NO_PEERS)),
            Some(Ok(_)) => (
                "Tailscale does not know which of them share their screen.",
                None,
            ),
        };
        let left_out = known.map_or(0, |peers| peers.left_out);
        self.found_panel(rows, status, help, left_out, palette, cx)
    }

    fn found_panel(
        &self,
        rows: Vec<impl IntoElement>,
        status: &'static str,
        help: Option<&'static str>,
        left_out: usize,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let choose = cx.listener(|this, index: &usize, _, cx| {
            let tailscale = *index == 1;
            if this.search.tailscale != tailscale {
                this.search.tailscale = tailscale;
                this.look_nearby(cx);
            }
        });
        let sources = choices(
            "nearby-source",
            vec![
                Choice::new("This network"),
                Choice::new("Tailscale").does("The Macs that Tailscale on this PC knows of"),
            ],
            usize::from(self.search.tailscale),
            palette,
            choose,
        );
        let status = div()
            .id("nearby-status")
            .role(gpui::Role::Status)
            .when(!rows.is_empty(), |status| {
                status.text_size(px(13.0)).text_color(palette.dim)
            })
            .child(status);
        let left_out =
            (left_out > 0).then(|| label(format!("{left_out} more are not shown."), palette));
        let list = (!rows.is_empty()).then(|| {
            div()
                .id("nearby-list")
                .max_h(px(ROW * ROWS))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows)
        });
        let refresh = button("refresh", "Refresh", palette)
            .on_click(cx.listener(|this, _, _, cx| this.look_nearby(cx)));
        panel("nearby", "Find Macs", palette)
            .child(sources)
            .children(list)
            .child(status)
            .children(help.map(|help| label(help, palette)))
            .children(left_out)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(refresh)
                    .child(self.close_button("nearby-done", "Close", palette, cx)),
            )
    }

    fn nearby_row(
        &self,
        id: (&'static str, usize),
        found: &Candidate,
        address: String,
        state: &'static str,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Press {
        let name = SharedString::from(found.label.clone());
        let chosen = (name.clone(), SharedString::from(address.clone()));
        let under = match state.is_empty() {
            true => address,
            false => format!("{address} · {state}"),
        };
        press(id, format!("{name}, {under}"), palette)
            .flex_none()
            .justify_start()
            .h(px(ROW))
            .px(px(12.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                    .child(label(under, palette).truncate()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.choose_nearby(chosen.clone(), window, cx);
            }))
    }
}
