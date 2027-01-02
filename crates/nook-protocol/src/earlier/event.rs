use nook_words::{and, say};
use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;
use crate::pull_request::BaseBranch;
use crate::task::TaskId;

/// The data of [`Event::ChangesTaken`]. Recorded with the worktree when the branch is made, and
/// with the commit to verify when it has got newer changes.
///
/// Also the data of [`Event::StartFound`], which is recorded right before the branch is made at the
/// start. So a daemon that is killed right after that leaves what the branch has. Alone, it does
/// not say that there is a branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltOn {
    /// The commit that has all of them. What the task changed is compared with it.
    pub start: String,
    pub of: Vec<Taken>,
    /// The commit of the base branch that GitHub named, if the start has it and the branch
    /// in the repository did not.
    pub from_github: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taken {
    pub task: TaskId,
    /// `None` if it had changed nothing.
    pub commit: Option<String>,
}

impl BuiltOn {
    #[must_use]
    pub fn tasks(&self) -> String {
        and({ self.of.iter() }.map(|of| say!("task {id}", id = of.task)))
    }
}

/// The data of [`Event::UpdateConflicted`]. The branch did not get the newer changes, and the agent
/// of the task can solve that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateConflict {
    pub commit: String,
    /// What the branch is built on once the agent has merged the start of it.
    pub built_on: BuiltOn,
    /// Each is on one line, because an agent is told them.
    #[serde(deserialize_with = "crate::github::files")]
    pub files: Vec<String>,
    /// The base branch, if Nook took that in by itself before the gates. `None` if somebody
    /// asked for the newer changes of the earlier tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<BaseBranch>,
    /// If the branch has the merge already, but it is not solved in these files, the commit or the tree
    /// that has them so: with conflict markers, or as Git had left them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_in: Option<String>,
    /// Why Nook could not ask the agent to solve it before the gates, if a person may wonder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_asked: Option<String>,
}

impl UpdateConflict {
    #[must_use]
    pub fn is_merged(&self) -> bool {
        self.left_in.is_some()
    }

    #[must_use]
    pub fn is_before_gates(&self) -> bool {
        self.base.is_some()
    }

    #[must_use]
    pub fn whose(&self) -> String {
        match &self.base {
            Some(base) => base.to_string(),
            None => self.built_on.tasks(),
        }
    }

    #[must_use]
    pub fn describe(&self) -> String {
        let whose = self.whose();
        let files = self.files.join(", ");
        if self.is_merged() {
            say!(
                "the last changes of {whose} are merged, but not solved in {files}",
                whose,
                files
            )
        } else {
            say!(
                "the last changes of {whose} conflict in {files}",
                whose,
                files
            )
        }
    }
}

/// The data of [`Event::UpdatePrepared`], recorded when the checks of a task run with newer
/// changes. Nook merged those with the commit of the task, and the run moves the branch to the
/// merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    pub commit: String,
    /// What the branch is built on once it has the update.
    pub built_on: BuiltOn,
    pub merged: String,
    /// As in [`UpdateConflict::base`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<BaseBranch>,
    /// The run began for this alone, because the pull request has to be up to date with `base`.
    /// Otherwise, an update with a `base` is from a run of the agent, before its gates.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub for_pull_request: bool,
    /// Somebody asked for it, and Nook did not do it by itself. Only said of one that is
    /// `for_pull_request`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_person: bool,
}

impl Update {
    /// Nook took the base branch in during a run of the agent, for which nobody waits.
    #[must_use]
    pub fn is_before_gates(&self) -> bool {
        self.base.is_some() && !self.for_pull_request
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{BuiltOn, Taken, Update, UpdateConflict};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;

    #[must_use]
    pub fn all() -> Vec<Response> {
        let update = Update {
            commit: "c0ffee".to_owned(),
            built_on: sample_built_on(),
            merged: "m3r6e".to_owned(),
            base: None,
            for_pull_request: false,
            by_person: false,
        };
        let of_base = Update {
            base: Some("main".into()),
            ..update.clone()
        };
        let for_pull_request = Update {
            for_pull_request: true,
            by_person: true,
            ..of_base.clone()
        };
        vec![
            sample_recorded(35, Event::ChangesTaken(sample_built_on())),
            sample_recorded(36, Event::UpdatePrepared(Box::new(update))),
            sample_recorded(37, Event::UpdateConflicted(Box::new(sample_conflict()))),
            sample_recorded(76, Event::UpdatePrepared(Box::new(of_base))),
            sample_recorded(
                77,
                Event::UpdateConflicted(Box::new(sample_base_conflict())),
            ),
            sample_recorded(78, Event::UpdatePrepared(Box::new(for_pull_request))),
        ]
    }

    #[must_use]
    pub fn sample_conflict() -> UpdateConflict {
        UpdateConflict {
            commit: "c0ffee".to_owned(),
            built_on: sample_built_on(),
            files: vec!["src/lib.rs".to_owned()],
            base: None,
            left_in: None,
            not_asked: None,
        }
    }

    #[must_use]
    pub fn sample_base_conflict() -> UpdateConflict {
        UpdateConflict {
            base: Some("main".into()),
            ..sample_conflict()
        }
    }

    #[must_use]
    pub fn sample_built_on() -> BuiltOn {
        BuiltOn {
            start: "ba5e2".to_owned(),
            of: vec![Taken {
                task: TaskId::new(1).unwrap(),
                commit: Some("c2".to_owned()),
            }],
            from_github: None,
        }
    }
}
