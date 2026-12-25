//! Stopping what the steps of a trial left, and removing its temporary files once nothing needs
//! them.
//!
//! The rules are those for a task, see [`crate::left`]. A step can have started a server that
//! everything of the user shares, and whose `TMPDIR` is then that of the trial. So this directory
//! can outlive the trial, and so do the names of the processes, which are otherwise only in the
//! records of the trial.

use std::fs;
use std::io;

use tokio::runtime::Handle;

use crate::Error;
use crate::error::describe;
use crate::event::LeftProcess;
use crate::left::remove::remove_temporary;
use crate::left::stop::Owner;
use crate::lock::ProjectLock;
use crate::paths::NookDir;
use crate::private;
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::task_dir::Whose;

/// Whether an earlier trial of `project` may have left something.
pub(crate) fn is_any(nook: &NookDir, project: &ProjectName) -> bool {
    let places = [nook.trial_tmp(project), nook.trial_left(project)];
    { places.iter() }.any(|place| fs::symlink_metadata(place).is_ok())
}

/// Stops what the trials of `project` left in their directories, and removes the temporary files if
/// nothing else of the trials runs. Returns what goes on.
///
/// No trial of the project may run. Must be called where it may block, with a Tokio runtime.
///
/// # Errors
///
/// Fails if the names of the processes cannot be read or written, or as [`Owner::stop_all`] does.
/// The temporary files stay then.
pub(crate) fn remove(nook: &NookDir, project: &ProjectName) -> Result<Vec<LeftProcess>, Error> {
    let going_on = stop(nook, project)?;
    remove_temporary(nook, project, Whose::Trial, going_on.is_empty());
    write_names(nook, project, &going_on)?;
    Ok(going_on)
}

/// Stops what works in the worktree or the temporary directory of the trial. Returns the other
/// processes that its steps started, which go on.
pub(super) fn stop(nook: &NookDir, project: &ProjectName) -> Result<Vec<LeftProcess>, Error> {
    let worktree = super::worktree_of(nook, project);
    let named = names(nook, project)?;
    let owner = Owner::new(Whose::Trial, &worktree, &nook.trial_tmp(project), named);
    Handle::current().block_on(owner.stop_all())
}

/// Adds the processes that the records of the trial name to those of earlier trials, before the
/// records go.
pub(super) fn keep_names(nook: &NookDir, project: &ProjectName) -> Result<(), Error> {
    let trial = nook.trial(project);
    if !trial.database(project).exists() {
        return Ok(());
    }
    let recorded = EventStore::open(&trial, project).and_then(|store| store.processes_left());
    let recorded = match recorded {
        Ok(recorded) => recorded,
        Err(error) => {
            // Otherwise a broken database would keep the trial, and every later one from starting.
            let error = describe(&error);
            tracing::warn!(%project, error, "could not read what a trial left running");
            return Ok(());
        }
    };
    let mut new: Vec<_> = recorded.into_values().flatten().collect();
    if new.is_empty() {
        return Ok(());
    }
    // Whoever looks for what earlier trials left changes the names too.
    let _lock = ProjectLock::acquire(&nook.project_lock(project))?;
    let mut all = names(nook, project)?;
    new.retain(|process| !all.contains(process));
    all.extend(new);
    write_names(nook, project, &all)
}

/// The processes that the steps of earlier trials left.
fn names(nook: &NookDir, project: &ProjectName) -> Result<Vec<LeftProcess>, Error> {
    let file = nook.trial_left(project);
    let failed = |error| Error::failed(format!("could not read {}", file.display()), error);
    let names = match fs::read(&file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        names => names.map_err(failed)?,
    };
    serde_json::from_slice(&names).map_err(|error| failed(error.into()))
}

/// Keeps the names of `processes` for the next look, or none if there are none.
fn write_names(
    nook: &NookDir,
    project: &ProjectName,
    processes: &[LeftProcess],
) -> Result<(), Error> {
    let file = nook.trial_left(project);
    let written = if processes.is_empty() {
        match fs::remove_file(&file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        }
    } else {
        let names = serde_json::to_vec(processes).expect("names and numbers are valid JSON");
        private::create_parent(&file).and_then(|()| private::replace(&file, &names))
    };
    written.map_err(|error| Error::failed(format!("could not write {}", file.display()), error))
}
