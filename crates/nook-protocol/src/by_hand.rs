//! The commits that the branch of a task has besides those that Nook recorded, as clients see
//! them.

use serde::{Deserialize, Serialize};

use crate::task::{Task, TaskState};

pub mod event;

/// What the branch of a task has besides the commit that Nook recorded last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByHand {
    /// The commit of the branch.
    pub commit: String,
    /// The commits that Nook did not record and that the base branch does not have, the oldest
    /// first. A merge is one commit. Only the newest are named if there are very many.
    pub commits: Vec<NewCommit>,
    /// How many there are.
    pub count: usize,
    /// Whether the branch also has commits of the base branch that came without a merge commit, for
    /// example with a rebase.
    pub from_base: bool,
    /// The commits that Nook recorded and that the branch does not have anymore, the oldest first.
    pub lost: Vec<CommitLine>,
    /// Whether the branch may have moved after the agent had ended. If not, the last run began with
    /// all of it or left it, and did not get as far as its gates.
    pub after_run: bool,
}

/// A commit in one line for a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitLine {
    /// The full hash.
    pub hash: String,
    /// The name of the author, safe to print in a terminal.
    pub author: String,
    /// The subject, safe to print in a terminal.
    pub subject: String,
}

/// A commit that Nook did not record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewCommit {
    #[serde(flatten)]
    pub line: CommitLine,
    pub by: CommitBy,
}

/// Who made a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitBy {
    /// A person, after the run was over.
    Person,
    /// The agent, or whoever committed while it ran.
    Agent,
    /// Nook cannot tell.
    Unknown,
}

/// What keeps a recheck from taking over the commits of a task, and what it would not take over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeNow {
    /// The files with changes that are not committed, without ignored ones, at most ten.
    pub uncommitted: Vec<String>,
    /// How many more there are.
    pub more: usize,
    /// That another branch is checked out, or that a merge or a rebase is not finished.
    pub in_the_way: Option<String>,
    /// Why Nook does not know any of this, or whether there are new commits.
    pub not_known: Option<String>,
}

impl CommitLine {
    /// Such as `1f3c5a7 Correct the name (Ada)`.
    #[must_use]
    pub fn describe(&self) -> String {
        let hash = self.hash.get(..7).unwrap_or(&self.hash);
        format!("{hash} {} ({})", self.subject, self.author)
    }
}

impl CommitBy {
    /// Who that is, for a person.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Person => "by you",
            Self::Agent => "by the agent",
            Self::Unknown => "Nook cannot tell by whom",
        }
    }
}

impl ByHand {
    /// What there is, such as `2 commits by you`.
    #[must_use]
    pub fn describe(&self) -> String {
        let plural = if self.count == 1 { "" } else { "s" };
        let count = self.count;
        if self.is_rewritten() {
            let how = if self.count == 0 && !self.from_base {
                "moved back"
            } else {
                "rewritten"
            };
            format!("the branch was {how}")
        } else if self.count == 0 {
            "newer commits of the base branch".to_owned()
        } else if self.is_all_by(CommitBy::Person) {
            format!("{count} commit{plural} by you")
        } else if self.is_all_by(CommitBy::Agent) {
            format!("{count} commit{plural} by the agent")
        } else {
            format!("{count} newer commit{plural}")
        }
    }

    /// What the board says about it, or `None` if all of it is what the agent committed in a run
    /// that did not get as far as its gates. Only the details say that.
    #[must_use]
    pub fn note(&self) -> Option<String> {
        let is_own = !self.after_run && !self.is_rewritten() && self.is_all_by(CommitBy::Agent);
        (!is_own).then(|| self.describe())
    }

    /// Why the pull request `number`, which has the recorded commit, is not merged without this, or
    /// `None` if the board says nothing about it either. The task is closed after a merge, and
    /// nobody could take it over anymore.
    pub(crate) fn why_not_merged(&self, number: u64) -> Option<String> {
        let what = self.note()?;
        let (them, are) = if self.is_rewritten() || self.count == 1 {
            ("it", "is")
        } else {
            ("them", "are")
        };
        let what = if self.is_rewritten() {
            format!("{what} since pull request #{number} was pushed")
        } else {
            format!("the branch has {what} that {are} not in pull request #{number}")
        };
        Some(format!(
            "{what}; let the gates run on {them} with c, or undo {them}"
        ))
    }

    /// Whether the branch does not have the commit anymore that Nook recorded.
    #[must_use]
    pub fn is_rewritten(&self) -> bool {
        !self.lost.is_empty()
    }

    /// Whether a person has to say once more that they want this: something is lost with it, or Nook
    /// cannot tell whether all of it is their work.
    #[must_use]
    pub fn needs_a_yes(&self) -> bool {
        self.is_rewritten() || !self.is_all_by(CommitBy::Person)
    }

    fn is_all_by(&self, by: CommitBy) -> bool {
        let are_named = self.count > 0 && self.commits.len() == self.count;
        are_named && self.commits.iter().all(|commit| commit.by == by)
    }
}

impl WorktreeNow {
    /// Whether there is nothing to say.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The files that are not committed, on one line.
    #[must_use]
    pub fn describe_uncommitted(&self) -> Option<String> {
        let mut files = self.uncommitted.clone();
        if self.more > 0 {
            files.push(format!("and {} more", self.more));
        }
        (!files.is_empty()).then(|| files.join(", "))
    }
}

impl Task {
    /// Whether commits that its branch gets now can be taken over: it has ended, and nobody has
    /// closed it.
    #[must_use]
    pub fn takes_commits(&self) -> bool {
        matches!(
            self.state,
            TaskState::NeedsReview | TaskState::Passed | TaskState::Failed | TaskState::Error
        )
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{ByHand, CommitBy, CommitLine, NewCommit};

    #[must_use]
    pub fn sample_line(hash: &str, subject: &str) -> CommitLine {
        CommitLine {
            hash: hash.to_owned(),
            author: "Ada".to_owned(),
            subject: subject.to_owned(),
        }
    }

    #[must_use]
    pub fn sample_by_hand() -> ByHand {
        ByHand {
            commit: "ba5eba11".to_owned(),
            commits: vec![NewCommit {
                line: sample_line("ba5eba11", "Correct the name"),
                by: CommitBy::Person,
            }],
            count: 1,
            from_base: true,
            lost: vec![sample_line("c0ffee", "Add the name")],
            after_run: true,
        }
    }
}

#[cfg(test)]
mod tests;
