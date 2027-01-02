//! What GitHub has in the branches that tasks start from, and the branch here next to it.
//!
//! Only GitHub names these commits. An agent can move every ref of the repository, also the
//! remote-tracking ones, but it [cannot push](crate::repository::no_push) to GitHub. They are in a
//! file of the project, so a daemon knows them also after a restart and while GitHub is silent. Git
//! can lose one that nothing uses, and then it is not known until GitHub names it again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use nook_protocol::base::OnGitHub;
use nook_protocol::event::unix_millis;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::records::config::LoadedConfig;
use crate::repository::bases::has_commit;
use crate::repository::git::git;
use crate::repository::project::ProjectName;
use crate::system::error::describe;
use crate::system::files::{file_error, read_if_exists};
use crate::system::paths::NookDir;
use crate::system::private;

/// So many commits are kept of each branch. A task that runs while the branch here moves to one of
/// them needs no person.
const KEPT: usize = 100;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Known {
    /// For each branch in the order in which GitHub named them, so the last one counts.
    #[serde(default)]
    branches: BTreeMap<String, Vec<Named>>,
    /// The hash of the `nook.toml` that a run used last, see
    /// [`is_new_here`](crate::records::config::is_new_here).
    #[serde(default)]
    pub(crate) nook_toml: Option<String>,
    /// Whether an agent or a lead can have been at work since then, also if the daemon ended
    /// meanwhile.
    #[serde(default)]
    pub(crate) is_watched: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Named {
    commit: String,
    /// When GitHub was asked.
    #[serde(rename = "at_ms", with = "unix_millis")]
    at: SystemTime,
}

impl Known {
    /// Nothing is known if the file cannot be read, so a task starts from the branch here.
    pub(crate) fn read(nook: &NookDir, project: &ProjectName) -> Self {
        let path = nook.github_base(project);
        let read = read_if_exists(&path).and_then(|bytes| match bytes {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|source| {
                Error::failed(format!("{} is not valid", path.display()), source)
            }),
            None => Ok(Self::default()),
        });
        read.unwrap_or_else(|error| {
            let error = describe(&error);
            tracing::warn!(%project, error, "nobody knows what GitHub had in the base branch");
            Self::default()
        })
    }

    pub(crate) fn has_named(&self, branch: &str, commit: &str) -> bool {
        let named = self.branches.get(branch);
        named.is_some_and(|named| named.iter().any(|it| it.commit == commit))
    }

    /// The `branch` on GitHub next to the commit `here` that it has in `repo`. `None` if GitHub has
    /// not named one that `repo` has.
    pub(crate) fn on_github(
        &self,
        repo: &Path,
        branch: &str,
        here: &str,
    ) -> Result<Option<OnGitHub>, Error> {
        let Some(Named { commit, at }) = self.branches.get(branch).and_then(|it| it.last()) else {
            return Ok(None);
        };
        if commit != here && !has_commit(repo, commit)? {
            return Ok(None);
        }
        let (ahead, behind) = apart(repo, here, commit)?;
        Ok(Some(OnGitHub {
            commit: commit.clone(),
            asked_at: *at,
            ahead,
            behind,
        }))
    }
}

/// What a task that starts now gets from GitHub: the base branch there, if the one here is a part
/// of it. Nobody is asked.
pub(crate) fn newest(
    nook: &NookDir,
    project: &ProjectName,
    repo: &Path,
    loaded: &LoadedConfig,
    here: &str,
) -> Result<Option<String>, Error> {
    if !loaded.config.take_in_base {
        return Ok(None);
    }
    let known = Known::read(nook, project).on_github(repo, loaded.base_branch(), here)?;
    Ok(known.filter(|it| it.ahead == 0).map(|it| it.commit))
}

/// GitHub was asked `at` that time, and `repo` has the commits that it named. An answer to an
/// earlier question than the last one changes nothing.
pub(crate) fn heard(
    nook: &NookDir,
    project: &ProjectName,
    named: &BTreeMap<String, String>,
    at: SystemTime,
) -> Result<(), Error> {
    change(nook, project, |known| {
        for (branch, commit) in named {
            let of_branch = known.branches.entry(branch.clone()).or_default();
            match of_branch.last_mut() {
                Some(last) if last.at > at => {}
                Some(last) if last.commit == *commit => last.at = at,
                _ => {
                    let commit = commit.clone();
                    of_branch.push(Named { commit, at });
                    let too_many = of_branch.len().saturating_sub(KEPT);
                    of_branch.drain(..too_many);
                }
            }
        }
    })
}

/// The `branch` is not on GitHub, or `None` of them is.
pub(crate) fn forget(
    nook: &NookDir,
    project: &ProjectName,
    branch: Option<&str>,
) -> Result<(), Error> {
    change(nook, project, |known| match branch {
        Some(branch) => drop(known.branches.remove(branch)),
        None => known.branches.clear(),
    })
}

pub(crate) fn change(
    nook: &NookDir,
    project: &ProjectName,
    change: impl FnOnce(&mut Known),
) -> Result<(), Error> {
    static WRITES: Mutex<()> = Mutex::new(());
    let _alone = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let before = Known::read(nook, project);
    let mut known = before.clone();
    change(&mut known);
    if known == before {
        return Ok(());
    }
    let path = nook.github_base(project);
    let json = serde_json::to_vec(&known).expect("it has only texts for keys");
    private::create_parent(&path)
        .and_then(|()| private::replace(&path, &json))
        .map_err(|error| file_error(&path, &error))
}

/// How many commits `here` has that `there` lacks, and the other way round. The daemon asks again
/// and again, so the last answers are kept.
fn apart(repo: &Path, here: &str, there: &str) -> Result<(u32, u32), Error> {
    type Pair = (PathBuf, String, String);
    const LAST: usize = 64;
    static COUNTED: Mutex<BTreeMap<Pair, (u32, u32)>> = Mutex::new(BTreeMap::new());
    if here == there {
        return Ok((0, 0));
    }
    let counted = || COUNTED.lock().unwrap_or_else(PoisonError::into_inner);
    let pair = (repo.to_owned(), here.to_owned(), there.to_owned());
    if let Some(known) = counted().get(&pair) {
        return Ok(*known);
    }
    let range = format!("{here}...{there}");
    let args = ["rev-list", "--left-right", "--count", &range];
    let counts = git(repo, args).text()?;
    let mut numbers = counts.split_whitespace().map(str::parse);
    let (Some(Ok(ahead)), Some(Ok(behind))) = (numbers.next(), numbers.next()) else {
        return Err(Error::git(&args.join(" "), "unexpected output"));
    };
    let mut counted = counted();
    if counted.len() == LAST {
        counted.clear();
    }
    counted.insert(pair, (ahead, behind));
    Ok((ahead, behind))
}
