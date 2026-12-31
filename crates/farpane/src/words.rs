//! The few words that differ between systems, where one of them would mislead on the
//! other. Nothing is decided by them.

/// What the user calls the system.
pub const SYSTEM: &str = if cfg!(windows) { "Windows" } else { "Linux" };
/// The look that goes with the system's.
pub const AS_SYSTEM: &str = if cfg!(windows) {
    "As Windows"
} else {
    "As the system"
};
/// Where the user can end a program that hangs.
pub const TASKS: &str = if cfg!(windows) {
    "Task Manager"
} else {
    "the system monitor"
};
/// What shows the folder of a file.
pub const FILE_MANAGER: &str = if cfg!(windows) {
    "Explorer"
} else {
    "The file manager"
};
/// The key beside Ctrl that has the system's logo.
pub const LOGO_KEY: &str = if cfg!(windows) {
    "Windows key"
} else {
    "Super key"
};
/// What a screenshot that could not be saved says.
pub const CANNOT_WRITE: &str = if cfg!(windows) {
    "Windows could not write the file"
} else {
    "the file could not be written"
};

/// What keeping this PC awake does. A Linux desktop is only asked for no screen saver,
/// and says itself whether that also keeps the PC from sleeping.
pub const KEEPS_AWAKE: &str = if cfg!(windows) {
    "No sleep and no screen saver while the Mac's window is visible"
} else {
    "No screen saver while the Mac's window is visible"
};
