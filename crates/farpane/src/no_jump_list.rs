//! Linux desktops have no list of a program's saved Macs that it could fill in, so there
//! is none. The Windows side is in `jump_list.rs`.

use async_channel::Receiver;

use crate::macs::Mac;

pub struct JumpList;

impl JumpList {
    /// Nothing is ever taken off a list that is not there.
    pub fn new() -> (Self, Receiver<String>) {
        (Self, async_channel::bounded(1).1)
    }

    pub fn show(&mut self, _: &[Mac]) {}

    pub fn connected(&mut self, _: &str, _: &[Mac]) {}
}
