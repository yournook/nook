//! The `nook.toml` of a repository is always read from a commit, never from a working tree, so an
//! agent cannot weaken the checks by editing it in its own worktree.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use sha2::{Digest as _, Sha256};
use toml::Table;

use crate::Error;
use crate::records::github_base::{self, Known};
use crate::repository::branch::{default_branch_at, resolve_branch};
use crate::repository::git::git;
use crate::repository::project::{Project, ProjectName, Registry};
use crate::system::paths::NookDir;

pub use nook_protocol::config::*;

use nook_protocol::base::SettingsFrom;

pub use settings::{Settings, merge};

pub mod event;
pub mod reader;
mod settings;

pub(crate) const CONFIG_FILE: &str = "nook.toml";

/// A file that does not exist has no settings.
///
/// Only `refs/heads/<branch>` is consulted, so a tag with the same name cannot stand in for the
/// branch. The file is read from the commit, so a branch that moves meanwhile cannot cause a
/// mismatch.
pub fn load(nook: &NookDir, repo: &Path, branch: &str) -> Result<LoadedConfig, Error> {
    load_at(nook, repo, branch, resolve_branch(repo, branch)?)
}

/// The `config_commit` is of the `branch`, but need not be the last one that is here.
pub(crate) fn load_at(
    nook: &NookDir,
    repo: &Path,
    branch: &str,
    config_commit: String,
) -> Result<LoadedConfig, Error> {
    with_home(home_settings(nook)?, repo, branch, config_commit)
}

fn with_home(
    home: Settings,
    repo: &Path,
    branch: &str,
    config_commit: String,
) -> Result<LoadedConfig, Error> {
    let project = project_settings(repo, &config_commit)?;
    let config = merge(home, project);
    tracing::debug!(%branch, %config_commit, "loaded the configuration");
    Ok(LoadedConfig {
        config,
        branch: branch.to_owned(),
        config_commit,
        settings_from: None,
    })
}

/// The `nook.toml` is the one that [GitHub named last](github_base) in the default branch, if the
/// branch here is a part of that, and otherwise the one here. So a run that starts from what GitHub
/// has gets the gates that are there. GitHub is not asked.
pub fn load_project(nook: &NookDir, name: &ProjectName) -> Result<(Project, LoadedConfig), Error> {
    let project = Registry::load(nook)?.find_by_name(name)?;
    let repo = &project.git_dir;
    let (branch, here) = default_branch_at(repo)?;
    let home = home_settings(nook)?;
    let on_github = if takes_in_base(&home, repo, &here) {
        Known::read(nook, name).on_github(repo, &branch, &here)?
    } else {
        None
    };
    let is_same = |commit| {
        let settings = |commit| project_settings(repo, commit).ok();
        settings(commit).is_some_and(|there| settings(&here) == Some(there))
    };
    let from = on_github
        .as_ref()
        .and_then(|it| match (it.ahead, it.behind) {
            _ if is_same(&it.commit) => None,
            (0, newer) => Some(SettingsFrom::GitHub {
                branch: branch.clone(),
                newer,
            }),
            (own, _) => Some(SettingsFrom::Here {
                branch: branch.clone(),
                own,
            }),
        });
    let commit = match on_github {
        Some(on_github) if on_github.ahead == 0 => on_github.commit,
        _ => here,
    };
    let loaded = with_home(home, repo, &branch, commit)?;
    Ok((
        project,
        LoadedConfig {
            settings_from: from,
            ..loaded
        },
    ))
}

/// The `nook.toml` here says it, because otherwise one would have to know first which one counts.
/// One that is not valid turns nothing off.
fn takes_in_base(home: &Settings, repo: &Path, here: &str) -> bool {
    let ours = project_settings(repo, here).ok();
    let ours = ours.and_then(|settings| settings.worktree.take_in_base);
    ours.or(home.worktree.take_in_base).unwrap_or(true)
}

/// Whether `loaded` has another `nook.toml` than there was before somebody began to work, and
/// GitHub does not have it either.
pub(crate) fn is_new_here(
    nook: &NookDir,
    project: &Project,
    loaded: &LoadedConfig,
) -> Result<bool, Error> {
    let known = Known::read(nook, &project.name);
    let Some(last) = known.nook_toml.as_ref().filter(|_| known.is_watched) else {
        return Ok(false);
    };
    let (branch, commit) = (&loaded.branch, &loaded.config_commit);
    if known.has_named(branch, commit) || *last == hash_at(&project.git_dir, commit)? {
        return Ok(false);
    }
    let on_github = known.on_github(&project.git_dir, branch, commit)?;
    Ok(on_github.is_none_or(|it| it.ahead > 0))
}

