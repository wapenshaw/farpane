//! Files that are dragged into the picture or out of it, the word on their way, and the
//! question before anything cuts a copy off.
//! What comes from the Mac goes to the user's Downloads, as GPUI cannot hand it to
//! another window of Windows.

use std::path::PathBuf;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use farpane_session::{Files, Input, Monitor};
use gpui::{
    AnyElement, Bounds, Context, DragMoveEvent, ElementId, ExternalPaths, FocusHandle, FontWeight,
    KeyDownEvent, MouseUpEvent, Pixels, Point, SharedString, Size, Window, div, point, prelude::*,
    px, size,
};

use super::notices::{line, track, word};
use super::{BAR_HEIGHT, BAR_TOP, Desktop};
use crate::macs::{Picture, Quality};
use crate::motion::{self, on, spring, stay, under};
use crate::parts::{From, button, card, centered, floating, opens, shield};
use crate::theme::{self, Palette, mix};
use crate::user_folders;
use crate::words::{FILE_MANAGER, SYSTEM};

/// How long the word on a copy that is there stays.
const TOLD: Duration = Duration::from_secs(8);
/// Where files from the Mac are let go.
const TARGET: Size<Pixels> = size(px(300.0), px(64.0));
/// How much of a name is shown.
const NAME: usize = 30;

#[derive(Default)]
pub(super) struct State {
    /// The files of this PC that are over the window, once they have been over the picture.
    /// The session knows of them from then on.
    over: Option<Vec<PathBuf>>,
    /// Files are being dragged on the Mac.
    leaving: bool,
    /// The pointer is where they can be let go.
    caught: bool,
    told: Vec<Copy>,
    last: u32,
    question: Option<Question>,
}

/// What the user asked for that would cut copies off.
#[derive(Debug, Clone)]
pub(super) enum Cuts {
    Disconnect,
    /// The window is to close.
    Close,
    Quality(Quality),
    /// Another screen of the Mac, or the virtual one, and what it is called.
    Screen(Option<Monitor>, SharedString),
    /// Standard, as the network is too slow for Smooth.
    Standard,
}

impl Cuts {
    /// What the card says, and the button that goes on with it.
    fn says(&self) -> (SharedString, &'static str) {
        let change = |to: &str| (format!("Changing to {to}"), "Change");
        let (does, button) = match self {
            Self::Disconnect => ("Disconnecting".into(), "Disconnect"),
            Self::Close => ("Closing".into(), "Close"),
            Self::Quality(quality) => change(quality.label()),
            Self::Screen(_, name) => change(name),
            Self::Standard => change(Picture::Standard.label()),
        };
        (format!("{does} stops the copy.").into(), button)
    }
}

/// Asked before something that cuts copies off.
struct Question {
    then: Cuts,
    /// Where the keyboard was, to go back there.
    before: Option<FocusHandle>,
    /// Its buttons, of which the one that keeps copying has the keyboard at first.
    keep: FocusHandle,
    stop: FocusHandle,
}

/// The word on one copy.
#[derive(Clone)]
pub(super) struct Copy {
    number: u32,
    to_mac: bool,
    what: SharedString,
    way: Way,
}

#[derive(Clone)]
enum Way {
    /// A delayed offer may belong to a previous gesture. Keep its exact paths
    /// until the user has seen them and chosen to copy.
    Review(Rc<[String]>, PathBuf),
    /// The session's number for it, and how much of it is there, in percent.
    Going(u32, Option<u64>),
    /// The same, after Cancel, until the session says that nothing more comes.
    Stopping(u32, Option<u64>),
    /// Where it is on this PC.
    There(Option<PathBuf>),
    /// It is not, or not all of it.
    Failed(SharedString),
}

impl Desktop {
    /// Files are over the window, and move.
    pub(super) fn files_move(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.takes_input() || self.keeps_input() {
            self.files_leave();
            return;
        }
        let at = event.event.position;
        self.pointer = at;
        self.edge_pan(at, window, cx);
        // Beside the picture they are nowhere on the Mac, until they come over it.
        let Some(place) = self.place(at, self.files.over.is_some(), window) else {
            return;
        };
        if self.files.over.is_some() {
            return self.send(Input::Move(place.0, place.1), cx);
        }
        let paths = event.drag(cx).paths().to_vec();
        let name = |path: &PathBuf| Some(path.file_name()?.to_string_lossy().into_owned());
        // A whole drive has no name.
        let names: Vec<_> = paths.iter().filter_map(name).collect();
        let all_named = names.len() == paths.len();
        self.files.over = Some(paths);
        if all_named {
            self.stop_typing();
            self.session.drag_files(names, place);
        }
    }

