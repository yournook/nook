//! Finding out what changed in the clones of other projects while an agent could read them.
//!
//! Nook reads each clone right before the agent starts ([`read`]) and compares it after the agent
//! has ended ([`compare`]): the refs that hold work, the Git settings with the hooks, the branch
//! that is checked out, the index, and every file that Git does not ignore. A file that is as it is
//! committed is known by its commit. Of any other one, Nook reads the content.
//!
//! Git starts programs that the settings of a clone name, such as a filter, when it looks at the
//! files. The agent may have set one, and it would run with the rights of Nook. So the settings are
//! compared first, without starting anything. If one changed, Nook looks at the refs and at nothing
//! else, and the rest is not known.
//!
//! What Nook did there itself is no difference: the branches of its tasks, by the same rule as in
//! the repository of a task, with the settings of these branches, and its fetches, which bring no
//! tag and change no branch of the clone. A task that agents work on there has a worktree of its
//! own, so no file of it is in the clone.
//!
//! All worktrees of a repository share its stashes, so a new one can be of a task there. It takes
//! nothing away, and what it took out of the files of the clone is seen in the files. So only a
//! stash that is gone counts.
//!
//! Who made any other difference is not known, because people work in their clones at any time. So
//! nothing is undone, and a [signal](crate::judgment) lets a person decide.
//!
//! These do not count: ignored files, because builds, editors, and servers write them all the time;
//! what is inside another repository there, apart from the commit of a submodule; and a file that
//! Git was told to take for unchanged.
//!
//! The disk of another project may never answer. So each clone is read in a thread of its own that
//! holds no lock, and is given up after a limit. What could not be read is never taken for
//! unchanged.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{RepoChanged, RepoGiven};
use crate::Error;
use crate::error::describe;
use crate::event::RefChange;
use crate::git::git;
use crate::lock::ProjectLock;
use crate::paths::NookDir;
use crate::project::{ProjectName, Registry};
use crate::refs::{self, Snapshot, differences, hash};
use crate::store::EventStore;
use crate::task::Task;
use crate::task_git::dir_of;

/// What a change of the branch that is checked out is called.
const CHECKED_OUT: &str = "the checked out branch";

/// What a stash that is gone is called.
const STASH: &str = "refs/stash";

/// What a change of the Git directory is called that Git takes for the clone.
const GIT_DIR: &str = "the Git directory of the clone";

/// Why only the settings and the refs are compared.
const CAN_START: &str = "Git could start a program that a changed setting names";

/// Why nothing is compared while something of the agent may still run.
pub(crate) const MAY_STILL_RUN: &str =
    "a process of that agent may still run, which could change it at any time";

/// Up to this size, the content of a file is compared, and otherwise its size and its time.
const READ_WHOLE: u64 = 1024 * 1024;

/// How long to look if somebody waits for the end: the user who stopped the task, or whoever waits
/// for the daemon to stop or to start. Both give up after a few seconds more.
pub(crate) const LIMIT_IF_STOPPED: Duration = Duration::from_secs(3);

/// How often is looked whether the lock of the other project is free.
const POLL: Duration = Duration::from_millis(20);

/// The clone of another project as it was right before an agent started that can read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CloneRead {
    repo: RepoGiven,
    /// Why it is not known, if so.
    state: Result<CloneState, String>,
}

/// What is compared of a clone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CloneState {
    /// The last event of its project before the rest was read, which tells the states that its
    /// tasks had.
    as_of: u64,
    /// What each setting held, as in [`RefChange`].
    settings: BTreeMap<String, String>,
    /// What each ref held, as in [`RefChange`].
    refs: BTreeMap<String, String>,
    contents: Contents,
}

/// What Git says about a clone only while it can start what the settings there name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Contents {
    /// The branch that is checked out, or the commit if there is none.
    checked_out: String,
    /// The commit of each stash.
    stashes: BTreeSet<String>,
    /// Each file that is not as it is committed, with what tells its content from another one.
    files: BTreeMap<String, String>,
}

/// What is not as it was in a clone.
#[derive(Debug, Default)]
struct Changes {
    /// The refs and settings.
    refs: Vec<RefChange>,
    files: Vec<String>,
    /// Why nobody knows what else changed, if so.
    not_compared: Option<String>,
}

