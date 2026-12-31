//! Links to a Mac, and files with one, going out and coming in. Whatever comes in is
//! only shown at first: nothing is looked up, asked or saved until the user agrees.

use std::path::{Path, PathBuf};

use gpui::{
    ClipboardItem, Context, Div, FontWeight, PathPromptOptions, SharedString, Stateful, Window,
    div, prelude::*, px,
};

use super::panel::panel;
use super::{Home, Popover, Problem};
use crate::connection_link::{self, Proposal};
use crate::folders;
use crate::macs::{Mac, Quality};
use crate::nearby::is_hidden;
use crate::parts::{Press, button, label};
use crate::portable::{self, EXTENSION, Profile, ProfileError};
use crate::theme::Palette;

/// What came in or goes out, and what came of it.
#[derive(Default)]
pub(super) struct Shared {
    link: Option<Proposal>,
    profile: Option<Profile>,
    /// What the user is told in the open panel.
    told: Option<SharedString>,
    /// How often something was to be shown. A file that is read late is not shown over
    /// what came after it.
    asked: u64,
}

impl Home {
    /// Show what a link is about. It goes no further by itself.
    pub(super) fn propose(&mut self, link: Proposal, window: &mut Window, cx: &mut Context<Self>) {
        self.shared.link = Some(link);
        self.show_shared(Popover::Link, window, cx);
    }

    fn show_shared(&mut self, popover: Popover, window: &mut Window, cx: &mut Context<Self>) {
        self.shared.told = None;
        self.shared.asked += 1;
        // Another question may be open, which this takes the place of.
        self.close_popover(window, cx);
        self.open_popover(popover, window, cx);
    }

