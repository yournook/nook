//! Crash recovery: what a starting daemon does with the tasks that an earlier
//! daemon left in Preparing, Running, or Verifying.
//!
//! Only a daemon moves a task through those states, and the caller holds the
//! single-instance lock, so a task found in one of them was left there by a
//! daemon that stopped without finishing it. Its process group may still run
//! without a supervisor (`docs/platform-behavior.md`, section 1), so recovery
//! stops the group first and then marks the task Error. Queued tasks are left
//! as they are, for the [`Scheduler`](crate::scheduler::Scheduler) to start.

pub(crate) mod event;

use std::io;

use crate::Error;
use crate::event::{Event, ProcessGroupStarted, StateChanged, current_run};
use crate::paths::NookDir;
use crate::project::{ProjectName, Registry};
use crate::store::EventStore;
use crate::supervisor::{GRACE, ProcessGroup, terminate};
use crate::task::{Task, TaskState};
use crate::task_log;
use crate::transition::Trigger;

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
    store: EventStore,
    tasks: Vec<(Task, u32)>,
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
    for project in Registry::load(nook)?.projects() {
        if !nook.database(&project.name).exists() {
            continue;
        }
        match find_orphans(nook, &project.name, boot.as_deref()) {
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
    for Orphans {
        project,
        mut store,
        tasks,
    } in orphans
    {
        for (task, run) in tasks {
            let logs = nook.task_logs(&project, task.id);
            task_log::trim_existing(&task_log::run_dir(&logs, run));
            // Usually gone already. A task that had none is no failure either.
            let _ = std::fs::remove_file(nook.task_index(&project, task.id));
            let _ = std::fs::remove_file(nook.changes_index(&project, task.id));
            let _ = std::fs::remove_dir_all(nook.changes_objects(&project, task.id));
            let marked = StateChanged::new(task.state, Trigger::DaemonCrashed, REASON.to_owned())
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

/// The active tasks of `project` and the process groups to stop for them: the
/// last group started for each task, if it was started in `boot`.
fn find_orphans(
    nook: &NookDir,
    project: &ProjectName,
    boot: Option<&str>,
) -> Result<(Orphans, Vec<u32>), Error> {
    let store = EventStore::open(nook, project)?;
    let mut tasks = store.tasks()?;
    tasks.retain(|task| {
        matches!(
            task.state,
            TaskState::Preparing | TaskState::Running | TaskState::Verifying
        )
    });
    let mut pgids = Vec::new();
    let mut with_runs = Vec::new();
    for task in tasks {
        let events = store.events(task.id)?;
        let last_group = events
            .iter()
            .rev()
            .find_map(|recorded| match &recorded.event {
                Event::ProcessGroupStarted(started) => Some(started),
                _ => None,
            });
        if let Some(ProcessGroupStarted { pgid, boot_id }) = last_group
            && boot == Some(boot_id.as_str())
        {
            pgids.push(*pgid);
        }
        with_runs.push((task, current_run(&events)));
    }
    let orphans = Orphans {
        project: project.clone(),
        store,
        tasks: with_runs,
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
    use crate::event::{ProcessGroupStarted, StateChanged, TaskCreated};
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
                },
            )
            .unwrap();
        (nook, store)
    }

    /// A process that leads its own group and is reaped by a thread once it
    /// dies, as a group left by an earlier daemon would be reaped by `init`.
    fn group_of_one() -> KillGroup {
        let mut child = std::process::Command::new("sh")
            .args(["-c", &format!("exec {}", run_until_stopped())])
            .process_group(0)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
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
