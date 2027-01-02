//! The directory for the temporary files of one task, which every step gets as `TMPDIR`. nook
//! removes only a directory with the file that names the task, and with it the configuration next
//! to it that keeps the Git of the agent from pushing.

pub(crate) mod gone;
pub(crate) mod trash;

use std::ffi::{CStr, OsStr};
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::CWD;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::system::delete::{Deletion, make_writable, remove_all};
use crate::system::paths::NookDir;
use crate::system::private;
use nook_protocol::project::ProjectName;
use nook_protocol::task::TaskId;

/// The file that names the task.
pub(crate) const MARK: &str = ".nook-task";

const MARK_ENTRY: &CStr = c".nook-task";

/// A number follows.
const TAKEN_IN: &str = ".nook-left-";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    project: String,
    task: u64,
}

/// Makes only what is missing. A program can have emptied the directory or made it read-only.
pub(crate) fn create(nook: &NookDir, project: &ProjectName, id: TaskId) -> Result<PathBuf, Error> {
    let dir = nook.task_tmp(project, id);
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
    if names(&dir, project, id) {
        return Ok(dir);
    }
    let mark = Mark {
        project: project.as_str().to_owned(),
        task: id.get(),
    };
    let mark = serde_json::to_vec(&mark).expect("a name and a number are valid JSON");
    write_new(&dir.join(MARK), &mark).map_err(failed)?;
    Ok(dir)
}

/// The agent can write in the directory, so this never writes through a link.
fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    remove_all(path)?;
    let mut file = private::file().write(true).create_new(true).open(path)?;
    file.write_all(contents)
}

/// Never follows a link. `None`, and the directory stays, if it does not have the mark of this
/// task, because it may not be nook's. The [configuration for the
/// Git](NookDir::git_config_of_agent) of the agent goes in each case.
///
/// If something cannot be deleted, the rest goes all the same. The mark goes last, so that the next
/// call goes on, also if nook is killed meanwhile. What nook has moved there out of the worktree
/// goes only if it is [cleared](trash). The rest moves to where nothing deletes it, or stays with
/// the mark. The caller holds the [`ProjectLock`](crate::system::lock::ProjectLock) of the project.
pub(crate) fn remove(nook: &NookDir, project: &ProjectName, id: TaskId) -> Option<Deletion> {
    let dir = nook.task_tmp(project, id);
    let mut deletion = Deletion::default();
    // Before the directory, whose mark says until the end that something is left.
    deletion.delete(&nook.git_config_of_agent(project, id));
    if fs::symlink_metadata(&dir).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return Some(deletion);
    }
    // Without permissions, not even its mark can be read.
    let _ = make_writable(CWD, &dir);
    if !names(&dir, project, id) {
        return None;
    }
    match trash::settle_all(&dir, &mut deletion) {
        Ok(stuck) => {
            for (name, error) in &stuck {
                deletion.keep(&dir.join(OsStr::from_bytes(name.to_bytes())), *error);
            }
            let stuck = stuck.iter().map(|(name, _)| &**name);
            let stay: Vec<&CStr> = stuck.chain([MARK_ENTRY]).collect();
            deletion.delete_others(&dir, &stay);
        }
        Err(error) => deletion.keep(&dir, error),
    }
    if deletion.left().is_none() {
        deletion.delete(&dir);
    }
    Some(deletion)
}

/// What nook has moved out of a worktree of the task and never deletes. What nook still decides
/// about is not in it.
pub(crate) fn kept(nook: &NookDir, project: &ProjectName, id: TaskId) -> Vec<PathBuf> {
    let dir = nook.task_tmp(project, id);
    let mut all = trash::all_kept(&dir);
    all.extend(trash::all_stuck(&dir));
    all
}

/// Does what [`remove`] does with what was moved out of a worktree, also if the directory has to
/// stay longer. Returns what a person has to look at: what is kept, and each directory with
/// something that could not be moved there. Under the same lock as [`remove`].
pub(crate) fn settle(nook: &NookDir, project: &ProjectName, id: TaskId) -> Vec<PathBuf> {
    let dir = nook.task_tmp(project, id);
    let mut stuck = Vec::new();
    let _ = make_writable(CWD, &dir);
    // `remove` says what cannot be deleted or listed, and deletes nothing then.
    if names(&dir, project, id)
        && let Ok(found) = trash::settle_all(&dir, &mut Deletion::default())
    {
        let paths = found
            .iter()
            .map(|(name, _)| OsStr::from_bytes(name.to_bytes()));
        stuck.extend(paths.map(|name| dir.join(name)));
    }
    let mut all = trash::all_kept(&dir);
    all.append(&mut stuck);
    all
}

/// Moves `dir`, which could not be deleted, into the directory of a task, so that its path is free
/// and that [`remove`] tries again. Returns where it is.
///
/// A link is refused, because what it leads to would stay where it is.
pub(crate) fn take_in(
    nook: &NookDir,
    project: &ProjectName,
    id: TaskId,
    dir: &Path,
) -> Result<PathBuf, Error> {
    let failed = |error| Error::failed(format!("could not move {}", dir.display()), error);
    if !is_dir(dir) {
        return Err(failed(io::ErrorKind::NotADirectory.into()));
    }
    // A directory that is not writable cannot be moved to another one.
    make_writable(CWD, dir).map_err(|error| failed(error.into()))?;
    let own = create(nook, project, id)?;
    // What an earlier worktree of the task left can still be there.
    let is_free = |place: &PathBuf| fs::symlink_metadata(place).is_err();
    let mut places = (1..).map(|number| own.join(format!("{TAKEN_IN}{number}")));
    let place = places.find(is_free).expect("there is always another one");
    fs::rename(dir, &place).map_err(failed)?;
    Ok(place)
}

/// Where [`take_in`] moved something that is still there.
pub(crate) fn taken_in(nook: &NookDir, project: &ProjectName, id: TaskId) -> Vec<PathBuf> {
    let entries = fs::read_dir(nook.task_tmp(project, id));
    let entries = entries.into_iter().flatten().flatten();
    let places = entries.filter(|entry| {
        entry
            .file_name()
            .as_bytes()
            .starts_with(TAKEN_IN.as_bytes())
    });
    places.map(|entry| entry.path()).collect()
}

fn names(dir: &Path, project: &ProjectName, id: TaskId) -> bool {
    let mark = dir.join(MARK);
    let is_file = fs::symlink_metadata(&mark).is_ok_and(|mark| mark.is_file());
    if !is_dir(dir) || !is_file {
        return false;
    }
    let mark = fs::read(&mark).ok();
    let mark: Option<Mark> = mark.and_then(|mark| serde_json::from_slice(&mark).ok());
    mark.is_some_and(|mark| mark.project == project.as_str() && mark.task == id.get())
}

fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

#[cfg(test)]
mod tests;
