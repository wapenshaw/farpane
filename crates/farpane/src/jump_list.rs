//! The Macs in the list that Windows shows for a right-click on Farpane's icon in the
//! taskbar. A click there starts Farpane with `--connect`.
//!
//! Windows keeps the list by the program's path. It holds the name and the ID of each
//! Mac, and neither its address nor its user.

use std::sync::mpsc;
use std::thread;

use async_channel::Receiver;
use windows::Win32::Foundation::{E_ACCESSDENIED, PROPERTYKEY};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface as _, Result};

use crate::macs::Mac;
use crate::user_folders;

/// What a shortcut is called.
const TITLE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9),
    pid: 2,
};
/// What comes before a Mac's ID on the command line.
const CONNECT: &str = "--connect ";
/// Stands for a Mac without a name, as anyone who sees the taskbar could read its address.
const UNNAMED: &str = "Unnamed Mac";
/// Longer than any command line that Farpane puts in the list.
const MOST_UNITS: usize = 1024;

/// A Mac in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    id: String,
    title: String,
}

/// The Macs that were connected before, the last one first.
fn entries(macs: &[Mac]) -> Vec<Entry> {
    // Windows shows the arguments nowhere, but takes them apart again.
    let plain = |id: &str| id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let mut macs: Vec<_> = macs
        .iter()
        .filter(|mac| mac.last_connected.is_some() && !mac.unlisted)
        .filter(|mac| !mac.id.is_empty() && plain(&mac.id))
        .collect();
    macs.sort_by_key(|mac| std::cmp::Reverse(mac.last_connected));
    let entry = |mac: &Mac| Entry {
        id: mac.id.clone(),
        title: mac.given_name().unwrap_or(UNNAMED).to_owned(),
    };
    macs.into_iter().map(entry).collect()
}

/// What the list is to have, and the ID of a Mac that was connected just now.
type Wanted = (Vec<Entry>, Option<String>);

/// Keeps the list as the saved Macs are, on a thread of its own, as Windows may take
/// its time.
pub struct JumpList {
    wanted: mpsc::Sender<Wanted>,
    last: Option<Vec<Entry>>,
}

impl JumpList {
    /// Also the IDs of the Macs that the user removes from the list.
    pub fn new() -> (Self, Receiver<String>) {
        let (wanted, wants) = mpsc::channel::<Wanted>();
        let (removed, removals) = async_channel::unbounded();
        thread::spawn(move || {
            // SAFETY: Undone below, on the same thread.
            let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            while let Ok((entries, connected)) = wants.recv() {
                match write_again(&entries, connected.as_deref(), write) {
                    Ok(ids) => {
                        for id in ids {
                            let _ = removed.try_send(id);
                        }
                    }
                    Err(error) => log::warn!("the taskbar's list was not changed: {error}"),
                }
            }
            if com.is_ok() {
                // SAFETY: Nothing made with COM is left on this thread.
                unsafe { CoUninitialize() };
            }
        });
        (Self { wanted, last: None }, removals)
    }

    /// Have the list show these Macs, if it does not yet.
    pub fn show(&mut self, macs: &[Mac]) {
        let entries = entries(macs);
        if self.last.as_ref() != Some(&entries) {
            let _ = self.wanted.send((entries.clone(), None));
            self.last = Some(entries);
        }
    }

    /// The same once this Mac was connected, which brings it back if the user had
    /// removed it from the list.
    pub fn connected(&mut self, id: &str, macs: &[Mac]) {
        let entries = entries(macs);
        let _ = self.wanted.send((entries.clone(), Some(id.to_owned())));
        self.last = Some(entries);
    }
}

/// Writes once more if the first time only told that `connected` was removed before.
/// It is not among those that are returned then.
fn write_again(
    entries: &[Entry],
    connected: Option<&str>,
    mut write: impl FnMut(&[Entry]) -> Result<Vec<String>>,
) -> Result<Vec<String>> {
    let mut removed = write(entries)?;
    let before = removed.len();
    removed.retain(|id| Some(id.as_str()) != connected);
    if removed.len() < before {
        let kept: Vec<_> = entries
            .iter()
            .filter(|entry| !removed.contains(&entry.id))
            .cloned()
            .collect();
        write(&kept)?;
    }
    Ok(removed)
}

