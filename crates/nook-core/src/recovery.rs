//! Crash recovery: what a starting daemon does with the tasks that an earlier
//! daemon left in Preparing, Running, or Verifying.
//!
//! Only a daemon moves a task through those states, and the caller holds the
//! single-instance lock, so a task found in one of them was left there by a
//! daemon that stopped without finishing it. Its process group may still run
//! without a supervisor (`docs/platform-behavior.md`, section 1), so recovery
//! stops the group first, then records the refs that changed since the run read them, as
//! that daemon would have (see [`refs`](crate::refs)), and what becomes of the task, see [`left`].
//! Queued tasks are left as they are, for the [`Scheduler`](crate::scheduler::Scheduler) to start.
//! A [trial](crate::trial) of an earlier daemon is stopped and removed.

pub(crate) mod event;
pub(crate) mod kept;
mod left;

use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::during;
use crate::error::describe;
use crate::event::ProcessGroupStarted;
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::reach::compare::LIMIT_IF_STOPPED;
use crate::store::EventStore;
use crate::supervisor::{GRACE, ProcessGroup, terminate};
use crate::task::{Task, TaskId, TaskState};
use crate::task_log;
use crate::trial;

use left::Left;

/// How the reason begins that is recorded for each task that an earlier daemon left active.
pub const REASON: &str = "daemon stopped unexpectedly";

/// The ID of the current boot of the machine, which changes on every reboot.
///
/// # Errors
///
/// Returns an error if the OS does not tell.
pub fn boot_id() -> io::Result<String> {
    #[cfg(target_os = "linux")]
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    #[cfg(not(target_os = "linux"))]
    let id = {
        let mut sysctl = std::process::Command::new("/usr/sbin/sysctl");
        let output = crate::spawn::output(sysctl.args(["-n", "kern.bootsessionuuid"]))?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "sysctl failed: {}",
                output.status
            )));
        }
        String::from_utf8(output.stdout).map_err(io::Error::other)?
    };
    let id = id.trim();
    if id.is_empty() {
        return Err(io::Error::other("the boot ID is empty"));
    }
    Ok(id.to_owned())
}

/// The active tasks of one project, each with the process group that was started for it last, and
/// the store to record in what becomes of them.
struct Orphans {
    project: ProjectName,
    /// The Git directory of its repository.
    git_dir: PathBuf,
    store: EventStore,
    tasks: Vec<(Task, Option<ProcessGroupStarted>)>,
}

/// Stops the process groups of the tasks that an earlier daemon left active
/// in every registered project, then records what becomes of each task, as [`left`] says.
/// Returns those that are still Verifying. The caller holds the single-instance lock, and has to
/// [run their checks again](crate::scheduler::Scheduler::check_again).
///
/// A group is stopped only if it was started in the current boot. A project
/// whose database cannot be read is logged and skipped, so that one broken
/// project does not keep the daemon from starting.
///
/// # Errors
///
/// Returns the errors of [`Registry::load`].
pub(crate) async fn recover(nook: &NookDir) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    let boot = boot_id()
        .inspect_err(|error| {
            tracing::warn!(%error, "could not read the boot ID; no process group will be stopped");
        })
        .ok();
    recover_in(nook, boot.as_deref()).await
}

/// Like [`recover`], in this `boot` of the machine if it is known.
async fn recover_in(
    nook: &NookDir,
    boot: Option<&str>,
) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    let mut orphans = Vec::new();
    let mut groups = Vec::new();
    let mut projects = Vec::new();
    for project in Registry::load(nook)?.projects() {
        let trial = nook.trial(&project.name);
        if trial.database(&project.name).exists() {
            match find_orphans(&trial, &project, boot) {
                Ok((_, pgids)) => {
                    groups.extend(pgids.into_iter().filter_map(ProcessGroup::orphan));
                }
                Err(error) => tracing::error!(
                    project = project.name.as_str(),
                    %error,
                    "could not find the processes of a trial"
                ),
            }
        }
        projects.push(project.clone());
        if !nook.database(&project.name).exists() {
            continue;
        }
        match find_orphans(nook, &project, boot) {
            Ok((found, pgids)) => {
                groups.extend(pgids.into_iter().filter_map(ProcessGroup::orphan));
                orphans.push(found);
            }
            Err(error) => tracing::error!(
                project = project.name.as_str(),
                %error,
                "could not recover the project"
            ),
        }
    }
    if !groups.is_empty() {
        tracing::info!(
            pgids = ?groups.iter().map(ProcessGroup::id).collect::<Vec<_>>(),
            "stopping the process groups of an earlier daemon"
        );
    }
    if let Err(error) = terminate(groups, GRACE).await {
        tracing::error!(%error, "could not stop the process groups of an earlier daemon");
    }
    for project in projects {
        during::remove_left(&nook.project_dir(&project.name));
        if let Err(error) = trial::discard(nook, &project) {
            tracing::error!(
                project = project.name.as_str(),
                error = describe(&error),
                "could not remove the trial of an earlier daemon"
            );
        }
    }
    let mut to_check = Vec::new();
    let patience = Cell::new(LIMIT_IF_STOPPED);
    for Orphans {
        project,
        git_dir,
        mut store,
        tasks,
    } in orphans
    {
        for (task, group) in tasks {
            trim_logs(&nook.task_logs(&project, task.id), &store, &task);
            let left = Left {
                nook,
                project: &project,
                git_dir: &git_dir,
                task: &task,
                still_runs: group.and_then(|group| still_runs(&group, boot)),
                is_repeated: false,
                patience: &patience,
            };
            let settled = left.settle(&mut store);
            remove_indexes(nook, &project, task.id);
            match settled {
                Ok(now) => {
                    tracing::warn!(
                        project = project.as_str(),
                        task = %task.id,
                        from = %task.state,
                        to = %now.state,
                        reason = now.reason,
                        "found a task left active by an earlier daemon"
                    );
                    if now.state == TaskState::Verifying {
                        to_check.push((project.clone(), task.id));
                    }
                }
                Err(error) => tracing::error!(
                    project = project.as_str(),
                    task = %task.id,
                    %error,
                    "could not record what becomes of a task left active by an earlier daemon"
                ),
            }
        }
    }
    Ok(to_check)
}

