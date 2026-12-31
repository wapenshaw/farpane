//! What a session has to say: small notices at the lower left, and cards in the middle
//! for what stops the work.

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, SharedString, Window, div, prelude::*, px,
};

use farpane_session::Mode;

use super::Desktop;
use super::files::{Copy, Cuts};
use super::lifecycle::Phase;
use super::shot::Shot;
use crate::macs::{Mac, Picture};
use crate::motion::{self, spring, stay, stay_all};
use crate::parts::{From, Press, TALL, button, card, centered, floating, meter, opens, slot};
use crate::theme::{self, Palette};
use std::time::Instant;

const WIDTH: f32 = 420.0;
const GAP: f32 = 10.0;
/// A text up to this long stands beside its button, and a longer one above it.
const SHORT: usize = 34;

/// Why something does not work, for the user to read and click away.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Told {
    pub about: About,
    pub text: SharedString,
}

/// What it is about, for those that end by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum About {
    /// A paste that was dropped. The next one ends it.
    Paste,
    /// The sound that is missing. Its return ends it.
    Sound,
    Other,
}

impl Told {
    pub fn new(about: About, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self { about, text }
    }

    pub fn is_of_sound(&self) -> bool {
        self.about == About::Sound
    }
}

impl<T: Into<SharedString>> std::convert::From<T> for Told {
    fn from(text: T) -> Self {
        Self::new(About::Other, text)
    }
}

/// One notice, with all that it takes to draw it, also on its way out.
#[derive(Clone)]
pub(super) enum Says {
    Word(SharedString),
    NoSound(SharedString),
    /// The video suffers, on a virtual screen or not.
    Struggling(bool),
    AskPassword(SharedString),
    AskPaste(usize),
    /// How much is typed, from 0 to 1.
    Typing(f32),
    Shot(Shot),
    Copy(Copy),
    /// The next session is on its way, and the last one still shows.
    Changing(SharedString),
}

impl Says {
    fn role(&self) -> gpui::Role {
        match self {
            Self::Typing(_) | Self::Shot(_) | Self::Copy(_) | Self::Changing(_) => {
                gpui::Role::Status
            }
            _ => gpui::Role::Alert,
        }
    }
}

/// What stops the work.
#[derive(Clone)]
struct Stop {
    title: &'static str,
    text: SharedString,
    asks: Asks,
}

#[derive(Clone, Copy)]
enum Asks {
    Nothing,
    /// It goes on by itself, unless the user leaves.
    Wait,
    Retry,
    Ended {
        again: bool,
    },
}

/// A line of text, and what can be done about it beside that.
pub(super) fn line(text: SharedString, part: Option<f32>, palette: &Palette) -> Div {
    let part = part.map(|part| {
        // It keeps its place as the number grows.
        div()
            .flex_none()
            .w(px(40.0))
            .text_right()
            .text_color(palette.dim)
            .child(format!("{}%", (part * 100.0) as u32))
    });
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_h(px(TALL))
        .child(div().flex_1().min_w_0().truncate().child(text))
        .children(part)
}

/// How much of something is done.
pub(super) fn track(id: impl Into<ElementId>, part: Option<f32>, palette: &Palette) -> Track {
    Track {
        id: id.into(),
        part: part.unwrap_or_default(),
        palette: *palette,
    }
}

#[derive(IntoElement)]
pub(super) struct Track {
    id: ElementId,
    part: f32,
    palette: Palette,
}

impl RenderOnce for Track {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let part = spring(self.id, self.part, motion::OPEN, window, cx);
        meter(part, &self.palette)
            .mt(px(2.0))
            .mb(px(6.0))
            .mr(px(8.0))
    }
}