/// Reads the clones that an agent is about to get. This blocks, at most for `limit`.
pub(crate) fn read(nook: &NookDir, given: Vec<RepoGiven>, limit: Duration) -> Vec<CloneRead> {
    let nook = nook.clone();
    let read = each_within(given, limit, move |repo| CloneState::read(&nook, repo));
    { read.into_iter() }
        .map(|(repo, state)| CloneRead { repo, state })
        .collect()
}

/// What is not as it was `before`, for each clone where that is so or not known. This blocks, at
/// most for `limit`.
pub(crate) fn compare(nook: &NookDir, before: Vec<CloneRead>, limit: Duration) -> Vec<RepoChanged> {
    let nook = nook.clone();
    let compared = each_within(before, limit, move |before: &CloneRead| {
        let state = before.state.as_ref().map_err(|why| {
            Error::other(format!("how it was before the agent is not known: {why}"))
        })?;
        // The other half is for the disk. So a change is still named if a step of Nook takes long.
        state.changes(&nook, &before.repo, limit / 2)
    });
    { compared.into_iter() }
        .filter_map(|(before, changes)| match changes {
            Ok(Changes {
                refs,
                files,
                not_compared,
            }) => RepoChanged::new(before.repo, refs, files, not_compared),
            Err(why) => Some(RepoChanged::unknown(before.repo, why)),
        })
        .collect()
}

/// Every clone of `before` as one that was not compared because of `why`.
pub(crate) fn not_compared(before: Vec<CloneRead>, why: &str) -> Vec<RepoChanged> {
    let clones = before.into_iter();
    clones
        .map(|before| RepoChanged::unknown(before.repo, why.to_owned()))
        .collect()
}

/// Does `work` for all of `items` at once, and returns what came of each, or why nothing did. One
/// that takes longer than `limit` is left to itself.
fn each_within<T, R>(
    items: Vec<T>,
    limit: Duration,
    work: impl Fn(&T) -> Result<R, Error> + Clone + Send + 'static,
) -> Vec<(T, Result<R, String>)>
where
    T: Clone + Send + 'static,
    R: Send + 'static,
{
    let end = Instant::now() + limit;
    let begun = items.into_iter().map(|item| {
        let (tell, told) = mpsc::channel();
        let (work, of) = (work.clone(), item.clone());
        // Nobody waits for it anymore if this fails.
        thread::spawn(move || drop(tell.send(work(&of))));
        (item, told)
    });
    let begun: Vec<_> = begun.collect();
    { begun.into_iter() }
        .map(|(item, told)| {
            let left = end.saturating_duration_since(Instant::now());
            let done = match told.recv_timeout(left) {
                Ok(done) => done.map_err(|error| describe(&error)),
                Err(_) => Err(format!("it took longer than {limit:.0?} to look at it")),
            };
            (item, done)
        })
        .collect()
}

impl CloneState {
    fn read(nook: &NookDir, repo: &RepoGiven) -> Result<Self, Error> {
        let name = &repo.project.name;
        let git_dir = git_dir(nook, name)?;
        // Before the refs, so that a task that changes its branch in between has a later event.
        let as_of = EventStore::open(nook, name)?.last_seq()?;
        Ok(Self {
            as_of,
            settings: read_settings(&git_dir, &repo.dir)?,
            refs: refs::of_clone(&git_dir)?,
            contents: Contents::read(&git_dir, &repo.dir)?,
        })
    }

    /// What is not as it was in this state of `repo`. A step that Nook takes there has as long as
    /// `patience` to end.
    ///
    /// The settings come first. If one changed that is not only about a branch, the contents are
    /// not read: Git would start what it names, such as a filter that the agent set.
    fn changes(
        &self,
        nook: &NookDir,
        repo: &RepoGiven,
        patience: Duration,
    ) -> Result<Changes, Error> {
        let name = &repo.project.name;
        let git_dir = git_dir(nook, name)?;
        let mut refs = differences(&self.settings, &read_settings(&git_dir, &repo.dir)?);
        let can_start = |change: &RefChange| refs::branch_of_setting(&change.name).is_none();
        let not_compared = refs.iter().any(can_start);
        refs.extend(differences(&self.refs, &refs::of_clone(&git_dir)?));
        let mut files = Vec::new();
        if !not_compared {
            let now = Contents::read(&git_dir, &repo.dir)?;
            refs.extend(self.contents.changed_refs(&now));
            let changed = differences(&self.contents.files, &now.files).into_iter();
            files.extend(changed.map(|file| file.name));
            files.sort();
        }
        refs.sort();
        if !refs.is_empty() {
            let store = EventStore::open(nook, name)?;
            let known = store.tasks_after(self.as_of)?;
            let is_expected = |change: &RefChange, tasks: &[Task]| {
                match refs::branch_of_setting(&change.name) {
                    // Git sets these when the branch of a task is pushed or deleted.
                    Some(branch) => tasks.iter().any(|task| task.branch == branch),
                    None => Snapshot::is_expected(&known, change, tasks),
                }
            };
            let lock = nook.project_lock(name);
            let try_lock = || ProjectLock::try_acquire(&lock);
            refs = unexplained(refs, is_expected, || store.tasks(), try_lock, patience)?;
        }
        Ok(Changes {
            refs,
            files,
            not_compared: not_compared.then(|| CAN_START.to_owned()),
        })
    }
}

