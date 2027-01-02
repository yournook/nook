//! Whom nook asks for what GitHub has.
//!
//! The settings of the repository decide that, and every agent can write them. Some are legitimate,
//! such as a key of its own in `core.sshCommand`. So they are read once, and the question is asked
//! outside of any repository with exactly what was read: a change during the question has no effect
//! on it. Whoever compares the [`Origin`] with an earlier one sees every other change.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::Error;
use crate::repository::git::{Git, Hooks, without_logins};
use crate::repository::github::{REMOTE, is_lost, parse_url, run};
use crate::system::environment::Environment;

/// The question waits that long for the remote.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);

/// Everything in them counts, for example `http.<url>.proxy`. What pushes are for is not in question.
const SECTIONS: [&str; 5] = ["credential", "http", "protocol", "ssh", "url"];

const KEYS: [&str; 8] = [
    "core.askpass",
    "core.gitproxy",
    "core.sshcommand",
    "remote.origin.proxy",
    "remote.origin.proxyauthmethod",
    "remote.origin.uploadpack",
    "remote.origin.url",
    "remote.origin.vcs",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Origin {
    /// Where Git goes, without logins. The name of the remote if it has no address.
    pub(crate) address: String,
    /// A hash of what the repository says of this. The settings of the user are not in it.
    settings: String,
}

impl Origin {
    /// Such as `yournook/nook`.
    pub(crate) fn on_github(&self) -> Option<String> {
        parse_url(&self.address)
    }
}

#[derive(Debug)]
pub(crate) struct Remote<'a> {
    pub(crate) repo: &'a Path,
    pub(crate) environment: &'a Environment,
    options: Vec<(String, OsString)>,
    pub(crate) origin: Origin,
}

impl<'a> Remote<'a> {
    pub(crate) fn read(repo: &'a Path, environment: &'a Environment) -> Result<Self, Error> {
        let args = ["config", "--list", "--null", "--show-scope"];
        let listed = Git::new(Hooks::Off, Some(environment), repo)
            .args(args)
            .bytes()?;
        let mut hash = Sha256::new();
        let mut options = Vec::new();
        let mut parts = listed.split(|byte| *byte == 0);
        while let (Some(scope), Some(option)) = (parts.next(), parts.next()) {
            let name = option.split(|byte| *byte == b'\n').next();
            let name = String::from_utf8_lossy(name.unwrap_or_default());
            if !decides(&name) {
                continue;
            }
            if matches!(scope, b"local" | b"worktree") {
                hash.update(option);
                hash.update([0]);
            }
            // One without a value is on.
            let value = option.get(name.len() + 1..).unwrap_or(b"true");
            options.push((name.into_owned(), OsStr::from_bytes(value).to_owned()));
        }
        let mut remote = Self {
            repo,
            environment,
            options,
            origin: Origin {
                address: String::new(),
                settings: format!("{:x}", hash.finalize()),
            },
        };
        remote.origin.address = remote.address()?;
        Ok(remote)
    }

    pub(crate) fn is_github(&self) -> bool {
        self.origin.on_github().is_some()
    }

    fn address(&self) -> Result<String, Error> {
        let address = self.git(["ls-remote", "--get-url", REMOTE]).text()?;
        Ok(without_logins(address.trim()))
    }

    /// The commits of those of the refs `names` that it has.
    pub(crate) fn tips<'n>(
        &self,
        names: impl Iterator<Item = &'n str>,
    ) -> Result<HashMap<String, String>, Error> {
        let failed = |detail: &str| Error::git("ls-remote", detail);
        let no_answer = |detail: String| Error::NoAnswer {
            what: "git ls-remote failed".to_owned(),
            detail,
        };
        // Git also lists each ref whose name only ends in one of these.
        let args = ["ls-remote", "--quiet", REMOTE].into_iter().chain(names);
        let git = self.git(args).without_prompt();
        let output = run(git, &[], TIMEOUT).map_err(|error| match error.kind() {
            io::ErrorKind::TimedOut => no_answer(error.to_string()),
            _ => failed(&error.to_string()),
        })?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = without_logins(said.trim());
            return Err(if is_lost(&said) {
                no_answer(said)
            } else {
                failed(&said)
            });
        }
        let listed = String::from_utf8_lossy(&output.stdout);
        let listed = listed.lines().filter_map(|line| line.split_once('\t'));
        Ok(listed
            .map(|(commit, name)| (name.to_owned(), commit.to_owned()))
            .collect())
    }

    fn git<'n>(&self, args: impl IntoIterator<Item = &'n str>) -> Git {
        Git::new(Hooks::Off, Some(self.environment), self.repo)
            .only_with(&self.options)
            .args(args)
    }
}

/// Git prints the section and the last part of the name in small letters.
fn decides(name: &str) -> bool {
    let section = name.split('.').next().unwrap_or_default();
    (SECTIONS.contains(&section) && !name.ends_with(".pushinsteadof")) || KEYS.contains(&name)
}

#[cfg(test)]
mod tests;
