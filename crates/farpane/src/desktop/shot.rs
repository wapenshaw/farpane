//! Saves the Mac's picture as a file, where Windows keeps its own screenshots.

use std::cell::Cell;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use farpane_canvas::tiles;
use farpane_session::still::Still;
use gpui::{
    AnyElement, Bounds, Context, ObjectFit, Pixels, RenderImage, SharedString, Task, Window, div,
    img, prelude::*, px, white,
};
use gpui_base::ElementExt as _;

use super::Desktop;
use super::notices::{line, word};
use crate::logbook;
use crate::motion::{self, lerp};
use crate::parts::button;
use crate::theme::Palette;
use crate::words::CANNOT_WRITE;
use crate::{folders, user_folders};

/// How long the word on it stays.
const TOLD: Duration = Duration::from_secs(8);
/// How many files of the same second and Mac are tried.
const MOST: u32 = 99;

/// The picture of it in the notice, in points.
const PHOTO: (f32, f32) = (78.0, 52.0);
/// The copy that shrinks into the notice has at most this many pixels.
const COPY: (u16, u16) = (960, 640);
/// How white the window gets, for a moment.
const FLASH: f32 = 0.4;

/// What the window tells of the last one.
#[derive(Clone)]
pub(super) struct Shot {
    /// Where it is, or why it is nowhere. `None` while Windows writes it.
    saved: Option<Result<PathBuf, SharedString>>,
    photo: Option<Arc<RenderImage>>,
}

#[derive(Default)]
pub(super) struct State {
    /// The last one, while the window tells of it.
    told: Option<Shot>,
    /// Takes that word away again.
    _forget: Option<Task<()>>,
    /// How many there were, so that each one shrinks into its notice.
    count: usize,
    /// It is in its notice, and no longer on its way there.
    landed: bool,
    /// Where the notice has it.
    place: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// What GPUI has to free once nothing draws it any more.
    old: Vec<Arc<RenderImage>>,
}

impl Desktop {
    pub(super) fn save_shot(&mut self, cx: &mut Context<Self>) {
        // One is still being written.
        if matches!(self.shot.told, Some(Shot { saved: None, .. })) {
            return;
        }
        let Some(still) = self.session.screen.still() else {
            return self.tell_of_shot(Err("There is no picture to save.".into()), cx);
        };
        self.shot.count += 1;
        self.shot.landed = false;
        self.shot._forget = None;
        self.shot.told = Some(Shot {
            saved: None,
            photo: None,
        });
        cx.notify();
        let name = file_name(&self.name, &logbook::now());
        let still = Arc::new(still);
        let whole = Arc::clone(&still);
        let copying = cx.background_spawn(async move {
            let (size, bgra) = still.small(COPY);
            tiles::image(size, bgra)
        });
        let saving = cx.background_spawn(async move {
            let folder = user_folders::screenshots()?;
            save(&whole, &folder, &name).context(CANNOT_WRITE)
        });
        cx.spawn(async move |this, cx| {
            let photo = copying.await;
            let _ = this.update(cx, |this, cx| {
                this.shot.old.push(Arc::clone(&photo));
                if let Some(told) = &mut this.shot.told {
                    told.photo = Some(photo);
                }
                cx.notify();
            });
            let saved = saving.await;
            let _ = this.update(cx, |this, cx| {
                let why = |error| format!("The screenshot was not saved. {error:#}.").into();
                this.tell_of_shot(saved.map_err(why), cx);
            });
        })
        .detach();
    }

