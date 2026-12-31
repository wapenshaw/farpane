//! What `windows_keys.rs` has that Linux has not: no hook takes keys there. Wayland is
//! asked to leave them to the window instead (`desktop/grab.rs`).

#![allow(dead_code, reason = "no key is ever taken, so none is ever made")]

use std::sync::Arc;

use crate::settings::keys::SystemKeys;

#[derive(Debug, Clone, Copy)]
pub enum Key {
    Windows,
    AltTab,
}

#[derive(Debug, Clone, Copy)]
pub struct Event {
    pub key: Key,
    pub down: bool,
}

#[derive(Default)]
pub struct Shared;

impl Shared {
    pub fn release(&self) {}

    pub fn is_current(&self, _: Event) -> bool {
        false
    }

    #[must_use]
    pub fn update(&self, _: SystemKeys, _: bool, _: bool, _: bool) -> bool {
        false
    }
}

pub enum Hook {}

impl Hook {
    pub fn install(_: (), _: Arc<Shared>, _: async_channel::Sender<Event>) -> anyhow::Result<Self> {
        anyhow::bail!("not on this system")
    }
}
