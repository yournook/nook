//! Only a daemon moves a task through Preparing, Running, and Verifying, and the caller holds the
//! single-instance lock, so a task found in one of them was left there by a daemon that stopped
//! without finishing it. Its process group may still run without a supervisor
//! (`docs/platform-behavior.md`, section 1), so recovery stops the group first if it is still [that
//! one](groups), then records the refs that changed (see [`refs`](crate::run::refs)), and then what
//! becomes of the task, see [`left`].

use std::cell::LazyCell;
use std::path::{Path, PathBuf};

use nook_protocol::event::ProcessGroupStarted;
use tokio::runtime::Handle;

use crate::Error;
use crate::records::store::{EventStore, Stores};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::task_log::{self, Step};
use crate::repository::project::{Project, ProjectName, Registry};
use crate::run::git_step;
use crate::run::tokens::Uncounted;
use crate::system::boot::boot_id;
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::paths::NookDir;
use crate::system::paths::has_database;
use crate::system::start_time::StartTime;

use groups::Group;
use left::Left;
use unsaid::{OpenTask, Unsaid};

pub(crate) mod event;
mod groups;
pub(crate) mod lead;
mod left;
mod teardown;
pub(crate) mod terminal;
pub(crate) mod unsaid;

/// How the recorded reason begins.
pub const REASON: &str = "daemon stopped unexpectedly";

/// What an earlier daemon left in one project.
struct Orphans {
    project: ProjectName,
    git_dir: PathBuf,
    store: EventStore,
    tasks: Vec<Task>,
    /// The groups started last, also for teardowns.
    groups: Vec<Group>,
}

#[derive(Debug, Default)]
pub(crate) struct Recovered {
    /// These are still Verifying: their [checks run
    /// again](crate::service::scheduler::Scheduler::check_again).
    pub(crate) to_check: Vec<(ProjectName, TaskId)>,
    pub(crate) unsaid: Unsaid,
    /// To be [read](crate::service::scheduler::Scheduler::count_left) once the clients are served.
    pub(crate) uncounted: Vec<Uncounted>,
}

/// The caller holds the single-instance lock, and has to go on with what this returns.
///
/// A group is stopped only if it was started in the current boot and is [proven](groups) to be that
/// of the step. If the system did not say in time what runs, the task stays as it is, and is
/// [returned](Recovered::unsaid) for another look. A project whose database cannot be read is
/// logged and skipped, so that it does not keep the daemon from starting.
pub(crate) async fn recover_within(stores: &Stores, time: StartTime) -> Result<Recovered, Error> {
    let boot = boot_id()
        .inspect_err(|error| {
            tracing::warn!(%error, "could not read the boot ID; no process group will be stopped");
        })
        .ok();
    recover_in_boot(stores, boot.as_deref(), time).await
}

#[cfg(test)]
pub(crate) async fn recover(nook: &NookDir) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    let stores = Stores::new(nook.clone());
    Ok(recover_within(&stores, StartTime::begin()).await?.to_check)
}

#[cfg(test)]
pub(crate) async fn recover_without_an_answer(nook: &NookDir) -> Recovered {
    let boot = boot_id().unwrap();
    let stop = async |groups: Vec<&mut Group>| groups::tests::nobody_says(groups);
    let stores = Stores::new(nook.clone());
    recover_with(&stores, Some(&boot), stop).await.unwrap()
}

/// `boot` is `None` if it is not known.
#[cfg(test)]
async fn recover_in(
    nook: &NookDir,
    boot: Option<&str>,
) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    let time = StartTime::begin();
    let stores = Stores::new(nook.clone());
    Ok(recover_in_boot(&stores, boot, time).await?.to_check)
}

/// `boot` is `None` if it is not known.
async fn recover_in_boot(
    stores: &Stores,
    boot: Option<&str>,
    time: StartTime,
) -> Result<Recovered, Error> {
    let stop = async |groups: Vec<&mut Group>| {
        groups::stop(groups, boot.is_some(), time.to_stop()).await;
    };
    recover_with(stores, boot, stop).await
}

