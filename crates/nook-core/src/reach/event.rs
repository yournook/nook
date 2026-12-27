//! What is recorded about the repositories that an agent can read besides its own.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::Reached;
use crate::Error;
use crate::event::{ChangedRepository, Event, RefChange};
use crate::store::EventStore;
use crate::task::TaskId;
use crate::text::one_line;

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
///
/// The names in it are from another repository, and are given to people and to agents. So each is on
/// one line and without control characters.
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
    /// Why it is not known what else changed, for a person, without a full stop. If there are
    /// `refs` all the same, one of them is a setting because of which Nook did not look further.
    pub not_compared: Option<String>,
}

/// How many files a [`RepoChanged`] has at most, and how many refs its description names.
const MOST_NAMED: usize = 20;

impl RepoChanged {
    /// The change of `repo` to these `refs` and `files`, and `not_compared` says why nobody knows
    /// the rest, if so. `None` if there is nothing of that.
    pub(super) fn new(
        repo: RepoGiven,
        refs: Vec<RefChange>,
        files: Vec<String>,
        not_compared: Option<String>,
    ) -> Option<Self> {
        if refs.is_empty() && files.is_empty() && not_compared.is_none() {
            return None;
        }
        let clean = |text: String| one_line(&text);
        let refs = refs.into_iter().map(|change| RefChange {
            name: clean(change.name),
            old: change.old.map(clean),
            new: change.new.map(clean),
        });
        Some(Self {
            project: repo.project,
            dir: repo.dir,
            refs: refs.collect(),
            more_files: files.len().saturating_sub(MOST_NAMED),
            files: files.into_iter().take(MOST_NAMED).map(clean).collect(),
            not_compared: not_compared.map(clean),
        })
    }

    /// `repo`, of which nobody knows what changed, because of `why`.
    pub(crate) fn unknown(repo: RepoGiven, why: String) -> Self {
        Self::new(repo, Vec::new(), Vec::new(), Some(why)).expect("this is something")
    }

    /// What a person has to know about it, for the agent of the run `run`, on one line.
    #[must_use]
    pub fn describe(&self, run: u32) -> String {
        let (label, dir) = (&self.project.label, self.dir.display());
        let refs = self.refs.iter().map(ToString::to_string);
        let mut listed: Vec<_> = refs.take(MOST_NAMED).collect();
        listed.extend(self.files.iter().cloned());
        let more = self.refs.len().saturating_sub(MOST_NAMED) + self.more_files;
        if more > 0 {
            listed.push(format!("and {more} more"));
        }
        let changed = listed.join(", ");
        let rest = match &self.not_compared {
            Some(why) if listed.is_empty() => {
                return one_line(&format!(
                    "Nook could not find out whether the clone of {label} in {dir} is as it was \
                     before the agent of run {run}: {why}"
                ));
            }
            Some(why) => format!("; the rest is not known, because {why}"),
            None => String::new(),
        };
        one_line(&format!(
            "the clone of {label} in {dir} is not as it was before the agent of run {run} \
             ({changed}{rest}); Nook does not know whether that was the agent or somebody else, \
             and undid nothing"
        ))
    }

    /// The same as [`describe`](Self::describe) in the fewest words.
    #[must_use]
    pub fn in_short(&self, run: u32) -> ChangedRepository {
        let refs = self.refs.iter().map(|change| {
            let name = &change.name;
            if let Some(branch) = name.strip_prefix("refs/heads/") {
                format!("branch {branch}")
            } else if let Some(tag) = name.strip_prefix("refs/tags/") {
                format!("tag {tag}")
            } else {
                name.clone()
            }
        });
        let mut changed: Vec<_> = refs.chain(self.files.iter().cloned()).collect();
        let more = changed.len().saturating_sub(MOST_NAMED) + self.more_files;
        changed.truncate(MOST_NAMED);
        ChangedRepository {
            run,
            project: self.project.name.clone(),
            label: one_line(&self.project.label),
            changed,
            more,
            is_complete: self.not_compared.is_none(),
        }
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
            ..RepoChanged::new(given.clone(), vec![moved], files, None).unwrap()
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