    fn tell_of_shot(&mut self, saved: Result<PathBuf, SharedString>, cx: &mut Context<Self>) {
        let photo = self.shot.told.take().and_then(|told| told.photo);
        self.shot.told = Some(Shot {
            photo: photo.filter(|_| saved.is_ok()),
            saved: Some(saved),
        });
        self.shot._forget = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOLD).await;
            let _ = this.update(cx, |this, cx| {
                this.shot.told = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn shot_says(&self) -> Option<Shot> {
        self.shot.told.clone()
    }

    /// Says that it is saved and shows where, or says why it is not.
    pub(super) fn shot_notice(
        &self,
        shot: &Shot,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (says, show) = match &shot.saved {
            None => ("Saving the screenshot…", None),
            Some(Ok(path)) => {
                let path = path.clone();
                let show = button("show-shot", "Show in folder", palette)
                    .raised(palette)
                    .on_click(Self::pressed(cx, move |this, _, cx| {
                        this.show_file(path.clone(), cx);
                        this.shot.told = None;
                    }));
                ("Screenshot saved", Some(show))
            }
            Some(Err(why)) => {
                let close = button("close-shot", "Close", palette)
                    .on_click(Self::pressed(cx, |this, _, _| this.shot.told = None));
                return word(why.clone(), close, palette);
            }
        };
        let place = Rc::clone(&self.shot.place);
        let photo = div()
            .flex_none()
            .w(px(PHOTO.0))
            .h(px(PHOTO.1))
            .on_prepaint(move |bounds, _, _| place.set(Some(bounds)))
            .children(shot.photo.clone().filter(|_| self.shot.landed).map(photo));
        let words = line(says.into(), None, palette).flex_1().children(show);
        vec![
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .ml(px(-8.0))
                .child(photo)
                .child(words)
                .into_any_element(),
        ]
    }

    /// The window lights up for a moment, and the picture shrinks into the notice.
    pub(super) fn shot_flies(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        self.shot.old.retain(|old| {
            let drawn = Arc::strong_count(old) > 1;
            if !drawn {
                // GPUI has nothing to free for one it never drew.
                let _ = window.drop_image(Arc::clone(old));
            }
            drawn
        });
        if self.shot.landed {
            return None;
        }
        let image = self.shot.told.as_ref()?.photo.clone()?;
        let part = motion::comes(&("shot", self.shot.count).into(), true, window, cx);
        self.shot.landed = part >= 1.0;
        let view = self.shown.lock().expect("no holder panics").view();
        let (view, there) = view.zip(self.shot.place.get())?;
        if self.shot.landed {
            return None;
        }
        let scale = window.scale_factor();
        let long = |length: u32| length as f32 * view.scale / scale;
        // Measured in the window, and drawn in the room for the picture.
        let origin = there.origin - self.room(window).origin;
        let [left, top, wide, high] = [
            (view.origin.0 / scale, origin.x),
            (view.origin.1 / scale, origin.y),
            (long(view.picture.0), there.size.width),
            (long(view.picture.1), there.size.height),
        ]
        .map(|(from, to)| px(lerp(from, f32::from(to), part)));
        let flies = div()
            .absolute()
            .left(left)
            .top(top)
            .w(wide)
            .h(high)
            .child(photo(image));
        let flash = div()
            .absolute()
            .inset_0()
            .bg(white().alpha(FLASH * (1.0 - part)));
        let both = div().absolute().inset_0().overflow_hidden();
        Some(both.child(flies).child(flash))
    }
}

fn photo(image: Arc<RenderImage>) -> impl IntoElement {
    img(image)
        .size_full()
        .rounded(px(6.0))
        .object_fit(ObjectFit::Cover)
}

/// Such as "Studio 2026-12-26 14.05.09".
fn file_name(mac: &str, now: &str) -> String {
    format!("{} {now}", folders::file_name(mac).trim())
}

/// Writes a new file and never replaces one. One that fails halfway is removed.
fn save(still: &Still, folder: &Path, name: &str) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let (path, file) = new_file(folder, name)?;
    let written = write_png(still, file);
    if written.is_err() {
        let _ = fs::remove_file(&path);
    }
    written.map(|()| path)
}

fn new_file(folder: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
    for count in 1..=MOST {
        let path = folder.join(match count {
            1 => format!("{name}.png"),
            _ => format!("{name} ({count}).png"),
        });
        match File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = error,
            Err(error) => return Err(error),
        }
    }
    Err(last)
}

fn write_png(still: &Still, file: File) -> anyhow::Result<()> {
    let (width, height) = still.size();
    let mut out = BufWriter::new(file);
    let mut png = png::Encoder::new(&mut out, width.into(), height.into());
    png.set_color(png::ColorType::Rgb);
    png.set_depth(png::BitDepth::Eight);
    png.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = png.write_header()?;
    writer.write_image_data(&still.rgb())?;
    writer.finish()?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use farpane_protocol::frame::Rect;
    use farpane_session::screen::Screen;

    use super::*;
    use crate::folders::Trial;

    fn one_pixel() -> Still {
        let screen = Screen::default();
        let rect = Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        screen.paint((1, 1), rect, (&[0; 4], 4), true).unwrap();
        screen.still().unwrap()
    }

    #[test]
    fn a_name_fits_a_file() {
        let name = |mac| file_name(mac, "2026-12-26 14.05.09");
        assert_eq!(name("Studio"), "Studio 2026-12-26 14.05.09");
        assert_eq!(name("a/b:c\n"), "a-b-c- 2026-12-26 14.05.09");
        assert_eq!(name("[fe80::1]:5900"), "[fe80--1]-5900 2026-12-26 14.05.09");
        assert!(name(&"x".repeat(500)).len() < 100);
    }

    #[test]
    fn a_picture_is_saved_as_it_is_and_replaces_nothing() {
        let screen = Screen::default();
        let rect = Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        };
        // Blue, green, red and white.
        let bgrx = [255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 255, 255, 0];
        screen.paint((2, 2), rect, (&bgrx, 8), true).unwrap();
        let still = screen.still().unwrap();
        // The folder is made if it is not there yet.
        let own = Trial::new();
        let folder = own.0.join("Screenshots");
        let first = save(&still, &folder, "Try").unwrap();
        let second = save(&still, &folder, "Try").unwrap();
        assert_eq!(first.file_name().unwrap(), "Try.png");
        assert_eq!(second.file_name().unwrap(), "Try (2).png");
        let file = io::BufReader::new(File::open(&first).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        assert_eq!(pixels, [0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255]);
    }

    #[test]
    fn a_folder_that_takes_no_file_is_an_error() {
        let own = Trial::new();
        let file = own.0.join("a file");
        fs::write(&file, "a file").unwrap();
        assert!(save(&one_pixel(), &file, "Try").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"a file");
        // A drive that is not there. Only Windows has drives: elsewhere that is a name
        // like any other, and a folder of that name would be made here.
        #[cfg(windows)]
        let mut drives = ('D'..='Z').map(|drive| PathBuf::from(format!("{drive}:\\")));
        #[cfg(windows)]
        if let Some(drive) = drives.find(|drive| !drive.exists()) {
            assert!(save(&one_pixel(), &drive.join("Screenshots"), "Try").is_err());
        }
    }
}
