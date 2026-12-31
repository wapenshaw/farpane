//! The statistics at the lower right.

use std::time::{Duration, Instant};

use farpane_session::{Observed, SoundSeen, VideoSeen};
use gpui::{
    Context, FontWeight, PathBuilder, SharedString, Window, canvas, div, point, prelude::*, px,
};

use super::Desktop;
use crate::motion::stay;
use crate::overlay::READINGS;
use crate::parts::{From, floating, opens, press};
use crate::theme::{self, Palette};

/// The delay the graph is at least high enough for, in milliseconds.
const HIGHEST: f32 = 20.0;
const GRAPH: (f32, f32) = (214.0, 34.0);

/// All that is shown, also on its way out.
#[derive(Clone)]
struct Numbers {
    delays: Vec<f32>,
    pictures: SharedString,
    mbit: SharedString,
    unseen: Option<SharedString>,
    picture: SharedString,
    decoder: Option<SharedString>,
    connected: Option<Duration>,
    video: &'static str,
    sound: &'static str,
    note: SharedString,
}

impl Desktop {
    pub(super) fn statistics(
        &mut self,
        has_room: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let seen = self.session.observed();
        // The sound has a session of its own where the picture comes over TCP.
        let sound = self.sound.observed().unwrap_or(seen);
        let overlay = self.overlay.as_ref().filter(|_| has_room);
        let numbers = overlay.map(|(overlay, _)| Numbers {
            delays: overlay.delays.iter().copied().collect(),
            pictures: overlay.pictures.clone().into(),
            mbit: overlay.mbit.clone().into(),
            unseen: overlay.unseen.clone().map(SharedString::from),
            picture: overlay.picture.clone().into(),
            decoder: overlay.decoder().map(SharedString::from),
            connected: self.life.retries.connected(Instant::now()),
            video: video(seen),
            sound: heard(sound, self.mac.sound),
            note: overlay.note().into(),
        });
        let stay = stay("statistics", numbers, window, cx)?;
        let Numbers {
            delays,
            pictures,
            mbit,
            unseen,
            picture,
            decoder,
            connected,
            video,
            sound,
            note,
        } = stay.what.clone();
        let small = |text: SharedString| {
            div()
                .mt(px(2.0))
                .text_size(px(13.0))
                .text_color(palette.dim)
                .child(text)
        };
        let delay: SharedString = match delays.last() {
            Some(delay) if *delay < 9.95 => format!("{delay:.1} ms").into(),
            Some(delay) => format!("{delay:.0} ms").into(),
            None => "– ms".into(),
        };
        let graph = graph(delays, palette);
        let panel = press("numbers", "Statistics", palette)
            .role(gpui::Role::Status)
            .tab_stop(false)
            .filled(palette.bg, palette.ink)
            .still()
            .hint(note, "")
            .flex_col()
            .items_start()
            .w_full()
            .px(px(16.0 - 1.0))
            .py(px(14.0 - 1.0))
            .rounded(theme::MAIN_RADIUS)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(20.0))
                            .line_height(px(26.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(delay),
                    )
                    .child(
                        div()
                            .pb(px(2.0))
                            .text_size(px(13.0))
                            .text_color(palette.dim)
                            .child("delay"),
                    ),
            )
            .child(graph)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .w(px(GRAPH.0))
                    .text_size(px(13.0))
                    .child(pictures)
                    .child(mbit),
            )
            // Beside the picture's rate, which it is no part of.
            .children(unseen.map(|unseen| small(unseen).w(px(GRAPH.0)).text_right()))
            .when(!picture.is_empty(), |panel| panel.child(small(picture)))
            .children(decoder.map(small))
            .child(small(video.into()))
            .child(small(sound.into()))
            .children(
                connected.map(|since| small(format!("Connected for {}", clock(since)).into())),
            );
        let panel = floating(palette)
            .absolute()
            .right(px(20.0))
            .bottom(px(20.0))
            .w(px(248.0))
            .rounded(theme::MAIN_RADIUS)
            .child(panel);
        Some(opens(&stay, From::Below, panel))
    }
}

/// It takes a step with each reading. If it glided, the window would be drawn without a
/// pause, which takes more than the whole session does.
fn graph(delays: Vec<f32>, palette: &Palette) -> impl IntoElement + use<> {
    let (ink, floor) = (palette.ink, palette.line);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let highest = delays.iter().copied().fold(HIGHEST, f32::max);
            let step = bounds.size.width / (READINGS - 1) as f32;
            let (right, bottom) = (bounds.right(), bounds.bottom());
            window.paint_quad(gpui::fill(
                gpui::Bounds::new(
                    point(bounds.left(), bottom - px(1.0)),
                    gpui::size(bounds.size.width, px(1.0)),
                ),
                floor,
            ));
            let count = delays.len();
            let points = delays.iter().enumerate().map(|(index, delay)| {
                let back = (count - 1 - index) as f32;
                let high = (bounds.size.height - px(5.0)) * (*delay / highest);
                point(right - step * back, bottom - px(3.0) - high)
            });
            let points = points.collect::<Vec<_>>();
            let [first, _, ..] = points[..] else {
                return;
            };
            let mut line = PathBuilder::stroke(px(1.5));
            line.move_to(first);
            for at in &points[1..] {
                line.line_to(*at);
            }
            if let Ok(line) = line.build() {
                let mask = gpui::ContentMask { bounds };
                window.with_content_mask(Some(mask), |window| window.paint_path(line, ink));
            }
        },
    )
    .w(px(GRAPH.0))
    .h(px(GRAPH.1))
    .mt(px(6.0))
    .mb(px(8.0))
}

/// How the picture arrives. It says only what this PC saw, and not where on the way
/// something is lost.
fn video(seen: Observed) -> &'static str {
    match seen.video {
        VideoSeen::NotRequested => "Picture arrives over TCP",
        VideoSeen::NotTested | VideoSeen::Negotiating => "Video: none yet",
        VideoSeen::LocalPortFailed => "Video: a UDP port here is in use",
        VideoSeen::NothingArrived => "Video: nothing arrives over UDP",
        VideoSeen::Incomplete => "Video: no whole picture yet",
        VideoSeen::Working => "Video arrives over UDP",
        VideoSeen::NotDecoded => "Video cannot be decoded here",
        VideoSeen::Refused => "Video: the Mac refused it",
        VideoSeen::Held => "Video: another viewer has it",
    }
}

/// The same for the sound. Whether anyone hears it is not known.
fn heard(seen: Observed, wanted: bool) -> &'static str {
    match seen.sound {
        _ if !wanted => "Sound is off",
        SoundSeen::NotRequested | SoundSeen::NotTested => "Sound: none yet",
        SoundSeen::Muted => "Sound is off",
        SoundSeen::Waiting => "Sound: none yet",
        SoundSeen::NothingArrived => "Sound: nothing arrives over UDP",
        SoundSeen::NotDecoded => "Sound cannot be decoded here",
        SoundSeen::NoDevice => "Sound: no speaker on this PC",
        SoundSeen::Playing => "Sound arrives over UDP",
    }
}

/// Such as 4:05, or 1:04:05 from an hour on.
fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_has_hours_only_from_an_hour_on() {
        let at = |seconds| clock(Duration::from_secs(seconds));
        assert_eq!(
            [at(9), at(245), at(3600), at(90_061)],
            ["0:09", "4:05", "1:00:00", "25:01:01"]
        );
    }
}
