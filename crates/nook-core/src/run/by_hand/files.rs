//! Whether the files of a worktree are still as the last step of the task left them. Git says that
//! of commits, and nothing says it of what is not committed.
//!
//! After each step, Nook keeps what each file was: its size, its times, and the hash of its content.
//! Before the next one, it reads only those whose size or times are others. All of that is done
//! only for a task that Nook may merge by itself: what no agent wrote in a run of Nook is merged by
//! a person, see `docs/task-model.md#what-nook-merges-by-itself`.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

use nook_protocol::event::{Event, Origin};
use nook_protocol::text::one_line;
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::task::spawn_blocking;

use crate::Error;
use crate::records::config::Worktree;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::prepared::made::LeftOut;
use crate::repository::project::ProjectName;
use crate::repository::task_git::TaskGit;
use crate::run::worktree::unfinished;
use crate::system::error::describe;
use crate::system::files::{file_error, read_if_exists};
use crate::system::paths::NookDir;
use crate::system::private;

const MAX_NAMED: usize = 5;

/// Where the files of a task are, and what is known about them.
#[derive(Debug, Clone, Copy)]
pub struct FilesAt<'a> {
    pub nook: &'a NookDir,
    pub project: &'a ProjectName,
    /// The Git directory.
    pub repo: &'a Path,
    /// For a worktree that no run has prepared yet.
    pub config: &'a Worktree,
}

impl FilesAt<'_> {
    /// `None` if nobody has to know it.
    pub(crate) fn files(&self, task: &Task, history: &History) -> Option<Files> {
        let (nook, project, id) = (self.nook, self.project, task.id);
        let config = history.worktree().unwrap_or(self.config);
        task.asks_nook_to_merge().then(|| Files {
            id,
            repo: self.repo.to_owned(),
            worktree: task.worktree.clone(),
            left_out: { history.left_out(task, config) }.map_err(|error| describe(&error)),
            index: nook.files_index(project, id),
            left: nook.files_left(project, id),
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Files {
    id: TaskId,
    repo: PathBuf,
    worktree: PathBuf,
    /// Or why nobody knows it.
    left_out: Result<LeftOut, String>,
    index: PathBuf,
    /// Has what the last step left.
    left: PathBuf,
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
    /// Such as a merge, which brings in what the next commit then has.
    unfinished: Option<String>,
    /// `None` for one that is not there.
    files: BTreeMap<String, Option<Content>>,
    /// Those that are filled in.
    submodules: BTreeSet<PathBuf>,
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
    /// Reads only those that are not as in `before`.
    fn look(&self, before: &Seen) -> Result<Seen, Error> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let at = now.map_or(0, |now| i64::try_from(now.as_secs()).unwrap_or(i64::MAX));
        let left_out = self.left_out.as_ref().map_err(Error::other)?;
        let index = self.index.clone();
        let git = TaskGit::reopen_as_it_is(self.id, &self.repo, &self.worktree, index)?;
        let found = git.files_now(left_out);
        let _ = fs::remove_file(&self.index);
        let found = found?;
        let files = found.files.into_iter().map(|path| {
            let name = path.to_string_lossy().into_owned();
            let seen = see(&self.worktree.join(&path), before, &name)?;
            Ok((name, seen))
        });
        Ok(Seen {
            at,
            unfinished: unfinished(git.git_dir())?.map(str::to_owned),
            files: files.collect::<Result<_, Error>>()?,
            submodules: found.submodules,
        })
    }

    /// Fast if the last step left nearly the same.
    pub(crate) fn now(&self) -> Result<Seen, Error> {
        self.look(&self.left().unwrap_or_default())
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

    /// Whether somebody else changed them since, or nobody can tell.
    pub(crate) fn changed_by_others(&self) -> Option<Origin> {
        let compared = self.left().and_then(|left| {
            let now = self.look(&left)?;
            Ok(changed(&left, &now))
        });
        match compared {
            Ok(names) if names.is_empty() => None,
            Ok(names) => {
                tracing::info!(task = %self.id, ?names, "somebody changed the files of the task");
                let more = names.len().saturating_sub(MAX_NAMED);
                let names = names.into_iter().take(MAX_NAMED).collect();
                Some(Origin::Files { names, more })
            }
            Err(error) => {
                let why = describe(&error);
                tracing::warn!(task = %self.id, why, "could not compare the files of the task");
                let why = one_line(&why);
                Some(Origin::Unseen { why })
            }
        }
    }
}

/// Holds the task back from the merge by Nook if somebody else changed its files since the last step
/// ended.
pub(crate) async fn hold_if_changed(store: &mut EventStore, id: TaskId, at: Option<&FilesAt<'_>>) {
    let held = async {
        let (task, history) = (store.task(id)?, store.history(id)?);
        let Some(files) = at.and_then(|at| at.files(&task, &history)) else {
            return Ok(());
        };
        let changed = spawn_blocking(move || files.changed_by_others()).await;
        match changed.expect("comparing the files does not panic") {
            Some(origin) => hold(store, id, &origin),
            None => Ok(()),
        }
    };
    if let Err(error) = held.await {
        let error = describe(&error);
        tracing::error!(task = %id, error, "could not hold back a task with changed files");
    }
}

pub(crate) fn hold(store: &mut EventStore, id: TaskId, origin: &Origin) -> Result<(), Error> {
    let hold = |task: &Task| {
        task.hold_merge_because(origin.clone())
            .map(Event::MergeHeld)
    };
    store.record_checked(id, |task| Ok(hold(task))).map(drop)
}

/// The names for a person.
fn changed(left: &Seen, now: &Seen) -> Vec<String> {
    // Git knows no other mode of a file.
    let of = |seen: &Seen, name: &String| {
        let content = seen.files.get(name)?.as_ref()?;
        Some((content.hash.clone(), content.stat.mode & 0o100))
    };
    let names: BTreeSet<_> = left.files.keys().chain(now.files.keys()).collect();
    let files = { names.into_iter() }.filter(|name| of(left, name) != of(now, name));
    let submodules = left.submodules.symmetric_difference(&now.submodules);
    let names = files
        .cloned()
        .chain(submodules.map(|it| it.display().to_string()));
    let unfinished = { now.unfinished.as_ref().or(left.unfinished.as_ref()) }
        .filter(|_| left.unfinished != now.unfinished)
        .map(|what| format!("unfinished {what}"));
    // First, because it can bring in many files.
    { unfinished.into_iter().chain(names) }
        .map(|name| one_line(&name))
        .collect()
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
