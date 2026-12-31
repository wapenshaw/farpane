//! What has a few choices, such as the quality. A button shows the chosen one and opens
//! all of them. Every drop-down of the start window is made here.

use gpui::{
    AnyElement, Bounds, Context, Div, FontWeight, Pixels, SharedString, Window, div, prelude::*, px,
};

use super::stage::Now;
use super::{Home, Popover};
use crate::drop_down::{self, AWAY, action, menu};
use crate::frame;
use crate::icons;
use crate::macs::{Data, Mac, Quality};
use crate::motion::{stay, under};
use crate::parts::{Choice, From, Press, TALL, opens, press};
use crate::settings::clipboard::Clipboard;
use crate::settings::keys::{Scrolling, SystemKeys};
use crate::theme::Palette;
use crate::words::LOGO_KEY;

/// The button that opens what can be done with the Mac as a whole.
const MORE: &str = "more";

/// Which of Windows' own keys go to the Mac.
const SYSTEM_KEYS: [(SystemKeys, &str); 3] = [
    (SystemKeys::Local, "Never"),
    (SystemKeys::FullScreen, "In full screen"),
    (SystemKeys::Focused, "Always"),
];

/// The speeds of `Scrolling::SPEEDS`. After them in the menu is the line that turns the
/// direction round.
const SPEEDS: [(&str, &str); 6] = [
    ("25%", "Scroll a quarter as far"),
    ("50%", "Scroll half as far"),
    ("Normal", ""),
    ("150%", "Scroll half as far again"),
    ("200%", "Scroll twice as far"),
    ("300%", "Scroll three times as far"),
];
const REVERSED: (&str, &str) = ("Reversed", "Scroll the other way");
/// Between the speeds and that line.
const GAP: f32 = 10.0;

