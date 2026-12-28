//! What is recorded about the commits that the branch of a task got outside of its runs.

use serde::{Deserialize, Serialize};

use super::ByHand;
#[cfg(doc)]
use crate::event::Event;

/// The data of [`Event::BranchLeft`], recorded when a run of the task is over. A commit that the
/// branch gets after that is not from the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchLeft {
    /// The commit of the branch at that time.
    pub commit: String,
    /// Whether nothing that a run of the task started ran anymore. If something did, or if Nook does
    /// not know it, that can have made a later commit.
    pub is_quiet: bool,
}

/// The data of [`Event::CommitsFound`], recorded when Nook finds other commits in the branch than
/// it found last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitsFound {
    /// `None` if the branch is where Nook recorded it again.
    pub by_hand: Option<Box<ByHand>>,
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{BranchLeft, CommitsFound};
    use crate::by_hand::samples::sample_by_hand;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        let left = BranchLeft {
            commit: "c0ffee".to_owned(),
            is_quiet: true,
        };
        let found = |by_hand| Event::CommitsFound(CommitsFound { by_hand });
        vec![
            sample_recorded(72, Event::BranchLeft(left)),
            sample_recorded(73, found(Some(Box::new(sample_by_hand())))),
            sample_recorded(74, found(None)),
            sample_recorded(75, Event::CommitsTaken(Box::new(sample_by_hand()))),
        ]
    }
}
