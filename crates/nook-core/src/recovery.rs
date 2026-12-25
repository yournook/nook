//! Crash recovery: what a starting daemon does with the tasks that an earlier
//! daemon left in Preparing, Running, or Verifying.
//!
//! Only a daemon moves a task through those states, and the caller holds the
//! single-instance lock, so a task found in one of them was left there by a
//! daemon that stopped without finishing it. Its process group may still run
//! without a supervisor (`docs/platform-behavior.md`, section 1), so recovery
//! stops the group first, then records the refs that changed since the run read them, as
//! that daemon would have (see [`refs`](crate::refs)), and marks the task Error. Queued
//! tasks are left as they are, for the [`Scheduler`](crate::scheduler::Scheduler) to start.
//! A [trial](crate::trial) of an earlier daemon is stopped and removed.

pub(crate) mod event;

use std::io;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::during;
use crate::error::describe;
use crate::event::{HeardOfRefs, ProcessGroupStarted, RefsChanged, StateChanged};
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::refs::{self, Snapshot};
use crate::store::EventStore;
use crate::supervisor::{GRACE, ProcessGroup, terminate};
use crate::task::Task;
use crate::task_git::TaskGit;
use crate::task_log;
use crate::transition::Trigger;
use crate::trial;

/// The reason recorded for a task that recovery marks Error.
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

/// The active tasks of one project, each with the run it is in, and the store
/// to mark them Error in.
struct Orphans {
    project: ProjectName,
    /// The Git directory of its repository.
    git_dir: PathBuf,
    store: EventStore,
    tasks: Vec<Task>,
}

/// Stops the process groups of the tasks that an earlier daemon left active
/// in every registered project, then marks those tasks Error with
/// [`REASON`]. The caller holds the single-instance lock.
///
/// A group is stopped only if it was started in the current boot. A project
/// whose database cannot be read is logged and skipped, so that one broken
/// project does not keep the daemon from starting.
///
/// # Errors
///
/// Returns the errors of [`Registry::load`].
pub(crate) async fn recover(nook: &NookDir) -> Result<(), Error> {
    let boot = boot_id()
        .inspect_err(|error| {
            tracing::warn!(%error, "could not read the boot ID; no process group will be stopped");
        })
        .ok();
    let mut orphans = Vec::new();
    let mut groups = Vec::new();
    let mut trials = Vec::new();
    for project in Registry::load(nook)?.projects() {
        let trial = nook.trial(&project.name);
        if trial.database(&project.name).exists() {
            match find_orphans(&trial, &project, boot.as_deref()) {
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
        trials.push(project.clone());
        if !nook.database(&project.name).exists() {
            continue;
        }
        match find_orphans(nook, &project, boot.as_deref()) {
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
    for project in trials {
        if let Err(error) = trial::discard(nook, &project) {
            tracing::error!(
                project = project.name.as_str(),
                error = describe(&error),
                "could not remove the trial of an earlier daemon"
            );
        }
    }
    for Orphans {
        project,
        git_dir,
        mut store,
        tasks,
    } in orphans
    {
        for task in tasks {
            if let Err(error) = record_ref_changes(nook, &project, &git_dir, &mut store, &task) {
                tracing::error!(
                    project = project.as_str(),
                    task = %task.id,
                    %error,
                    "could not compare the refs of a task left active by an earlier daemon"
                );
            }
            let logs = nook.task_logs(&project, task.id);
            trim_logs(&logs, &store, &task);
            // Usually gone already. A task that had none is no failure either.
            let _ = std::fs::remove_file(nook.task_index(&project, task.id));
            let _ = std::fs::remove_file(nook.changes_index(&project, task.id));
            let _ = std::fs::remove_dir_all(nook.changes_objects(&project, task.id));
            let marked = StateChanged::new(task.state, Trigger::DaemonCrashed, REASON.to_owned())
                .map(|change| change.out_of_sight(&task_log::run_dir(&logs, task.runs)))
                .and_then(|change| store.change_state(task.id, change));
            match marked {
                Ok(_) => tracing::warn!(
                    project = project.as_str(),
                    task = %task.id,
                    from = %task.state,
                    "marked a task left active by an earlier daemon as error"
                ),
                Err(error) => tracing::error!(
                    project = project.as_str(),
                    task = %task.id,
                    %error,
                    "could not mark a task left active by an earlier daemon as error"
                ),
            }
        }
    }
    Ok(())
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

/// Records the refs and the settings that changed since the last run of the active `task`
/// read them, as that run would have when its agent or its checks ended. The tasks that
/// are still active are expected to change their branches.
fn record_ref_changes(
    nook: &NookDir,
    project: &ProjectName,
    git_dir: &Path,
    store: &mut EventStore,
    task: &Task,
) -> Result<(), Error> {
    let Some(read) = store.refs_read(task.id)? else {
        return Ok(());
    };
    let snapshot = Snapshot::kept(store, read)?;
    let index = nook.task_index(project, task.id);
    // The refs can still be compared if the agent removed the worktree.
    let git = TaskGit::reopen(task.id, git_dir, &task.worktree, index)
        .inspect_err(|error| {
            tracing::warn!(task = %task.id, %error, "the settings cannot be compared");
        })
        .ok();
    let lock = nook.project_lock(project);
    let changes = snapshot.changes(store, &lock, git_dir, git.as_ref())?;
    // The remote is not asked, because the daemon would start only after it has answered.
    let (pulled, heard) = (Vec::new(), HeardOfRefs::Nothing);
    let found = RefsChanged {
        changes,
        pulled,
        heard,
    };
    refs::note(store, task.id, found)
}

/// The active tasks of `project` and the process groups to stop for them: the
/// last group started for each task and the one beside it, if it was started in `boot`.
fn find_orphans(
    nook: &NookDir,
    project: &Project,
    boot: Option<&str>,
) -> Result<(Orphans, Vec<u32>), Error> {
    let store = EventStore::open(nook, &project.name)?;
    let mut tasks = store.tasks()?;
    tasks.retain(|task| task.state.is_active());
    let mut pgids = Vec::new();
    for task in &tasks {
        if let Some(ProcessGroupStarted {
            pgid,
            boot_id,
            beside,
        }) = store.history(task.id)?.process_group
            && boot == Some(boot_id.as_str())
        {
            pgids.push(pgid);
            pgids.extend(beside);
        }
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
mod tests {
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Stdio;

    use nook_test_support::{
        TempHome, TestRepo, kill_process_group, live_processes_in_group, run_until_stopped,
    };

    use super::{REASON, boot_id, recover};
    use crate::event::{
        Event, ProcessGroupStarted, RefChange, RefsRead, StateChanged, TaskCreated,
    };
    use crate::operation::log;
    use crate::paths::NookDir;
    use crate::store::EventStore;
    use crate::task::TaskState;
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
