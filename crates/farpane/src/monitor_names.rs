//! The names a user gives the Mac's monitors. The Mac's messages say nothing
//! about what a monitor is, so these are the only names a monitor can have.

use farpane_session::Monitor;
use serde::{Deserialize, Serialize};

use crate::macs::Mac;

/// Longer names are cut to this many characters.
const MOST_CHARS: usize = 32;
/// A Mac has at most as many monitors as the layout allows.
const MOST_NAMES: usize = 25;

/// What the user called one monitor. It is kept with the Mac, also while the
/// monitor is off, and matched again by its ID, or its size, when it comes back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorName {
    pub id: u32,
    pub pixels: (u16, u16),
    pub name: String,
}

/// The name a user typed, trimmed and cut, or `None` if nothing is left.
pub fn clean(text: &str) -> Option<String> {
    let name: String = text.trim().chars().take(MOST_CHARS).collect();
    (!name.is_empty()).then_some(name)
}

/// Store the name of one monitor, or forget it when `text` is empty.
pub fn set(mac: &mut Mac, monitor: &Monitor, text: &str) {
    mac.monitor_names.retain(|saved| saved.id != monitor.id);
    if let Some(name) = clean(text) {
        mac.monitor_names.push(MonitorName {
            id: monitor.id,
            pixels: monitor.pixels,
            name,
        });
        mac.monitor_names.truncate(MOST_NAMES);
    }
}

/// The name the user gave each monitor, if any. A monitor is matched by its ID,
/// as its size can be changed. If its ID is new, it takes the name of the one monitor of its
/// size that is gone, when there is exactly one of each.
pub fn given(monitors: &[Monitor], saved: &[MonitorName]) -> Vec<Option<String>> {
    let exact = |monitor: &Monitor| saved.iter().find(|name| name.id == monitor.id);
    let mut found: Vec<Option<String>> = monitors
        .iter()
        .map(|monitor| exact(monitor).map(|name| name.name.clone()))
        .collect();
    let gone: Vec<&MonitorName> = saved
        .iter()
        .filter(|name| !monitors.iter().any(|monitor| monitor.id == name.id))
        .collect();
    for (at, monitor) in monitors.iter().enumerate() {
        if found[at].is_some() {
            continue;
        }
        let same_size_gone: Vec<&&MonitorName> = gone
            .iter()
            .filter(|name| name.pixels == monitor.pixels)
            .collect();
        let same_size_now = monitors
            .iter()
            .filter(|other| other.pixels == monitor.pixels)
            .count();
        if let ([name], 1) = (same_size_gone.as_slice(), same_size_now) {
            found[at] = Some(name.name.clone());
        }
    }
    found
}

/// What to call each monitor: the user's name, or else "Main", "Second",
/// "Third" and so on. The others are counted from left to right, named or not.
pub fn names(monitors: &[Monitor], saved: &[MonitorName]) -> Vec<String> {
    const COUNTED: [&str; 5] = ["Second", "Third", "Fourth", "Fifth", "Sixth"];
    let found = given(monitors, saved);
    let mut others = 0;
    monitors
        .iter()
        .zip(found)
        .map(|(monitor, given)| {
            let counted = if monitor.main {
                "Main".to_owned()
            } else {
                others += 1;
                match COUNTED.get(others - 1) {
                    Some(name) => (*name).to_owned(),
                    None => format!("Screen {}", others + 1),
                }
            };
            given.unwrap_or(counted)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: u32, pixels: (u16, u16), main: bool) -> Monitor {
        Monitor {
            id,
            main,
            origin: (0, 0),
            points: pixels,
            pixels,
        }
    }

    fn saved(id: u32, pixels: (u16, u16), name: &str) -> MonitorName {
        MonitorName {
            id,
            pixels,
            name: name.into(),
        }
    }

    #[test]
    fn unnamed_monitors_are_counted_beside_the_main_one() {
        let monitors = [
            monitor(1, (1920, 1080), false),
            monitor(3, (1920, 1080), true),
        ];
        assert_eq!(names(&monitors, &[]), ["Second", "Main"]);
    }

    #[test]
    fn a_name_replaces_the_default_and_keeps_the_count() {
        let monitors = [
            monitor(1, (1920, 1080), false),
            monitor(3, (2560, 1440), true),
            monitor(5, (1280, 800), false),
        ];
        let saved = [saved(1, (1920, 1080), "Built-in display")];
        assert_eq!(
            names(&monitors, &saved),
            ["Built-in display", "Main", "Third"]
        );
    }

    #[test]
    fn a_name_is_kept_for_a_monitor_that_is_off() {
        let saved = [saved(1, (1920, 1080), "Left")];
        let only_main = [monitor(3, (2560, 1440), true)];
        assert_eq!(given(&only_main, &saved), [None]);
        let back = [
            monitor(3, (2560, 1440), true),
            monitor(1, (1920, 1080), false),
        ];
        assert_eq!(given(&back, &saved), [None, Some("Left".into())]);
    }

    #[test]
    fn a_name_stays_when_the_size_of_its_monitor_changes() {
        let saved = [saved(1, (1920, 1080), "Left")];
        let larger = [monitor(1, (2560, 1440), false)];
        assert_eq!(given(&larger, &saved), [Some("Left".into())]);
    }

    #[test]
    fn a_monitor_with_a_new_id_takes_the_name_of_the_one_gone() {
        let saved = [saved(1, (1920, 1080), "Left")];
        let new_id = [monitor(7, (1920, 1080), false)];
        assert_eq!(given(&new_id, &saved), [Some("Left".into())]);
    }

    #[test]
    fn two_of_one_size_are_not_guessed() {
        let saved = [
            saved(1, (1920, 1080), "Left"),
            saved(2, (1920, 1080), "Right"),
        ];
        let new_ids = [
            monitor(7, (1920, 1080), false),
            monitor(8, (1920, 1080), false),
        ];
        assert_eq!(given(&new_ids, &saved), [None, None]);
    }

    #[test]
    fn setting_and_clearing_a_name() {
        let mut mac = Mac::default();
        let one = monitor(1, (1920, 1080), false);
        set(&mut mac, &one, "  Desk  ");
        assert_eq!(mac.monitor_names, [saved(1, (1920, 1080), "Desk")]);
        set(&mut mac, &one, "Desk two");
        assert_eq!(mac.monitor_names, [saved(1, (1920, 1080), "Desk two")]);
        set(&mut mac, &one, "   ");
        assert!(mac.monitor_names.is_empty());
    }

    #[test]
    fn a_long_name_is_cut() {
        let name = clean(&"x".repeat(100)).unwrap();
        assert_eq!(name.chars().count(), MOST_CHARS);
        assert_eq!(clean(" \t "), None);
    }
}
