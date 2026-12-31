//! Which display server to ask GPUI for on Linux. GPUI ends with a panic if the one it
//! takes does not answer, so it is tried first, and only what surely cannot work is left
//! out.

use std::ffi::OsString;
use std::os::linux::net::SocketAddrExt as _;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};

/// Where X servers of this computer listen.
const X_SOCKETS: &str = "/tmp/.X11-unix";

/// What the environment says of the display servers.
#[derive(Default)]
pub struct Environment {
    wayland_display: Option<OsString>,
    /// A connection that is open already was handed down.
    wayland_socket: bool,
    runtime_dir: Option<OsString>,
    x_display: Option<OsString>,
}

impl Environment {
    /// Read without taking anything from it.
    pub fn here() -> Self {
        let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        Self {
            wayland_display: set("WAYLAND_DISPLAY"),
            wayland_socket: set("WAYLAND_SOCKET").is_some(),
            runtime_dir: set("XDG_RUNTIME_DIR"),
            x_display: set("DISPLAY"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Open {
    /// GPUI may choose, and takes Wayland if it is named.
    Either,
    /// Only X11. Wayland is named but did not answer, if `silent`.
    X11 { silent: bool },
    /// There is nothing to open a window on.
    Nothing,
}

pub fn choose(environment: &Environment, force_x11: bool) -> Open {
    choose_in(environment, force_x11, Path::new(X_SOCKETS))
}

fn choose_in(environment: &Environment, force_x11: bool, x_sockets: &Path) -> Open {
    let wayland = environment.wayland_display.as_ref().filter(|_| !force_x11);
    if let Some(name) = wayland
        && (environment.wayland_socket || wayland_answers(name, environment))
    {
        return Open::Either;
    }
    match &environment.x_display {
        Some(display) if x_may_answer(display, x_sockets) => Open::X11 {
            silent: wayland.is_some(),
        },
        _ => Open::Nothing,
    }
}

/// Found as `libwayland` finds it: by its whole path, or beside the session's others.
fn wayland_answers(name: &OsString, environment: &Environment) -> bool {
    let name = PathBuf::from(name);
    let path = match (name.is_absolute(), &environment.runtime_dir) {
        (true, _) => name,
        (false, Some(folder)) => Path::new(folder).join(name),
        (false, None) => return false,
    };
    UnixStream::connect(path).is_ok()
}

/// A display of this computer is `:0` or `unix:0`, maybe with a screen. Any other may be
/// across the network, which only the X library can try.
fn x_may_answer(display: &OsString, sockets: &Path) -> bool {
    let number = display.to_str().and_then(|display| {
        let (host, rest) = display.rsplit_once(':')?;
        let number = rest.split('.').next()?.parse::<u32>().ok()?;
        matches!(host, "" | "unix").then_some(number)
    });
    let Some(number) = number else {
        return true;
    };
    let path = sockets.join(format!("X{number}"));
    // The X library tries the name without a file first.
    let name = SocketAddr::from_abstract_name(path.as_os_str().as_encoded_bytes());
    name.is_ok_and(|name| UnixStream::connect_addr(&name).is_ok())
        || UnixStream::connect(path).is_ok()
}

#[cfg(test)]
mod tests;