impl Contents {
    /// Those of the clone in `dir` as they are now.
    fn read(git_dir: &Path, dir: &Path) -> Result<Self, Error> {
        let stashes = read_stashes(git_dir)?;
        let options = [
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            // Git would run in them with their settings.
            "--ignore-submodules=dirty",
        ];
        // Nothing is written there.
        let status = { git(dir, ["status"]).args(options) }.env("GIT_OPTIONAL_LOCKS", "0");
        let (checked_out, files) = read_status(&status.bytes()?, dir)?;
        Ok(Self {
            checked_out,
            stashes,
            files,
        })
    }

    /// The branch that is checked out, if that is another one `now`, and the stashes that are gone.
    fn changed_refs(&self, now: &Self) -> Vec<RefChange> {
        // With its commit, `git stash apply` brings it back.
        let gone = self.stashes.difference(&now.stashes);
        let gone = gone.map(|commit| RefChange {
            name: STASH.to_owned(),
            old: Some(commit.clone()),
            new: None,
        });
        let mut changed: Vec<_> = gone.collect();
        if self.checked_out != now.checked_out {
            changed.push(RefChange {
                name: CHECKED_OUT.to_owned(),
                old: Some(self.checked_out.clone()),
                new: Some(now.checked_out.clone()),
            });
        }
        changed
    }
}

/// The settings of the clone in `dir`, whose Git directory is `git_dir`, and which one Git takes
/// there. Nothing that they name is started.
fn read_settings(git_dir: &Path, dir: &Path) -> Result<BTreeMap<String, String>, Error> {
    let mut settings = refs::settings_of_clone(git_dir)?;
    // It can be named by a file in `dir`, and another one has other settings.
    let taken = dir_of(dir, "--git-dir")?;
    let taken = taken
        .canonicalize()
        .map_err(|error| Error::failed(format!("cannot look at {}", taken.display()), error))?;
    settings.insert(GIT_DIR.to_owned(), taken.display().to_string());
    Ok(settings)
}

/// The Git directory of the project `name`.
fn git_dir(nook: &NookDir, name: &ProjectName) -> Result<PathBuf, Error> {
    let project = Registry::load(nook)?.find_by_name(name);
    let project = project.map_err(|_| Error::other("it was removed from Nook"))?;
    Ok(project.git_dir)
}

/// The commit of each stash of the repository with this `git_dir`.
fn read_stashes(git_dir: &Path) -> Result<BTreeSet<String>, Error> {
    // A pattern may match nothing, as without any stash. The name alone would be an error then.
    let args = ["rev-list", "--walk-reflogs", "--glob=refs/stas[h]"];
    let printed = git(git_dir, args).text()?;
    Ok(printed.lines().map(str::to_owned).collect())
}

