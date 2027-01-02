//! GitHub merges the commit that was queued. A push to the branch meanwhile neither takes the pull
//! request out of the merge queue nor changes what is merged, although GitHub then names the new
//! commit as the last one of a merged pull request. So Nook pushes nothing to a pull request in the
//! queue, and remembers which commit was queued.

use serde::{Deserialize, Serialize};

use super::{PullRequestState, PullRequestStatus};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MergeQueue {
    /// The base branch has none.
    NoQueue,
    NotQueued,
    /// This stays once it was merged from the queue.
    Queued {
        /// It gets another one if it is queued again.
        id: String,
        /// The one that is merged, which is not always the last one of the branch.
        commit: String,
    },
    /// By GitHub, without a merge.
    TakenOut {
        id: String,
        /// The one that was queued. For another one, this is over.
        commit: String,
        /// In the words of GitHub, on one line.
        reason: Option<String>,
    },
    /// By a person, or by a program with the login of one.
    TakenOutByPerson {
        id: String,
        /// The one that was queued. For another one, this is over.
        commit: String,
    },
}

impl PullRequestStatus {
    #[must_use]
    pub fn is_in_merge_queue(&self) -> bool {
        self.state == PullRequestState::Open
            && matches!(self.merge_queue, MergeQueue::Queued { .. })
    }

    #[must_use]
    pub fn has_merge_queue(&self) -> bool {
        self.merge_queue != MergeQueue::NoQueue
    }

    /// GitHub names only the last commit of the branch, and somebody can have pushed since. So
    /// `before` says which commit was queued.
    pub(super) fn remember_queued(&mut self, before: &Self) {
        use MergeQueue::{Queued, TakenOut, TakenOutByPerson};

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
            )
            | (
                TakenOutByPerson {
                    id: known,
                    commit: queued,
                },
                TakenOutByPerson { id, commit },
            ) if known == id => {
                commit.clone_from(queued);
            }
            (
                Queued { commit: queued, .. },
                TakenOut { commit, .. } | TakenOutByPerson { commit, .. },
            ) => commit.clone_from(queued),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
