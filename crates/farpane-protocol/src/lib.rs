#![forbid(unsafe_code)]

//! Apple Screen Sharing (RFB 003.889) without any networking or UI.
//!
//! Callers move the bytes. This crate builds and parses messages, runs the SRP
//! arithmetic, seals and opens encrypted records and rebuilds frames.

pub mod adaptive;
pub mod cursor;
mod error;
pub mod files;
pub mod frame;
pub mod groups;
pub mod media;
pub mod messages;
pub mod pasteboard;
pub mod record;
pub mod signin;
pub mod srp;
mod wire;

pub use error::Error;
pub use wire::{read_array, skip};

pub type Result<T, E = Error> = std::result::Result<T, E>;