/// Those of `changes` that `is_expected` does not hold for with the present `tasks` of the project,
/// whose lock `try_lock` takes if it is free.
///
/// A step of Nook changes a branch and then records what it did, both under the lock. So before a
/// change counts, the tasks are read again with the lock. If somebody has that for longer than
/// `patience`, for example for the teardown of a large worktree, the change counts.
fn unexplained<L>(
    changes: Vec<RefChange>,
    is_expected: impl Fn(&RefChange, &[Task]) -> bool,
    tasks: impl Fn() -> Result<Vec<Task>, Error>,
    mut try_lock: impl FnMut() -> Result<Option<L>, Error>,
    patience: Duration,
) -> Result<Vec<RefChange>, Error> {
    let rest = |mut changes: Vec<RefChange>| {
        let tasks = tasks()?;
        changes.retain(|change| !is_expected(change, &tasks));
        Ok(changes)
    };
    let changes = rest(changes)?;
    if changes.is_empty() {
        return Ok(changes);
    }
    let end = Instant::now() + patience;
    loop {
        if let Some(_lock) = try_lock()? {
            return rest(changes);
        }
        if Instant::now() >= end {
            return Ok(changes);
        }
        thread::sleep(POLL);
    }
}

/// Reads what `git status` printed about the clone in `dir`: the branch that is checked out, or the
/// commit if there is none, and each file that is not as it is committed.
fn read_status(printed: &[u8], dir: &Path) -> Result<(String, BTreeMap<String, String>), Error> {
    let (mut commit, mut branch) = (String::new(), None);
    let mut files = BTreeMap::new();
    for entry in printed.split(|&byte| byte == 0) {
        // How many fields are before the path.
        let fields = match entry.first() {
            None => continue,
            Some(b'#') => {
                let header = String::from_utf8_lossy(entry);
                if let Some(oid) = header.strip_prefix("# branch.oid ") {
                    oid.clone_into(&mut commit);
                } else if let Some(head) = header.strip_prefix("# branch.head ") {
                    branch = (head != "(detached)").then(|| head.to_owned());
                }
                continue;
            }
            Some(b'?') => 1,
            Some(b'1') => 8,
            Some(b'u') => 10,
            Some(_) => return Err(Error::git("status", "unexpected output")),
        };
        let path = entry.splitn(fields + 1, |&byte| byte == b' ').last();
        let path = path.unwrap_or_default();
        let name = match str::from_utf8(path) {
            Ok(name) => name.to_owned(),
            Err(_) => path.escape_ascii().to_string(),
        };
        // What is before the path has what is staged, and an `S` for a submodule.
        let staged = String::from_utf8_lossy(entry.strip_suffix(path).unwrap_or(entry));
        let is_submodule = staged.contains(" S");
        let path = dir.join(OsStr::from_bytes(path));
        let content = match fs::symlink_metadata(&path) {
            Ok(found) if is_submodule && found.is_dir() => head_of(&path)?,
            Ok(found) => content_of(&path, &found),
            Err(error) => match error.kind() {
                // It was there a moment ago, such as a file that an editor writes while it saves.
                ErrorKind::NotFound | ErrorKind::NotADirectory if fields == 1 => continue,
                ErrorKind::NotFound | ErrorKind::NotADirectory => "gone".to_owned(),
                _ => return Err(Error::failed(format!("cannot look at {name}"), error)),
            },
        };
        files.insert(name, format!("{staged}{content}"));
    }
    Ok((branch.unwrap_or(commit), files))
}

/// The commit that is checked out in the submodule at `path`, which `git status` does not name. It
/// is empty if there is no repository.
fn head_of(path: &Path) -> Result<String, Error> {
    let git_dir = path.join(".git");
    let is_there = git_dir.try_exists();
    let is_there = is_there
        .map_err(|error| Error::failed(format!("cannot look at {}", git_dir.display()), error))?;
    if !is_there {
        // Git would answer for the repository around it.
        return Ok(String::new());
    }
    git(path, ["rev-parse", "--verify", "HEAD"]).text()
}

/// What tells the file at `path`, which was `found` there, from one with another content or mode. A
/// directory is a repository of its own, and what is in it does not count.
fn content_of(path: &Path, found: &Metadata) -> String {
    let content = if found.is_dir() {
        String::new()
    } else {
        let whole = if found.is_symlink() {
            fs::read_link(path)
                .ok()
                .map(|to| to.into_os_string().into_vec())
        } else if found.is_file() && found.len() <= READ_WHOLE {
            fs::read(path).ok()
        } else {
            None
        };
        // Also of one that cannot be read, and of a FIFO, which would wait for a writer.
        let outside = || {
            let (size, seconds) = (found.len(), found.mtime());
            format!("{size} {seconds} {}", found.mtime_nsec())
        };
        whole.map_or_else(outside, |content| hash(&content))
    };
    format!("{:o} {content}", found.mode())
}

#[cfg(test)]
mod tests;
