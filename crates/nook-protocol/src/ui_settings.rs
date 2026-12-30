//! What a person can choose for the screen. The old place of these settings, which `nook-core`
//! reads, has the same tables and keys as the file for them, which `nook-tui` reads.

use std::collections::BTreeMap;
use std::fmt;

/// How a person reads the path of the file.
pub const UI_FILE: &str = "~/.nook/ui.toml";
/// The same for the old place of the settings.
pub const OLD_FILE: &str = "~/.nook/nook.toml";

/// One setting. Each is on until somebody turns it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Setting {
    /// Whether a task that needs the user sends a desktop notification.
    Desktop,
    /// Whether it rings the bell of the terminal.
    Sound,
    /// Whether text that is selected with the mouse is copied. Without it, nothing is
    /// selected, and the clipboard is never written, also not for an agent.
    Copy,
    /// Whether the mark of what nook runs turns. Without it, the mark stands still.
    Motion,
    /// Whether the last row of the screen lists keys.
    Hints,
}

impl Setting {
    pub const ALL: [Self; 5] = [
        Self::Desktop,
        Self::Sound,
        Self::Copy,
        Self::Motion,
        Self::Hints,
    ];

    /// Those that `~/.nook/nook.toml` can still have.
    pub const IN_THE_OLD_PLACE: [Self; 4] = [Self::Desktop, Self::Sound, Self::Copy, Self::Motion];

    /// Its table and its key.
    #[must_use]
    pub fn name(self) -> (&'static str, &'static str) {
        match self {
            Self::Desktop => ("notify", "desktop"),
            Self::Sound => ("notify", "sound"),
            Self::Copy => ("clipboard", "copy"),
            Self::Motion => ("screen", "motion"),
            Self::Hints => ("screen", "hints"),
        }
    }
}

impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (table, key) = self.name();
        write!(f, "{table}.{key}")
    }
}

/// The tables of the file.
pub const TABLES: [&str; 3] = ["notify", "clipboard", "screen"];

/// The settings in `~/.nook/nook.toml`, or why nobody knows them.
pub type OldPlace = Result<BTreeMap<Setting, bool>, String>;
