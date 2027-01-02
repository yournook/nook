use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};

pub(crate) mod protocol;

/// What a person types to leave an agent, which is no message to it.
#[must_use]
pub fn is_farewell(line: &[u8]) -> bool {
    matches!(line.trim_ascii(), b"/exit" | b"/quit" | b"exit" | b"quit")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    pub rows: NonZeroU16,
    pub cols: NonZeroU16,
}

impl TerminalSize {
    /// For a terminal whose size is not known.
    pub const DEFAULT: Self = Self {
        rows: NonZeroU16::new(24).unwrap(),
        cols: NonZeroU16::new(80).unwrap(),
    };
}