/// What is known of the `nook.toml` that counted before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Before {
    Forgotten,
    /// It stays if somebody is already at work.
    CountsIfWatched,
}

/// Somebody is at work from now on who must not change the `nook.toml` of `loaded`, so any other
/// one is [new](is_new_here).
pub(crate) fn remember(
    nook: &NookDir,
    project: &Project,
    loaded: &LoadedConfig,
    before: Before,
) -> Result<(), Error> {
    let hash = hash_at(&project.git_dir, &loaded.config_commit)?;
    github_base::change(nook, &project.name, |known| {
        if before == Before::Forgotten || !known.is_watched {
            known.nook_toml = Some(hash);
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

/// Without `~/.nook/nook.toml`, there are no settings.
pub fn home_settings(nook: &NookDir) -> Result<Settings, Error> {
    let path = nook.config_file();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            return Ok(Settings::default());
        }
        Err(source) => {
            return Err(Error::failed(
                format!("could not read {}", path.display()),
                source,
            ));
        }
    };
    parse_bytes(ConfigFile::Home, bytes)
}

/// The daemon asks again and again, so the settings of the last two commits of each repository are
/// kept, which takes no git to read again. There are two because the branch here and the one on
/// GitHub can have different ones.
fn project_settings(repo: &Path, commit: &str) -> Result<Settings, Error> {
    static LAST: Mutex<BTreeMap<PathBuf, Vec<(String, Settings)>>> = Mutex::new(BTreeMap::new());
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(kept) = last().get(repo)
        && let Some((_, settings)) = kept.iter().find(|(of, _)| of == commit)
    {
        return Ok(settings.clone());
    }
    let settings = read_project_settings(repo, commit)?;
    let mut last = last();
    let kept = last.entry(repo.to_owned()).or_default();
    kept.insert(0, (commit.to_owned(), settings.clone()));
    kept.truncate(2);
    Ok(settings)
}

fn read_project_settings(repo: &Path, commit: &str) -> Result<Settings, Error> {
    let Some(entry) = git(repo, ["ls-tree", "--full-tree", commit, "--", CONFIG_FILE]).line()?
    else {
        return Ok(Settings::default());
    };
    let mode = entry.split_whitespace().next().unwrap_or_default();
    if !matches!(mode, "100644" | "100755") {
        let found = match mode {
            "040000" => "a directory".to_owned(),
            "120000" => "a symbolic link".to_owned(),
            "160000" => "a submodule".to_owned(),
            _ => format!("an entry of mode {mode}"),
        };
        let message = format!("must be a regular file, found {found}");
        return Err(file_issue(ConfigFile::Project, &message));
    }
    let spec = format!("{commit}:{CONFIG_FILE}");
    let bytes = git(repo, ["cat-file", "blob", &spec])
        .find()?
        .unwrap_or_default();
    parse_bytes(ConfigFile::Project, bytes)
}

fn parse_bytes(file: ConfigFile, bytes: Vec<u8>) -> Result<Settings, Error> {
    let text =
        String::from_utf8(bytes).map_err(|_| file_issue(file, "the file is not valid UTF-8"))?;
    Settings::parse(file, &text)
}

/// The `nook.toml` is that of a working tree, which the user is about to commit. If it cannot be
/// read, only `home` counts.
pub(crate) fn kind_hints_in(home: Settings, root: &Path) -> Vec<String> {
    let bytes = fs::read(root.join(CONFIG_FILE)).ok();
    let project = bytes.and_then(|bytes| parse_bytes(ConfigFile::Project, bytes).ok());
    merge(home, project.unwrap_or_default()).kind_hints()
}

/// Returns `false`, and changes nothing, if a `nook.toml` exists.
pub(crate) fn create(root: &Path, text: &str) -> Result<bool, Error> {
    let path = root.join(CONFIG_FILE);
    // `create_new` never opens an existing file, not even one that appears right now.
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(text.as_bytes()));
    match created {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(source) => Err(Error::failed(
            format!("could not create {}", path.display()),
            source,
        )),
    }
}

fn file_issue(file: ConfigFile, message: &str) -> Error {
    invalid(file, &[format!("{CONFIG_FILE}: {message}")])
}

fn invalid(file: ConfigFile, issues: &[String]) -> Error {
    Error::other(format!("{file} is not valid:\n{}", issues.join("\n")))
}

#[cfg(test)]
mod tests;
