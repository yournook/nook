//! The `nook.toml` of a repository is always read from a commit, never from a working tree, so an
//! agent cannot weaken the checks by editing it in its own worktree.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::Error;
use crate::records::github_base::Known;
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

/// The `nook.toml` is [the one that counts](Counts). GitHub is not asked.
pub fn load_project(nook: &NookDir, name: &ProjectName) -> Result<(Project, LoadedConfig), Error> {
    let project = Registry::load(nook)?.find_by_name(name)?;
    let loaded = Counts::read(nook, &project)?.load(&project.git_dir)?;
    Ok((project, loaded))
}

/// Which `nook.toml` counts, also if that one is not valid: the one that [GitHub named
/// last](crate::records::github_base) in the default branch, if the branch here is a part of that,
/// and otherwise the one here. So a run that starts from what GitHub has gets the gates that are
/// there.
pub(crate) struct Counts {
    home: Settings,
    /// The default branch.
    pub(crate) branch: String,
    /// Its last commit here.
    pub(crate) here: String,
    /// The commit that the `nook.toml` is from.
    pub(crate) commit: String,
    from: Option<SettingsFrom>,
    takes_in_base: bool,
}

impl Counts {
    pub(crate) fn read(nook: &NookDir, project: &Project) -> Result<Self, Error> {
        let repo = &project.git_dir;
        let (branch, here) = default_branch_at(repo)?;
        let home = home_settings(nook)?;
        let takes_in_base = takes_in_base(&home, repo, &here);
        let on_github = if takes_in_base {
            Known::read(nook, &project.name).on_github(repo, &branch, &here)?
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
            _ => here.clone(),
        };
        Ok(Self {
            home,
            branch,
            here,
            commit,
            from,
            takes_in_base,
        })
    }

    pub(crate) fn load(self, repo: &Path) -> Result<LoadedConfig, Error> {
        let mut loaded = with_home(self.home, repo, &self.branch, self.commit)?;
        loaded.settings_from = self.from;
        loaded.config.take_in_base = self.takes_in_base;
        Ok(loaded)
    }
}

/// The `nook.toml` here says it, also for the run itself. That of GitHub counts only because nook
/// asks there, so it could turn that off, but never on again. One that is not valid turns nothing
/// off.
fn takes_in_base(home: &Settings, repo: &Path, here: &str) -> bool {
    let ours = project_settings(repo, here).ok();
    let ours = ours.and_then(|settings| settings.worktree.take_in_base);
    ours.or(home.worktree.take_in_base).unwrap_or(true)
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
