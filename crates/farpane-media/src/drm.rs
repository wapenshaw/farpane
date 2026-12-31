//! This PC's graphics adapters as Linux lists them, one for each render node.

use std::fs;
use std::path::{Path, PathBuf};

use crate::Adapter;
use crate::ffmpeg::{AMD, INTEL, NVIDIA};

/// The names of all cards on PCI, where Fedora, Debian and what is made from them keep it.
const NAMES: [&str; 2] = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"];

/// A render node, which is what VA-API opens, and the card behind it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Node {
    pub(crate) path: PathBuf,
    pub(crate) vendor: u32,
    device: u32,
}

impl Node {
    /// Only the maker is known on a PC without the list of names.
    pub(crate) fn adapter(&self) -> Adapter {
        let maker = match self.vendor {
            INTEL => "Intel",
            AMD => "AMD",
            NVIDIA => "NVIDIA",
            _ => "Other",
        };
        let names = NAMES.iter().find_map(|path| fs::read(path).ok());
        let names = names.unwrap_or_default();
        let model = model(&String::from_utf8_lossy(&names), self.vendor, self.device);
        Adapter {
            vendor: self.vendor,
            name: format!("{maker} {}", model.as_deref().unwrap_or("graphics")),
        }
    }
}

/// What a card is sold as, such as "Quadro P620", in a list of names. It has a line for
/// each vendor and below that one for each of its devices, which starts with a tab.
fn model(names: &str, vendor: u32, device: u32) -> Option<String> {
    let (vendor, device) = (format!("{vendor:04x}  "), format!("\t{device:04x}  "));
    let mut lines = names.lines().skip_while(|line| !line.starts_with(&vendor));
    lines.next()?;
    let line = lines
        .take_while(|line| line.starts_with(['\t', '#']))
        .find_map(|line| line.strip_prefix(&device))?;
    // The chip comes first: "GP107GLM [Quadro P620]".
    let sold_as = line
        .split_once('[')
        .and_then(|(_, name)| name.split_once(']'));
    Some(sold_as.map_or(line, |(name, _)| name).trim().into())
}

pub(crate) fn nodes() -> Vec<Node> {
    nodes_in(Path::new("/sys/class/drm"), Path::new("/dev/dri"))
}

/// The nodes that `class` lists, in their order, as files in `devices`.
fn nodes_in(class: &Path, devices: &Path) -> Vec<Node> {
    let Ok(entries) = fs::read_dir(class) else {
        return Vec::new();
    };
    let mut nodes: Vec<(u32, Node)> = entries
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let number = name.strip_prefix("renderD")?.parse().ok()?;
            // A card that is not on PCI, as in some small computers, has no vendor.
            let id = |of: &str| {
                let id = fs::read_to_string(class.join(&name).join("device").join(of)).ok()?;
                u32::from_str_radix(id.trim().strip_prefix("0x")?, 16).ok()
            };
            let (vendor, device) = (id("vendor")?, id("device").unwrap_or_default());
            let path = devices.join(&name);
            Some((
                number,
                Node {
                    path,
                    vendor,
                    device,
                },
            ))
        })
        .collect();
    nodes.sort_by_key(|&(number, _)| number);
    nodes.into_iter().map(|(_, node)| node).collect()
}

/// Those that VA-API is for, the one to try first at the front: Intel's and then
/// AMD's. NVIDIA's cards have a route of their own.
pub(crate) fn for_vaapi(mut nodes: Vec<Node>) -> Vec<Node> {
    nodes.retain(|node| [INTEL, AMD].contains(&node.vendor));
    nodes.sort_by_key(|node| node.vendor != INTEL);
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_nodes_are_listed_in_order_and_vaapi_takes_intel_and_amd() {
        let class = std::env::temp_dir().join(format!("farpane-drm-{}", std::process::id()));
        for (name, vendor) in [
            ("renderD130", Some("0x8086\n")),
            ("renderD128", Some("0x10de\n")),
            ("renderD129", Some("0x1002\n")),
            ("renderD131", None),
            ("renderD132", Some("what\n")),
            ("card0", Some("0x8086\n")),
        ] {
            let device = class.join(name).join("device");
            fs::create_dir_all(&device).unwrap();
            if let Some(vendor) = vendor {
                fs::write(device.join("vendor"), vendor).unwrap();
            }
        }
        let found = nodes_in(&class, Path::new("/dev/dri"));
        fs::remove_dir_all(&class).unwrap();
        let listed = |nodes: &[Node]| -> Vec<(String, u32)> {
            let one = |node: &Node| (node.path.to_string_lossy().into_owned(), node.vendor);
            nodes.iter().map(one).collect()
        };
        let node = |number: u32, vendor| (format!("/dev/dri/renderD{number}"), vendor);
        assert_eq!(
            listed(&found),
            [node(128, NVIDIA), node(129, AMD), node(130, INTEL)]
        );
        assert_eq!(
            listed(&for_vaapi(found)),
            [node(130, INTEL), node(129, AMD)]
        );
    }

    #[test]
    fn a_card_is_called_what_it_is_sold_as() {
        let names = "# A list\n\
            1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\
            \t1cbd  Of another maker\n\
            10de  NVIDIA Corporation\n\
            \t1cbc  GP107GLM [Quadro P600 Mobile]\n\
            \t1cbd  GP107GLM [Quadro P620]\n\
            \t\t1028 097d  Of one PC\n\
            \t1cbe  GP107GL\n\
            8086  Intel Corporation\n\
            \t9bc4  CometLake-H GT2 [UHD Graphics]\n";
        let model = |vendor, device| model(names, vendor, device);
        assert_eq!(model(NVIDIA, 0x1cbd).unwrap(), "Quadro P620");
        assert_eq!(model(NVIDIA, 0x1cbe).unwrap(), "GP107GL");
        assert_eq!(model(INTEL, 0x9bc4).unwrap(), "UHD Graphics");
        assert_eq!(model(NVIDIA, 0x9bc4), None, "it is Intel's");
        assert_eq!(model(0x1234, 0x9bc4), None);
    }

    #[test]
    fn a_pc_without_render_nodes_has_no_adapters() {
        assert!(nodes_in(Path::new("/nowhere"), Path::new("/dev/dri")).is_empty());
    }
}