/// Removes what an earlier daemon used to look at the worktree of the task `id`.
fn remove_indexes(nook: &NookDir, project: &ProjectName, id: TaskId) {
    // Usually gone already. A task that had none is no failure either.
    let _ = std::fs::remove_file(nook.task_index(project, id));
    let _ = std::fs::remove_file(nook.changes_index(project, id));
    let _ = std::fs::remove_dir_all(nook.changes_objects(project, id));
}

/// Records how the last step of `task` ended, which this daemon could not do before because its
/// event store failed. It is what the next daemon would do: the settings are compared first, and a
/// stop by the user counts. Returns whether there was such an end.
///
/// A step that succeeded is left to the caller, because nothing went on after it.
///
/// # Errors
///
/// Fails if the store still does.
pub(crate) fn record_kept_end(
    nook: &NookDir,
    project: &ProjectName,
    git_dir: &Path,
    store: &mut EventStore,
    task: &Task,
) -> Result<bool, Error> {
    let ended = store.kept(task.id)?.ended;
    let Some(ended) = ended.filter(|ended| ended.to != TaskState::Verifying) else {
        return Ok(false);
    };
    // The comparison can take a while, and the next daemon has to know it if this one stops then.
    // While nothing can be written, it would be made for nothing.
    store.try_keep_end(task.id, &ended)?;
    let left = Left {
        nook,
        project,
        git_dir,
        task,
        // The end says so itself.
        still_runs: None,
        is_repeated: true,
        patience: &Cell::new(LIMIT_IF_STOPPED),
    };
    left.settle(store)?;
    Ok(true)
}

/// That a process of `group`, or of the one beside it, may still run after it was to be stopped, if
/// so. Without the ID of this `boot`, it was not even tried.
pub(crate) fn still_runs(group: &ProcessGroupStarted, boot: Option<&str>) -> Option<String> {
    if boot.is_some_and(|boot| boot != group.boot_id) {
        return None;
    }
    let mut groups = group.pgids().filter_map(ProcessGroup::orphan);
    let id = groups.find(ProcessGroup::may_run)?.id();
    Some(format!("its process group {id} may still run"))
}

/// Trims the logs of the last run of `task` in `logs`, its log directory, also those of its
/// checks if they ran again, and of the gates that ran before its agent ended.
fn trim_logs(logs: &Path, store: &EventStore, task: &Task) {
    let run = task_log::run_dir(logs, task.runs);
    task_log::trim_existing(&run);
    for dir in during::log_dirs() {
        task_log::trim_existing(&run.join(dir));
    }
    match store.history(task.id) {
        Ok(history) => task_log::trim_existing(&history.check_logs(logs)),
        Err(error) => tracing::error!(task = %task.id, %error, "could not trim the task logs"),
    }
}

/// The active tasks of `project` and the process groups to stop for them: the
/// last group started for each task and the one beside it, if it was started in `boot`.
fn find_orphans(
    nook: &NookDir,
    project: &Project,
    boot: Option<&str>,
) -> Result<(Orphans, Vec<u32>), Error> {
    let store = EventStore::open(nook, &project.name)?;
    let mut tasks = Vec::new();
    let mut pgids = Vec::new();
    for task in store.tasks()? {
        if !task.state.is_active() {
            continue;
        }
        let group = store.history(task.id)?.process_group;
        if let Some(started) = &group
            && boot == Some(started.boot_id.as_str())
        {
            pgids.extend(started.pgids());
        }
        tasks.push((task, group));
    }
    let orphans = Orphans {
        project: project.name.clone(),
        git_dir: project.git_dir.clone(),
        store,
        tasks,
    };
    Ok((orphans, pgids))
}

#[cfg(test)]
mod tests;
