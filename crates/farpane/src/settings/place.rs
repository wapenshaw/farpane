//! Where the window was, for each Mac.

use serde::{Deserialize, Serialize};

/// Where the window was when it was not full screen, in points, so that it means
/// the same when a monitor's scaling changes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// Its top left corner.
    pub origin: (f32, f32),
    /// Its size.
    pub size: (f32, f32),
    /// A point on the monitor it was on last. Full screen opens there.
    pub monitor: (f32, f32),
}
