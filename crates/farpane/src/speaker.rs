//! Whether Farpane can play the Mac's sound here. Where it cannot, no connection is opened
//! for the sound and nothing offers it. Windows always can. Elsewhere that takes FFmpeg and
//! an output, which are tried out as Farpane starts.

use farpane_session::NoSound;
use gpui::{App, AppContext as _, Global};

/// What was found out, or what a test says.
pub struct Speaker(pub Result<(), NoSound>);

impl Global for Speaker {}

pub fn there(cx: &App) -> bool {
    cx.try_global::<Speaker>()
        .map_or(cfg!(windows), |speaker| speaker.0.is_ok())
}

/// What stands where the sound would be set.
pub fn why_not(cx: &App) -> &'static str {
    words(
        cx.try_global::<Speaker>()
            .and_then(|speaker| speaker.0.err()),
    )
}

/// `None` while it is still being tried.
fn words(why: Option<NoSound>) -> &'static str {
    match why {
        None => "Checking…",
        Some(NoSound::FFmpeg) => "FFmpeg did not load",
        Some(NoSound::Decoder) => "FFmpeg cannot decode it",
        Some(NoSound::Output) => "No sound output",
    }
}

/// Tries it out, away from the window's thread, as an output can take seconds to open.
pub fn look(cx: &mut App) {
    if cfg!(windows) {
        return;
    }
    let found = cx.background_spawn(async { farpane_session::sound_possible() });
    cx.spawn(async move |cx| {
        let found = found.await;
        cx.update(|cx| {
            if let Err(why) = found {
                log::info!("no sound here: {}", words(Some(why)));
            }
            cx.set_global(Speaker(found));
            cx.refresh_windows();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_there_is_no_sound_is_said_in_a_few_words_without_paths() {
        for why in [
            None,
            Some(NoSound::FFmpeg),
            Some(NoSound::Decoder),
            Some(NoSound::Output),
        ] {
            let said = words(why);
            assert!(said.len() <= 24 && !said.contains(['/', '\\']), "{said}");
        }
    }
}