    /// They left the window, or the drag was given up.
    pub(super) fn files_leave(&mut self) {
        if self.files.over.take().is_some() {
            self.session.drag_files_away();
        }
    }

    /// They are let go over the window. Beside the picture, or on what floats there, they
    /// are for nobody.
    pub(super) fn files_drop(&mut self, at: Point<Pixels>, on_picture: bool, window: &Window) {
        let Some(paths) = self.files.over.take() else {
            return;
        };
        match self
            .place(at, false, window)
            .filter(|_| on_picture && self.takes_input() && !self.keeps_input())
        {
            Some(place) => self.session.drop_files(paths, place),
            None => self.session.drag_files_away(),
        }
    }

    /// The pointer drags something on the Mac. Returns whether that changes what the
    /// window shows.
    pub(super) fn files_follow(&mut self, at: Point<Pixels>, window: &Window) -> bool {
        let room = self.room(window);
        let caught = self.files.leaving && catches(at - room.origin, room.size);
        std::mem::replace(&mut self.files.caught, caught) != caught
    }

    /// The button goes up. True if files from the Mac are let go here, so that this is
    /// not for the Mac.
    pub(super) fn files_take(&mut self, event: &MouseUpEvent, window: &Window) -> bool {
        let leaving = std::mem::take(&mut self.files.leaving);
        self.files.caught = false;
        let room = self.room(window);
        if !leaving || !catches(event.position - room.origin, room.size) {
            return false;
        }
        let Some(at) = self.place(event.position, true, window) else {
            return false;
        };
        match user_folders::downloads() {
            Ok(folder) => self.session.take_files(folder, at),
            Err(error) => {
                self.tell_of_copy(false, "".into(), Way::Failed(format!("{error:#}.").into()));
                // Nothing may be let go on the Mac instead.
                self.session
                    .input(Input::KeyDown("escape".into(), Default::default()));
                self.session.input(Input::KeyUp("escape".into()));
                self.session.input(Input::ReleaseAll);
            }
        }
        true
    }

    /// Nothing is dragged any more, as the session let go of all.
    pub(super) fn files_let_go(&mut self) {
        self.dismiss_offer();
        (self.files.leaving, self.files.caught) = (false, false);
        self.files.over = None;
    }

    fn dismiss_offer(&mut self) {
        self.files
            .told
            .retain(|copy| !matches!(copy.way, Way::Review(..)));
    }

    fn confirm_offer(&mut self, number: u32) {
        if !self.takes_input() {
            return;
        }
        // A dismissed or replaced notice can still be animating out.
        if let Some(copy) = self.files.told.iter().find(|copy| copy.number == number)
            && let Way::Review(paths, folder) = &copy.way
        {
            self.session.get_files(paths.to_vec(), folder.clone());
            self.dismiss_offer();
        }
    }

    /// The session with these copies is over.
    pub(super) fn files_end(&mut self) {
        self.files_let_go();
        let told = &mut self.files.told;
        told.retain(|copy| !matches!(copy.way, Way::Stopping(..)));
        for copy in told {
            if let Way::Going(..) = copy.way {
                copy.way = Way::Failed(copy.failure("The connection ended."));
            }
        }
    }

    pub(super) fn files_event(&mut self, files: Files, cx: &mut Context<Self>) {
        let job = |copy: &Copy, job| matches!(copy.way, Way::Going(one, _) | Way::Stopping(one, _) if one == job);
        match files {
            Files::Dragged(items) => {
                if items > 0 {
                    self.dismiss_offer();
                }
                self.files.leaving = items > 0 && self.pressed > 0;
                self.files.caught &= self.files.leaving;
            }
            Files::Review { paths, folder } => {
                self.dismiss_offer();
                if self.takes_input() {
                    let paths = paths.into_iter().map(|path| path.0).collect();
                    self.tell_of_copy(false, "".into(), Way::Review(paths, folder.0));
                }
            }
            Files::Began {
                job,
                to_mac,
                name,
                items,
            } => {
                self.tell_of_copy(to_mac, what(&name.0, items), Way::Going(job, None));
            }
            Files::Moved {
                job: at,
                done,
                total,
            } => {
                let mut told = self.files.told.iter_mut();
                if let Some(copy) = told.find(|copy| job(copy, at))
                    && let Way::Going(_, part) = &mut copy.way
                {
                    *part = percent(done, total);
                }
            }
            Files::Ended {
                job: at,
                stopped,
                place,
                why,
            } => {
                let Some(at) = self.files.told.iter().position(|copy| job(copy, at)) else {
                    return;
                };
                let copy = &mut self.files.told[at];
                let number = copy.number;
                match (why, &copy.way) {
                    // It can be too late for Cancel.
                    (None, _) => {
                        copy.way = Way::There(place.map(|place| place.0));
                        self.forget_copy(number, cx);
                    }
                    // Only the Mac's own user can remove it there.
                    (_, Way::Stopping(_, Some(_))) if copy.to_mac => {
                        let why = "The copy was stopped. What the Mac had by then is still there.";
                        copy.way = Way::Failed(why.into());
                        self.forget_copy(number, cx);
                    }
                    (_, Way::Stopping(..)) if stopped => {
                        self.files.told.remove(at);
                    }
                    (Some(why), _) => copy.way = Way::Failed(copy.failure(&why)),
                }
            }
            Files::Refused(why) => {
                self.tell_of_copy(true, "".into(), Way::Failed(why.into()));
            }
        }
    }

