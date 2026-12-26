//! Stopping what the steps of a trial left, and removing its temporary files once nothing needs
//! them.
//!
//! The rules are those for a task, see [`crate::left`]. A step can have started a server that
//! everything of the user shares, and whose `TMPDIR` is then that of the trial. So this directory
//! can outlive the trial, and so do the names of the processes, which are otherwise only in the
//! records of the trial. Each trial has a directory of its own in the marked one, and all of them
//! go together.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;

use crate::Error;
use crate::delete::remove_all;
use crate::error::describe;
use crate::event::LeftProcess;
use crate::left::recorded::{RecordedLeft, this_boot};
use crate::left::remove::{NeededBy, remove_temporary};
use crate::left::stop::Owner;
use crate::lock::ProjectLock;
use crate::paths::NookDir;
use crate::private;
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::task_dir::{self, Whose};

/// What the trials of a project left, as [`NookDir::trial_left`] has it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Left {
    processes: Vec<LeftProcess>,
    /// The boot of the computer in which a trial can have left others too, because a step could not
    /// name what it left, or because the records of the trial could not be read before they went.
    /// None of them runs after the next start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unknown_in: Option<String>,
}

/// Makes an empty directory for the temporary files of a new trial of `project`. Those of earlier
/// trials stay as they are, because a server can still use them. The path is short for the reason
/// that [`NookDir::task_tmp`] says.
///
/// # Errors
///
/// Fails as [`task_dir::create`] does, or if the directory cannot be made.
pub(super) fn create_temporary(nook: &NookDir, project: &ProjectName) -> Result<PathBuf, Error> {
    let of_all = task_dir::create(nook, project, Whose::Trial)?;
    let is_free = |dir: &PathBuf| fs::symlink_metadata(dir).is_err();
    let mut dirs = (1_u64..).map(|number| of_all.join(number.to_string()));
    let dir = dirs.find(is_free).expect("there is always another one");
    { DirBuilder::new().mode(0o700).create(&dir) }
        .map_err(|error| Error::failed(format!("could not create {}", dir.display()), error))?;
    Ok(dir)
}

/// Whether an earlier trial of `project` may have left something.
pub(crate) fn is_any(nook: &NookDir, project: &ProjectName) -> bool {
    let places = [nook.trial_tmp(project), nook.trial_left(project)];
    { places.iter() }.any(|place| fs::symlink_metadata(place).is_ok())
}

/// Stops what the trials of `project` left in their directories, and removes the temporary files if
/// nothing else of the trials runs. Returns what goes on.
///
/// If a trial could not be removed, only its records name what it left, so the names are kept
/// first.
///
/// The caller holds the [`ProjectLock`] while no trial of the project runs, or is the trial, whose
/// steps have ended. Must be called where it may block, with a Tokio runtime.
///
/// # Errors
///
/// Fails if the names of the processes cannot be read or written, or as [`Owner::stop_all`] does.
/// The temporary files stay then.
pub(crate) fn remove(nook: &NookDir, project: &ProjectName) -> Result<Vec<LeftProcess>, Error> {
    let (processes, unknown_in) = recorded(nook, project)?;
    add(nook, project, processes, unknown_in)?;
    let going_on = stop(nook, project)?;
    let unknown_in = match read(nook, project)?.unknown_in {
        Some(boot) => Some(this_boot()?).filter(|this| *this == boot),
        None => None,
    };
    let needed_by = NeededBy::from(&going_on, unknown_in.is_some());
    remove_temporary(nook, project, Whose::Trial, needed_by);
    let left = Left {
        processes: going_on.clone(),
        unknown_in,
    };
    write(nook, project, &left)?;
    Ok(going_on)
}

/// Stops what works in the worktree or the temporary directories of the trials. Returns the other
/// processes that their steps started, which go on.
pub(super) fn stop(nook: &NookDir, project: &ProjectName) -> Result<Vec<LeftProcess>, Error> {
    let worktree = super::worktree_of(nook, project);
    let named = read(nook, project)?.processes;
    let owner = Owner::new(Whose::Trial, &worktree, &nook.trial_tmp(project), named);
    Handle::current().block_on(owner.stop_all())
}

