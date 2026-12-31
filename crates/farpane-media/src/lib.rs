//! Decodes the Mac's video and sound with FFmpeg's libraries, which are loaded
//! when a session needs them, and plays the sound.

// What talks to Windows, a graphics card, FFmpeg or ALSA is marked below, and nothing
// else may need `unsafe`.
#![deny(unsafe_code)]

#[cfg(target_os = "linux")]
mod drm;
#[allow(unsafe_code)]
mod ffmpeg;
mod layout;
mod playback;
#[cfg_attr(target_os = "linux", path = "linux_speaker.rs")]
#[allow(unsafe_code)]
mod speaker;

pub use ffmpeg::{
    Adapter, Chroma, FFmpeg, Plan, Route, Sound, Video, VideoFrame, adapter_index, adapters,
};
pub use speaker::Speaker;