    fn tell_of_copy(&mut self, to_mac: bool, what: SharedString, way: Way) {
        self.files.last += 1;
        let number = self.files.last;
        self.files.told.push(Copy {
            number,
            to_mac,
            what,
            way,
        });
    }

    /// Open the folder of this file, or say where it is.
    pub(super) fn show_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (tell, shown) = async_channel::bounded(1);
        let folder = path.parent().unwrap_or(&path).display().to_string();
        thread::spawn(move || {
            let _ = tell.send_blocking(user_folders::show(&path));
        });
        cx.spawn(async move |this, cx| {
            let Ok(Err(error)) = shown.recv().await else {
                return;
            };
            // Its text could name the file.
            log::warn!(
                "{FILE_MANAGER} did not show a file: {:?}",
                user_folders::code(&error)
            );
            let why = format!("{SYSTEM} could not show the file. It was saved in {folder}.");
            let _ = this.update(cx, |this, cx| {
                this.tell_of_copy(false, "".into(), Way::Failed(why.into()));
                cx.notify();
            });
        })
        .detach();
    }

    fn drop_copy(&mut self, number: u32) {
        self.files.told.retain(|copy| copy.number != number);
    }

    fn forget_copy(&mut self, number: u32, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOLD).await;
            let _ = this.update(cx, |this, cx| {
                this.drop_copy(number);
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_copy(&mut self, number: u32) {
        let mut told = self.files.told.iter_mut();
        if let Some(copy) = told.find(|copy| copy.number == number)
            && let Way::Going(job, part) = copy.way
        {
            copy.way = Way::Stopping(job, part);
            self.session.stop_copy(job);
        }
    }

    /// Whether files are copied now, or wait for that.
    pub(super) fn is_copying(&self) -> bool {
        let mut told = self.files.told.iter();
        told.any(|copy| matches!(copy.way, Way::Going(..)))
    }

    /// Whether the user is asked first, as doing this now would cut copies off.
    pub(super) fn asks_first(
        &mut self,
        then: Cuts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.life.asks_before_cutting(self.is_copying()) {
            return false;
        }
        // Asked again, as for the window's X while the question is open.
        let before = match self.files.question.take() {
            Some(question) => question.before,
            None => window.focused(cx),
        };
        let (keep, stop) = (cx.focus_handle(), cx.focus_handle());
        keep.focus(window, cx);
        self.let_go();
        self.panel.close();
        // It may have been asked from the taskbar.
        window.activate_window();
        self.files.question = Some(Question {
            then,
            before,
            keep,
            stop,
        });
        cx.notify();
        true
    }

    /// Whether the question is open. It has the keyboard, and the Mac gets nothing.
    pub(super) fn is_asking(&self) -> bool {
        self.files.question.is_some()
    }

    /// The copies go on, and what was asked for does not happen.
    fn keep_copying(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(question) = self.files.question.take() {
            question
                .before
                .unwrap_or_else(|| self.focus.clone())
                .focus(window, cx);
            cx.notify();
        }
    }

    /// Takes the question away once nothing is left that it is about. What was asked
    /// for does not happen then, as the user did not say that it should.
    pub(super) fn drop_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.life.asks_before_cutting(self.is_copying()) {
            self.keep_copying(window, cx);
        }
    }

    fn stop_and_do(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(then) = self.files.question.as_ref().map(|one| one.then.clone()) else {
            return;
        };
        self.keep_copying(window, cx);
        let all: Vec<_> = self.files.told.iter().map(|copy| copy.number).collect();
        for number in all {
            self.stop_copy(number);
        }
        match then {
            Cuts::Disconnect => self.disconnect(window, cx),
            Cuts::Close => {
                if self.close_asked(window, cx) {
                    window.remove_window();
                }
            }
            Cuts::Quality(quality) => self.choose_quality(quality, window, cx),
            Cuts::Screen(monitor, name) => self.show_screen(monitor, &name, window, cx),
            Cuts::Standard => self.use_standard(window, cx),
        }
    }

    /// A key while the question is open. Escape keeps copying, Tab goes from one button
    /// to the other, and what presses a button is left to that.
    pub(super) fn question_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(question) = &self.files.question else {
            return;
        };
        match &*event.keystroke.key {
            "escape" => self.keep_copying(window, cx),
            "tab" => {
                let next = match question.keep.is_focused(window) {
                    true => &question.stop,
                    false => &question.keep,
                };
                next.focus(window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The question over the picture, while it is open or on its way out.
    pub(super) fn question(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let asked = self.files.question.as_ref().map(|question| {
            let (mut text, stops) = question.then.says();
            let mut told = self.files.told.iter();
            // Only the Mac's own user can remove what is half there.
            if told.any(|copy| copy.to_mac && matches!(copy.way, Way::Going(..))) {
                text = format!("{text} Part of it stays on the Mac.").into();
            }
            (text, stops, question.stop.clone(), question.keep.clone())
        });
        let stay = stay("question", asked, window, cx)?;
        let (text, stops, stop, keep) = stay.what.clone();
        let buttons = vec![
            button("stop-copies", stops, palette)
                .track_focus(&stop)
                .on_click(cx.listener(|this, _, window, cx| this.stop_and_do(window, cx))),
            button("keep-copying", "Keep copying", palette)
                .track_focus(&keep)
                .strong(palette)
                .px(px(18.0))
                .on_click(cx.listener(|this, _, window, cx| this.keep_copying(window, cx))),
        ];
        let card = card("Files are being copied", text, buttons, palette)
            .id("question")
            .role(gpui::Role::AlertDialog);
        let question = div()
            .absolute()
            .inset_0()
            // A press beside the card keeps copying, as one beside the settings closes them.
            .when(!stay.leaves, |this| {
                this.child(
                    shield()
                        .id("behind-question")
                        .bg(theme::scrim(0.6))
                        .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                            this.keep_copying(window, cx);
                        })),
                )
            })
            .child(
                centered()
                    .p(px(12.0))
                    .child(opens(&stay, From::Below, card)),
            );
        Some(question.into_any_element())
    }

    /// Where files from the Mac can be let go, while some are dragged there.
    pub(super) fn files_target(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let stay = stay("target", self.files.leaving.then_some(()), window, cx)?;
        let caught = on(self.files.caught && !stay.leaves);
        let caught = spring("caught".into(), caught, motion::TOUCH, window, cx);
        // Only what is seen moves. The place where files are caught stays.
        let bounds = target(self.room(window).size);
        let edge = || {
            div()
                .absolute()
                .inset(px(-1.0))
                .rounded(theme::BAR_RADIUS)
                .border_2()
        };
        let place = floating(palette)
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .flex()
            .items_center()
            .justify_center()
            .bg(mix(palette.bg, palette.accent_soft, caught))
            .font_weight(FontWeight::MEDIUM)
            .child(
                edge()
                    .border_dashed()
                    .border_color(palette.dim)
                    .opacity(1.0 - caught),
            )
            .child(edge().border_color(palette.accent).opacity(caught))
            .child("Drop here to copy to Downloads");
        Some(opens(&stay, From::Above, place).into_any_element())
    }

    /// Each copy that there is something to say about, with its number.
    pub(super) fn copies_said(&self) -> impl Iterator<Item = (u32, Copy)> {
        self.files
            .told
            .iter()
            .map(|copy| (copy.number, copy.clone()))
    }

    /// How a copy goes, with what can be done about it.
    pub(super) fn copy_notice(
        &self,
        id: &ElementId,
        copy: &Copy,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let number = copy.number;
        match &copy.way {
            Way::Review(paths, _) => {
                let cancel = button("cancel-offer", "Cancel", palette).on_click(Self::pressed(
                    cx,
                    move |this, _, _| {
                        this.drop_copy(number);
                    },
                ));
                let accept =
                    button("accept-offer", "Copy to Downloads", palette)
                        .on_click(Self::pressed(cx, move |this, _, _| {
                            this.confirm_offer(number)
                        }));
                let list = div()
                    .id("offered-paths")
                    .max_h(px(140.0))
                    .overflow_y_scroll()
                    .children(
                        paths
                            .iter()
                            .map(|path| div().child(path.escape_debug().to_string())),
                    );
                vec![
                    div()
                        .child("These files may be from an earlier drag. Check before copying.")
                        .into_any_element(),
                    list.into_any_element(),
                    div()
                        .flex()
                        .gap(px(8.0))
                        .children([cancel, accept])
                        .into_any_element(),
                ]
            }
            Way::Going(_, part) => {
                let part = part.map(|part| part as f32 / 100.0);
                let stop = button("stop-copy", "Cancel", palette)
                    .on_click(Self::pressed(cx, move |this, _, _| this.stop_copy(number)));
                vec![
                    line(copy.going().into(), part, palette)
                        .child(stop)
                        .into_any_element(),
                    track(under(id, "track"), part, palette).into_any_element(),
                ]
            }
            Way::Stopping(..) => {
                vec![line(copy.stopping().into(), None, palette).into_any_element()]
            }
            Way::There(place) => {
                let show = place.clone().map(|place| {
                    button("show-copy", "Show in folder", palette)
                        .raised(palette)
                        .on_click(Self::pressed(cx, move |this, _, cx| {
                            this.show_file(place.clone(), cx);
                            this.drop_copy(number);
                        }))
                });
                vec![
                    line(copy.there().into(), None, palette)
                        .children(show)
                        .into_any_element(),
                ]
            }
            Way::Failed(why) => {
                let close = button("close-copy", "Close", palette).on_click(Self::pressed(
                    cx,
                    move |this, _, _| {
                        this.drop_copy(number);
                    },
                ));
                word(why.clone(), close, palette)
            }
        }
    }
}

