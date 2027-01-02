//! Whether the files of a worktree are still as the last step of the task left them. Git says that
//! of commits, and nothing says it of what is not committed.
//!
//! After each step, also one of Nook itself, Nook [keeps](Files::keep) what each file was: its size,
//! its times, and the hash of its content. Before the next one, it
//! [compares](Files::changed_by_others) them, and reads only those whose size or times are others.
//! So whatever changes between two steps is from somebody else. What changes during a step of Nook
//! itself is known too, because Nook [knows what it does](Files::follow).
//!
//! Nobody can tell what a gate writes from what somebody else writes meanwhile. The files that
//! changed then are remembered, and count once Nook is about to
//! [commit](Files::in_commit_by_others) them.
//!
//! All of that is done only for a task that Nook may merge by itself: what no agent wrote in a run
//! of Nook is merged by a person, see `docs/task-model.md#what-nook-merges-by-itself`. Once the task
//! is held back for such a reason, there is nothing more to find out until a person releases it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io, thread};

use nook_protocol::by_hand::CommitBy;
use nook_protocol::event::{Event, Origin};
use nook_protocol::text::one_line;
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::task::spawn_blocking;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::prepared::made::LeftOut;
use crate::repository::project::ProjectName;
use crate::repository::task_git::TaskGit;
use crate::run::commit::ALL_SUBMODULES;
use crate::run::worktree::unfinished;
use crate::system::error::describe;
use crate::system::files::{file_error, read_if_exists};
use crate::system::paths::NookDir;
use crate::system::private;

const MAX_NAMED: usize = 5;

/// The files that changed are read, and the task goes on only then.
const PATIENCE: Duration = Duration::from_secs(60);

/// Where the files of a task are, and what is known about them.
#[derive(Debug, Clone, Copy)]
pub struct FilesAt<'a> {
    pub nook: &'a NookDir,
    pub project: &'a ProjectName,
    /// The Git directory.
    pub repo: &'a Path,
    /// Whether what changes until the files are kept is from a gate, or from whoever worked there
    /// at the same time.
    pub in_gates: bool,
}