/// What the line of the sheet says, with this name for the speed.
fn scrolled(scrolling: Scrolling, speed: SharedString) -> SharedString {
    match (scrolling.reverse, scrolling.speed) {
        (false, _) => speed,
        (true, Scrolling::NORMAL) => REVERSED.0.into(),
        (true, _) => format!("{speed}, reversed").into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    Quality,
    NetworkLimit,
    Clipboard,
    SystemKeys,
    Wheel,
    Touchpad,
}

impl Pick {
    const ALL: [Self; 6] = [
        Self::Quality,
        Self::NetworkLimit,
        Self::Clipboard,
        Self::SystemKeys,
        Self::Wheel,
        Self::Touchpad,
    ];

    /// Its ID, its name, and what it is for if the name and the choices do not say it.
    fn says(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Quality => ("quality", Quality::NAME, ""),
            Self::NetworkLimit => ("network-limit", Data::NAME, Data::TIP),
            Self::Clipboard => ("clipboard", Clipboard::NAME, Clipboard::TIP),
            Self::SystemKeys => (
                "system-keys",
                LOGO_KEY,
                if cfg!(windows) {
                    "When the Windows key and Alt+Tab go to the Mac. \
                     Ctrl+Alt+Delete and Win+L always stay with Windows"
                } else {
                    "When the Super key and Alt+Tab go to the Mac, if the desktop allows it. \
                     Ctrl+Alt+Home gives them back"
                },
            ),
            Self::Wheel => ("wheel", "Mouse wheel", ""),
            Self::Touchpad => ("touchpad", "Touchpad", ""),
        }
    }

    fn choices(self) -> Vec<Choice> {
        let one = |label: &'static str| Choice::new(label);
        match self {
            Self::Quality => Quality::ALL.map(|it| one(it.label()).does(it.tip())).into(),
            Self::NetworkLimit => Data::ALL.map(|it| one(it.label())).into(),
            Self::Clipboard => Clipboard::ALL
                .map(|it| one(it.label()).does(it.tip()))
                .into(),
            Self::SystemKeys => SYSTEM_KEYS.map(|(_, name)| one(name)).into(),
            Self::Wheel | Self::Touchpad => {
                let lines = SPEEDS.into_iter().chain([REVERSED]);
                lines.map(|(name, does)| one(name).does(does)).collect()
            }
        }
    }

    /// Which of them is the chosen one.
    fn chosen(self, mac: &Mac) -> Option<usize> {
        let speed = |scrolling: Scrolling| {
            Scrolling::SPEEDS
                .iter()
                .position(|one| *one == scrolling.speed)
        };
        match self {
            Self::Quality => Quality::ALL.iter().position(|one| *one == mac.quality()),
            Self::NetworkLimit => Data::ALL.iter().position(|one| *one == mac.data),
            Self::Clipboard => Clipboard::ALL
                .iter()
                .position(|one| one.same_ways(&mac.clipboard)),
            Self::SystemKeys => {
                let mut all = SYSTEM_KEYS.iter();
                all.position(|(one, _)| *one == mac.keys.system)
            }
            Self::Wheel => speed(mac.keys.wheel),
            Self::Touchpad => speed(mac.keys.touchpad),
        }
    }

    /// The scrolling that this one is about.
    fn scrolling(self, mac: &Mac) -> Option<Scrolling> {
        match self {
            Self::Wheel => Some(mac.keys.wheel),
            Self::Touchpad => Some(mac.keys.touchpad),
            _ => None,
        }
    }

    /// Whether the line at this index has a tick.
    fn is_on(self, index: usize, mac: &Mac) -> bool {
        match self.scrolling(mac) {
            Some(scrolling) if index == SPEEDS.len() => scrolling.reverse,
            _ => self.chosen(mac) == Some(index),
        }
    }

    fn choose(self, index: usize, mac: &mut Mac) {
        let scroll = |scrolling: &mut Scrolling| match Scrolling::SPEEDS.get(index) {
            Some(speed) => scrolling.speed = *speed,
            None => scrolling.reverse = !scrolling.reverse,
        };
        match self {
            Self::Quality => mac.use_quality(Quality::ALL[index]),
            Self::NetworkLimit => mac.data = Data::ALL[index],
            Self::Clipboard => {
                let ways = &Clipboard::ALL[index];
                (mac.clipboard.to_mac, mac.clipboard.from_mac) = (ways.to_mac, ways.from_mac);
            }
            Self::SystemKeys => mac.keys.system = SYSTEM_KEYS[index].0,
            Self::Wheel => scroll(&mut mac.keys.wheel),
            Self::Touchpad => scroll(&mut mac.keys.touchpad),
        }
    }
}

/// A drop-down that is open: its button, and whether that is in the sheet.
#[derive(Clone, Copy)]
struct Beside {
    button: Bounds<Pixels>,
    in_sheet: bool,
}

