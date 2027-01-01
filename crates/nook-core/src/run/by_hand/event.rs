use crate::records::task::history::History;

pub use nook_protocol::by_hand::event::*;

pub(crate) fn is_known(found: &CommitsFound, history: &History) -> bool {
    found.by_hand.as_deref() == history.by_hand.as_ref() && found.kept == history.commits_by_hand
}