impl FilesAt<'_> {
    /// `None` if nobody has to know it, also because the task is held back already for a reason
    /// that a comparison would give.
    pub(crate) fn files(&self, task: &Task, history: &History) -> Option<Files> {
        let is_open = !task.is_held_for_its_files();
        (is_open && task.asks_nook_to_merge()).then(|| self.find(task, history))?
    }

    /// For a person who ends the hold: what is there then is the start of the next comparison.
    /// `None` if the files hold nothing back.
    pub(crate) fn files_to_release(&self, task: &Task, history: &History) -> Option<Files> {
        let is_held = task.is_held_for_its_files();
        let files = (is_held && task.asks_nook_to_merge()).then(|| self.find(task, history))??;
        Some(Files {
            // A step of the task can look at the files at the same time.
            index: self.nook.files_index_of_release(self.project, task.id),
            ..files
        })
    }

    fn find(&self, task: &Task, history: &History) -> Option<Files> {
        let (nook, project, id) = (self.nook, self.project, task.id);
        let config = history.worktree()?;
        Some(Files {
            id,
            repo: self.repo.to_owned(),
            worktree: task.worktree.clone(),
            left_out: LeftOut::new(config, history.placed.as_ref()),
            index: nook.files_index(project, id),
            left: nook.files_left(project, id),
            in_gates: self.in_gates,
            patience: PATIENCE,
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Files {
    id: TaskId,
    repo: PathBuf,
    worktree: PathBuf,
    left_out: LeftOut,
    index: PathBuf,
    /// Has what the last step left.
    left: PathBuf,
    in_gates: bool,
    patience: Duration,
}

/// What [`Files::keep`] writes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Left {
    Seen(Seen),
    /// Why nobody knows it.
    Unseen(String),
}

/// What the worktree had at a moment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seen {
    /// In seconds.
    at: i64,
    /// The commit that is checked out.
    head: String,
    /// Such as a merge, which brings in what the next commit then has.
    unfinished: Option<String>,
    /// `None` for one that is not there.
    files: BTreeMap<String, Option<Content>>,
    /// Those that are filled in, with the commit that each has checked out.
    submodules: BTreeMap<String, Option<String>>,
    /// The names of what changed while a gate ran, and is still like that.
    by_gates: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Content {
    stat: Stat,
    hash: String,
}

/// If all of it is the same, the file is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stat {
    inode: u64,
    mode: u32,
    size: u64,
    /// In seconds and nanoseconds. Nobody can set the second one, which is when the file was changed
    /// in any way.
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Files {
    fn open(&self) -> Result<TaskGit, Error> {
        let index = self.index.clone();
        TaskGit::reopen_as_it_is(self.id, &self.repo, &self.worktree, index)
    }

    /// Reads only those that are not as in `before`. The index of `git` has the checked out commit
    /// then.
    fn look(&self, git: &TaskGit, before: &Seen) -> Result<Seen, Error> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let at = now.map_or(0, |now| i64::try_from(now.as_secs()).unwrap_or(i64::MAX));
        let head = git.head()?;
        let found = git.files_now(&self.left_out)?;
        let files = found.files.into_iter().map(|path| {
            let name = path.to_string_lossy().into_owned();
            let seen = see(&self.worktree.join(&path), before, &name)?;
            Ok((name, seen))
        });
        let submodules = found.submodules.into_iter();
        let mut now = Seen {
            at,
            head,
            unfinished: unfinished(git.git_dir())?.map(str::to_owned),
            files: files.collect::<Result<_, Error>>()?,
            submodules: submodules
                .map(|(path, commit)| (path.to_string_lossy().into_owned(), commit))
                .collect(),
            by_gates: BTreeSet::new(),
        };
        let by_gates = before.by_gates.iter();
        now.by_gates = by_gates
            .filter(|name| before.has(name) == now.has(name))
            .cloned()
            .collect();
        Ok(now)
    }

    /// Fast if the last step left nearly the same.
    pub(crate) fn now(&self) -> Result<Seen, Error> {
        self.within_limit(|files| {
            let left = files.left().unwrap_or_default();
            let mut now = files.look(&files.open()?, &left)?;
            if files.in_gates {
                let changed = changed(&left, &now);
                now.by_gates.extend(changed);
            }
            Ok(now)
        })
    }

    /// The disk can be away. What `work` still does then goes on by itself.
    fn within_limit<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let (sender, receiver) = sync_channel(1);
        let files = self.clone();
        thread::spawn(move || sender.send(work(&files)));
        match receiver.recv_timeout(self.patience) {
            Ok(done) => done,
            Err(RecvTimeoutError::Timeout) => Err(Error::other(format!(
                "reading the files took more than {:?}",
                self.patience
            ))),
            Err(RecvTimeoutError::Disconnected) => panic!("reading the files does not panic"),
        }
    }

    fn left(&self) -> Result<Seen, Error> {
        let left = read_if_exists(&self.left)?;
        let left = left.ok_or_else(|| Error::other("nothing says how the last step left them"))?;
        match serde_json::from_slice(&left) {
            Ok(Left::Seen(seen)) => Ok(seen),
            Ok(Left::Unseen(why)) => Err(Error::other(why)),
            Err(error) => Err(Error::failed("could not read what the files were", error)),
        }
    }

    /// Without `seen`, nobody knows what the last step left.
    pub(crate) fn keep(&self, seen: Result<Seen, Error>) {
        let left = seen.map_or_else(|error| Left::Unseen(describe(&error)), Left::Seen);
        if let Left::Unseen(error) = &left {
            tracing::warn!(task = %self.id, error, "nobody will know who changed the files");
        }
        let left = serde_json::to_vec(&left).map_err(io::Error::from);
        if let Err(error) = left.and_then(|left| private::replace(&self.left, &left)) {
            tracing::warn!(task = %self.id, %error, "could not keep what the files are");
            // What is in there is older.
            let _ = fs::remove_file(&self.left);
        }
    }

    /// For a person who takes the files as they are now.
    pub(crate) fn accept(&self) {
        self.keep(self.now().map(Seen::without_gates));
    }

    /// What somebody else did there since the last step ended, or why nobody can tell.
    pub(crate) fn changed_by_others(&self) -> Vec<Origin> {
        self.by_others(|files| files.compare(false))
    }

    /// Like [`changed_by_others`](Self::changed_by_others), for what Nook is about to commit. What
    /// changed while a gate ran is in there too if the agent has not written it again.
    pub(crate) fn in_commit_by_others(&self) -> Vec<Origin> {
        self.by_others(|files| files.compare(true))
    }

    /// After Nook itself brought the worktree to `commit`. If it has nothing but that and what the
    /// last step left, this is kept for the next comparison. Otherwise, returns what somebody else
    /// did there meanwhile.
    pub(crate) fn follow(&self, commit: &str) -> Vec<Origin> {
        let commit = commit.to_owned();
        self.by_others(move |files| {
            let git = files.open()?;
            let left = files.left()?;
            let now = files.look(&git, &left)?;
            let moved = names_between(&git, &left.head, &now.head)?;
            let is_moved = |name: &String| {
                let mut dirs = Path::new(name).ancestors();
                dirs.any(|dir| dir.to_str().is_some_and(|dir| moved.contains(dir)))
            };
            let mut names = changed(&left, &now);
            names.retain(|name| !is_moved(name));
            let differs = not_committed(&git, &now)?;
            names.extend(moved.into_iter().filter(|name| differs.contains(name)));
            let others = origins(&now, now.head != commit, now.unfinished.as_ref(), names);
            if others.is_empty() {
                files.keep(Ok(now.without_gates()));
            }
            Ok(others)
        })
    }

    fn compare(&self, is_committed_now: bool) -> Result<Vec<Origin>, Error> {
        let left = self.left()?;
        let git = self.open()?;
        let now = self.look(&git, &left)?;
        let mut names = changed(&left, &now);
        let has_moved = now.head != left.head;
        if has_moved {
            // The commit says that of the others.
            let differs = not_committed(&git, &now)?;
            names.retain(|name| differs.contains(name) || now.is_in_submodule(name));
        }
        if is_committed_now {
            names.extend(now.by_gates.iter().cloned());
        }
        let unfinished = { now.unfinished.as_ref().or(left.unfinished.as_ref()) }
            .filter(|_| left.unfinished != now.unfinished);
        Ok(origins(&now, has_moved, unfinished, names))
    }

    fn by_others(
        &self,
        look: impl FnOnce(&Self) -> Result<Vec<Origin>, Error> + Send + 'static,
    ) -> Vec<Origin> {
        match self.within_limit(look) {
            Ok(others) => {
                if !others.is_empty() {
                    tracing::info!(task = %self.id, ?others, "somebody changed the task");
                }
                others
            }
            Err(error) => {
                let why = describe(&error);
                tracing::warn!(task = %self.id, why, "could not compare the files of the task");
                let why = one_line(&why);
                vec![Origin::Unseen { why }]
            }
        }
    }
}

