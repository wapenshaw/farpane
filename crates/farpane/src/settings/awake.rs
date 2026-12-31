//! Whether this PC stays awake while a session is visible.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Awake {
    /// Neither sleep nor the screen saver while the session is visible.
    pub keep: bool,
}

impl Default for Awake {
    fn default() -> Self {
        Self { keep: true }
    }
}
