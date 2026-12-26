//! What is recorded about the repositories that an agent can read besides its own.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::Reached;
use crate::Error;
use crate::event::Event;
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

impl EventStore {
    /// Records which repositories the agent of the task `id` is about to get.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_repos(&mut self, id: TaskId, repos: ReposGiven) -> Result<(), Error> {
        self.record(id, Event::ReposGiven(repos))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{RepoGiven, RepoMissing, ReposGiven};
    use crate::event::Event;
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

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(70, Event::ReposGiven(sample_repos()))]
    }
}
