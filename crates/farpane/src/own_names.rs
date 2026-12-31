//! The names of the user and of this computer, which no log and no report may have.

/// The name by which this computer is known, without a domain.
#[cfg(windows)]
pub fn computer() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

#[cfg(not(windows))]
pub fn computer() -> Option<String> {
    let file = |path| std::fs::read_to_string(path).ok();
    short_name([
        file("/proc/sys/kernel/hostname"),
        file("/etc/hostname"),
        std::env::var("HOSTNAME").ok(),
    ])
}

/// The first of them that is a name, without its domain.
#[cfg(not(windows))]
fn short_name(hosts: [Option<String>; 3]) -> Option<String> {
    let mut short = hosts.into_iter().flatten().map(|host| {
        let first = host.trim().split('.').next().unwrap_or_default();
        first.to_owned()
    });
    short.find(|name| !name.is_empty() && name != "localhost")
}

/// Each with what stands for it: "user", "PC" or, on Linux, "home".
#[cfg(windows)]
pub fn all() -> Vec<(&'static str, String)> {
    let named = |(of, kind)| Some((kind, std::env::var(of).ok()?));
    [("USERNAME", "user"), ("COMPUTERNAME", "PC")]
        .into_iter()
        .filter_map(named)
        .collect()
}

#[cfg(not(windows))]
pub fn all() -> Vec<(&'static str, String)> {
    let variable = |name| std::env::var(name).ok();
    let last = std::env::home_dir().and_then(|home| {
        let last = home.file_name()?.to_str()?;
        Some(last.to_owned())
    });
    let users = [variable("USER"), variable("LOGNAME"), last];
    let file = |path| std::fs::read_to_string(path).ok();
    let hosts = [
        file("/etc/hostname"),
        file("/proc/sys/kernel/hostname"),
        variable("HOSTNAME"),
    ];
    let mut names = names_of(users, hosts);
    // A path in the user's own folder says who they are, and may have it in another way
    // than by their name.
    let home = std::env::home_dir().filter(|home| home.file_name().is_some());
    let home = home.and_then(|home| Some(home.to_str()?.to_owned()));
    names.extend(home.map(|home| ("home", home)));
    names
}

#[cfg(not(windows))]
fn names_of(users: [Option<String>; 3], hosts: [Option<String>; 3]) -> Vec<(&'static str, String)> {
    let mut names: Vec<(&'static str, String)> = Vec::new();
    let mut add = |kind, name: &str| {
        let name = name.trim();
        // Every computer is that to itself, and hiding it would hide what an address is.
        let is_none = name.is_empty() || name.split('.').next() == Some("localhost");
        if !is_none && !names.iter().any(|(_, known)| known == name) {
            names.push((kind, name.to_owned()));
        }
    };
    for user in users.into_iter().flatten() {
        add("user", &user);
    }
    for host in hosts.into_iter().flatten() {
        // Also without the domain, as it is often written.
        add("PC", &host);
        add("PC", host.split('.').next().unwrap_or_default());
    }
    names
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn the_computer_is_the_first_name_it_has_without_its_domain() {
        let some = |text: &str| Some(text.to_owned());
        let hosts = [some("localhost\n"), some("box.lan\n"), some("other")];
        assert_eq!(short_name(hosts), some("box"));
        assert_eq!(short_name([None, some("\n"), None]), None);
    }

    #[test]
    fn every_way_to_name_the_user_and_the_computer_is_there_once() {
        let some = |text: &str| Some(text.to_owned());
        let names = names_of(
            [some("al"), some("al"), some("home-of-al")],
            [
                some("box.lan\n"),
                some("box"),
                some("localhost.localdomain"),
            ],
        );
        let expected = [
            ("user", "al"),
            ("user", "home-of-al"),
            ("PC", "box.lan"),
            ("PC", "box"),
        ];
        let expected = expected.map(|(kind, name)| (kind, name.to_owned()));
        assert_eq!(names, expected);
    }
}