impl Seen {
    fn without_gates(self) -> Self {
        let by_gates = BTreeSet::new();
        Self { by_gates, ..self }
    }

    /// What Git would commit of it: it knows no other mode of a file.
    fn has(&self, name: &str) -> (Option<(&str, u32)>, Option<&Option<String>>) {
        let content = self.files.get(name).and_then(Option::as_ref);
        let content = content.map(|it| (&*it.hash, it.stat.mode & 0o100));
        (content, self.submodules.get(name))
    }

    fn is_in_submodule(&self, name: &str) -> bool {
        let mut dirs = Path::new(name).ancestors().skip(1);
        dirs.any(|dir| { dir.to_str() }.is_some_and(|dir| self.submodules.contains_key(dir)))
    }
}

/// Holds the task back from the merge by Nook if somebody else changed its files since the last step
/// ended.
pub(crate) async fn hold_if_changed(store: &mut EventStore, id: TaskId, at: Option<&FilesAt<'_>>) {
    let held = async {
        let Some(files) = find(store, id, at)? else {
            return Ok(());
        };
        let changed = spawn_blocking(move || files.changed_by_others()).await;
        hold(
            store,
            id,
            changed.expect("comparing the files does not panic"),
        )
    };
    if let Err(error) = held.await {
        let error = describe(&error);
        tracing::error!(task = %id, error, "could not hold back a task with changed files");
    }
}

/// For right after Nook brought the worktree to `commit`, see [`Files::follow`].
pub(crate) async fn follow(
    store: &mut EventStore,
    id: TaskId,
    at: Option<&FilesAt<'_>>,
    commit: &str,
) -> Result<(), Error> {
    let Some(files) = find(store, id, at)? else {
        return Ok(());
    };
    let commit = commit.to_owned();
    let others = spawn_blocking(move || files.follow(&commit)).await;
    hold(
        store,
        id,
        others.expect("comparing the files does not panic"),
    )
}

