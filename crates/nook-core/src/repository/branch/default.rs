//! The default branch of a repository, which is found once and kept until a file that it
//! depends on changes.
//!
//! The daemon asks for it on every batch of events, and git takes three processes or more
//! to answer. So Nook remembers the answer with the content of the files that git read for
//! it, and compares the files each time, which starts no process. These are the files:
//! - `origin/HEAD` and the branch that it points to.
//! - The local branches that git looked for, up to the one that it found, and `packed-refs`.
//! - If `origin/HEAD` did not decide: every file that can set `init.defaultBranch`, also
//!   those that do not exist yet, and `HEAD`, on which a conditional include can depend.
//!
//! A wrong default branch would give a task the wrong checks. So the answer is only kept if
//! the files explain it, and else git is asked again the next time. That happens with refs
//! in the `reftable` format, with a ref that is an alias of another one, with a directory
//! that is not the Git directory of a repository, and with a Git before 2.42, which cannot
//! say where the configuration of the user is.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::resolve_branch;
use crate::Error;
use crate::repository::git::git;
use crate::system::files::{file_error, read_if_exists};

const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";

/// Returns the name of the repository's default branch.
///
/// Only local refs are consulted and nothing is fetched. The candidates, in
/// order, are the branch `origin/HEAD` points to, `init.defaultBranch`,
/// `main` and `master`. The first one that exists as a local branch wins.
///
/// # Errors
///
/// Returns [`Error::DefaultBranchNotFound`] if none of them exists. Also fails if
/// git cannot be run.
pub fn default_branch(repo: &Path) -> Result<String, Error> {
    default_branch_at(repo).map(|(branch, _)| branch)
}

/// The default branch, as [`default_branch`] finds it, and the full hash of its commit.
pub(crate) fn default_branch_at(repo: &Path) -> Result<(String, String), Error> {
    static LAST: Mutex<BTreeMap<PathBuf, Arc<Kept>>> = Mutex::new(BTreeMap::new());
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    // Not compared under the lock, so that a slow disk holds up only its own project.
    let kept = last().get(repo).cloned();
    if let Some(kept) = kept
        && kept.files.are_unchanged()
    {
        return Ok(kept.found.clone());
    }
    let (found, files) = find(repo)?;
    if let Some(files) = files {
        let found = found.clone();
        last().insert(repo.to_owned(), Arc::new(Kept { found, files }));
    }
    Ok(found)
}

/// A default branch with its commit, and the files that it depends on.
struct Kept {
    found: (String, String),
    files: Files,
}

/// Asks git for the default branch and its commit. The files are those that it depends on,
/// or `None` if they do not explain it.
fn find(repo: &Path) -> Result<((String, String), Option<Files>), Error> {
    let target = git(repo, ["symbolic-ref", "--quiet", ORIGIN_HEAD]).line()?;
    let origin_head = target
        .as_deref()
        .and_then(|target| target.strip_prefix("refs/remotes/origin/"));
    let mut tried = Vec::new();
    let mut look_for = |name: String| {
        let commit = resolve_branch(repo, &name).ok();
        tried.push(format!("refs/heads/{name}"));
        commit.map(|commit| (name, commit))
    };
    let of_origin = origin_head.and_then(|name| look_for(name.to_owned()));
    let (found, configuration) = if let Some(found) = of_origin {
        (found, Some(Files::default()))
    } else {
        let (configured, files) = configured(repo)?;
        let fallbacks = ["main", "master"].map(str::to_owned);
        let found = configured.into_iter().chain(fallbacks).find_map(look_for);
        (found.ok_or(Error::DefaultBranchNotFound)?, files)
    };
    let refs = refs_that_explain(repo, target.as_deref(), &tried, &found.1);
    let files = configuration.zip(refs).map(|(mut files, refs)| {
        files.0.extend(refs.0);
        files
    });
    Ok((found, files))
}

/// The files of the refs, if they say what git said: `origin/HEAD` points to `target`, and
/// of the branches `tried`, only the last one exists and is at `commit`.
///
/// They are read after git was asked, so a change in between also gives `None`.
fn refs_that_explain(
    repo: &Path,
    target: Option<&str>,
    tried: &[String],
    commit: &str,
) -> Option<Files> {
    let names = [ORIGIN_HEAD].into_iter().chain(target);
    let names = names.chain(tried.iter().map(String::as_str));
    // The last one, because git writes a ref there before it deletes the file of the ref.
    let names = names.chain(["packed-refs"]);
    let files = Files::read(names.map(|name| repo.join(name))).ok()?;

    let text = |name: &str| files.text(&repo.join(name));
    let origin_head = text(ORIGIN_HEAD);
    let points_to = origin_head.as_deref().and_then(|text| {
        let target = text.strip_prefix("ref:")?;
        Some(target.trim())
    });
    let packed = text("packed-refs").unwrap_or_default();
    let commit_of = |name: &String| {
        text(name).or_else(|| {
            let mut refs = packed.lines().filter_map(|line| line.split_once(' '));
            refs.find_map(|(commit, of)| (of == name).then(|| commit.to_owned()))
        })
    };
    let (last, earlier) = tried.split_last()?;
    let is_explained = points_to == target
        && commit_of(last).as_deref() == Some(commit)
        && earlier.iter().all(|name| commit_of(name).is_none());
    is_explained.then_some(files)
}

