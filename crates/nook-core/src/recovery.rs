//! Crash recovery: what a starting daemon does with the tasks that an earlier
//! daemon left in Preparing, Running, or Verifying.
//!
//! Only a daemon moves a task through those states, and the caller holds the
//! single-instance lock, so a task found in one of them was left there by a
//! daemon that stopped without finishing it. Its process group may still run
//! without a supervisor (`docs/platform-behavior.md`, section 1), so recovery
//! stops the group first if it is still [that one](groups), then records the refs that
//! changed since the run read them, as that daemon would have (see [`refs`](crate::refs)),
//! and what becomes of the task, see [`left`].
//! Queued tasks are left as they are, for the [`Scheduler`](crate::scheduler::Scheduler) to start.
//! A [trial](crate::trial) of an earlier daemon is stopped and removed. So is a [`teardown`] stopped
//! that ran for a task that is over, and so is the program of a [`lead`].

pub(crate) mod event;
mod groups;
pub(crate) mod kept;
pub(crate) mod lead;
mod left;
mod teardown;
pub(crate) mod unsaid;

use std::cell::{Cell, LazyCell};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::runtime::Handle;

use crate::Error;
use crate::during;
use crate::environment::Environment;
use crate::error::describe;
use crate::event::ProcessGroupStarted;
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::reach::compare::LIMIT_IF_STOPPED;
use crate::start_time::StartTime;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::task_dir::Whose;
use crate::task_log::{self, Step};
use crate::trial;

use groups::Group;
use left::Left;
use unsaid::{OpenTask, Unsaid};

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

/// The active tasks of one project or of its trial, and the store to record in what becomes of them.
struct Orphans {
    project: ProjectName,
    /// The Git directory of its repository.
    git_dir: PathBuf,
    store: EventStore,
    tasks: Vec<Task>,
    /// The process groups that were started last for these tasks, and for the teardowns of others.
    groups: Vec<Group>,
}

/// What a starting daemon found of an earlier one and has to go on with.
#[derive(Debug, Default)]
pub(crate) struct Recovered {
    /// The tasks that are still Verifying. Their [checks run
    /// again](crate::scheduler::Scheduler::check_again).
    pub(crate) to_check: Vec<(ProjectName, TaskId)>,
    /// What the system did not say in time. The daemon [looks
    /// again](crate::scheduler::Scheduler::look_again).
    pub(crate) unsaid: Unsaid,
}

/// Stops the process groups of the tasks that an earlier daemon left active
/// in every registered project, then records what becomes of each task, as [`left`] says.
/// The caller holds the single-instance lock, and has to go on with what this returns.
///
/// A group is stopped only if it was started in the current boot and is [proven](groups) to be that
/// of the step. Another one that may still run is recorded. If the system did not say in time what runs,
/// the task stays as it is, and is [returned](Recovered::unsaid) for another look. A project
/// whose database cannot be read is logged and skipped, so that one broken
/// project does not keep the daemon from starting. To stop the groups takes no longer than there
/// is `time`.
///
/// # Errors
///
/// Returns the errors of [`Registry::load`].
pub(crate) async fn recover_within(nook: &NookDir, time: StartTime) -> Result<Recovered, Error> {
    let boot = boot_id()
        .inspect_err(|error| {
            tracing::warn!(%error, "could not read the boot ID; no process group will be stopped");
        })
        .ok();
    recover_in_boot(nook, boot.as_deref(), time).await
}

/// Like [`recover_within`], for a daemon that starts now. Returns the tasks whose checks run again.
#[cfg(test)]
pub(crate) async fn recover(nook: &NookDir) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    Ok(recover_within(nook, StartTime::begin()).await?.to_check)
}

/// Like [`recover_within`], but nobody says what runs.
#[cfg(test)]
pub(crate) async fn recover_without_an_answer(nook: &NookDir) -> Recovered {
    let boot = boot_id().unwrap();
    let stop = async |groups: Vec<&mut Group>| groups::tests::nobody_says(groups);
    recover_with(nook, Some(&boot), stop).await.unwrap()
}

/// Like [`recover`], in this `boot` of the machine if it is known.
#[cfg(test)]
async fn recover_in(
    nook: &NookDir,
    boot: Option<&str>,
) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    let time = StartTime::begin();
    Ok(recover_in_boot(nook, boot, time).await?.to_check)
}

/// Like [`recover_within`], in this `boot` of the machine if it is known.
async fn recover_in_boot(
    nook: &NookDir,
    boot: Option<&str>,
    time: StartTime,
) -> Result<Recovered, Error> {
    let stop = async |groups: Vec<&mut Group>| {
        groups::stop(groups, boot.is_some(), time.to_stop()).await;
    };
    recover_with(nook, boot, stop).await
}

