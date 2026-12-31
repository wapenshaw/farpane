//! One connection to a Mac. [`Session`] runs it on threads of its own, says how
//! it is going through events, and keeps the picture in a [`screen::Screen`].

// What talks to Windows, a graphics card or FFmpeg is marked below, and nothing
// else may need `unsafe`.
#![deny(unsafe_code)]

pub mod address;
pub mod check;
mod closing;
pub mod connect;
mod ending;
pub mod flow;
mod hearing;
pub mod input;
mod limit;
mod mdns;
pub mod observed;
pub mod screen;
mod session;
pub mod stats;
pub mod still;
pub mod udp;
pub mod updates;
mod video;

pub use address::Address;
pub use closing::{close_in_background, wait_for_closes};
pub use ending::{Cause, Fault};
pub use farpane_media::{Chroma, Plan, Route};
pub use farpane_protocol::cursor::Cursor;
pub use farpane_protocol::messages::VirtualDisplay;
pub use farpane_protocol::pasteboard::{MOST_PICTURE, MOST_TEXT, Picture};
pub use input::Input;
pub use observed::{Observed, SoundSeen, VideoSeen};
pub use session::{
    Event, Files, HOLD_INTERVAL, IGNORES_INPUT, Login, Mode, Monitor, Options, Place, Session,
    Stage, Text,
};
pub use video::{NoSound, decoders, decoders_generation, decodes, ffmpeg, sound_possible};
