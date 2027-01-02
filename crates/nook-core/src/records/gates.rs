//! What decides the gates of the next task, and whether an agent or a lead can have changed it.
//!
//! Who made a commit or wrote a Git setting is not known. So while somebody is at work, nook keeps
//! [`Counted`]: the `nook.toml` that counts, and whom nook asks for the one of GitHub. Another one
//! is fine only if it says the same as the one in the commit that GitHub has named last, and has
//! named since. Every earlier one could bring back old gates.

use std::path::Path;

use nook_protocol::stop::{GatesChange, WhyChanged};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use toml::Table;

use crate::Error;
use crate::records::config::{CONFIG_FILE, LoadedConfig};
use crate::records::github_base::{self, Known};
use crate::repository::bases::{has_commit, is_ancestor};
use crate::repository::branch::resolve_branch;
use crate::repository::git::git;
use crate::repository::project::Project;
use crate::repository::remote::{Origin, Remote};
use crate::system::environment::Environment;
use crate::system::paths::NookDir;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Counted {
    /// The default branch.
    branch: String,
    /// A hash, see [`hash_at`].
    nook_toml: String,
    /// The commit that the `nook.toml` is from.
    commit: String,
    /// The last commit of the branch here.
    here: String,
    pub(crate) origin: Origin,
}

/// What came of asking GitHub about a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Heard {
    Answer,
    NoAnswer,
    NotOnGitHub,
}

/// What is known of the `nook.toml` that counted before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Before {
    Forgotten,
    /// It stays if somebody is already at work.
    CountsIfWatched,
}

impl Counted {
    /// What counts now.
    pub(crate) fn read(
        project: &Project,
        loaded: &LoadedConfig,
        environment: &Environment,
    ) -> Result<Self, Error> {
        let repo = &project.git_dir;
        Ok(Self {
            branch: loaded.branch.clone(),
            nook_toml: hash_at(repo, &loaded.config_commit)?,
            commit: loaded.config_commit.clone(),
            here: resolve_branch(repo, &loaded.branch)?,
            origin: Remote::read(repo, environment)?.origin,
        })
    }

    /// Whether whoever agrees to the one agrees to the other.
    pub(crate) fn says_the_same(&self, other: &Self) -> bool {
        let what = |it: &Self| (it.branch.clone(), it.nook_toml.clone(), it.origin.clone());
        what(self) == what(other)
    }

    /// What somebody can have changed since they are at work. `None` if that is nothing that a
    /// person has to see.
    pub(crate) fn change(
        &self,
        nook: &NookDir,
        project: &Project,
        heard: Heard,
    ) -> Result<Option<GatesChange>, Error> {
        let known = Known::read(nook, &project.name);
        let Some(before) = known.watched() else {
            return Ok(None);
        };
        let of = |why| {
            Ok(Some(GatesChange {
                branch: self.branch.clone(),
                commit: self.commit.clone(),
                why,
            }))
        };
        if before.origin != self.origin {
            let (was, is) = (&before.origin.address, &self.origin.address);
            return of(if was == is {
                WhyChanged::WhomNookAsks
            } else {
                WhyChanged::Address {
                    was: was.clone(),
                    is: is.clone(),
                }
            });
        }
        if before.branch != self.branch {
            let was = before.branch.clone();
            return of(WhyChanged::DefaultBranch { was });
        }
        if before.nook_toml == self.nook_toml {
            return Ok(None);
        }
        let repo = &project.git_dir;
        let last = known.last(&self.branch);
        let last = match last {
            Some(last) if has_commit(repo, last)? => Some(last),
            _ => None,
        };
        if let Some(last) = last
            && known.has_answered
            && (last == self.commit || hash_at(repo, last)? == self.nook_toml)
        {
            return Ok(None);
        }
        of(match (heard, last) {
            // Then another one counted, which was that of GitHub.
            _ if before.here == self.here => WhyChanged::CountsAgain,
            (Heard::NotOnGitHub, _) => WhyChanged::NotOnGitHub,
            (Heard::NoAnswer, _) => WhyChanged::NoAnswer,
            (Heard::Answer, Some(last)) if is_ancestor(repo, &self.commit, last)? => {
                WhyChanged::Older
            }
            (Heard::Answer, _) => WhyChanged::Own,
        })
    }

    /// Somebody is at work from now on who must not change this.
    pub(crate) fn remember(
        self,
        nook: &NookDir,
        project: &Project,
        before: Before,
    ) -> Result<(), Error> {
        github_base::change(nook, &project.name, |known| {
            if before == Before::Forgotten || !known.is_watched {
                known.counted = Some(self);
                known.has_answered = false;
            }
            known.is_watched = true;
        })
    }

    /// The project was stopped for this, so whoever starts it again agrees to it.
    pub(crate) fn name_in_stop(self, nook: &NookDir, project: &Project) -> Result<(), Error> {
        github_base::change(nook, &project.name, |known| {
            known.named_in_stop = Some(self);
        })
    }

    /// A person starts the project again. They have read only of what the stop named, so anything
    /// else that counts by now stops it once more.
    pub(crate) fn agree(self, nook: &NookDir, project: &Project) -> Result<(), Error> {
        github_base::change(nook, &project.name, |known| {
            let named = known.named_in_stop.take();
            if named.is_some_and(|named| named.says_the_same(&self)) {
                known.counted = Some(self);
            }
        })
    }

    /// An agent or a lead has ended. nook has to look again also if nobody `is_at_work` anymore, as
    /// long as there is a change that no stop has named.
    pub(crate) fn watch_on(
        &self,
        nook: &NookDir,
        project: &Project,
        is_changed: bool,
        is_at_work: impl FnOnce() -> bool,
    ) -> Result<(), Error> {
        // Asked only now, so that whoever begins to work meanwhile is seen here or watched later.
        github_base::change(nook, &project.name, |known| {
            let named = known.named_in_stop.as_ref();
            let is_named = named.is_some_and(|named| named.says_the_same(self));
            let is_open = known.is_watched && is_changed && !is_named;
            known.is_watched = is_at_work() || is_open;
        })
    }
}

/// The hash of everything in the `nook.toml` except the limits that say how many tasks there can be
/// at once, which change nothing about any of them.
fn hash_at(repo: &Path, commit: &str) -> Result<String, Error> {
    let file = format!("{commit}:{CONFIG_FILE}");
    let bytes = match git(repo, ["rev-parse", "--verify", "--quiet", &file]).line()? {
        Some(blob) => git(repo, ["cat-file", "blob", &blob]).find()?,
        None => None,
    };
    let text = String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned();
    let text = text.parse::<Table>().map_or(text, |mut table| {
        for limit in ["max_parallel", "max_in_review"] {
            table.remove(limit);
        }
        table.to_string()
    });
    Ok(format!("{:x}", Sha256::digest(text)))
}
