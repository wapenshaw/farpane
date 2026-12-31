//! Shows the Mac's picture in a GPUI window.

// What talks to Windows and the graphics card is marked below, and nothing else may
// need `unsafe`.
#![deny(unsafe_code)]

#[cfg(windows)]
#[allow(unsafe_code)]
pub mod layer;
pub mod tiles;
pub mod video;
pub mod view;
