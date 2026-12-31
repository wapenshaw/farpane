//! Tests that need a real Mac, called gates. Gate A ([`gate`]) signs in with SRP, turns on
//! encryption, receives a lossless frame and sends input. Gate B ([`gate_b`])
//! measures pushed updates and input while the screen scrolls. Gate C
//! ([`gate_c`]) asks the person using the Mac before showing their screen. Gate D
//! ([`gate_d`]) records High Performance video and sound. Gate E ([`gate_e`])
//! loses packets of that video on purpose. Gate F ([`gate_f`]) receives it without
//! being allowed through Windows Firewall. Gate G ([`gate_g`]) finds out whether the
//! Mac ignores input right after connecting, and what brings its pointer's shape
//! in Smooth. docs/TESTING.md has what they found.

#![forbid(unsafe_code)]

pub mod gate;
pub mod gate_b;
pub mod gate_c;
pub mod gate_d;
pub mod gate_e;
pub mod gate_f;
pub mod gate_g;
pub mod loss;
pub mod matroska;
pub mod receive;
mod updates;

pub use farpane_session::connect::Config;
