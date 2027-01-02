//! The default branch, kept until a file that it depends on changes, because git takes three
//! processes or more to find it, and the daemon asks on every batch of events.
//!
//! A wrong default branch would give a task the wrong checks. So the answer is only kept if the
//! files that git read for it explain it. They do not with refs in the `reftable` format, with a
//! ref that is an alias, and with a Git before 2.42, which cannot say where the configuration of
//! the user is.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::{find_branch, resolve_branch};
use crate::Error;
use crate::repository::git::git;
use crate::system::files::{file_error, read_if_exists};

const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";
const PACKED_REFS: &str = "packed-refs";

/// The first that exists as a local branch: what `origin/HEAD` points to, `init.defaultBranch`,
/// `main`, `master`. Nothing is fetched.
pub fn default_branch(repo: &Path) -> Result<String, Error> {
    default_branch_at(repo).map(|(branch, _)| branch)
}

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

/// As [`find_branch`], kept in the same way.
pub(crate) fn commit_at(repo: &Path, branch: &str) -> Result<Option<String>, Error> {
    type Last = BTreeMap<(PathBuf, String), Arc<(Option<String>, Files)>>;
    const LAST: usize = 64;
    static COMMITS: Mutex<Last> = Mutex::new(BTreeMap::new());
    let last = || COMMITS.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (repo.to_owned(), branch.to_owned());
    let kept = last().get(&key).cloned();
    if let Some(kept) = kept
        && kept.1.are_unchanged()
    {
        return Ok(kept.0.clone());
    }
    let commit = find_branch(repo, branch)?;
    let name = format!("refs/heads/{branch}");
    let files = Files::read([&*name, PACKED_REFS].map(|name| repo.join(name)));
    if let Ok(files) = files
        && files.commit_of(repo, &name) == commit
    {
        let mut last = last();
        if last.len() == LAST {
            last.clear();
        }
        last.insert(key, Arc::new((commit.clone(), files)));
    }
    Ok(commit)
}

struct Kept {
    found: (String, String),
    files: Files,
}

/// The files are `None` if they do not explain the answer.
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

/// `None` if the files of the refs do not say what git said. They are read after git was asked, so
/// a change in between also gives `None`.
fn refs_that_explain(
    repo: &Path,
    target: Option<&str>,
    tried: &[String],
    commit: &str,
) -> Option<Files> {
    let names = [ORIGIN_HEAD].into_iter().chain(target);
    let names = names.chain(tried.iter().map(String::as_str));
    // `packed-refs` is last: git writes a ref there before it deletes its file.
    let names = names.chain([PACKED_REFS]);
    let files = Files::read(names.map(|name| repo.join(name))).ok()?;

    let origin_head = files.text(&repo.join(ORIGIN_HEAD));
    let points_to = origin_head.as_deref().and_then(|text| {
        let target = text.strip_prefix("ref:")?;
        Some(target.trim())
    });
    let commit_of = |name: &String| files.commit_of(repo, name);
    let (last, earlier) = tried.split_last()?;
    let is_explained = points_to == target
        && commit_of(last).as_deref() == Some(commit)
        && earlier.iter().all(|name| commit_of(name).is_none());
    is_explained.then_some(files)
}

/// The files that can set `init.defaultBranch` are `None` if they are not all known or changed
/// meanwhile.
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
        // These files could have changed since git read them.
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

/// Also the configuration files that do not exist. `None` if git cannot say where they are.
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

struct Settings {
    default_branch: Option<String>,
    /// Also the files that are included, if they do not exist or their condition is not met.
    files: BTreeSet<PathBuf>,
    /// Some names only git understands.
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
            // The other settings are from the environment, which stays.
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

/// `None` if only git knows the file, as with `~user/`.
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

#[derive(Default)]
struct Files(Vec<(PathBuf, Option<Content>)>);

impl Files {
    fn read(paths: impl IntoIterator<Item = PathBuf>) -> Result<Self, Error> {
        let files = paths
            .into_iter()
            // The times of `/dev/null` change whenever a program writes to it.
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

    /// What the file of the ref `name` says, or else `packed-refs`.
    fn commit_of(&self, repo: &Path, name: &str) -> Option<String> {
        self.text(&repo.join(name)).or_else(|| {
            let packed = self.text(&repo.join(PACKED_REFS))?;
            let mut refs = packed.lines().filter_map(|line| line.split_once(' '));
            refs.find_map(|(commit, of)| (of == name).then(|| commit.to_owned()))
        })
    }

    fn text(&self, path: &Path) -> Option<String> {
        let (_, content) = self.0.iter().find(|(other, _)| other == path)?;
        let text = String::from_utf8_lossy(&content.as_ref()?.bytes);
        Some(text.trim().to_owned())
    }
}

/// Two changes can have the same times. A file that was changed and put back counts as changed.
#[derive(PartialEq)]
struct Content {
    inode: u64,
    changed: (i64, i64),
    bytes: Vec<u8>,
}

impl Content {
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