impl Copy {
    fn going(&self) -> String {
        match self.to_mac {
            true => format!("Copying {} to the Mac", self.what),
            false => format!("Copying {} to Downloads", self.what),
        }
    }

    fn stopping(&self) -> String {
        format!("Stopping the copy of {}", self.what)
    }

    fn there(&self) -> String {
        match self.to_mac {
            true => format!("Copied {} to the Mac", self.what),
            false => format!("Copied {} to Downloads", self.what),
        }
    }

    fn failure(&self, why: &str) -> SharedString {
        format!("Not all of {} was copied. {why}", self.what).into()
    }
}

/// Names what is copied, such as "film.mov and 2 more".
fn what(first: &str, items: usize) -> SharedString {
    let mut name: String = first.chars().take(NAME).collect();
    if name.len() < first.len() {
        name.push('…');
    }
    match items {
        0 | 1 => name.into(),
        items => format!("{name} and {} more", items - 1).into(),
    }
}

/// Nothing while it is not known. It says 100 only at the end.
fn percent(done: u64, total: u64) -> Option<u64> {
    let part = u128::from(done) * 100 / u128::from(total.max(1));
    (total > 0).then(|| part.min(99) as u64)
}

/// The place for files from the Mac, below the bar.
fn target(window: Size<Pixels>) -> Bounds<Pixels> {
    let left = ((window.width - TARGET.width) / 2.0).max(px(0.0));
    let top = BAR_TOP * 2.0 + BAR_HEIGHT;
    Bounds::new(point(left, top), TARGET)
}