/// Does what [`recover_within`] says, with this way to `stop` the groups.
async fn recover_with(
    nook: &NookDir,
    boot: Option<&str>,
    stop: impl AsyncFnOnce(Vec<&mut Group>),
) -> Result<Recovered, Error> {
    // Without the boot, nothing is stopped, however often it is looked again.
    let is_open = |group: &Group| boot.is_some() && group.is_open();
    let mut unsaid = Unsaid::default();
    let mut orphans = Vec::new();
    let mut trials = Vec::new();
    let mut projects = Vec::new();
    for project in Registry::load(nook)?.projects() {
        let trial = nook.trial(&project.name);
        match find_orphans(&trial, &project, |_| Whose::Trial, boot) {
            Ok(found) => trials.push(found),
            Err(error) => tracing::error!(
                project = project.name.as_str(),
                error = describe(&error),
                "could not find the processes of a trial"
            ),
        }
        // What a trial left is noted beside the database, so not while nobody can tell where that is.
        if nook.has_database(&project.name).is_ok() {
            projects.push(project.clone());
        }
        match find_orphans(nook, &project, Whose::Task, boot) {
            Ok(found) => orphans.push(found),
            Err(error) => tracing::error!(
                project = project.name.as_str(),
                error = describe(&error),
                "could not recover the project"
            ),
        }
    }
    let mut leads = lead::find(nook, boot);
    let found = trials.iter_mut().chain(&mut orphans);
    let found = found.flat_map(|found| &mut found.groups);
    let found = found.chain(leads.iter_mut().flat_map(|lead| &mut lead.groups));
    stop(found.collect()).await;
    for lead in leads {
        lead.note(nook);
    }
    // Before the trial is removed, which looks there for what still needs its temporary files.
    for mut trial in trials {
        for group in trial.groups {
            group.record_once(&mut trial.store);
            unsaid.add_if_unmistakable(group, is_open);
        }
    }
    for project in projects {
        during::remove_left(&nook.project_dir(&project.name));
        discard_trial(nook, &project);
    }
    let mut to_check = Vec::new();
    let patience = Cell::new(LIMIT_IF_STOPPED);
    for Orphans {
        project,
        git_dir,
        mut store,
        tasks,
        mut groups,
    } in orphans
    {
        let mut settling = Vec::new();
        for task in tasks {
            let groups = groups.extract_if(.., |group| group.is_of(task.id));
            let found = OpenTask {
                project: project.clone(),
                git_dir: git_dir.clone(),
                groups: groups.collect(),
                task,
            };
            if found.groups.iter().any(is_open) {
                let (project, id) = (project.as_str(), found.task.id);
                tracing::warn!(project, task = %id, "a task may still run, or has not ended in time; looking again");
                unsaid.tasks.push(found);
            } else {
                settling.push(found);
            }
        }
        // Before the tasks end, so that this is done again if this daemon is killed too.
        for group in settling.iter().flat_map(|found| &found.groups) {
            group.record_once(&mut store);
        }
        // Those of teardowns.
        for group in groups {
            group.record_once(&mut store);
            unsaid.add_if_unmistakable(group, is_open);
        }
        for found in settling {
            let id = found.task.id;
            match settle(nook, &found, &mut store, &patience, None) {
                Ok(now) if now.state == TaskState::Verifying => {
                    to_check.push((project.clone(), id));
                }
                Ok(_) => {}
                Err(error) => tracing::error!(
                    project = project.as_str(),
                    task = %id,
                    %error,
                    "could not record what becomes of a task left active by an earlier daemon"
                ),
            }
        }
    }
    Ok(Recovered { to_check, unsaid })
}

/// Records in `store` what becomes of the active task that was `found`, after what may still run of it
/// is recorded, and returns it as it is then. For `patience`, see [`Left::patience`].
///
/// A daemon that starts has no time to ask the remote, and does not try again after an error of the store.
/// A later caller does both, and gives the environment that it `asks_with`.
///
/// # Errors
///
/// Fails as [`Left::settle`] does.
fn settle(
    nook: &NookDir,
    found: &OpenTask,
    store: &mut EventStore,
    patience: &Cell<Duration>,
    asks_with: Option<&Environment>,
) -> Result<Task, Error> {
    let OpenTask {
        project,
        git_dir,
        task,
        groups,
    } = found;
    let still_runs = groups.iter().find_map(|group| group.still_runs(task.id));
    let may_run = still_runs.is_some();
    trim_logs(&nook.task_logs(project, task.id), store, task);
    let left = Left {
        nook,
        project,
        git_dir,
        task,
        agent_may_run: LazyCell::new(Box::new(move || may_run)),
        still_runs,
        is_repeated: asks_with.is_some(),
        patience,
        asks_with,
    };
    let now = left.settle(store)?;
    remove_git_files(nook, project, task.id);
    tracing::warn!(
        project = project.as_str(),
        task = %task.id,
        from = %task.state,
        to = %now.state,
        reason = now.reason,
        "found a task left active by an earlier daemon"
    );
    Ok(now)
}

