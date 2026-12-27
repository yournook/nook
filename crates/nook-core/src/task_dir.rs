//! The directory for the temporary files of one task, with a file that says whose it is.
//!
//! Every step gets it as `TMPDIR`. Without it, all tasks and all other programs of the user
//! share one directory, and nothing there says which task made what. Nook removes only a
//! directory with the file that names the task, and with it the configuration next to it that
//! keeps the Git of the agent from pushing.
//!
//! The [trials](crate::trial) of a project share such a directory, in which each has one of its
//! own. It is not in that of the trial, because it can have to stay longer.

use std::ffi::CStr;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rustix::fs::CWD;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::delete::{Deletion, make_writable, remove_all};
use crate::paths::NookDir;
use crate::private;
use crate::project::ProjectName;
use crate::task::TaskId;

/// The file in the directory that names the task.
pub(crate) const MARK: &str = ".nook-task";

/// [`MARK`] as the system takes it.
const MARK_ENTRY: &CStr = c".nook-task";

/// What [`MARK`] has.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    project: String,
    /// 0 for the trial of the project, as in `NOOK_TASK_ID`.
    task: u64,
}

/// Whose directory it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    Task(TaskId),
    /// That of the trials of the project, of which one runs at a time.
    Trial,
}

impl From<TaskId> for Whose {
    fn from(id: TaskId) -> Self {
        Self::Task(id)
    }
}

impl fmt::Display for Whose {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Task(id) => write!(f, "task {id}"),
            Self::Trial => f.write_str("the trial"),
        }
    }
}

impl Whose {
    /// Its `NOOK_TASK_ID`.
    pub(crate) fn number(self) -> u64 {
        match self {
            Self::Task(id) => id.get(),
            Self::Trial => 0,
        }
    }

    fn dir(self, nook: &NookDir, project: &ProjectName) -> PathBuf {
        match self {
            Self::Task(id) => nook.task_tmp(project, id),
            Self::Trial => nook.trial_tmp(project),
        }
    }
}

/// Makes the directory of a task with its mark, or only what is missing. A program can have
/// emptied the directory since the last run, or have made it read-only.
///
/// # Errors
///
/// Fails if something else is at its path, or if it cannot be written.
pub(crate) fn create(
    nook: &NookDir,
    project: &ProjectName,
    whose: impl Into<Whose>,
) -> Result<PathBuf, Error> {
    let whose = whose.into();
    let dir = whose.dir(nook, project);
    let failed = |error| Error::failed(format!("could not prepare {}", dir.display()), error);
    private::create_dir(&dir).map_err(failed)?;
    if !is_dir(&dir) {
        return Err(Error::other(format!(
            "{} is a link, so nook does not use it for temporary files; delete it",
            dir.display()
        )));
    }
    make_writable(CWD, &dir).map_err(|error| failed(error.into()))?;
    // On a full disk, writing it again would only lose it.
    if names(&dir, project, whose) {
        return Ok(dir);
    }
    let mark = Mark {
        project: project.as_str().to_owned(),
        task: whose.number(),
    };
    let mark = serde_json::to_vec(&mark).expect("a name and a number are valid JSON");
    write_new(&dir.join(MARK), &mark).map_err(failed)?;
    Ok(dir)
}

/// Writes `contents` to a new file at `path`, in place of the one there. The agent can write in
/// the directory, so this never writes through a link.
fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    remove_all(path)?;
    let mut file = private::file().write(true).create_new(true).open(path)?;
    file.write_all(contents)
}

/// Removes the directory of a task with everything in it, and never follows a link in it.
/// Returns `None` and leaves the directory if it does not have the mark of this task, because it
/// may not be Nook's. The [configuration for the Git](NookDir::git_config_of_agent) of its agent
/// goes in each case.
///
/// If something cannot be deleted, the rest goes all the same. The mark goes last, so it is still
/// there then, also if Nook is killed meanwhile, and the next call goes on.
pub(crate) fn remove(nook: &NookDir, project: &ProjectName, whose: Whose) -> Option<Deletion> {
    let dir = whose.dir(nook, project);
    let mut deletion = Deletion::default();
    // Before the directory, whose mark says until the end that something is left.
    if let Whose::Task(id) = whose {
        deletion.delete(&nook.git_config_of_agent(project, id));
    }
    if fs::symlink_metadata(&dir).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return Some(deletion);
    }
    // Without permissions, not even its mark can be read.
    let _ = make_writable(CWD, &dir);
    if !names(&dir, project, whose) {
        return None;
    }
    deletion.delete_others(&dir, MARK_ENTRY);
    if deletion.left().is_none() {
        deletion.delete(&dir);
    }
    Some(deletion)
}

/// Moves `dir`, which could not be deleted, into the directory of a task, so that its path is free
/// and that [`remove`] tries again. Returns where it is.
///
/// # Errors
///
/// Fails if the directory of the task cannot be prepared, or if `dir` cannot be moved. A link to
/// a directory cannot, because what it leads to would stay where it is.
pub(crate) fn take_in(
    nook: &NookDir,
    project: &ProjectName,
    whose: Whose,
    dir: &Path,
) -> Result<PathBuf, Error> {
    let failed = |error| Error::failed(format!("could not move {}", dir.display()), error);
    if !is_dir(dir) {
        return Err(failed(io::ErrorKind::NotADirectory.into()));
    }
    // A directory that is not writable cannot be moved to another one.
    make_writable(CWD, dir).map_err(|error| failed(error.into()))?;
    let own = create(nook, project, whose)?;
    // What an earlier worktree of the task left can still be there.
    let is_free = |place: &PathBuf| fs::symlink_metadata(place).is_err();
    let mut places = (1..).map(|number| own.join(format!(".nook-left-{number}")));
    let place = places.find(is_free).expect("there is always another one");
    fs::rename(dir, &place).map_err(failed)?;
    Ok(place)
}

/// Whether `dir` is a directory and no link, and has a mark that says that it is of `whose`.
fn names(dir: &Path, project: &ProjectName, whose: Whose) -> bool {
    let mark = dir.join(MARK);
    let is_file = fs::symlink_metadata(&mark).is_ok_and(|mark| mark.is_file());
    if !is_dir(dir) || !is_file {
        return false;
    }
    let mark = fs::read(&mark).ok();
    let mark: Option<Mark> = mark.and_then(|mark| serde_json::from_slice(&mark).ok());
    mark.is_some_and(|mark| mark.project == project.as_str() && mark.task == whose.number())
}

/// Whether `path` itself is a directory, and no link to one.
fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

#[cfg(test)]
mod tests;
