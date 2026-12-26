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
//! A [trial](crate::trial) of an earlier daemon is stopped and removed. So is a [`teardown`] stopped
//! that ran for a task that is over.

pub(crate) mod event;
pub(crate) mod kept;
mod left;
mod teardown;

use std::io;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::during;
use crate::error::describe;
use crate::event::ProcessGroupStarted;
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::store::EventStore;
use crate::supervisor::{GRACE, ProcessGroup, terminate};
use crate::task::{Task, TaskId, TaskState};
use crate::task_log;
use crate::trial;

use left::Left;
use teardown::Teardown;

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
    /// Those of the tasks that are over.
    teardowns: Vec<Teardown>,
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
    for Orphans {
        project,
        git_dir,
        mut store,
        tasks,
        teardowns,
    } in orphans
    {
        teardown::stop(teardowns, &mut store, boot.is_some()).await;
        for (task, group) in tasks {
            trim_logs(&nook.task_logs(&project, task.id), &store, &task);
            let left = Left {
                nook,
                project: &project,
                git_dir: &git_dir,
                task: &task,
                still_runs: group.and_then(|group| still_runs(&group, boot)),
            };
            let settled = left.settle(&mut store);
            remove_git_files(nook, &project, task.id);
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

/// Removes the files that Git needed only while the task `id` was active.
fn remove_git_files(nook: &NookDir, project: &ProjectName, id: TaskId) {
    // Usually gone already. A task that had none is no failure either.
    let _ = std::fs::remove_file(nook.task_index(project, id));
    let _ = std::fs::remove_file(nook.changes_index(project, id));
    let _ = std::fs::remove_dir_all(nook.changes_objects(project, id));
}

/// That a process of `group`, or of the one beside it, may still run after it was to be stopped, if
/// so. Without the ID of this `boot`, it was not even tried.
fn still_runs(group: &ProcessGroupStarted, boot: Option<&str>) -> Option<String> {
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
    let mut teardowns = Vec::new();
    for task in store.tasks()? {
        if !task.state.is_active() {
            let id = task.id;
            match teardown::find(&store, task, boot) {
                Ok(teardown) => teardowns.extend(teardown),
                // The task is over, and others can have an agent that still runs.
                Err(error) => tracing::error!(
                    project = project.name.as_str(),
                    task = %id,
                    %error,
                    "could not find out whether a teardown of the task still runs"
                ),
            }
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
        teardowns,
    };
    Ok((orphans, pgids))
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Stdio;

    use nook_test_support::{
        TempHome, TestRepo, kill_process_group, live_processes_in_group, run_until_stopped,
    };
    use rusqlite::Connection;
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

    use super::{REASON, boot_id, recover, recover_in, still_runs};
    use crate::config::Failure;
    use crate::event::{
        Event, ProcessGroupStarted, RefChange, RefsRead, StateChanged, TaskCreated,
    };
    use crate::operation::log;
    use crate::paths::NookDir;
    use crate::store::EventStore;
    use crate::store::fixture::created;
    use crate::task::{TaskId, TaskState};
    use crate::task_log;
    use crate::transition::Trigger;

    /// Kills the group when the test ends, even when it panics.
    struct KillGroup(u32);

    impl Drop for KillGroup {
        fn drop(&mut self) {
            kill_process_group(self.0);
        }
    }

    /// A store of the project `app`, registered from a repository in `home`,
    /// with one Running task whose last process group is `pgid` of `boot`.
    fn running_task(home: &TempHome, pgid: u32, boot: String) -> (NookDir, EventStore) {
        let nook = NookDir::new(home.nook_dir());
        let repo = TestRepo::init(home.path().join("repo"));
        let project = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let mut store = EventStore::open(&nook, &project).unwrap();
        let task = store
            .create_task(|id| {
                TaskCreated::new(
                    Trigger::Run,
                    format!("nook/{id}"),
                    PathBuf::from(format!("/w/{id}")),
                    "run".to_owned(),
                )
                .unwrap()
            })
            .unwrap();
        let change =
            StateChanged::new(task.state, Trigger::PreparationSucceeded, "ok".to_owned()).unwrap();
        store.change_state(task.id, change).unwrap();
        store
            .record_process_group(
                task.id,
                ProcessGroupStarted {
                    pgid,
                    boot_id: boot,
                    beside: None,
                    leader_started: None,
                },
            )
            .unwrap();
        (nook, store)
    }

    /// A process that leads its own group and is reaped by a thread once it
    /// dies, as a group left by an earlier daemon would be reaped by `init`.
    fn group_of_one() -> KillGroup {
        let mut command = std::process::Command::new("sh");
        command
            .args(["-c", &format!("exec {}", run_until_stopped())])
            .process_group(0)
            .stdin(Stdio::null());
        let mut child = crate::spawn::spawn_blocking(&mut command).unwrap();
        let group = KillGroup(child.id());
        std::thread::spawn(move || child.wait());
        group
    }

    #[test]
    fn the_boot_id_is_stable_within_a_boot() {
        let id = boot_id().unwrap();
        assert_eq!(boot_id().unwrap(), id);
    }

    #[tokio::test]
    async fn a_group_of_this_boot_is_stopped() {
        let home = TempHome::new();
        let group = group_of_one();
        let (nook, store) = running_task(&home, group.0, boot_id().unwrap());

        recover(&nook).await.unwrap();

        let task = &store.tasks().unwrap()[0];
        assert_eq!(
            (task.state, task.reason.as_str()),
            (TaskState::Error, REASON)
        );
        assert_eq!(live_processes_in_group(group.0), Vec::<u32>::new());
    }

    /// An older task can have an event that this Nook cannot read. That is no reason to let the agent
    /// of another task go on.
    #[tokio::test]
    async fn a_task_that_is_over_and_cannot_be_read_does_not_keep_a_group_from_being_stopped() {
        let home = TempHome::new();
        let group = group_of_one();
        let (nook, mut store) = running_task(&home, group.0, boot_id().unwrap());
        let broken = store.create_task(|_| created("nook/broken")).unwrap().id;
        let database = Connection::open(nook.database(&"app".parse().unwrap())).unwrap();
        let sql = "INSERT INTO events (task_id, kind, data, recorded_at) \
                   VALUES (?1, 'state_changed', '{}', 0)";
        database.execute(sql, [broken.get()]).unwrap();
        store.events(broken).unwrap_err();
        assert!(!store.task(broken).unwrap().state.is_active());

        recover(&nook).await.unwrap();

        assert_eq!(live_processes_in_group(group.0), Vec::<u32>::new());
        let task = &store.tasks().unwrap()[0];
        assert_eq!(
            (task.state, task.reason.as_str()),
            (TaskState::Error, REASON)
        );
    }

    #[tokio::test]
    async fn the_agent_is_stopped_with_the_gate_that_ran_before_it_ended() {
        let home = TempHome::new();
        let (agent, gate) = (group_of_one(), group_of_one());
        let (nook, mut store) = running_task(&home, agent.0, boot_id().unwrap());
        let id = store.tasks().unwrap()[0].id;
        let started = ProcessGroupStarted {
            pgid: gate.0,
            boot_id: boot_id().unwrap(),
            beside: Some(agent.0),
            leader_started: None,
        };
        store.record_process_group(id, started).unwrap();
        let log = { nook.task_logs(&"app".parse().unwrap(), id) }.join("during-3/check-1.stdout");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        // A sparse file, so it takes no space.
        let file = std::fs::File::create(&log).unwrap();
        file.set_len(task_log::LIMIT * 2).unwrap();

        recover(&nook).await.unwrap();

        for group in [agent, gate] {
            assert_eq!(live_processes_in_group(group.0), Vec::<u32>::new());
        }
        assert_eq!(std::fs::metadata(&log).unwrap().len(), task_log::LIMIT);
    }

    /// Git of a run whose task has ended can have gone on until the daemon was gone.
    #[tokio::test]
    async fn the_diffs_of_all_runs_are_deleted_and_nothing_else() {
        let home = TempHome::new();
        let (nook, store) = running_task(&home, 1, "another boot".to_owned());
        let id = store.tasks().unwrap()[0].id;
        let project = "app".parse().unwrap();
        let ended = TaskId::new(100).unwrap();
        let diffs = [(id, 1), (id, 2), (ended, 1)].map(|(id, run)| nook.during(&project, id, run));
        let kept = nook.setup_again(&project, id);
        for dir in diffs.iter().chain([&kept]) {
            std::fs::create_dir(dir).unwrap();
            std::fs::write(dir.join("file"), "").unwrap();
        }

        recover(&nook).await.unwrap();

        assert_eq!(diffs.map(|dir| dir.exists()), [false; 3]);
        assert!(kept.exists() && nook.database(&project).exists());
    }

    #[tokio::test]
    async fn a_group_that_may_still_run_keeps_the_task_from_being_retried() {
        let home = TempHome::new();
        let group = group_of_one();
        let (nook, mut store) = running_task(&home, group.0, boot_id().unwrap());
        let id = store.tasks().unwrap()[0].id;
        let end = StateChanged::new(
            TaskState::Running,
            Trigger::AgentFailed,
            "the end".to_owned(),
        );
        let end = end.unwrap().with_failure(Some(Failure::Agent));
        let read = RefsRead {
            as_of: store.last_seq().unwrap(),
            refs: [].into(),
            settings: [].into(),
        };
        store.keep_refs_read(id, &read).unwrap();
        store.keep_end(id, &end);

        // The ID of this boot could not be read, so the group was not stopped.
        recover_in(&nook, None).await.unwrap();

        let says = format!("the end; its process group {} may still run", group.0);
        let task = store.task(id).unwrap();
        assert_eq!((task.state, task.reason), (TaskState::Error, says));
        assert_ne!(live_processes_in_group(group.0), Vec::<u32>::new());
    }

    #[test]
    fn only_a_group_of_this_boot_that_is_there_may_still_run() {
        let group = group_of_one();
        let of = |pgid, boot: &str| ProcessGroupStarted {
            pgid,
            boot_id: boot.to_owned(),
            beside: None,
            leader_started: None,
        };
        let says = format!("its process group {} may still run", group.0);
        assert_eq!(still_runs(&of(group.0, "a"), Some("a")), Some(says));
        assert_eq!(still_runs(&of(group.0, "a"), Some("b")), None);
        // No process has an ID as high as this.
        assert_eq!(
            still_runs(&of(i32::MAX.unsigned_abs(), "a"), Some("a")),
            None
        );
        // The agent beside a gate counts too, also if that is gone.
        let beside = ProcessGroupStarted {
            beside: Some(group.0),
            ..of(i32::MAX.unsigned_abs(), "a")
        };
        let says = format!("its process group {} may still run", group.0);
        assert_eq!(still_runs(&beside, Some("a")), Some(says));
    }

    #[test]
    fn a_process_that_nobody_reaps_does_not_run_anymore() {
        let mut command = std::process::Command::new("true");
        let mut child = crate::spawn::spawn_blocking(command.process_group(0)).unwrap();
        let id = Pid::from_child(&child);
        // It stays there after this.
        let exited = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
        waitid(WaitId::Pid(id), exited).unwrap();

        let group = ProcessGroupStarted {
            pgid: child.id(),
            boot_id: "a".to_owned(),
            beside: None,
            leader_started: None,
        };
        assert_eq!(still_runs(&group, Some("a")), None);
        child.wait().unwrap();
    }

    #[tokio::test]
    async fn what_the_agent_was_told_is_in_doubt_if_it_told_of_no_operation() {
        for (operations, in_doubt) in [("", true), ("{}\n", false)] {
            let home = TempHome::new();
            let (nook, store) = running_task(&home, 1, "another boot".to_owned());
            let id = store.tasks().unwrap()[0].id;
            let logs = nook.task_logs(&"app".parse().unwrap(), id);
            std::fs::create_dir_all(&logs).unwrap();
            std::fs::write(log::path(&logs), operations).unwrap();

            recover(&nook).await.unwrap();

            let last = store.events(id).unwrap().pop().unwrap().event;
            let Event::StateChanged(change) = last else {
                panic!("{last:?}");
            };
            assert_eq!(change.agent_in_doubt, in_doubt, "{operations:?}");
        }
    }

    #[tokio::test]
    async fn a_ref_that_is_gone_is_found() {
        let home = TempHome::new();
        let (nook, mut store) = running_task(&home, 1, "another boot".to_owned());
        let id = store.tasks().unwrap()[0].id;
        let read = RefsRead {
            as_of: store.last_seq().unwrap(),
            refs: [("refs/tags/v1".to_owned(), "c0ffee".to_owned())].into(),
            settings: [].into(),
        };
        store.keep_refs_read(id, &read).unwrap();

        recover(&nook).await.unwrap();

        let run = store.history(id).unwrap().runs.pop().unwrap();
        let changes: Vec<_> = { run.ref_changes.into_iter() }
            .flat_map(|changed| changed.changes)
            .filter(|change| change.name.starts_with("refs/"))
            .collect();
        let gone = RefChange {
            name: "refs/tags/v1".to_owned(),
            old: Some("c0ffee".to_owned()),
            new: None,
        };
        assert_eq!(changes, [gone]);
    }

    #[tokio::test]
    async fn a_log_over_the_limit_is_trimmed() {
        let home = TempHome::new();
        let (nook, store) = running_task(&home, 1, "another boot".to_owned());
        let id = store.tasks().unwrap()[0].id;
        let logs = nook.task_logs(&"app".parse().unwrap(), id);
        std::fs::create_dir_all(&logs).unwrap();
        let log = logs.join("agent.stdout");
        // A sparse file, so it takes no space.
        let file = std::fs::File::create(&log).unwrap();
        file.set_len(task_log::LIMIT * 2).unwrap();

        recover(&nook).await.unwrap();

        let content = std::fs::read(&log).unwrap();
        assert_eq!(content.len() as u64, task_log::LIMIT);
        assert!(content.ends_with(task_log::CUT.as_bytes()));
    }

    #[tokio::test]
    async fn the_log_of_checks_that_ran_again_is_trimmed() {
        let home = TempHome::new();
        let (nook, mut store) = running_task(&home, 1, "another boot".to_owned());
        let id = store.tasks().unwrap()[0].id;
        for trigger in [Trigger::AgentSucceeded, Trigger::ChecksRestarted] {
            let state = store.task(id).unwrap().state;
            let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
            store.change_state(id, change).unwrap();
        }
        let logs = nook.task_logs(&"app".parse().unwrap(), id);
        let log = logs.join("pass-2/check-1.stdout");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        // A sparse file, so it takes no space.
        let file = std::fs::File::create(&log).unwrap();
        file.set_len(task_log::LIMIT * 2).unwrap();

        recover(&nook).await.unwrap();

        assert_eq!(std::fs::metadata(&log).unwrap().len(), task_log::LIMIT);
    }

    #[tokio::test]
    async fn the_log_of_the_run_that_was_active_is_trimmed_and_not_that_of_an_earlier_run() {
        let home = TempHome::new();
        let (nook, mut store) = running_task(&home, 1, "another boot".to_owned());
        let id = store.tasks().unwrap()[0].id;
        for trigger in [
            Trigger::AgentSucceeded,
            Trigger::CheckFailed,
            Trigger::Recheck,
        ] {
            let state = store.task(id).unwrap().state;
            let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
            store.change_state(id, change).unwrap();
        }
        let logs = nook.task_logs(&"app".parse().unwrap(), id);
        let (first, second) = (
            logs.join("check-1.stdout"),
            logs.join("run-2/check-1.stdout"),
        );
        std::fs::create_dir_all(second.parent().unwrap()).unwrap();
        for log in [&first, &second] {
            // Sparse files, so they take no space.
            let file = std::fs::File::create(log).unwrap();
            file.set_len(task_log::LIMIT * 2).unwrap();
        }

        recover(&nook).await.unwrap();

        assert_eq!(
            std::fs::metadata(&first).unwrap().len(),
            task_log::LIMIT * 2
        );
        assert_eq!(std::fs::metadata(&second).unwrap().len(), task_log::LIMIT);
    }

    #[tokio::test]
    async fn a_group_of_another_boot_is_not_signalled() {
        let home = TempHome::new();
        // The ID now names a live group of this boot, as a reused one would.
        let group = group_of_one();
        let (nook, store) = running_task(&home, group.0, "another boot".to_owned());

        recover(&nook).await.unwrap();

        let task = &store.tasks().unwrap()[0];
        assert_eq!(
            (task.state, task.reason.as_str()),
            (TaskState::Error, REASON)
        );
        assert_ne!(live_processes_in_group(group.0), Vec::<u32>::new());
    }
}