/// Removes the trial of `project` that an earlier daemon left, if there is one.
fn discard_trial(nook: &NookDir, project: &Project) {
    if let Err(error) = trial::discard(nook, project) {
        tracing::error!(
            project = project.name.as_str(),
            error = describe(&error),
            "could not remove the trial of an earlier daemon"
        );
    }
}

/// Removes the files that Git needed only while the task `id` was active.
fn remove_git_files(nook: &NookDir, project: &ProjectName, id: TaskId) {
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
/// Unlike the next daemon, this asks the remote with `environment` whether a branch was only pulled.
///
/// This has to be called where [`ensure_over`] can be.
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
    environment: &Environment,
) -> Result<bool, Error> {
    let Some(ended) =
        { store.kept(task.id)?.ended }.filter(|ended| ended.to != TaskState::Verifying)
    else {
        return Ok(false);
    };
    // The comparison can take a while, and the next daemon has to know it if this one stops then.
    // While nothing can be written, it would be made for nothing.
    store.try_keep_end(task.id, &ended)?;
    let started = store.history(task.id)?.process_group;
    let left = Left {
        nook,
        project,
        git_dir,
        task,
        // The end says so itself.
        still_runs: None,
        agent_may_run: LazyCell::new(Box::new(|| ensure_over(task, started).is_err())),
        is_repeated: true,
        patience: &Cell::new(LIMIT_IF_STOPPED),
        asks_with: Some(environment),
    };
    left.settle(store)?;
    Ok(true)
}

/// Makes sure that nothing runs anymore of the group `started`, or of the one beside it, which is what
/// is known of the last run of `task`. That has ended, but it may be that nobody could stop them, or
/// that the daemon was gone before it had. Stops nothing. Every [proof](groups) counts, so what only
/// got the ID of a group that is gone does not.
///
/// This waits for the runtime, so it has to be called where it may block, and while nothing is locked
/// that the runtime can wait for.
///
/// # Errors
///
/// Fails if a process of it may still run. That can be over later.
pub(crate) fn ensure_over(task: &Task, started: Option<ProcessGroupStarted>) -> Result<(), Error> {
    if started.is_none() {
        return Ok(());
    }
    let boot = boot_id().ok();
    let whose = Whose::Task(task.id);
    let mut groups = groups_of(task, Step::Agent, started, whose, boot.as_deref());
    Handle::current().block_on(groups::look_at(groups.iter_mut().collect()));
    let left = groups.iter().find_map(|group| group.still_runs(task.id));
    left.map_or(Ok(()), |why| Err(Error::other(why)))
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

/// The active tasks of `project` in the records of `nook`, and the process groups that may still run
/// for its tasks: the last group started for each and the one beside it, unless that was in another
/// `boot`. `whose` tells what a task is for its processes.
fn find_orphans(
    nook: &NookDir,
    project: &Project,
    whose: impl Fn(TaskId) -> Whose,
    boot: Option<&str>,
) -> Result<Orphans, Error> {
    let store = EventStore::open(nook, &project.name)?;
    let mut tasks = Vec::new();
    let mut groups = Vec::new();
    for task in store.tasks()? {
        let (step, started) = if task.state.is_active() {
            let history = store.history(task.id)?;
            (step_of(&task, &history), history.process_group)
        } else {
            let started = teardown::find(&store, &task).unwrap_or_else(|error| {
                // The task is over, and others can have an agent that still runs.
                tracing::error!(
                    project = project.name.as_str(),
                    task = %task.id,
                    %error,
                    "could not find out whether a teardown of the task still runs"
                );
                None
            });
            (Step::Teardown, started)
        };
        groups.extend(groups_of(&task, step, started, whose(task.id), boot));
        if task.state.is_active() {
            tasks.push(task);
        }
    }
    Ok(Orphans {
        project: project.name.clone(),
        git_dir: project.git_dir.clone(),
        store,
        tasks,
        groups,
    })
}

/// The group `started` by the `step` of `task` and the one beside it, unless that was in another
/// `boot`. Their processes work for `whose`.
fn groups_of(
    task: &Task,
    step: Step,
    started: Option<ProcessGroupStarted>,
    whose: Whose,
    boot: Option<&str>,
) -> Vec<Group> {
    let started = started.filter(|it| boot.is_none_or(|boot| boot == it.boot_id));
    let leaders = started.iter().flat_map(ProcessGroupStarted::leaders);
    leaders
        .filter_map(|leader| Group::new((task.id, step), leader, whose, &task.worktree))
        .collect()
}

/// The step that the active `task` was at. What runs beside its agent counts as the agent.
fn step_of(task: &Task, history: &History) -> Step {
    match task.state {
        TaskState::Preparing => Step::Setup,
        TaskState::Verifying => {
            let run = history.run();
            let ended = history.checks.iter().filter(|check| check.run == run);
            Step::Check(ended.count() + 1)
        }
        _ => Step::Agent,
    }
}

#[cfg(test)]
mod tests;
