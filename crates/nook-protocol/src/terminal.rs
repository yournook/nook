//! The size of the terminal of an interactive agent, and what clients send to it.

use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};

pub(crate) mod protocol;

/// The size of a terminal in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    /// The number of rows.
    pub rows: NonZeroU16,
    /// The number of columns.
    pub cols: NonZeroU16,
}

impl TerminalSize {
    /// The usual size of a terminal, for one whose size is not known.
    pub const DEFAULT: Self = Self {
        rows: NonZeroU16::new(24).unwrap(),
        cols: NonZeroU16::new(80).unwrap(),
    };
}
