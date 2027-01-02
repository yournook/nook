//! What decides the gates of the next task, and whether an agent or a lead can have changed it.
//!
//! Who made a commit or wrote a Git setting is not known. So while somebody is at work, nook keeps
//! [`Counted`]: the `nook.toml` that counts, and whom nook asks for the one of GitHub. Another one
//! is fine only if it says the same as the one in the commit that GitHub has named last, and has
//! named since. Every earlier one could bring back old gates. So could that one too, if the one
//! before was not from GitHub: a person can have stricter gates that are not pushed yet.

use std::path::Path;

use nook_protocol::stop::{Difference, GatesChange, WhyChanged};
use nook_protocol::text::one_line;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use toml::Table;

use crate::Error;
use crate::records::config::{CONFIG_FILE, Counts};
use crate::records::github_base::{self, Known};
use crate::repository::bases::{has_commit, is_ancestor};
use crate::repository::git::git;
use crate::repository::project::{Project, ProjectName};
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
    /// What counts now, also if the `nook.toml` is not valid.
    pub(crate) fn read(
        project: &Project,
        counts: &Counts,
        environment: &Environment,
    ) -> Result<Self, Error> {
        let repo = &project.git_dir;
        Ok(Self {
            branch: counts.branch.clone(),
            nook_toml: hash_at(repo, &counts.commit)?,
            commit: counts.commit.clone(),
            here: counts.here.clone(),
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
        if !known.is_watched {
            return Ok(None);
        }
        let Some(before) = &known.counted else {
            return Ok(Some(GatesChange::UnknownBefore {
                branch: self.branch.clone(),
                commit: self.commit.clone(),
                address: one_line(&self.origin.address),
                settings: { self.origin.settings() }.map(one_line).collect(),
            }));
        };
        let mut differences = before.other_origin(self);
        if before.branch != self.branch {
            differences.push(Difference::DefaultBranch {
                was: before.branch.clone(),
                is: self.branch.clone(),
            });
        }
        if before.nook_toml != self.nook_toml {
            let why = self.why(before, &known, &project.git_dir, heard)?;
            if differences.is_empty() && why == WhyChanged::AsOnGitHub {
                return Ok(None);
            }
            differences.push(Difference::NookToml {
                branch: self.branch.clone(),
                was: before.commit.clone(),
                is: self.commit.clone(),
                why,
            });
        }
        Ok((!differences.is_empty()).then_some(GatesChange::Changed(differences)))
    }

    fn other_origin(&self, now: &Self) -> Vec<Difference> {
        let (was, is) = (&self.origin, &now.origin);
        let is_elsewhere = was.address != is.address;
        let address = is_elsewhere.then(|| Difference::Address {
            was: one_line(&was.address),
            is: one_line(&is.address),
        });
        let names = was.other_settings(is).into_iter();
        // The address says it already.
        let names = names.filter(|name| !is_elsewhere || *name != "remote.origin.url");
        let names: Vec<_> = names.map(one_line).collect();
        let settings = (!names.is_empty()).then_some(Difference::Settings(names));
        address.into_iter().chain(settings).collect()
    }

    /// Why another `nook.toml` counts than `before`.
    fn why(
        &self,
        before: &Self,
        known: &Known,
        repo: &Path,
        heard: Heard,
    ) -> Result<WhyChanged, Error> {
        let last = match known.last(&self.branch) {
            Some(last) if has_commit(repo, last)? => Some(last),
            _ => None,
        };
        if let Some(last) = last
            && known.has_answered
            && (last == self.commit || hash_at(repo, last)? == self.nook_toml)
        {
            return Ok(if before.is_from_github(known, last, repo)? {
                WhyChanged::AsOnGitHub
            } else {
                WhyChanged::OwnIsGone
            });
        }
        Ok(match (heard, last) {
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

    /// Whether GitHub has named the commit, or what the commit adds to the branch there leaves the
    /// `nook.toml` as it is. A person can have pushed it meanwhile.
    fn is_from_github(&self, known: &Known, last: &str, repo: &Path) -> Result<bool, Error> {
        if known.has_named(&self.branch, &self.commit) {
            return Ok(true);
        }
        if !has_commit(repo, &self.commit)? {
            return Ok(false);
        }
        let common = git(repo, ["merge-base", &self.commit, last]).line()?;
        common.map_or(Ok(false), |common| {
            Ok(hash_at(repo, &common)? == self.nook_toml)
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

/// Somebody is at work from now on who must not change what `counts`. `None` if that cannot be read,
/// and then everything that counts later is a change.
pub(crate) fn remember(
    nook: &NookDir,
    project: &ProjectName,
    counts: Option<Counted>,
    before: Before,
) -> Result<(), Error> {
    github_base::change(nook, project, |known| {
        if before == Before::Forgotten || !known.is_watched {
            known.counted = counts;
            known.has_answered = false;
        }
        known.is_watched = true;
    })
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

#[cfg(test)]
mod tests;