/// Whether files that are let go at this place stay on this PC: there, and anywhere
/// outside the window.
fn catches(at: Point<Pixels>, window: Size<Pixels>) -> bool {
    let inside = Bounds::new(Point::default(), window);
    !inside.contains(&at) || target(window).contains(&at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_the_mac_are_caught_at_the_top_and_outside() {
        let window = size(px(1000.0), px(700.0));
        let at = |x: f32, y: f32| catches(point(px(x), px(y)), window);
        let middle = target(window).center();
        assert!(catches(middle, window));
        assert!(at(-1.0, 300.0) && at(500.0, 701.0));
        assert!(!at(500.0, 400.0) && !at(20.0, 20.0));
    }

    #[test]
    fn a_copy_is_named_after_its_first_file() {
        assert_eq!(what("film.mov", 1), "film.mov");
        assert_eq!(what("film.mov", 3), "film.mov and 2 more");
        assert_eq!(what(&"ä".repeat(50), 1).chars().count(), NAME + 1);
    }

    #[test]
    fn the_part_that_is_there_is_never_all_before_the_end() {
        assert_eq!(percent(0, 0), None);
        assert_eq!(percent(1, 3), Some(33));
        assert_eq!(percent(3, 3), Some(99));
        assert_eq!(percent(u64::MAX, u64::MAX), Some(99));
    }
}
