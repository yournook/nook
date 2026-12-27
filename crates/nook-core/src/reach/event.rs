//! What is recorded about the repositories that an agent can read besides its own.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::Reached;
use crate::Error;
use crate::event::{Event, RefChange};
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::ReposGiven`]: the repositories of the other projects of a
/// [`Reach`](super::Reach), as Nook found them right before an agent got its text. Recorded in
/// each run of an agent whose task has a reach, and again if the agent starts anew in the same
/// run, or later because its project was stopped meanwhile. The last one of a run counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReposGiven {
    /// Those that the agent can read, in the order of the reach.
    pub given: Vec<RepoGiven>,
    /// Those that it started without.
    pub missing: Vec<RepoMissing>,
}

/// A repository in [`ReposGiven`] that an agent can read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoGiven {
    #[serde(flatten)]
    pub project: Reached,
    /// The directory of the clone, without links in its path.
    pub dir: PathBuf,
    /// The commit that was checked out, or `None` if there was none yet.
    pub commit: Option<String>,
    /// The branch that was checked out, or `None` if there was only a commit.
    pub branch: Option<String>,
    /// Whether there were changes that were not committed. The agent sees them.
    pub is_changed: bool,
}

/// A repository in [`ReposGiven`] that an agent started without.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoMissing {
    #[serde(flatten)]
    pub project: Reached,
    /// Why, for a person and for the agent, without a full stop.
    pub reason: String,
}

/// The data of [`Event::ReposCompared`]: Nook has looked at the repositories in [`ReposGiven`] again
/// after the agent had ended. Recorded once for each agent that could read one, also if nothing
/// changed, so that nobody compares them again when a person may have changed something since.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReposCompared {
    /// Those that a person has to look at, in the order of the reach.
    pub changed: Vec<RepoChanged>,
}

/// A repository that is not as it was before an agent started that could read it, or of which Nook
/// does not know that. It is not known who changed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoChanged {
    #[serde(flatten)]
    pub project: Reached,
    /// The directory of the clone.
    pub dir: PathBuf,
    /// Every changed ref and Git setting, and the branch that is checked out, if that changed.
    pub refs: Vec<RefChange>,
    /// The files that changed, or of which something else is staged, ordered by path. At most 20.
    pub files: Vec<String>,
    /// How many others there are.
    pub more_files: usize,
    /// Why it is not known what changed, for a person, without a full stop. The rest is empty then.
    pub not_compared: Option<String>,
}

/// How many files a [`RepoChanged`] has at most, and how many refs its description names.
const MOST_NAMED: usize = 20;

impl RepoChanged {
    /// The change of `repo` to these `refs` and `files`, or `None` if there is none.
    pub(super) fn new(
        repo: RepoGiven,
        refs: Vec<RefChange>,
        mut files: Vec<String>,
    ) -> Option<Self> {
        let more_files = files.len().saturating_sub(MOST_NAMED);
        files.truncate(MOST_NAMED);
        let is_changed = !refs.is_empty() || !files.is_empty();
        is_changed.then_some(Self {
            project: repo.project,
            dir: repo.dir,
            refs,
            files,
            more_files,
            not_compared: None,
        })
    }

    /// `repo`, of which nobody knows what changed, because of `why`.
    pub(crate) fn unknown(repo: RepoGiven, why: String) -> Self {
        Self {
            project: repo.project,
            dir: repo.dir,
            refs: Vec::new(),
            files: Vec::new(),
            more_files: 0,
            not_compared: Some(why),
        }
    }

    /// Whether it is known that something changed.
    pub(crate) fn is_known(&self) -> bool {
        self.not_compared.is_none()
    }

    /// What a person has to know about it, for the agent of the run `run`.
    #[must_use]
    pub fn describe(&self, run: u32) -> String {
        let (label, dir) = (&self.project.label, self.dir.display());
        if let Some(why) = &self.not_compared {
            return format!(
                "Nook could not find out whether the clone of {label} in {dir} is as it was before \
                 the agent of run {run}: {why}"
            );
        }
        let refs = self.refs.iter().map(ToString::to_string);
        let mut listed: Vec<_> = refs.take(MOST_NAMED).collect();
        listed.extend(self.files.iter().cloned());
        let more = self.refs.len().saturating_sub(MOST_NAMED) + self.more_files;
        if more > 0 {
            listed.push(format!("and {more} more"));
        }
        format!(
            "the clone of {label} in {dir} is not as it was before the agent of run {run} ({}); \
             Nook does not know whether that was the agent or somebody else, and undid nothing",
            listed.join(", ")
        )
    }
}

impl EventStore {
    /// Records which repositories the agent of the task `id` is about to get.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_repos(&mut self, id: TaskId, repos: ReposGiven) -> Result<(), Error> {
        self.record(id, Event::ReposGiven(repos))
    }

    /// Records what `changed` in the repositories that the last agent of the task `id` could read.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_repos_compared(
        &mut self,
        id: TaskId,
        changed: Vec<RepoChanged>,
    ) -> Result<(), Error> {
        for repo in &changed {
            let (project, dir) = (&repo.project.name, repo.dir.display());
            tracing::warn!(task = %id, %project, %dir, "the clone of another project changed");
        }
        self.record(id, Event::ReposCompared(ReposCompared { changed }))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{RepoChanged, RepoGiven, RepoMissing, ReposCompared, ReposGiven};
    use crate::event::{Event, RefChange};
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::reach::{Reach, Reached};

    fn reached(name: &str, label: &str) -> Reached {
        Reached {
            name: name.parse().unwrap(),
            label: label.to_owned(),
        }
    }

    pub(crate) fn sample_reach() -> Reach {
        Reach {
            group: Some("shop".parse().unwrap()),
            projects: vec![
                reached("app", "app"),
                reached("api-k3x9", "api"),
                reached("web-m2p4", "web"),
            ],
        }
    }

    pub(crate) fn sample_repos() -> ReposGiven {
        ReposGiven {
            given: vec![RepoGiven {
                project: reached("api-k3x9", "api"),
                dir: "/src/api".into(),
                commit: Some("c0ffee".to_owned()),
                branch: Some("main".to_owned()),
                is_changed: true,
            }],
            missing: vec![RepoMissing {
                project: reached("web-m2p4", "web"),
                reason: "it was removed from Nook".to_owned(),
            }],
        }
    }

    /// One that changed, and one of which that is not known.
    pub(crate) fn sample_changed() -> Vec<RepoChanged> {
        let [given] = &sample_repos().given[..] else {
            panic!("one is given")
        };
        let moved = RefChange {
            name: "refs/heads/main".to_owned(),
            old: Some("c0ffee".to_owned()),
            new: Some("ba5e".to_owned()),
        };
        let files = vec!["notes.txt".to_owned()];
        let changed = RepoChanged {
            more_files: 2,
            ..RepoChanged::new(given.clone(), vec![moved], files).unwrap()
        };
        let why = "it took longer than 60s to look at it".to_owned();
        vec![changed, RepoChanged::unknown(given.clone(), why)]
    }

    pub(crate) fn all() -> Vec<Response> {
        let changed = sample_changed();
        vec![
            sample_recorded(70, Event::ReposGiven(sample_repos())),
            sample_recorded(71, Event::ReposCompared(ReposCompared { changed })),
        ]
    }
}

#[cfg(test)]
mod tests;
