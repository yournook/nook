//! The state machine itself is in `nook-protocol`.

use std::path::Path;

use nook_protocol::event::StateChanged;

use crate::records::task::undelivered::is_in_doubt;

pub use nook_protocol::transition::*;

/// The `change`, after which nobody can say how far the agent came.
pub(crate) fn out_of_sight(change: StateChanged, logs: &Path) -> StateChanged {
    StateChanged {
        agent_in_doubt: is_in_doubt(logs),
        ..change
    }
}