/// Puts these in the list, and returns the IDs of those that the user removed. Windows
/// takes none of them again until the list was written once without.
fn write(entries: &[Entry]) -> Result<Vec<String>> {
    let own = std::env::current_exe().unwrap_or_default();
    // Only the program itself has an icon.
    let icon = HSTRING::from(own.as_os_str());
    let alias = user_folders::package().and_then(|package| user_folders::alias(&package).ok());
    let program = HSTRING::from(alias.unwrap_or(own).as_os_str());
    // SAFETY: COM is set up on this thread, and every pointer is to a local that
    // outlives its call.
    unsafe {
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let mut slots = 0;
        let gone: IObjectArray = list.BeginList(&mut slots)?;
        let mut removed = Vec::new();
        for at in 0..gone.GetCount()? {
            let Ok(link) = gone.GetAt::<IShellLinkW>(at) else {
                continue;
            };
            let mut units = [0; MOST_UNITS];
            link.GetArguments(&mut units)?;
            let end = units.iter().position(|unit| *unit == 0).unwrap_or(0);
            let args = String::from_utf16_lossy(&units[..end]);
            removed.extend(args.strip_prefix(CONNECT).map(str::to_owned));
        }
        let links: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        let kept = entries.iter().filter(|entry| !removed.contains(&entry.id));
        for entry in kept.take(slots as usize) {
            links.AddObject(&link(&program, &icon, entry)?)?;
        }
        if links.GetCount()? > 0
            && let Err(error) = list.AppendCategory(&HSTRING::from("Macs"), &links)
        {
            // The user has Windows show no recent things. Then the list is empty.
            if error.code() != E_ACCESSDENIED {
                let _ = list.AbortList();
                return Err(error);
            }
        }
        list.CommitList()?;
        Ok(removed)
    }
}

/// A shortcut that connects to this Mac.
fn link(program: &HSTRING, icon: &HSTRING, entry: &Entry) -> Result<IShellLinkW> {
    // SAFETY: As in `write`.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(program)?;
        link.SetArguments(&HSTRING::from(format!("{CONNECT}{}", entry.id)))?;
        link.SetIconLocation(icon, 0)?;
        let store: IPropertyStore = link.cast()?;
        store.SetValue(&TITLE, &PROPVARIANT::from(entry.title.as_str()))?;
        store.Commit()?;
        Ok(link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_of_an_unnamed_mac_does_not_show_its_address() {
        let first = Mac {
            address: "192.0.2.44".into(),
            ..Mac::default()
        };
        let mut second = first.copy();
        second.address = "office.test".into();
        second.last_connected = Some(1);
        let list = entries(&[second]);
        assert_eq!(list.len(), 1);
        assert!(
            !list[0].title.contains(&first.address),
            "taskbar title {:?}",
            list[0].title
        );
    }

    #[test]
    fn a_mac_that_was_removed_comes_back_once_it_is_connected() {
        let entry = |id: &str| Entry {
            id: id.into(),
            title: id.into(),
        };
        let entries = [entry("a"), entry("b"), entry("c")];
        for (connected, writes) in [(Some("a"), 2), (Some("c"), 1), (None, 1)] {
            // As Windows does it: what was removed is told and left out once.
            let mut gone = vec!["a".to_owned(), "b".to_owned()];
            let mut shown = Vec::new();
            let write = |entries: &[Entry]| {
                let removed = std::mem::take(&mut gone);
                let kept = entries.iter().filter(|entry| !removed.contains(&entry.id));
                shown.push(kept.map(|entry| entry.id.clone()).collect::<Vec<_>>());
                Ok(removed)
            };
            let removed = write_again(&entries, connected, write).unwrap();
            assert_eq!(shown.len(), writes);
            let last = shown.last().unwrap();
            assert_eq!(last.contains(&"a".into()), connected == Some("a"));
            assert!(!last.contains(&"b".into()) && last.contains(&"c".into()));
            assert_eq!(removed.contains(&"a".into()), connected != Some("a"));
        }
    }

    #[test]
    fn the_list_has_the_macs_that_were_connected_the_last_one_first() {
        let mac = |id: &str, name: &str, last_connected| Mac {
            id: id.into(),
            name: name.into(),
            address: "studio.local".into(),
            last_connected,
            ..Mac::default()
        };
        let removed = Mac {
            unlisted: true,
            ..mac("d", "Removed", Some(9))
        };
        let macs = [
            mac("a1", "Lanaya", Some(5)),
            mac("b-2", "", Some(7)),
            Mac {
                address: "192.0.2.7".into(),
                ..mac("f", " \t", Some(6))
            },
            mac("c", "Never", None),
            removed,
            mac("e\" --stats", "Not ours", Some(8)),
        ];
        let listed = entries(&macs);
        let listed: Vec<_> = listed
            .iter()
            .map(|entry| (entry.id.as_str(), entry.title.as_str()))
            .collect();
        assert_eq!(listed, [("b-2", UNNAMED), ("f", UNNAMED), ("a1", "Lanaya")]);
    }
}