/// For right after a step that had its end.
pub(crate) async fn keep(
    store: &mut EventStore,
    id: TaskId,
    at: Option<&FilesAt<'_>>,
) -> Result<(), Error> {
    if let Some(files) = find(store, id, at)? {
        let kept = spawn_blocking(move || files.keep(files.now())).await;
        kept.expect("reading the files does not panic");
    }
    Ok(())
}

pub(crate) fn find(
    store: &EventStore,
    id: TaskId,
    at: Option<&FilesAt<'_>>,
) -> Result<Option<Files>, Error> {
    let (task, history) = (store.task(id)?, store.history(id)?);
    Ok(at.and_then(|at| at.files(&task, &history)))
}

/// Records each that is not known yet.
pub(crate) fn hold(store: &mut EventStore, id: TaskId, others: Vec<Origin>) -> Result<(), Error> {
    for origin in others {
        let hold = |task: &Task| task.hold_merge_because(origin).map(Event::MergeHeld);
        store.record_checked(id, |task| Ok(hold(task)))?;
    }
    Ok(())
}

/// A commit comes first, because it says more than the names of files.
fn origins(
    now: &Seen,
    has_moved: bool,
    unfinished: Option<&String>,
    names: BTreeSet<String>,
) -> Vec<Origin> {
    let commit = has_moved.then(|| Origin::Commit {
        hash: now.head.clone(),
        by: CommitBy::Unknown,
    });
    // Such a merge can bring in many files.
    let unfinished = unfinished.map(|what| format!("unfinished {what}"));
    let names: Vec<_> = { unfinished.into_iter().chain(names) }
        .map(|name| one_line(&name))
        .collect();
    let files = (!names.is_empty()).then(|| Origin::Files {
        more: names.len().saturating_sub(MAX_NAMED),
        names: names.into_iter().take(MAX_NAMED).collect(),
    });
    commit.into_iter().chain(files).collect()
}

/// Those of files and submodules.
fn changed(left: &Seen, now: &Seen) -> BTreeSet<String> {
    let names = [left, now].map(|seen| seen.files.keys().chain(seen.submodules.keys()));
    { names.into_iter().flatten() }
        .filter(|name| left.has(name) != now.has(name))
        .cloned()
        .collect()
}

/// The names of what differs from the checked out commit, without those in submodules. The index of
/// `git` has to hold that commit.
fn not_committed(git: &TaskGit, now: &Seen) -> Result<HashSet<String>, Error> {
    let differing = git.paths_that_differ(&now.head)?;
    Ok(differing.tracked.into_iter().chain(differing.new).collect())
}

fn names_between(git: &TaskGit, from: &str, to: &str) -> Result<HashSet<String>, Error> {
    let names = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
    let names = git.git(names).args([ALL_SUBMODULES, from, to]);
    Ok(names.entries()?.into_iter().collect())
}

fn see(path: &Path, before: &Seen, name: &str) -> Result<Option<Content>, Error> {
    let failed = |error: &io::Error| file_error(path, error);
    let found = match fs::symlink_metadata(path) {
        Err(error) if is_gone(&error) => return Ok(None),
        found => found.map_err(|error| failed(&error))?,
    };
    let stat = Stat {
        inode: found.ino(),
        mode: found.mode(),
        size: found.size(),
        modified: (found.mtime(), found.mtime_nsec()),
        changed: (found.ctime(), found.ctime_nsec()),
    };
    // Some file systems count the time in steps, so a change right after Nook looked can have the
    // time from before.
    let known = { before.files.get(name).and_then(Option::as_ref) }
        .filter(|known| known.stat == stat && stat.changed.0 + 2 < before.at);
    let hash = match known {
        Some(known) => known.hash.clone(),
        None if found.is_symlink() => {
            let target = fs::read_link(path).map_err(|error| failed(&error))?;
            format!("link {:x}", Sha256::digest(target.as_os_str().as_bytes()))
        }
        None if found.is_file() => hash_of(path).map_err(|error| failed(&error))?,
        // Git takes neither a directory nor a pipe for a file.
        None => return Ok(None),
    };
    Ok(Some(Content { stat, hash }))
}

fn hash_of(path: &Path) -> io::Result<String> {
    // Something else can be there by now, and a pipe would wait for a writer.
    let flags = OFlags::NONBLOCK | OFlags::NOFOLLOW;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Something else can be where one of its directories was.
fn is_gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

#[cfg(test)]
mod tests;