impl Home {
    /// The quality in the start window.
    pub(super) fn quality_button(&self, now: &Now, idle: bool, cx: &mut Context<Self>) -> Div {
        let palette = &now.palette;
        let (is_open, button) = self.opener(Pick::Quality, palette, cx);
        let (_, name, _) = Pick::Quality.says();
        let value = self.mac.quality().label();
        let button = button
            .raised(palette)
            .h(px(TALL))
            // For the longest name, so that nothing beside it moves.
            .w(px(176.0))
            .pl(px(12.0))
            .pr(px(10.0))
            .gap(px(8.0))
            .whitespace_nowrap()
            .child(div().text_color(palette.dim).child(name))
            .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(value))
            .arrow(16.0, is_open)
            .possible(idle);
        self.openers.note(Pick::Quality.says().0, is_open, button)
    }

    /// A line of the sheet: the name, and the chosen one.
    pub(super) fn pick_row(&self, pick: Pick, now: &Now, cx: &mut Context<Self>) -> Div {
        let palette = &now.palette;
        let (id, name, does) = pick.says();
        let (value, tip) = self.picked(pick);
        let (name, value) = (div().child(name), div().child(value));
        let does = if does.is_empty() { tip } else { does.into() };
        let (is_open, button) = self.opener(pick, palette, cx);
        let button = drop_down::pick_row(button, name, value, is_open, palette).hint(does, "");
        self.openers.note(id, is_open, button)
    }

    /// The name of what is chosen, and what it does.
    fn picked(&self, pick: Pick) -> (SharedString, SharedString) {
        let chosen = pick.chosen(&self.mac);
        let chosen = chosen.map(|index| pick.choices().swap_remove(index));
        let (mut label, does) = chosen.map_or_else(Default::default, |one| (one.label, one.does));
        if let Some(scrolling) = pick.scrolling(&self.mac) {
            label = scrolled(scrolling, label);
        }
        (label, does)
    }

    /// What opens the choices, without a look yet, and whether they are open.
    fn opener(&self, pick: Pick, palette: &Palette, cx: &mut Context<Self>) -> (bool, Press) {
        let (id, name, _) = pick.says();
        let is_open = self.popover == Some(Popover::Pick(pick));
        let button = press(id, format!("{name}: {}", self.picked(pick).0), palette)
            .aria_expanded(is_open)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_popover(Popover::Pick(pick), window, cx);
            }));
        (is_open, button)
    }

    /// Opens what can be done with the Mac as a whole.
    pub(super) fn more_button(&self, palette: &Palette, cx: &mut Context<Self>) -> Div {
        let is_open = self.popover == Some(Popover::More);
        let button = press(MORE, "More: duplicate, share or delete", palette)
            .aria_expanded(is_open)
            .h(px(TALL))
            .px(px(12.0))
            .gap(px(8.0))
            .font_weight(FontWeight::MEDIUM)
            .child("More")
            .arrow(16.0, is_open)
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_popover(Popover::More, window, cx);
            }));
        self.openers.note(MORE, is_open, button)
    }

    /// The drop-downs that are open or on their way out.
    pub(super) fn menus(
        &self,
        now: &Now,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = &now.palette;
        let mut menus = Vec::new();
        let inside = frame::origin(window);
        let beside = |id, popover| {
            (self.popover == Some(popover)).then(|| Beside {
                // Measured in the window, and drawn inside its frame.
                button: {
                    let at = self.openers.place(id);
                    Bounds::new(at.origin - inside, at.size)
                },
                in_sheet: self.all,
            })
        };
        for pick in Pick::ALL {
            let (id, name, _) = pick.says();
            let is_open = beside(id, Popover::Pick(pick));
            let Some(stay) = stay(under(&id.into(), "menu"), is_open, window, cx) else {
                continue;
            };
            let choices = pick.choices().into_iter().enumerate();
            let items = choices.map(|(index, choice)| {
                let is_on = pick.is_on(index, &self.mac);
                // The direction is no speed, so it stands apart from those.
                let apart = pick.scrolling(&self.mac).is_some() && index == SPEEDS.len();
                drop_down::line(choice, Some(is_on), palette)
                    .when(apart, |line| line.mt(px(GAP)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_popover(window, cx);
                        this.pick(pick, index, cx);
                    }))
            });
            let Beside { button, in_sheet } = stay.what;
            // They open upwards, as there is always room above.
            let above = now.view.1 - f32::from(button.top()) + AWAY;
            let menu = menu(name, items.collect(), palette).bottom(px(above));
            let menu = match in_sheet {
                true => menu.right(drop_down::from_right(button, now.view.0)),
                false => menu.left(button.left()),
            };
            let menu = opens(&stay, From::Below, menu);
            menus.push(self.keeps_focus(under(&id.into(), "focus"), menu));
        }
        let more = stay("more-menu", beside(MORE, Popover::More), window, cx);
        menus.extend(more.map(|stay| {
            let button = stay.what.button;
            let menu = menu("More", self.actions(palette, cx).into(), palette)
                .top(button.bottom() + px(AWAY))
                .right(px(now.view.0) - button.right());
            self.keeps_focus("more-focus", opens(&stay, From::Above, menu))
        }));
        menus
    }

    /// What can be done with the Mac as a whole.
    fn actions(&self, palette: &Palette, cx: &mut Context<Self>) -> [Press; 3] {
        let action = |name: &'static str, path| action(name, palette).icon(path, 20.0).child(name);
        // Each closes the drop-down first, so that the keyboard is back at its button.
        [
            action("Duplicate", icons::COPY).on_click(cx.listener(|this, _, window, cx| {
                this.close_popover(window, cx);
                this.duplicate(window, cx);
            })),
            action("Share", icons::SHARE).on_click(cx.listener(|this, _, window, cx| {
                this.close_popover(window, cx);
                this.open_share(window, cx);
            })),
            action("Delete", icons::DELETE)
                .ink(palette.danger)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_popover(window, cx);
                    this.ask_to_delete(window, cx);
                })),
        ]
    }

    fn pick(&mut self, pick: Pick, index: usize, cx: &mut Context<Self>) {
        match pick {
            // The screens may have to change with it, which it then says.
            Pick::Quality => self.set_quality(Quality::ALL[index], cx),
            _ => self.change(cx, |mac| pick.choose(index, mac)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_picked_is_the_chosen_one_and_changes_nothing_else() {
        for pick in Pick::ALL {
            for index in 0..pick.choices().len() {
                let mut mac = Mac::default();
                pick.choose(index, &mut mac);
                assert!(pick.is_on(index, &mac), "{pick:?} {index}");
                for other in Pick::ALL.into_iter().filter(|other| *other != pick) {
                    let was = other.chosen(&Mac::default());
                    assert_eq!(other.chosen(&mac), was, "{pick:?} {other:?}");
                }
            }
        }
    }

    #[test]
    fn a_speed_and_the_direction_are_chosen_each_on_its_own() {
        let mut mac = Mac::default();
        let line = |name: &str| {
            let lines = Pick::Wheel.choices();
            lines.iter().position(|one| one.label == name).unwrap()
        };
        Pick::Wheel.choose(line("Reversed"), &mut mac);
        Pick::Wheel.choose(line("50%"), &mut mac);
        assert_eq!(mac.keys.wheel.apply(2.0), -1.0);
        assert_eq!(mac.keys.touchpad, Scrolling::default());
        assert!(Pick::Wheel.is_on(line("50%"), &mac));
        assert!(Pick::Wheel.is_on(line("Reversed"), &mac));
        let says = |mac: &Mac| scrolled(mac.keys.wheel, "50%".into());
        assert_eq!(says(&mac), "50%, reversed");
        Pick::Wheel.choose(line("Reversed"), &mut mac);
        assert_eq!(mac.keys.wheel.apply(2.0), 1.0);
        assert!(!Pick::Wheel.is_on(line("Reversed"), &mac));
    }

    #[test]
    fn every_way_to_share_text_has_a_name() {
        for (first, second) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut mac = Mac::default();
            (mac.clipboard.to_mac, mac.clipboard.from_mac) = (first, second);
            // Pictures have a switch of their own, which choosing a way leaves on.
            mac.clipboard.pictures = true;
            let name = |pick: Pick| pick.choices().swap_remove(pick.chosen(&mac).unwrap()).label;
            let clipboard = match (first, second) {
                (true, true) => "Both ways",
                (true, false) => "To the Mac",
                (false, true) => "From the Mac",
                (false, false) => "Not shared",
            };
            assert_eq!(name(Pick::Clipboard), clipboard);
            let mut chosen = mac.clone();
            Pick::Clipboard.choose(Pick::Clipboard.chosen(&mac).unwrap(), &mut chosen);
            assert!(chosen.clipboard.pictures);
        }
    }

    /// The names are in the order of the speeds that they stand for.
    #[test]
    fn every_speed_has_a_name() {
        for (speed, (name, _)) in Scrolling::SPEEDS.into_iter().zip(SPEEDS) {
            let says = match speed {
                Scrolling::NORMAL => "Normal".into(),
                _ => format!("{speed}%"),
            };
            assert_eq!(name, says);
        }
    }
}