/// [`recover_within`] with this way to `stop`.
async fn recover_with(
    stores: &Stores,
    boot: Option<&str>,
    stop: impl AsyncFnOnce(Vec<&mut Group>),
) -> Result<Recovered, Error> {
    let nook = stores.nook();
    let is_open = |group: &Group| boot.is_some() && group.is_open();
    let mut unsaid = Unsaid::default();
    let mut orphans = Vec::new();
    let registry = Registry::load(nook)?;
    for project in registry.projects() {
        match find_orphans(stores, &project, boot) {
            Ok(found) => orphans.push(found),
            Err(error) => tracing::error!(
                project = project.name.as_str(),
                error = describe(&error),
                "could not recover the project"
            ),
        }
    }
    let mut leads = lead::find(nook, &registry, boot);
    let mut terminals = terminal::find(nook, boot);
    let found = orphans.iter_mut().flat_map(|found| &mut found.groups);
    let programs = leads.iter_mut().filter_map(|lead| lead.program.as_mut());
    let shells = terminals.iter_mut().filter_map(|it| it.shell.as_mut());
    stop(found.chain(programs).chain(shells).collect()).await;
    lead::forget_of_gone(nook, &registry, &leads);
    terminal::forget_over(&terminals);
    let programs = leads.into_iter().filter_map(|lead| lead.program);
    let shells = terminals.into_iter().filter_map(|it| it.shell);
    for program in programs.chain(shells) {
        unsaid.add_if_unmistakable(program, is_open);
    }
    for project in registry.projects() {
        // Not while nobody can tell where its directory is.
        if has_database(nook, &project.name).is_ok() {
            git_step::remove_left(&nook.project_dir(&project.name));
        }
    }
    let (mut to_check, mut uncounted) = (Vec::new(), Vec::new());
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
        for group in groups {
            group.record_once(&mut store);
            unsaid.add_if_unmistakable(group, is_open);
        }
        for found in settling {
            let id = found.task.id;
            match settle(nook, &found, &mut store, None) {
                Ok((now, left)) => {
                    uncounted.extend(left);
                    if now.state == TaskState::Verifying {
                        to_check.push((project.clone(), id));
                    }
                }
                Err(error) => tracing::error!(
                    project = project.as_str(),
                    task = %id,
                    %error,
                    "could not record what becomes of a task left active by an earlier daemon"
                ),
            }
        }
    }
    Ok(Recovered {
        to_check,
        unsaid,
        uncounted,
    })
}

/// Returns the task as it is then, and what its agent used if nobody has read that.
///
/// A daemon that starts has no time to ask the remote, and does not try again after an error of the
/// store. A later caller does both, and gives the environment that it `asks_with`.
fn settle(
    nook: &NookDir,
    found: &OpenTask,
    store: &mut EventStore,
    asks_with: Option<&Environment>,
) -> Result<(Task, Option<Uncounted>), Error> {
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
        asks_with,
    };
    let uncounted = Uncounted::of(store, nook, project, task);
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
    Ok((now, uncounted))
}

/// Git needed them only while the task was active.
fn remove_git_files(nook: &NookDir, project: &ProjectName, id: TaskId) {
    // The files are usually gone already.
    let _ = std::fs::remove_file(nook.task_index(project, id));
    let _ = std::fs::remove_file(nook.changes_index(project, id));
    let _ = std::fs::remove_dir_all(nook.changes_objects(project, id));
    let _ = std::fs::remove_file(nook.files_index(project, id));
}

/// For a step whose end this daemon could not record because the event store failed. The settings
/// are compared first, and a stop by the user counts. Returns whether there was such an end, and
/// what the agent used if nobody has read that.
///
/// A step that succeeded is left to the caller, because nothing went on after it.
///
/// Unlike the next daemon, this asks the remote with `environment` whether a branch was only
/// pulled. It has to be called where [`ensure_over`] can be.
pub(crate) fn record_kept_end(
    nook: &NookDir,
    project: &ProjectName,
    git_dir: &Path,
    store: &mut EventStore,
    task: &Task,
    environment: &Environment,
) -> Result<(bool, Option<Uncounted>), Error> {
    let Some(ended) =
        { store.kept(task.id)?.ended }.filter(|ended| ended.to != TaskState::Verifying)
    else {
        return Ok((false, None));
    };
    // The comparison can take a while, and the next daemon has to know the end if this one stops
    // then.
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
        asks_with: Some(environment),
    };
    let uncounted = Uncounted::of(store, nook, project, task);
    left.settle(store)?;
    Ok((true, uncounted))
}

/// The run has ended, but it may be that nobody could stop the group, or that the daemon was gone
/// before it had. Stops nothing. Every [proof](groups) counts, so what only got the ID of a group
/// that is gone does not.
///
/// This waits for the runtime, so it has to be called where it may block, and while nothing is
/// locked that the runtime can wait for.
pub(crate) fn ensure_over(task: &Task, started: Option<ProcessGroupStarted>) -> Result<(), Error> {
    if started.is_none() {
        return Ok(());
    }
    let boot = boot_id().ok();
    let mut group = group_of(task, Step::Agent, started, boot.as_deref());
    Handle::current().block_on(groups::look_at(group.iter_mut().collect()));
    let left = group.and_then(|group| group.still_runs(task.id));
    left.map_or(Ok(()), |why| Err(Error::other(why)))
}

/// The logs of the checks are trimmed too if they ran again.
fn trim_logs(logs: &Path, store: &EventStore, task: &Task) {
    task_log::trim_existing(&task_log::run_dir(logs, task.runs));
    match store.history(task.id) {
        Ok(history) => task_log::trim_existing(&history.check_logs(logs)),
        Err(error) => tracing::error!(task = %task.id, %error, "could not trim the task logs"),
    }
}

/// Returns the last group started for each task, unless that was in another `boot`.
fn find_orphans(stores: &Stores, project: &Project, boot: Option<&str>) -> Result<Orphans, Error> {
    let store = stores.open(&project.name)?;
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
        groups.extend(group_of(&task, step, started, boot));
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

fn group_of(
    task: &Task,
    step: Step,
    started: Option<ProcessGroupStarted>,
    boot: Option<&str>,
) -> Option<Group> {
    let started = started.filter(|it| boot.is_none_or(|boot| boot == it.boot_id))?;
    Group::new((task.id, step), started.leader(), &task.worktree)
}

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
