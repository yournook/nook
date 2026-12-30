//! The merge queue of GitHub: it tests several pull requests together, merges those that pass,
//! and takes out the one that fails.
//!
//! GitHub merges the commit that was queued. A push to the branch meanwhile neither takes the pull
//! request out nor changes what is merged, although GitHub then names the new commit as the last
//! one of a merged pull request. So Nook pushes nothing to a pull request in the queue, and
//! remembers which commit was queued.

use serde::{Deserialize, Serialize};

use super::{PullRequestState, PullRequestStatus};

/// Where a pull request is in the merge queue of its base branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MergeQueue {
    /// The base branch has none.
    NoQueue,
    /// It is not in the queue, or a person took it out.
    NotQueued,
    /// It is in the queue. This stays once it was merged from there.
    Queued {
        /// What GitHub calls this place in the queue. It gets another one if it is queued again.
        id: String,
        /// The commit that is merged, which is not always the last one of the branch.
        commit: String,
    },
    /// GitHub took it out without a merge.
    TakenOut {
        /// What GitHub calls that event.
        id: String,
        /// The commit that was queued. For another one, this is over.
        commit: String,
        /// Why, in the words of GitHub, on one line.
        reason: Option<String>,
    },
}

impl PullRequestStatus {
    /// Whether GitHub is to merge it from the merge queue.
    #[must_use]
    pub fn is_in_merge_queue(&self) -> bool {
        self.state == PullRequestState::Open
            && matches!(self.merge_queue, MergeQueue::Queued { .. })
    }

    /// Whether its base branch has a merge queue, so that nothing is merged past it.
    #[must_use]
    pub fn has_merge_queue(&self) -> bool {
        self.merge_queue != MergeQueue::NoQueue
    }

    /// Corrects which commit was queued by what is known from `before`. GitHub names only the last
    /// one of the branch, and somebody can have pushed since.
    pub(super) fn remember_queued(&mut self, before: &Self) {
        use MergeQueue::{Queued, TakenOut};

        match (&before.merge_queue, &mut self.merge_queue) {
            (Queued { commit: queued, .. }, _) if self.state == PullRequestState::Merged => {
                self.commit.clone_from(queued);
                self.merge_queue = before.merge_queue.clone();
            }
            (
                Queued {
                    id: known,
                    commit: queued,
                },
                Queued { id, commit },
            )
            | (
                TakenOut {
                    id: known,
                    commit: queued,
                    ..
                },
                TakenOut { id, commit, .. },
            ) if known == id => {
                commit.clone_from(queued);
            }
            (Queued { commit: queued, .. }, TakenOut { commit, .. }) => commit.clone_from(queued),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
