//! What is recorded about the commits that the branch of a task got outside of its runs.

use serde::{Deserialize, Serialize};

use super::{ByHand, NewCommit};
#[cfg(doc)]
use crate::event::Event;
use crate::task::history::History;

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
/// it found last, and when it records a commit that does not have all of the earlier ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitsFound {
    /// `None` if the branch is where Nook recorded it again.
    pub by_hand: Option<Box<ByHand>>,
    /// Those of the commits by hand with which an earlier run went on that the branch or the
    /// recorded commit still has. The others are no part of the task anymore.
    pub kept: Vec<NewCommit>,
    /// Whether the base branch was not known. Who made a commit can then still be found out later.
    pub without_base: bool,
}

impl CommitsFound {
    /// Whether the `history` says the same already.
    pub(crate) fn is_known(&self, history: &History) -> bool {
        self.by_hand.as_deref() == history.by_hand.as_ref() && self.kept == history.commits_by_hand
    }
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
        let found = |by_hand, kept| {
            Event::CommitsFound(CommitsFound {
                by_hand,
                kept,
                without_base: false,
            })
        };
        let by_hand = Box::new(sample_by_hand());
        let kept = by_hand.commits.clone();
        vec![
            sample_recorded(72, Event::BranchLeft(left)),
            sample_recorded(73, found(Some(by_hand), kept)),
            sample_recorded(74, found(None, Vec::new())),
            sample_recorded(75, Event::CommitsTaken(Box::new(sample_by_hand()))),
        ]
    }
}