    /// A link that was typed or pasted as the address of a new Mac.
    pub(super) fn link_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.fields.address.read(cx).value().trim().to_owned();
        if self.is_saved(cx) || !text.contains("://") {
            return false;
        }
        match connection_link::parse(&text) {
            Ok(link) => self.propose(link, window, cx),
            Err(why) => self.problem = Some(Problem::of(why.to_string())),
        }
        cx.notify();
        true
    }

    /// A link that was pasted over the address of a saved Mac, or typed there. That stays as
    /// it was, and the link is shown as one for another Mac.
    pub(super) fn link_pasted(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        // What was typed letter by letter has changed it already.
        let before = self.before_edit.clone();
        if let Some(before) = before.filter(|before| before.id == self.mac.id)
            && before.address != self.mac.address
        {
            self.change(cx, |mac| mac.address = before.address);
            self.find_password(false, window, cx);
        }
        let kept = SharedString::from(self.mac.address.clone());
        self.fields
            .address
            .update(cx, |field, cx| field.set_value(kept, window, cx));
        match connection_link::parse(text.trim()) {
            Ok(link) => self.propose(link, window, cx),
            Err(why) => {
                // The rest of it is not for this field either.
                window.blur(cx);
                self.problem = Some(Problem::of(format!("{why} The saved address stays.")));
            }
        }
        cx.notify();
    }

    /// Fill in what the link says for a Mac that is not saved yet.
    fn use_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(link) = self.shared.link.clone() else {
            return;
        };
        self.close_popover(window, cx);
        (self.attempt, self.all) = (None, false);
        // What else was typed for a new Mac stays.
        let mut mac = match self.is_saved(cx) {
            true => Mac::default(),
            false => self.mac.clone(),
        };
        mac.address = link.address.typed();
        if let Some(quality) = link.picture {
            mac.use_quality(quality);
        }
        self.show(mac, window, cx);
        self.focus_missing(window, cx);
    }

    pub(super) fn link_preview(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let link = self.shared.link.as_ref();
        let address = link.map(|link| link.address.typed()).unwrap_or_default();
        let quality = link.and_then(|link| link.picture);
        let quality = quality.map(|quality| (Quality::NAME, quality.label().into()));
        let rows = [("Address", SharedString::from(address))];
        let accept = button("use-link", "Use for a new Mac", palette)
            .strong(palette)
            .px(px(22.0))
            .on_click(cx.listener(|this, _, window, cx| this.use_link(window, cx)));
        panel("link", "Link to a Mac", palette)
            .child(facts(rows.into_iter().chain(quality), palette))
            .child(label(
                "Farpane has not contacted it. Anyone can write a link, so check the address \
                 before you type a password.",
                palette,
            ))
            .child(self.answers(accept, palette, cx))
    }

    /// The way out of such a dialog, and beside it what it is for.
    fn answers(&self, accept: Press, palette: &Palette, cx: &mut Context<Self>) -> Div {
        let cancel = button("cancel-shared", "Cancel", palette)
            .on_click(cx.listener(|this, _, window, cx| this.close_popover(window, cx)));
        div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .child(cancel)
            .child(accept)
    }

    /// Show what others would get of the Mac that is shown.
    pub(super) fn open_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shared.profile = Some(profile_of(&self.mac));
        self.show_shared(Popover::Share, window, cx);
    }

    pub(super) fn share(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let profile = self.shared.profile.as_ref();
        let copy = button("copy-link", "Copy link", palette)
            .hint("A farpane:// link with the address and the quality", "")
            .on_click(cx.listener(|this, _, _, cx| this.copy_link(cx)));
        let save = button("save-file", "Save as file…", palette)
            .on_click(cx.listener(|this, _, window, cx| this.save_profile(window, cx)));
        panel("share", "Share this Mac", palette)
            .children(profile.map(|profile| contents(profile, true, palette)))
            .child(label(
                "Names and addresses can tell others about your network. No user name, password \
                 or other setting is included.",
                palette,
            ))
            .children(self.told(palette))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(copy)
                    .child(save)
                    .child(div().flex_1())
                    .child(self.close_button("share-done", "Done", palette, cx)),
            )
    }

    fn told(&self, palette: &Palette) -> Option<Stateful<Div>> {
        let told = self.shared.told.clone()?;
        let told = div().id("told").role(gpui::Role::Status).child(told);
        Some(told.text_color(palette.ink))
    }

    fn copy_link(&mut self, cx: &mut Context<Self>) {
        let address = self.mac.address.parse();
        let link = address
            .map_err(|_| connection_link::LinkError::Address)
            .and_then(|address| connection_link::write(&address, Some(self.mac.quality())));
        self.shared.told = Some(match link {
            Ok(link) => {
                cx.write_to_clipboard(ClipboardItem::new_string(link));
                "The link is copied.".into()
            }
            Err(_) => "This address cannot be written as a link.".into(),
        });
        cx.notify();
    }

    fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.shared.profile.clone() else {
            return;
        };
        let name = file_name(&profile.name);
        // Windows begins in the folder that was used last.
        let asked = cx.prompt_for_new_path(Path::new(""), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = asked.await else {
                return;
            };
            let saved = cx.background_spawn(async move {
                // Windows has asked about the name that was typed, and not about another.
                let (path, replace) = with_extension(path);
                portable::write(&profile, &path, replace)
            });
            let told = match saved.await {
                Ok(()) => "The file is saved.".into(),
                Err(error) => SharedString::from(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if this.popover == Some(Popover::Share) {
                    this.shared.told = Some(told);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Have the user choose a file with a Mac, and show what it says.
    pub(super) fn open_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.shared.asked += 1;
        let asked_for = self.shared.asked;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = cx.background_spawn(async move { portable::read(&path) });
            let read: Result<Profile, ProfileError> = read.await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                _ if this.shared.asked != asked_for => {}
                Ok(profile) => this.preview(profile, window, cx),
                Err(error) => {
                    this.problem = Some(Problem::of(error.to_string()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn preview(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        let name = SharedString::from(profile.name.trim().to_owned());
        self.shared.profile = Some(profile);
        self.show_shared(Popover::Import, window, cx);
        self.fields.import.update(cx, |field, cx| {
            field.set_value(name, window, cx);
            field.focus(window, cx);
        });
    }

    /// Another saved Mac has the name that is typed for this one.
    fn is_taken(&self, cx: &gpui::App) -> bool {
        let name = self.fields.import.read(cx).value().trim().to_lowercase();
        let mut macs = self.macs(cx).iter();
        !name.is_empty() && macs.any(|mac| mac.title().trim().to_lowercase() == name)
    }

    pub(super) fn import(&self, palette: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let profile = self.shared.profile.as_ref();
        let taken = self.is_taken(cx);
        let save = button("save-import", "Save as new Mac", palette)
            .strong(palette)
            .px(px(22.0))
            .possible(!taken)
            .on_click(cx.listener(|this, _, window, cx| this.save_import(window, cx)));
        let help = match taken {
            true => "A saved Mac has this name. Give this one another.",
            false => {
                "Farpane has not contacted it. Only sign in if you know where the file is from."
            }
        };
        panel("import", "Mac from a file", palette)
            .child(self.field("Name", &self.fields.import, palette, cx))
            .children(profile.map(|profile| contents(profile, false, palette)))
            .child(label(help, palette))
            .child(self.answers(save, palette, cx))
    }

    /// Save it with a new ID and no sign-in, and have the user type that.
    pub(super) fn save_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popover != Some(Popover::Import) || self.is_taken(cx) {
            return;
        }
        let Some(profile) = self.shared.profile.clone() else {
            return;
        };
        let name = self.fields.import.read(cx).value().trim().to_owned();
        self.close_popover(window, cx);
        (self.attempt, self.all) = (None, false);
        self.show(mac_of(name, profile), window, cx);
        self.add(cx);
        self.open_sign_in(window, cx);
    }
}

fn profile_of(mac: &Mac) -> Profile {
    // A profile with what does not show is refused.
    let shown = |text: &str| {
        let text: String = text.chars().filter(|c| !is_hidden(*c)).collect();
        text.trim().to_owned()
    };
    Profile {
        name: shown(&mac.name),
        address: mac.address.trim().to_owned(),
        picture: mac.quality(),
    }
}

fn mac_of(name: String, profile: Profile) -> Mac {
    let mut mac = Mac {
        name,
        address: profile.address,
        ..Mac::default()
    };
    mac.use_quality(profile.picture);
    mac
}

/// Names and what they stand for, one under the other.
fn facts(rows: impl IntoIterator<Item = (&'static str, SharedString)>, palette: &Palette) -> Div {
    let rows = rows.into_iter().map(|(name, value)| {
        div()
            .flex()
            .gap(px(16.0))
            .child(label(name, palette).flex_none().w(px(72.0)).pt(px(1.0)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(value),
            )
    });
    div().flex().flex_col().gap(px(8.0)).children(rows)
}

fn contents(profile: &Profile, named: bool, palette: &Palette) -> Div {
    let mut rows = Vec::new();
    if named && !profile.name.is_empty() {
        rows.push(("Name", SharedString::from(profile.name.clone())));
    }
    rows.push(("Address", profile.address.clone().into()));
    let quality: Quality = profile.picture;
    rows.push((Quality::NAME, quality.label().into()));
    facts(rows, palette)
}

/// A name that Windows takes, from one that the user gave the Mac.
fn file_name(name: &str) -> String {
    let name = folders::file_name(name);
    let name = name.trim_matches([' ', '.']);
    format!("{}{EXTENSION}", if name.is_empty() { "Mac" } else { name })
}

/// The path with the ending of a profile, and whether the user has agreed to lose the
/// file that may be there.
fn with_extension(path: PathBuf) -> (PathBuf, bool) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.to_lowercase().ends_with(EXTENSION) {
        return (path, true);
    }
    let name = name.strip_suffix(".json").unwrap_or(&name);
    let name = format!("{}{EXTENSION}", name.trim_end_matches(".farpane"));
    (path.with_file_name(name), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macs::Picture;

    #[test]
    fn the_copy_of_an_unnamed_mac_shares_only_its_own_address() {
        let first = Mac {
            address: "192.0.2.44".into(),
            ..Mac::default()
        };
        let mut second = first.copy();
        second.address = "office.test".into();
        let profile = profile_of(&second);
        let text = profile.to_json().unwrap();
        assert_eq!(profile.address, "office.test");
        assert!(
            !text.contains(&first.address),
            "other address in profile: {text}"
        );
        assert!(!file_name(&profile.name).contains(&first.address));
    }

    #[test]
    fn a_shared_mac_comes_back_without_what_is_private() {
        let mut mac = Mac {
            name: " Stu\u{202e}dio ".into(),
            address: "studio.local".into(),
            user: "somebody".into(),
            remember: true,
            view_only: true,
            ..Mac::default()
        };
        mac.use_quality(Quality::Only(Picture::Standard));
        let text = profile_of(&mac).to_json().unwrap();
        assert!(text.contains("\"Studio\""));
        for private in ["somebody", &mac.id, "user", "remember", "viewOnly"] {
            assert!(!text.contains(private), "{private}");
        }
        let back = mac_of("Another".into(), portable::parse(text.as_bytes()).unwrap());
        assert_eq!(
            (back.name.as_str(), &*back.address),
            ("Another", "studio.local")
        );
        assert_eq!(back.quality(), Quality::Only(Picture::Standard));
        assert_ne!(back.id, mac.id);
        assert_eq!((back.user.as_str(), back.remember), ("", false));
        assert!(!back.view_only && !back.clipboard.to_mac && !back.clipboard.from_mac);
    }

    #[test]
    fn a_file_gets_a_name_that_windows_takes() {
        for (name, file) in [
            ("Studio", "Studio.farpane.json"),
            (r"..\a/b:c", "-a-b-c.farpane.json"),
            ("", "Mac.farpane.json"),
            (" . ", "Mac.farpane.json"),
        ] {
            assert_eq!(file_name(name), file);
        }
        assert!(file_name(&"x".repeat(500)).len() < 100);
    }

    #[test]
    fn only_the_name_that_windows_asked_about_is_replaced() {
        for (typed, saved, replace) in [
            ("a.farpane.json", "a.farpane.json", true),
            ("A.FARPANE.JSON", "A.FARPANE.JSON", true),
            ("a", "a.farpane.json", false),
            ("a.json", "a.farpane.json", false),
            ("a.farpane", "a.farpane.json", false),
            ("a.txt", "a.txt.farpane.json", false),
        ] {
            let folder = Path::new("folder");
            assert_eq!(
                with_extension(folder.join(typed)),
                (folder.join(saved), replace)
            );
        }
    }
}
