use std::fs;
use std::os::unix::net::UnixListener;

use super::*;

/// A folder for the sockets of one test, whose path is short enough for them.
struct Trial(PathBuf);

impl Trial {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("fp-{:x}", rand::random::<u64>()));
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn environment(&self, wayland: Option<&str>, x: Option<&str>) -> Environment {
        Environment {
            wayland_display: wayland.map(Into::into),
            wayland_socket: false,
            runtime_dir: Some(self.0.clone().into()),
            x_display: x.map(Into::into),
        }
    }

    fn chooses(&self, environment: &Environment, force_x11: bool) -> Open {
        choose_in(environment, force_x11, &self.0)
    }

    fn listens(&self, name: &str) -> UnixListener {
        UnixListener::bind(self.0.join(name)).unwrap()
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_wayland_compositor_that_answers_is_left_to_gpui() {
    let trial = Trial::new();
    let _compositor = trial.listens("wayland-7");
    let by_name = trial.environment(Some("wayland-7"), None);
    assert_eq!(trial.chooses(&by_name, false), Open::Either);
    let path = trial.0.join("wayland-7");
    let mut by_path = trial.environment(path.to_str(), None);
    by_path.runtime_dir = None;
    assert_eq!(trial.chooses(&by_path, false), Open::Either);
}

#[test]
fn x11_is_asked_for_when_wayland_does_not_answer() {
    let trial = Trial::new();
    let _server = trial.listens("X3");
    // A socket that was left behind, and one that never was.
    drop(trial.listens("wayland-1"));
    for name in ["wayland-1", "wayland-2"] {
        let environment = trial.environment(Some(name), Some(":3.0"));
        assert_eq!(
            trial.chooses(&environment, false),
            Open::X11 { silent: true }
        );
    }
    let without = trial.environment(None, Some("unix:3"));
    assert_eq!(trial.chooses(&without, false), Open::X11 { silent: false });
}

#[test]
fn nothing_is_opened_when_neither_answers() {
    let trial = Trial::new();
    for environment in [
        trial.environment(None, None),
        trial.environment(Some("wayland-1"), None),
        trial.environment(Some("wayland-1"), Some(":4")),
    ] {
        assert_eq!(trial.chooses(&environment, false), Open::Nothing);
    }
}

#[test]
fn x11_that_is_forced_needs_an_x_server_whatever_wayland_does() {
    let trial = Trial::new();
    let _compositor = trial.listens("wayland-7");
    let environment = trial.environment(Some("wayland-7"), Some(":5"));
    assert_eq!(trial.chooses(&environment, true), Open::Nothing);
    let _server = trial.listens("X5");
    assert_eq!(
        trial.chooses(&environment, true),
        Open::X11 { silent: false }
    );
}

#[test]
fn a_connection_handed_down_and_a_display_elsewhere_are_taken_on_trust() {
    let trial = Trial::new();
    let mut handed = trial.environment(Some("wayland-1"), None);
    handed.wayland_socket = true;
    assert_eq!(trial.chooses(&handed, false), Open::Either);
    let far = trial.environment(None, Some("far.example:0"));
    assert_eq!(trial.chooses(&far, false), Open::X11 { silent: false });
}
