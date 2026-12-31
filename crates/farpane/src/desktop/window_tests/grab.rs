//! The desktop's own shortcuts, with a stand-in for the desktop that leaves them to the
//! window or does not.

use std::cell::Cell;

use gpui::Modifiers;

use super::super::grab::{Asks, State};
use super::*;
use crate::settings::keys::SystemKeys;

const COMMAND: u32 = 0xffeb;
const OPTION: u32 = 0xffe7;
const TAB: u32 = 0xff09;

#[derive(Clone, Default)]
struct Desk {
    asked: Rc<Cell<bool>>,
    refuses: Rc<Cell<bool>>,
}

impl Asks for Desk {
    fn ask(&mut self, _: &Window, wanted: bool) {
        self.asked.set(wanted);
    }

    fn has_them(&mut self) -> bool {
        self.asked.get() && !self.refuses.get()
    }

    fn close(self: Box<Self>, _: &Window) {
        self.asked.set(false);
    }
}

fn with_desk(setting: SystemKeys, cx: &mut TestAppContext) -> (Connected, Desk) {
    let here = connected(vec![Script::default()], |mac| mac.keys.system = setting, cx);
    let desk = Desk::default();
    let stand_in = desk.clone();
    here.with(cx, move |this, window, cx| {
        this.keys.grab = State::stand_in(stand_in);
        this.follow_grab(window, cx);
    });
    (here, desk)
}

/// The keys that the Mac got, once the window was closed.
fn keys_of(here: &Connected, cx: &mut TestAppContext) -> Vec<(u32, bool)> {
    if here.is_there(cx) {
        here.leave(cx);
    }
    let [seen] = here.seen();
    let keys = seen.done.iter().filter_map(|done| match done {
        Done::Key(key, down) => Some((*key, *down)),
        _ => None,
    });
    keys.collect()
}

fn press(here: &Connected, keys: &'static str, cx: &mut TestAppContext) {
    here.with(cx, move |this, window, cx| {
        this.key_down(&down(keys, false), window, cx);
    });
}

#[gpui::test]
fn alt_tab_is_the_macs_command_tab_while_the_desktop_leaves_it(cx: &mut TestAppContext) {
    let (here, _) = with_desk(SystemKeys::Focused, cx);
    press(&here, "alt-tab", cx);
    let keys = keys_of(&here, cx);
    assert!(keys.contains(&(COMMAND, true)) && keys.contains(&(TAB, true)));
}

/// Where the desktop keeps its shortcuts, an Alt+Tab that comes anyway stays what it is.
#[gpui::test]
fn alt_tab_is_option_tab_where_the_desktop_keeps_its_shortcuts(cx: &mut TestAppContext) {
    let (here, desk) = with_desk(SystemKeys::Focused, cx);
    desk.refuses.set(true);
    press(&here, "alt-tab", cx);
    let keys = keys_of(&here, cx);
    assert!(keys.contains(&(OPTION, true)) && keys.contains(&(TAB, true)));
    assert!(!keys.contains(&(COMMAND, true)));
}

#[gpui::test]
fn alt_f4_still_closes_the_window_that_has_the_shortcuts(cx: &mut TestAppContext) {
    let (here, _) = with_desk(SystemKeys::Focused, cx);
    press(&here, "alt-f4", cx);
    assert!(!here.is_there(cx));
}

#[gpui::test]
fn super_held_as_the_desktop_takes_its_shortcuts_back_is_let_go_on_the_mac(
    cx: &mut TestAppContext,
) {
    let (here, desk) = with_desk(SystemKeys::Focused, cx);
    let holds = |platform: bool, cx: &mut TestAppContext| {
        let keys = Modifiers {
            platform,
            ..Modifiers::default()
        };
        VisualTestContext::from_window(here.window.into(), cx).simulate_modifiers_change(keys);
    };
    holds(true, cx);
    desk.refuses.set(true);
    // Looked at again by the timer.
    wait(Duration::from_millis(200), cx);
    // Still held here, as a click would find it.
    here.with(cx, |this, window, cx| {
        let held = this.held_keys(window.modifiers());
        this.send(Input::Modifiers(held), cx);
    });
    holds(false, cx);
    holds(true, cx);
    holds(false, cx);
    assert_eq!(
        keys_of(&here, cx),
        [
            (COMMAND, true),
            (COMMAND, false),
            (COMMAND, true),
            (COMMAND, false)
        ]
    );
}

#[gpui::test]
fn the_shortcuts_are_asked_for_as_the_setting_says(cx: &mut TestAppContext) {
    for (setting, full_screen_only) in [
        (SystemKeys::Local, None),
        (SystemKeys::FullScreen, Some(true)),
        (SystemKeys::Focused, Some(false)),
    ] {
        let (here, desk) = with_desk(setting, cx);
        assert_eq!(
            desk.asked.get(),
            full_screen_only == Some(false),
            "{setting:?}"
        );
        here.with(cx, |this, window, cx| this.toggle_full_screen(window, cx));
        here.with(cx, |this, window, cx| this.follow_grab(window, cx));
        assert_eq!(desk.asked.get(), full_screen_only.is_some(), "{setting:?}");
        // The bar takes the keyboard from the picture, which is a way out.
        here.with(cx, |this, window, cx| this.enter_bar(window, cx));
        here.with(cx, |this, window, cx| this.follow_grab(window, cx));
        assert!(!desk.asked.get(), "{setting:?}");
    }
}
