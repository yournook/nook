//! Whom nook asks for what GitHub has.
//!
//! The settings of the repository decide that, and every agent can write them. Some are legitimate,
//! such as a key of its own in `core.sshCommand`. So they are read once, and the question is asked
//! outside of any repository with exactly what was read: a change during the question has no effect
//! on it. Whoever compares the [`Origin`] with an earlier one sees every other change, except that
//! of a login: a new token lets nobody else answer for GitHub.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::Error;
use crate::repository::git::{Git, Hooks, without_logins};
use crate::repository::github::{REMOTE, parse_url, run};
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
    /// What the repository says of this: the names, without logins, each with a hash of its values.
    /// The settings of the user are not in it.
    settings: BTreeMap<String, String>,
}

impl Origin {
    /// Such as `yournook/nook`.
    pub(crate) fn on_github(&self) -> Option<String> {
        parse_url(&self.address)
    }

    /// The names of its settings.
    pub(crate) fn settings(&self) -> impl Iterator<Item = &str> {
        self.settings.keys().map(String::as_str)
    }

    /// The names of the settings that `other` does not have, or not with the same values.
    pub(crate) fn other_settings<'a>(&'a self, other: &'a Self) -> Vec<&'a str> {
        let names: BTreeSet<_> = { self.settings.keys() }
            .chain(other.settings.keys())
            .collect();
        { names.into_iter() }
            .filter(|name| self.settings.get(*name) != other.settings.get(*name))
            .map(String::as_str)
            .collect()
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
        let mut hashes: BTreeMap<String, Sha256> = BTreeMap::new();
        let mut options = Vec::new();
        let mut parts = listed.split(|byte| *byte == 0);
        while let (Some(scope), Some(option)) = (parts.next(), parts.next()) {
            let name = option.split(|byte| *byte == b'\n').next();
            let name = String::from_utf8_lossy(name.unwrap_or_default());
            if !decides(&name) {
                continue;
            }
            // One without a value is on.
            let value = option.get(name.len() + 1..).unwrap_or(b"true");
            if matches!(scope, b"local" | b"worktree") && !is_login(&name, value) {
                let hash = hashes.entry(without_logins(&name)).or_default();
                hash.update(without_login_in(&name, value));
                hash.update([0]);
            }
            options.push((name.into_owned(), OsStr::from_bytes(value).to_owned()));
        }
        let mut remote = Self {
            repo,
            environment,
            options,
            origin: Origin {
                address: String::new(),
                settings: { hashes.into_iter() }
                    .map(|(name, hash)| (name, format!("{:x}", hash.finalize())))
                    .collect(),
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
        // Git also lists each ref whose name only ends in one of these.
        let args = ["ls-remote", "--quiet", REMOTE].into_iter().chain(names);
        let git = self.git(args).without_prompt();
        let output = run(git, &[], TIMEOUT).map_err(|error| failed(&error.to_string()))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            return Err(failed(&without_logins(said.trim())));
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

/// Whether the setting only says who asks. Git sends the cookies and these headers to the same
/// address as before. Another header, such as `Host`, could reach somebody else there.
fn is_login(name: &str, value: &[u8]) -> bool {
    let Some(name) = name.strip_prefix("http.") else {
        return false;
    };
    match name.rsplit('.').next() {
        Some("cookiefile") => true,
        Some("extraheader") => {
            let value = String::from_utf8_lossy(value);
            let header = value.split(':').next().unwrap_or_default();
            let header = header.trim().to_ascii_lowercase();
            let is_known = ["authorization", "proxy-authorization", "cookie"];
            // A second line would be another header.
            !value.contains(char::is_control)
                && (is_known.contains(&header.as_str()) || header.contains("token"))
        }
        _ => false,
    }
}

/// The value of a setting that names an address, without the login there.
fn without_login_in<'v>(name: &str, value: &'v [u8]) -> Cow<'v, [u8]> {
    let is_proxy = name.rsplit('.').next() == Some("proxy");
    if !is_proxy && name != "remote.origin.url" && !name.ends_with(".insteadof") {
        return Cow::Borrowed(value);
    }
    let value = String::from_utf8_lossy(value);
    let value = match value.rsplit_once('@') {
        // That of a proxy can be without `http://`.
        Some((_, host)) if is_proxy && !value.contains("://") => host.to_owned(),
        _ => without_logins(&value),
    };
    Cow::Owned(value.into_bytes())
}

#[cfg(test)]
mod tests;