/// A question, or something that needs more words.
pub(super) fn asks(
    title: &'static str,
    text: impl Into<SharedString>,
    buttons: Vec<Press>,
    palette: &Palette,
) -> Vec<AnyElement> {
    let title = div()
        .mt(px(6.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title);
    let text = div()
        .mt(px(4.0))
        .mr(px(8.0))
        .text_color(palette.dim)
        .child(text.into());
    vec![
        title.into_any_element(),
        text.into_any_element(),
        below(buttons).into_any_element(),
    ]
}

/// A text with its button.
pub(super) fn word(text: SharedString, button: Press, palette: &Palette) -> Vec<AnyElement> {
    if text.chars().count() <= SHORT {
        return vec![line(text, None, palette).child(button).into_any_element()];
    }
    vec![
        div().mt(px(6.0)).mr(px(8.0)).child(text).into_any_element(),
        below(vec![button]).into_any_element(),
    ]
}

fn below(buttons: Vec<Press>) -> Div {
    div()
        .flex()
        .gap(px(8.0))
        .mt(px(12.0))
        .mb(px(6.0))
        .children(buttons)
}

impl Desktop {
    /// All that is to be said now, from the top to the bottom.
    pub(super) fn says(&self) -> Vec<(ElementId, Says)> {
        let mut all: Vec<(ElementId, Says)> = Vec::new();
        if let Some(told) = &self.silent {
            let why = told.text.clone();
            let said = match self.tells_of_sound() {
                true => Says::NoSound(why),
                false => Says::Word(why),
            };
            all.push(("silent".into(), said));
        }
        all.extend(
            self.shot_says()
                .map(|shot| ("shot".into(), Says::Shot(shot))),
        );
        all.extend(
            self.copies_said()
                .map(|(number, copy)| (("copy", number).into(), Says::Copy(copy))),
        );
        all.extend(self.typing_says().map(|typing| ("typing".into(), typing)));
        if self.struggling {
            let is_virtual = matches!(self.session.mode, Mode::HighPerformance(Some(_)));
            all.push(("struggling".into(), Says::Struggling(is_virtual)));
        }
        let early = || {
            let early = "The Mac gets what you typed and clicked in a moment…";
            (self.early && self.listens()).then(|| early.into())
        };
        let coming = self.life.coming().cloned().or_else(early);
        all.extend(coming.map(|to| ("changing".into(), Says::Changing(to))));
        all
    }

    pub(super) fn notices(
        &mut self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let all = if self.life.is_away() {
            Vec::new()
        } else {
            self.says()
        };
        let stays = stay_all("notices", all, window, cx);
        let mut slots = Vec::with_capacity(stays.len());
        for (id, stay) in stays {
            let content = self.notice(&id, &stay.what, palette, cx);
            let notice = floating(palette)
                .id(id.clone())
                .role(stay.what.role())
                .w_full()
                .pl(px(18.0))
                .pr(px(10.0))
                .py(px(8.0))
                .children(content);
            slots.push(slot(id, &stay, GAP, notice));
        }
        let room = f32::from(self.room(window).size.width) - 40.0;
        div()
            .absolute()
            .left(px(20.0))
            .bottom(px(20.0 - GAP))
            .w(px(WIDTH.min(room)))
            .flex()
            .flex_col()
            .children(slots)
    }

    fn notice(
        &self,
        id: &ElementId,
        says: &Says,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let act = |id, name| button(id, name, palette).raised(palette);
        match says {
            Says::Word(text) => {
                let close = button("close-word", "Close", palette)
                    .on_click(Self::pressed(cx, |this, _, _| this.silent = None));
                word(text.clone(), close, palette)
            }
            // The speaker on the bar mutes it, and this tries again.
            Says::NoSound(why) => asks(
                "No sound from the Mac",
                why.clone(),
                vec![
                    act("retry-sound", "Try again")
                        .on_click(Self::pressed(cx, |this, _, cx| this.retry_sound(cx))),
                    button("close-sound", "Close", palette)
                        .on_click(Self::pressed(cx, |this, _, _| this.silent = None)),
                ],
                palette,
            ),
            Says::Struggling(is_virtual) => {
                let mut why = String::from(
                    "This network loses too much of the video. Standard sends less often, but \
                     nothing gets lost.",
                );
                // The Mac turns its own ones on again, so whoever is there sees what is
                // done.
                if *is_virtual {
                    why.push_str(
                        " It cannot show the virtual screen. It shows the Mac's own screen, \
                         which turns on for anyone near the Mac to see.",
                    );
                }
                asks(
                    "The network is too slow for Smooth",
                    why,
                    vec![
                        act("use-standard", "Use Standard")
                            .on_click(Self::pressed(cx, |this, window, cx| {
                                this.use_standard(window, cx)
                            })),
                        button("stay-smooth", "Stay with Smooth", palette)
                            .on_click(Self::pressed(cx, |this, _, _| this.struggling = false)),
                    ],
                    palette,
                )
            }
            Says::AskPassword(_) | Says::AskPaste(_) | Says::Typing(_) => {
                self.typing_notice(says, palette, cx)
            }
            Says::Shot(shot) => self.shot_notice(shot, palette, cx),
            Says::Copy(copy) => self.copy_notice(id, copy, palette, cx),
            Says::Changing(to) => vec![line(to.clone(), None, palette).into_any_element()],
        }
    }

    /// Standard in place of Smooth, which this network is too slow for.
    pub(super) fn use_standard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asks_first(Cuts::Standard, window, cx) {
            return;
        }
        let standard = |mac: &mut Mac| mac.use_picture(Picture::Standard);
        self.change("Standard", standard, window, cx);
    }

    /// What stops the work now, if anything does.
    fn stops(&self) -> Option<Stop> {
        let stop = |title, text: SharedString, asks| Some(Stop { title, text, asks });
        match self.life.phase() {
            Phase::Connected if self.life.asleep => stop(
                "The Mac's display is asleep",
                "The picture comes back when it wakes.".into(),
                Asks::Nothing,
            ),
            Phase::Connected if self.life.quiet => stop(
                "Not responding",
                "The Mac has sent nothing for a while. The picture comes back when it does.".into(),
                Asks::Nothing,
            ),
            Phase::Connected => None,
            // The last session still shows the Mac, so the notice is a small one.
            Phase::Changing(_) if self.life.keeps_last() => None,
            Phase::Changing(to) => {
                let asks = if self.life.is_away() {
                    Asks::Wait
                } else {
                    Asks::Nothing
                };
                stop("One moment", to.clone(), asks)
            }
            Phase::Retrying { why, at } => {
                let left = at.saturating_duration_since(Instant::now()).as_secs_f32();
                let text = format!("{why} Trying again in {} s.", left.ceil().max(1.0));
                stop("Connection lost", text.into(), Asks::Retry)
            }
            Phase::Ended { why, again } => {
                let asks = Asks::Ended { again: *again };
                stop("Disconnected", why.clone(), asks)
            }
        }
    }

    /// The card for what stops the work, with the picture darker behind it.
    pub(super) fn stop_card(
        &mut self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // While another session is on its way, the picture takes no input.
        let changes = self.life.coming().is_some();
        let stays = stay("stops", self.stops(), window, cx);
        let dark = match (&stays, changes) {
            (Some(stay), _) if !stay.leaves => 0.6,
            (_, true) => 0.25,
            _ => 0.0,
        };
        let dark = spring("dark".into(), dark, motion::OPEN, window, cx).clamp(0.0, 1.0);
        let card = stays.map(|stay| {
            let buttons = self.answers(stay.what.asks, palette, cx);
            let card = card(stay.what.title, stay.what.text.clone(), buttons, palette)
                .id("stops")
                .role(gpui::Role::Alert);
            opens(&stay, From::Below, card)
        });
        centered()
            .p(px(12.0))
            .when(dark > 0.0, |this| this.bg(theme::scrim(dark)))
            .children(card)
    }

    fn answers(&self, asks: Asks, palette: &Palette, cx: &mut Context<Self>) -> Vec<Press> {
        let act = |id, name| button(id, name, palette).strong(palette).px(px(18.0));
        match asks {
            Asks::Nothing => Vec::new(),
            Asks::Wait => vec![
                button("leave", "Disconnect", palette)
                    .on_click(cx.listener(|this, _, window, cx| this.disconnect(window, cx))),
            ],
            Asks::Retry => vec![
                button("cancel", "Cancel", palette)
                    .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                act("retry", "Retry now")
                    .on_click(cx.listener(|this, _, window, cx| this.attempt(window, cx))),
            ],
            Asks::Ended { again } => {
                let close = match again {
                    true => button("close", "Close", palette),
                    false => act("close", "Close"),
                };
                let close =
                    close.on_click(cx.listener(|this, _, window, cx| this.disconnect(window, cx)));
                let again = again.then(|| {
                    act("again", "Try again").on_click(cx.listener(|this, _, window, cx| {
                        if let Some(next) = this.life.try_again() {
                            this.connect(next, window, cx);
                        }
                    }))
                });
                [close].into_iter().chain(again).collect()
            }
        }
    }
}
