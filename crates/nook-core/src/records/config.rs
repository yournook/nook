//! Loading and validation of `nook.toml`.
//!
//! Two files of the same format can configure a task: `~/.nook/nook.toml`
//! holds what applies to every project, and the `nook.toml` of a repository
//! what applies to that project. Both are optional. The file of the repository
//! is always read from a commit, never from a working tree, so an agent cannot
//! weaken the checks by editing it in its own worktree.
//!
//! Each text is parsed once, here, into [`Settings`], and [`merge`]
//! makes one [`Config`] of them. Everything downstream trusts that type.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::Error;
use crate::repository::branch::{default_branch_at, resolve_branch};
use crate::repository::git::git;
use crate::repository::project::{Project, ProjectName, Registry};
use crate::system::paths::NookDir;

pub use nook_protocol::config::*;

pub use settings::{Settings, merge};

pub mod event;
pub mod reader;
mod settings;

pub(crate) const CONFIG_FILE: &str = "nook.toml";

/// Reads and validates both files and merges them: `~/.nook/nook.toml` as it is
/// now, and the `nook.toml` of `repo` as committed on the local branch `branch`.
/// A file that does not exist has no settings.
///
/// Only `refs/heads/<branch>` is consulted, so a tag or another ref with the
/// same name cannot stand in for the branch. The branch is resolved to a
/// commit first and the file is read from that commit, so a branch that moves
/// meanwhile cannot cause a mismatch. The working tree is never consulted.
/// `repo` is any path inside the repository.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] if `branch` is not a local branch. Also fails
/// if a file is not valid, if the one of the repository is not a regular file, if
/// `~/.nook/nook.toml` cannot be read, and if git cannot be run.
pub fn load(nook: &NookDir, repo: &Path, branch: &str) -> Result<LoadedConfig, Error> {
    load_at(nook, repo, branch, resolve_branch(repo, branch)?)
}

/// As [`load`], from `config_commit`, which `branch` points to.
fn load_at(
    nook: &NookDir,
    repo: &Path,
    branch: &str,
    config_commit: String,
) -> Result<LoadedConfig, Error> {
    let project = project_settings(repo, &config_commit)?;
    let config = merge(home_settings(nook)?, project);
    tracing::debug!(%branch, %config_commit, "loaded the configuration");
    Ok(LoadedConfig {
        config,
        branch: branch.to_owned(),
        config_commit,
    })
}

/// The project `name` and its configuration, from the default branch of its
/// repository and from `~/.nook/nook.toml`.
///
/// # Errors
///
/// Returns the errors of [`Registry::load`], [`Registry::find_by_name`],
/// [`default_branch`](crate::repository::branch::default_branch), and [`load`].
pub fn load_project(nook: &NookDir, name: &ProjectName) -> Result<(Project, LoadedConfig), Error> {
    let project = Registry::load(nook)?.find_by_name(name)?;
    let (branch, commit) = default_branch_at(&project.git_dir)?;
    let loaded = load_at(nook, &project.git_dir, &branch, commit)?;
    Ok((project, loaded))
}

/// Reads and validates `~/.nook/nook.toml`. Without that file, there are no
/// settings for every project.
///
/// # Errors
///
/// Fails if the file cannot be read, also if it is a symbolic link to nothing, and if it
/// is not valid.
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

/// The settings in the `nook.toml` at the root of `commit`, if it has one.
///
/// The daemon asks again and again, and what a commit has never changes. So the settings
/// of the last commit of each repository are kept, which takes no git to read again.
fn project_settings(repo: &Path, commit: &str) -> Result<Settings, Error> {
    static LAST: Mutex<BTreeMap<PathBuf, (String, Settings)>> = Mutex::new(BTreeMap::new());
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((of, settings)) = last().get(repo)
        && of == commit
    {
        return Ok(settings.clone());
    }
    let settings = read_project_settings(repo, commit)?;
    last().insert(repo.to_owned(), (commit.to_owned(), settings.clone()));
    Ok(settings)
}

/// Reads and validates the `nook.toml` at the root of `commit`, if it has one.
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

/// The [`Config::kind_hints`] of a project with the settings `home` for every project and the
/// `nook.toml` in `root`, the root of a working tree, which the user is about to commit. If
/// that file cannot be read, only `home` counts.
pub(crate) fn kind_hints_in(home: Settings, root: &Path) -> Vec<String> {
    let bytes = fs::read(root.join(CONFIG_FILE)).ok();
    let project = bytes.and_then(|bytes| parse_bytes(ConfigFile::Project, bytes).ok());
    merge(home, project.unwrap_or_default()).kind_hints()
}

/// The configuration that a project gets once the `nook.toml` in `root`, the root of a
/// working tree, is committed as it is now. Without that file, only `~/.nook/nook.toml`
/// counts.
///
/// # Errors
///
/// Fails if a file cannot be read or is not valid.
pub(crate) fn load_as_written(nook: &NookDir, root: &Path) -> Result<Config, Error> {
    let path = root.join(CONFIG_FILE);
    let project = match fs::read(&path) {
        Ok(bytes) => parse_bytes(ConfigFile::Project, bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Settings::default(),
        Err(source) => {
            return Err(Error::failed(
                format!("could not read {}", path.display()),
                source,
            ));
        }
    };
    Ok(merge(home_settings(nook)?, project))
}

/// Creates a `nook.toml` with the content `text` in `root`, the root of a working tree.
///
/// Returns `false`, and changes nothing, if something of that name exists.
///
/// # Errors
///
/// Fails if the file cannot be written.
pub(crate) fn create(root: &Path, text: &str) -> Result<bool, Error> {
    let path = root.join(CONFIG_FILE);
    // `create_new` never opens an existing file, not even one that appears
    // at the same moment.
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

/// An error for a problem with the file as a whole rather than with one key.
fn file_issue(file: ConfigFile, message: &str) -> Error {
    invalid(file, &[format!("{CONFIG_FILE}: {message}")])
}

fn invalid(file: ConfigFile, issues: &[String]) -> Error {
    Error::other(format!("{file} is not valid:\n{}", issues.join("\n")))
}

#[cfg(test)]
mod tests;