/// `init.defaultBranch`, and the files that can set it, or `None` instead of them if they
/// are not all known or changed meanwhile.
fn configured(repo: &Path) -> Result<(Option<String>, Option<Files>), Error> {
    let Some(of_user) = files_of_user() else {
        return Ok((Settings::read(repo)?.default_branch, None));
    };
    let own = ["config", "config.worktree", "HEAD"].map(PathBuf::from);
    let paths = of_user.iter().chain(&own).map(|path| repo.join(path));
    let mut paths: BTreeSet<PathBuf> = paths.collect();
    let mut before = Files::read(paths.iter().cloned());
    let mut settings = Settings::read(repo)?;
    if !settings.files.is_subset(&paths) {
        // Only the settings name these files, which could have changed since git read them.
        paths.append(&mut settings.files);
        before = Files::read(paths.iter().cloned());
        settings = Settings::read(repo)?;
    }
    let are_known = settings.names_all_files && settings.files.is_subset(&paths);
    let files = before
        .ok()
        .filter(|files| are_known && files.are_unchanged());
    Ok((settings.default_branch, files))
}

/// The configuration files of the system and of the user, whether they exist or not, or
/// `None` if git cannot say it. They depend on the environment, which stays as it is.
fn files_of_user() -> Option<&'static [PathBuf]> {
    static FILES: OnceLock<Option<Vec<PathBuf>>> = OnceLock::new();
    let find = || {
        let mut files = Vec::new();
        for name in ["GIT_CONFIG_SYSTEM", "GIT_CONFIG_GLOBAL"] {
            // Outside of any repository, whose configuration could have an error.
            let found = git(Path::new("/"), ["var", name]).find().ok()?;
            let found = String::from_utf8(found.unwrap_or_default()).ok()?;
            files.extend(found.lines().map(PathBuf::from));
        }
        Some(files)
    };
    FILES.get_or_init(find).as_deref()
}

/// What the configuration that applies in a repository says.
struct Settings {
    default_branch: Option<String>,
    /// The files that have settings, and those that they include, also if these do not
    /// exist or their condition is not met.
    files: BTreeSet<PathBuf>,
    /// Whether `files` has all of them. Some names only git understands.
    names_all_files: bool,
}

impl Settings {
    fn read(repo: &Path) -> Result<Self, Error> {
        let args = ["config", "--list", "--show-origin", "--null"];
        let entries = git(repo, args).entries()?;
        let mut settings = Self {
            default_branch: None,
            files: BTreeSet::new(),
            names_all_files: true,
        };
        let (entries, _) = entries.as_chunks();
        for [origin, setting] in entries {
            // A setting without `=` has no value.
            let (key, value) = setting.split_once('\n').unwrap_or((setting, ""));
            if key == "init.defaultbranch" {
                let name = value.trim();
                settings.default_branch = (!name.is_empty()).then(|| name.to_owned());
            }
            // The other settings are from the environment, which stays as it is.
            let Some(file) = origin.strip_prefix("file:") else {
                continue;
            };
            settings.add_file(file_in(repo, file));
            if key == "include.path" || key.starts_with("includeif.") {
                let file = repo.join(file);
                settings.add_file(file_in(file.parent().unwrap_or(repo), value));
            }
        }
        Ok(settings)
    }

    fn add_file(&mut self, file: Option<PathBuf>) {
        self.names_all_files &= file.is_some();
        self.files.extend(file);
    }
}

/// The file that `name` in the configuration means, if it is relative to `dir`, or `None`
/// if only git knows it, as with `~user/`.
fn file_in(dir: &Path, name: &str) -> Option<PathBuf> {
    // The name was not UTF-8, or is relative to where git is installed.
    if name.contains(char::REPLACEMENT_CHARACTER) || name.starts_with("%(") {
        return None;
    }
    let Some(rest) = name.strip_prefix('~') else {
        return Some(dir.join(name));
    };
    let home = PathBuf::from(std::env::var_os("HOME")?);
    rest.strip_prefix('/').map(|rest| home.join(rest))
}

/// What files hold, in the order in which they were read.
#[derive(Default)]
struct Files(Vec<(PathBuf, Option<Content>)>);

impl Files {
    /// Fails if there is something else than a file at one of `paths`.
    fn read(paths: impl IntoIterator<Item = PathBuf>) -> Result<Self, Error> {
        let files = paths
            .into_iter()
            // Stands for no file, and its times change whenever a program writes to it.
            .filter(|path| path != Path::new("/dev/null"));
        files
            .map(|path| Content::read(&path).map(|content| (path, content)))
            .collect::<Result<_, _>>()
            .map(Self)
    }

    fn are_unchanged(&self) -> bool {
        self.0
            .iter()
            .all(|(path, content)| Content::read(path).is_ok_and(|now| now == *content))
    }

    /// What the file at `path` holds, without the space around it.
    fn text(&self, path: &Path) -> Option<String> {
        let (_, content) = self.0.iter().find(|(other, _)| other == path)?;
        let text = String::from_utf8_lossy(&content.as_ref()?.bytes);
        Some(text.trim().to_owned())
    }
}

/// What a file holds. The times alone would not do, because two changes can have the same
/// one. With them, a file that was changed and put back does not count as unchanged.
#[derive(PartialEq)]
struct Content {
    inode: u64,
    changed: (i64, i64),
    bytes: Vec<u8>,
}

impl Content {
    /// `None` if there is no file at `path`.
    fn read(path: &Path) -> Result<Option<Self>, Error> {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(file_error(path, &error)),
        };
        if !metadata.is_file() {
            return Err(Error::other(format!("{} is not a file", path.display())));
        }
        let content = read_if_exists(path)?.map(|bytes| Self {
            inode: metadata.ino(),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            bytes,
        });
        Ok(content)
    }
}

#[cfg(test)]
mod tests;
