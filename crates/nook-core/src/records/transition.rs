//! Changes of the state of a task as the daemon records them. The state machine is in
//! `nook-protocol`.

use std::path::Path;

use nook_protocol::event::StateChanged;

use crate::records::task::undelivered::is_in_doubt;

pub use nook_protocol::transition::*;

/// The `change`, after which nobody can say how far the agent came. `logs` is the directory
/// of its run.
pub(crate) fn out_of_sight(change: StateChanged, logs: &Path) -> StateChanged {
    StateChanged {
        agent_in_doubt: is_in_doubt(logs),
        ..change
    }
}

#[cfg(test)]
mod tests;
