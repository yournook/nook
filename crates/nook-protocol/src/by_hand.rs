//! The commits that the branch of a task has besides those that Nook recorded, as clients see
//! them.

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::pull_request::event::Origin;
use crate::task::{Task, TaskState};

pub mod event;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByHand {
    pub commit: String,
    /// The commits that Nook did not record and that the base branch does not have, the oldest
    /// first. A merge is one commit. Only the newest are named if there are very many.
    pub commits: Vec<NewCommit>,
    pub count: usize,
    /// Whether the branch also has commits of the base branch that came without a merge commit, for
    /// example with a rebase.
    pub from_base: bool,
    /// The commits that Nook recorded and that the branch does not have anymore, the oldest first.
    pub lost: Vec<CommitLine>,
    /// Whether the branch may have moved after the agent had ended. If not, the last run began with
    /// all of it or left it, and did not get as far as its gates.
    pub after_run: bool,
    /// Whether a run certainly left the branch like this: its agent, or its setup before the task
    /// had an agent. An older Nook did not record it.
    #[serde(default)]
    pub is_from_run: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitLine {
    /// The full hash.
    pub hash: String,
    /// The name, safe to print in a terminal.
    pub author: String,
    /// Safe to print in a terminal.
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewCommit {
    #[serde(flatten)]
    pub line: CommitLine,
    pub by: CommitBy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitBy {
    /// A person, after the run was over.
    Person,
    /// The agent, or whoever committed while it ran.
    Agent,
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
    #[must_use]
    pub fn describe(&self) -> String {
        let hash = self.hash.get(..7).unwrap_or(&self.hash);
        format!("{hash} {} ({})", self.subject, self.author)
    }
}

impl CommitBy {
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Person => say!("by you"),
            Self::Agent => say!("by the agent"),
            Self::Unknown => say!("nook cannot tell by whom"),
        }
    }
}

impl ByHand {
    #[must_use]
    pub fn describe(&self) -> String {
        let count = self.count;
        if self.is_rewritten() && count == 0 && !self.from_base {
            say!("the branch was moved back").to_owned()
        } else if self.is_rewritten() {
            say!("the branch was rewritten").to_owned()
        } else if self.count == 0 {
            say!("newer commits of the base branch").to_owned()
        } else if self.is_all_by(CommitBy::Person) {
            say!(one "{count} commit by you", many "{count} commits by you", count = count)
        } else if self.is_all_by(CommitBy::Agent) {
            say!(
                one "{count} commit by the agent",
                many "{count} commits by the agent",
                count = count
            )
        } else {
            say!(one "{count} newer commit", many "{count} newer commits", count = count)
        }
    }

    /// This is `None` if all of it is what the agent committed in a run that did not get as far as
    /// its gates. Only the details say that.
    #[must_use]
    pub fn note(&self) -> Option<String> {
        let is_own = !self.after_run && !self.is_rewritten() && self.is_all_by(CommitBy::Agent);
        (!is_own).then(|| self.describe())
    }

    /// What keeps Nook from merging the task by itself, unless a run left the branch like this.
    pub(crate) fn origin_of_others(&self) -> Option<Origin> {
        let mut commits = self.commits.iter().rev();
        let by_person = commits.find(|it| it.by == CommitBy::Person);
        let origin = match by_person {
            Some(NewCommit { line, by }) => Origin::Commit {
                hash: line.hash.clone(),
                by: *by,
            },
            None => Origin::Commit {
                hash: self.commit.clone(),
                by: CommitBy::Unknown,
            },
        };
        (!self.is_from_run).then_some(origin)
    }

    /// The task is closed after a merge, and nobody could take the commits over anymore. This is
    /// `None` if the board says nothing about them either.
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
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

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
    /// The task has ended, and nobody has closed it.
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
            is_from_run: false,
        }
    }
}

#[cfg(test)]
mod tests;
