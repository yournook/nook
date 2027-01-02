//! Where a task starts in the base branch, and why there.

use std::path::Path;

use nook_protocol::base::{OnGitHub, StartedBase, StartedFrom, WhyHere};

use crate::Error;
use crate::records::config::LoadedConfig;
use crate::records::github_base::Known;
use crate::repository::branch::find_branch;
use crate::repository::project::ProjectName;
use crate::system::paths::NookDir;

/// What came of asking GitHub for the last commit of the base branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// GitHub has answered. It can also have said that it has no such branch.
    Answered,
    NoAnswer,
    NotOnGitHub,
    /// With `take_in_base = false`, and for the checks of a task alone.
    No,
}

#[derive(Debug)]
pub(crate) struct Chosen {
    branch: String,
    commit: String,
    from: StartedFrom,
}

impl Chosen {
    pub(crate) fn find(
        nook: &NookDir,
        project: &ProjectName,
        repo: &Path,
        loaded: &LoadedConfig,
        asked: Asked,
    ) -> Result<Self, Error> {
        let branch = loaded.base_branch().to_owned();
        let known = match asked {
            Asked::Answered | Asked::NoAnswer => Known::read(nook, project),
            Asked::NotOnGitHub | Asked::No => Known::default(),
        };
        let is_from_now = asked == Asked::Answered;
        let here = match find_branch(repo, &branch)? {
            Some(here) => here,
            None => {
                let Some(commit) = known.only_on_github(repo, &branch)? else {
                    return Err(Error::BranchNotFound { branch });
                };
                let from = StartedFrom::OnlyOnGitHub { is_from_now };
                return Ok(Self {
                    branch,
                    commit,
                    from,
                });
            }
        };
        let on_github = known.on_github(repo, &branch, &here)?;
        let why = match (asked, on_github) {
            (
                _,
                Some(OnGitHub {
                    commit,
                    ahead: 0,
                    behind,
                    ..
                }),
            ) => {
                let from = StartedFrom::GitHub {
                    newer: behind,
                    is_from_now,
                };
                return Ok(Self {
                    branch,
                    commit,
                    from,
                });
            }
            (Asked::No, _) => WhyHere::TurnedOff,
            (Asked::NotOnGitHub, _) => WhyHere::NotOnGitHub,
            // The commits here can have reached GitHub since.
            (Asked::NoAnswer, _) => WhyHere::NoAnswer,
            (Asked::Answered, Some(it)) => WhyHere::OwnCommits { count: it.ahead },
            (Asked::Answered, None) => WhyHere::NoBranch,
        };
        Ok(Self {
            branch,
            commit: here,
            from: StartedFrom::Here { why },
        })
    }

    /// `None` if the branch here counts.
    pub(crate) fn on_github(&self) -> Option<&str> {
        (!matches!(self.from, StartedFrom::Here { .. })).then_some(&self.commit)
    }

    /// `None` if the task needed something else and has another `start` for that.
    pub(crate) fn why(self, start: &str) -> Option<StartedBase> {
        (self.commit == start).then_some(StartedBase {
            branch: self.branch,
            from: self.from,
        })
    }
}
