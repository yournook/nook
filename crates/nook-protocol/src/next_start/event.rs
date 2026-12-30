//! What is recorded about a start that did not come about.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::next_start::StartReason;

/// The data of [`Event::StartFailed`](crate::event::Event::StartFailed). Nook could not start a
/// task by itself when it was due. The user has to know why, and Nook tries again for as long as
/// the task stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartFailed {
    /// Why it was to start.
    pub why: StartReason,
    /// What went wrong.
    pub detail: String,
}

impl fmt::Display for StartFailed {
    /// For a person: `no retry yet: the worktree is gone`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no {} yet: {}", self.why.describe(), self.detail)
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::StartFailed;
    use crate::event::Event;
    use crate::next_start::StartReason;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn sample_start_failed() -> StartFailed {
        StartFailed {
            why: StartReason::AutoRetry,
            detail: "the worktree is gone".to_owned(),
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![sample_recorded(
            34,
            Event::StartFailed(sample_start_failed()),
        )]
    }
}