/// Adds the processes that the records of the trial name to those of earlier trials, before the
/// records go. If the records cannot be read, it keeps that some are unknown.
pub(super) fn keep_names(nook: &NookDir, project: &ProjectName) -> Result<(), Error> {
    let (processes, unknown_in) = match recorded(nook, project) {
        Ok(recorded) => recorded,
        Err(error) => {
            // Otherwise a broken database would keep the trial, and every later one from starting.
            let error = describe(&error);
            tracing::warn!(%project, error, "could not read what a trial left running");
            (Vec::new(), Some(this_boot()?))
        }
    };
    // Whoever looks for what earlier trials left changes the names too.
    let _lock = ProjectLock::acquire(&nook.project_lock(project))?;
    add(nook, project, processes, unknown_in)
}

/// The processes that the records of a trial name, or none if there are no records, and this boot
/// if there can be others.
fn recorded(
    nook: &NookDir,
    project: &ProjectName,
) -> Result<(Vec<LeftProcess>, Option<String>), Error> {
    let trial = nook.trial(project);
    let found = fs::symlink_metadata(trial.database(project));
    // Records that only cannot be looked up can name some.
    if found.is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return Ok((Vec::new(), None));
    }
    let store = EventStore::open(&trial, project)?;
    let (mut processes, mut unknown_in) = (Vec::new(), None);
    // Only one task stands for a trial, and there is none if the trial got no further.
    for task in store.tasks()? {
        let recorded = RecordedLeft::of_task(&store, task.id)?;
        unknown_in = unknown_in.or(recorded.unknown_in_this_boot()?);
        processes.extend(recorded.processes);
    }
    Ok((processes, unknown_in))
}

/// Adds `new` processes to those of earlier trials, and with `unknown_in`, that there can be
/// others. The caller is one of those that [`remove`] names, or holds the [`ProjectLock`].
fn add(
    nook: &NookDir,
    project: &ProjectName,
    mut new: Vec<LeftProcess>,
    unknown_in: Option<String>,
) -> Result<(), Error> {
    if new.is_empty() && unknown_in.is_none() {
        return Ok(());
    }
    let mut left = read(nook, project)?;
    new.retain(|process| !left.processes.contains(process));
    left.processes.extend(new);
    left.unknown_in = unknown_in.or(left.unknown_in);
    write(nook, project, &left)
}

/// What earlier trials left.
fn read(nook: &NookDir, project: &ProjectName) -> Result<Left, Error> {
    let file = nook.trial_left(project);
    let failed = |error| Error::failed(format!("could not read {}", file.display()), error);
    let left = match fs::read(&file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Left::default()),
        left => left.map_err(failed)?,
    };
    serde_json::from_slice(&left).map_err(|error| failed(error.into()))
}

/// Keeps `left` for the next look, or nothing if nothing is left.
fn write(nook: &NookDir, project: &ProjectName, left: &Left) -> Result<(), Error> {
    let file = nook.trial_left(project);
    let written = if left.processes.is_empty() && left.unknown_in.is_none() {
        remove_all(&file)
    } else {
        let left = serde_json::to_vec(left).expect("names and numbers are valid JSON");
        private::create_parent(&file).and_then(|()| private::replace(&file, &left))
    };
    written.map_err(|error| Error::failed(format!("could not write {}", file.display()), error))
}

#[cfg(test)]
mod tests {
    use nook_test_support::TempHome;

    use super::*;

    #[test]
    fn a_project_without_a_trial_has_nothing_to_look_for() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let project = "app".parse().unwrap();
        assert!(!is_any(&nook, &project));

        let left = Left {
            processes: Vec::new(),
            unknown_in: Some("a boot".to_owned()),
        };
        write(&nook, &project, &left).unwrap();
        assert!(is_any(&nook, &project));

        write(&nook, &project, &Left::default()).unwrap();
        assert!(!is_any(&nook, &project));
        create_temporary(&nook, &project).unwrap();
        assert!(is_any(&nook, &project));
    }
}
