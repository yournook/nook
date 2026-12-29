//! The sandbox that an agent brings along.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Kind;

/// What a command could change to get out of the sandbox or to take over a login, below the
/// home folder: the data of Nook, the settings of the agents with their hooks, the keys of SSH,
/// and what macOS starts by itself.
fn protected() -> impl Iterator<Item = &'static str> {
    let settings = Kind::all().map(|kind| kind.settings());
    { [".nook"].into_iter().chain(settings) }.chain([".ssh", "Library/LaunchAgents"])
}

/// A sandbox around the commands of an agent and what they start. The system itself limits
/// where they can write and which hosts they can reach.
///
/// It is stored with each task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sandbox {
    /// The hosts that stay reachable, each of which [`Sandbox::is_host`] takes.
    pub hosts: Vec<String>,
    /// The directories that commands may write to in addition to those that the agent opens
    /// itself, as in `nook.toml`. [`Sandbox::is_directory`] takes each of them.
    pub write: Vec<String>,
    /// Whether commands reach the servers on this machine and can start some themselves.
    pub localhost: bool,
}

impl Sandbox {
    /// Whether `text` names a host, such as `crates.io`, or all below one, such as
    /// `*.example.com`. An agent would take anything else for a host that does not exist, or
    /// for all of them.
    #[must_use]
    pub fn is_host(text: &str) -> bool {
        let below = text.strip_prefix("*.");
        let labels = below.unwrap_or(text).split('.');
        let is_label = |label: &str| {
            !label.is_empty() && { label.bytes() }
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        // `*.com` would be nearly everything.
        below.is_none_or(|below| below.contains('.')) && labels.into_iter().all(is_label)
    }

    /// Whether `text` is the path of a directory below `/` or `~/`. An agent could take a `*`
    /// for more than one of them, and `..` hides which one it is.
    #[must_use]
    pub fn is_directory(text: &str) -> bool {
        let below = text.strip_prefix("~/").or_else(|| text.strip_prefix('/'));
        below.is_some_and(|below| {
            let mut parts = Path::new(below).components();
            !below.is_empty()
                && !below.contains(['*', '?', '[', ']'])
                && parts.all(|part| matches!(part, Component::Normal(_)))
        })
    }

    /// What it is, in a few words for people.
    #[must_use]
    pub fn describe(&self) -> String {
        let hosts = self.hosts.iter().map(String::as_str);
        let reached: Vec<_> = hosts.chain(self.localhost.then_some("localhost")).collect();
        let reached = if reached.is_empty() {
            "no host".to_owned()
        } else {
            format!("only {}", reached.join(", "))
        };
        let written = if self.write.is_empty() {
            String::new()
        } else {
            format!(" and can also write in {}", self.write.join(", "))
        };
        format!("a sandbox for its commands, which reach {reached}{written}")
    }

    /// The absolute paths of the directories in [`Sandbox::write`], without links, for an agent
    /// with the variables `environment`.
    ///
    /// # Errors
    ///
    /// Fails with a sentence for the user if one of them would undo the sandbox.
    pub(crate) fn writable(
        &self,
        environment: &BTreeMap<OsString, OsString>,
    ) -> Result<Vec<String>, String> {
        if self.write.is_empty() {
            return Ok(Vec::new());
        }
        let home = environment.get(OsStr::new("HOME")).map(Path::new);
        let home = home.ok_or(
            "there is no HOME, so nobody can tell which directories `sandbox_write` of its \
             [[agent]] opens",
        )?;
        let protected: Vec<_> = protected().map(|name| real(&home.join(name))).collect();
        let writable = self.write.iter().map(|text| {
            let refused =
                |why: &str| format!("`sandbox_write` of its [[agent]] has {text:?}, which {why}");
            let dir = { text.strip_prefix("~/") }
                .map_or_else(|| PathBuf::from(text), |below| home.join(below));
            // With a `/` at the end, the system would follow a link.
            let dir: PathBuf = dir.components().collect();
            // A command can put a link in place of a directory that it may write to, and the
            // next agent would then get what the link leads to.
            if { dir.symlink_metadata() }.is_ok_and(|found| !found.is_dir()) {
                return Err(refused(
                    "is a link or a file: name the directory itself, without the link",
                ));
            }
            let dir = real(&dir);
            let opens = |kept: &&PathBuf| kept.starts_with(&dir) || dir.starts_with(kept);
            if let Some(kept) = protected.iter().find(opens) {
                return Err(refused(&format!(
                    "would let commands change {} and get around the sandbox: name only the \
                     directory that a tool needs",
                    kept.display()
                )));
            }
            { dir.into_os_string().into_string() }
                .map_err(|_| refused("leads to a path that is not UTF-8"))
        });
        writable.collect()
    }
}

/// `path` without links. What does not exist yet stays as it is.
pub(crate) fn real(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => real(parent).join(name),
            _ => path.to_owned(),
        })
}

/// Fails if one of `programs`, which a sandbox needs on the system `os`, is not in the `PATH` of
/// `environment`. Each has its package, which has the same name on the distributions that the
/// error names. An agent that `is_lead` is never without its sandbox.
pub(crate) fn check_programs(
    os: &str,
    environment: &BTreeMap<OsString, OsString>,
    programs: &[(&str, &str)],
    is_lead: bool,
) -> Result<(), String> {
    if os != "linux" {
        return Ok(());
    }
    let path = environment.get(OsStr::new("PATH"));
    let dirs: Vec<_> = path.into_iter().flat_map(std::env::split_paths).collect();
    let missing: Vec<_> = programs
        .iter()
        .filter(|(program, _)| !dirs.iter().any(|dir| dir.join(program).is_file()))
        .map(|&(_, package)| package)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let packages = missing.join(" ");
    let without = if is_lead {
        ""
    } else {
        ", or set sandbox = false in its [[agent]]"
    };
    Err(format!(
        "its sandbox needs packages that are missing: {}. Run `sudo apt-get install {packages}` \
         on Debian and Ubuntu, or `sudo dnf install {packages}` on Fedora{without}",
        missing.join(", ")
    ))
}

#[cfg(test)]
mod tests;
