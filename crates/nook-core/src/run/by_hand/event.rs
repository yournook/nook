//! Recording the commits that the branch of a task got outside of its runs in the event store.

use crate::records::task::history::History;

pub use nook_protocol::by_hand::event::*;

/// Whether the `history` says the same as `found` already.
pub(crate) fn is_known(found: &CommitsFound, history: &History) -> bool {
    found.by_hand.as_deref() == history.by_hand.as_ref() && found.kept == history.commits_by_hand
}
