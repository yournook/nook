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
//! that ran for a task that is over.

pub(crate) mod event;
mod groups;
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
use crate::start_time::StartTime;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::task_dir::Whose;
use crate::task_log::{self, Step};
use crate::trial;

use groups::Group;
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

/// Stops the process groups of the tasks that an earlier daemon left active
/// in every registered project, then records what becomes of each task, as [`left`] says.
/// Returns those that are still Verifying. The caller holds the single-instance lock, and has to
/// [run their checks again](crate::scheduler::Scheduler::check_again).
///
/// A group is stopped only if it was started in the current boot and is [proven](groups) to be that
/// of the step. Another one that may still run is recorded. A project
/// whose database cannot be read is logged and skipped, so that one broken
/// project does not keep the daemon from starting. To stop the groups takes no longer than there
/// is `time`.
///
/// # Errors
///
/// Returns the errors of [`Registry::load`].
pub(crate) async fn recover_within(
    nook: &NookDir,
    time: StartTime,
) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    let boot = boot_id()
        .inspect_err(|error| {
            tracing::warn!(%error, "could not read the boot ID; no process group will be stopped");
        })
        .ok();
    recover_in_boot(nook, boot.as_deref(), time).await
}

/// Like [`recover_within`], for a daemon that starts now.
#[cfg(test)]
pub(crate) async fn recover(nook: &NookDir) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    recover_within(nook, StartTime::begin()).await
}

/// Like [`recover`], in this `boot` of the machine if it is known.
#[cfg(test)]
async fn recover_in(
    nook: &NookDir,
    boot: Option<&str>,
) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    recover_in_boot(nook, boot, StartTime::begin()).await
}

/// Like [`recover_within`], in this `boot` of the machine if it is known.
async fn recover_in_boot(
    nook: &NookDir,
    boot: Option<&str>,
    time: StartTime,
) -> Result<Vec<(ProjectName, TaskId)>, Error> {
    let mut orphans = Vec::new();
    let mut trials = Vec::new();
    let mut projects = Vec::new();
    for project in Registry::load(nook)?.projects() {
        let trial = nook.trial(&project.name);
        if trial.database(&project.name).exists() {
            match find_orphans(&trial, &project, |_| Whose::Trial, boot) {
                Ok(found) => trials.push(found),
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
        match find_orphans(nook, &project, Whose::Task, boot) {
            Ok(found) => orphans.push(found),
            Err(error) => tracing::error!(
                project = project.name.as_str(),
                %error,
                "could not recover the project"
            ),
        }
    }
    let found = trials.iter_mut().chain(&mut orphans);
    let found = found.flat_map(|found| &mut found.groups).collect();
    groups::stop(found, boot.is_some(), time.to_stop()).await;
    // Before the trial is removed, which looks there for what still needs its temporary files.
    for mut trial in trials {
        for group in trial.groups {
            group.record(&mut trial.store);
        }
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
        groups,
    } in orphans
    {
        let why = |task: &Task| groups.iter().find_map(|group| group.still_runs(task.id));
        let tasks: Vec<_> = tasks.into_iter().map(|task| (why(&task), task)).collect();
        // Before the tasks end, so that this is done again if this daemon is killed too.
        for group in groups {
            group.record(&mut store);
        }
        for (still_runs, task) in tasks {
            trim_logs(&nook.task_logs(&project, task.id), &store, &task);
            let left = Left {
                nook,
                project: &project,
                git_dir: &git_dir,
                task: &task,
                still_runs,
                is_repeated: false,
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
    };
    left.settle(store)?;
    Ok(true)
}

/// That a process of the group `started`, or of the one beside it, may still run, if so. They are of
/// the last run of `task`, which has ended. Stops nothing. Every [proof](groups) counts, so what only
/// got the ID of a group that is gone does not.
pub(crate) async fn still_runs(task: &Task, started: ProcessGroupStarted) -> Option<String> {
    let boot = boot_id().ok();
    let step = Step::Agent;
    let mut groups = groups_of(
        task,
        step,
        Some(started),
        Whose::Task(task.id),
        boot.as_deref(),
    );
    groups::look_at(groups.iter_mut().collect()).await;
    groups.iter().find_map(|group| group.still_runs(task.id))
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
mod tests {
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Stdio;

    use nook_test_support::{
        TempHome, TestRepo, kill_process_group, live_processes_in_group, run_until_stopped,
    };
    use rusqlite::Connection;
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

    use super::event::Leader;
    use super::{REASON, boot_id, recover, recover_in};
    use crate::config::Failure;
    use crate::event::{
        Event, ProcessGroupStarted, RefChange, RefsRead, StateChanged, TaskCreated,
    };
    use crate::left::group::started;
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

    impl KillGroup {
        /// What is recorded of a step that is this group, in the boot `boot`.
        async fn recorded(&self, boot: &str) -> ProcessGroupStarted {
            ProcessGroupStarted::new(self.leader().await, boot.to_owned(), None)
        }

        async fn leader(&self) -> Leader {
            let (pgid, started) = (self.0, started(self.0).await);
            assert!(started.is_some());
            let mark = None;
            Leader {
                pgid,
                started,
                mark,
            }
        }

        fn runs(&self) -> bool {
            !live_processes_in_group(self.0).is_empty()
        }
    }

    /// The group of a task that was active before the computer started again.
    fn of_another_boot() -> ProcessGroupStarted {
        let leader = Leader {
            // No process has an ID as high as this.
            pgid: i32::MAX.unsigned_abs(),
            started: None,
            mark: None,
        };
        ProcessGroupStarted::new(leader, "another boot".to_owned(), None)
    }

    /// A store of the project `app`, registered from a repository in `home`,
    /// with one Running task whose last process group is `started`.
    fn running_task(home: &TempHome, started: ProcessGroupStarted) -> (NookDir, EventStore) {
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
        store.record_process_group(task.id, started).unwrap();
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
        let started = group.recorded(&boot_id().unwrap()).await;
        let (nook, store) = running_task(&home, started);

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
        let started = group.recorded(&boot_id().unwrap()).await;
        let (nook, mut store) = running_task(&home, started);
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
        let boot = boot_id().unwrap();
        let (nook, mut store) = running_task(&home, agent.recorded(&boot).await);
        let id = store.tasks().unwrap()[0].id;
        let beside = Some(agent.leader().await);
        let started = ProcessGroupStarted::new(gate.leader().await, boot, beside);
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
        let (nook, store) = running_task(&home, of_another_boot());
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
        let started = group.recorded(&boot_id().unwrap()).await;
        let (nook, mut store) = running_task(&home, started);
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

    /// The reason why the checks of a task do not run again after a crash, whose last group is
    /// `started`, or `None` if the task has no such reason.
    async fn why_not_checked_again(started: ProcessGroupStarted, boot: &str) -> Option<String> {
        let home = TempHome::new();
        let (nook, mut store) = running_task(&home, of_another_boot());
        let id = store.tasks().unwrap()[0].id;
        let checks = Trigger::AgentSucceeded;
        let checks = StateChanged::new(TaskState::Running, checks, "ok".to_owned()).unwrap();
        store.change_state(id, checks).unwrap();
        store.record_process_group(id, started).unwrap();

        recover_in(&nook, Some(boot)).await.unwrap();

        let reason = store.task(id).unwrap().reason;
        let (_, why) = reason.split_once("; ").expect("it has no commit");
        why.contains("may still run").then(|| why.to_owned())
    }

    #[tokio::test]
    async fn only_a_group_of_this_boot_that_is_there_may_still_run() {
        let group = group_of_one();
        let unproven = |pgid| Leader {
            pgid,
            started: None,
            mark: None,
        };
        // No process has an ID as high as this.
        let gone = || unproven(i32::MAX.unsigned_abs());
        // The system has given out the ID again.
        let another = || Leader {
            started: Some("long ago".to_owned()),
            ..unproven(group.0)
        };
        let of = |leader, beside| ProcessGroupStarted::new(leader, "a".to_owned(), beside);
        let says = Some(format!("its process group {} may still run", group.0));
        for (started, boot, expected) in [
            (of(unproven(group.0), None), "a", &says),
            (of(unproven(group.0), None), "b", &None),
            (of(gone(), None), "a", &None),
            (of(another(), None), "a", &None),
            // The agent beside a gate counts too, also if that is gone.
            (of(gone(), Some(unproven(group.0))), "a", &says),
        ] {
            let shown = format!("{started:?} in {boot}");
            let why = why_not_checked_again(started, boot).await;
            assert_eq!(&why, expected, "{shown}");
        }
        assert!(group.runs());
    }

    #[tokio::test]
    async fn a_process_that_nobody_reaps_does_not_run_anymore() {
        let mut command = std::process::Command::new("true");
        let mut child = crate::spawn::spawn_blocking(command.process_group(0)).unwrap();
        let id = Pid::from_child(&child);
        // It stays there after this.
        let exited = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
        waitid(WaitId::Pid(id), exited).unwrap();

        let leader = Leader {
            pgid: child.id(),
            started: None,
            mark: None,
        };
        let started = ProcessGroupStarted::new(leader, "a".to_owned(), None);
        assert_eq!(why_not_checked_again(started, "a").await, None);
        child.wait().unwrap();
    }

    #[tokio::test]
    async fn what_the_agent_was_told_is_in_doubt_if_it_told_of_no_operation() {
        for (operations, in_doubt) in [("", true), ("{}\n", false)] {
            let home = TempHome::new();
            let (nook, store) = running_task(&home, of_another_boot());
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
        let (nook, mut store) = running_task(&home, of_another_boot());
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
        let (nook, store) = running_task(&home, of_another_boot());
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
        let (nook, mut store) = running_task(&home, of_another_boot());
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
        let (nook, mut store) = running_task(&home, of_another_boot());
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
        let (nook, store) = running_task(&home, group.recorded("another boot").await);

        recover(&nook).await.unwrap();

        let task = &store.tasks().unwrap()[0];
        assert_eq!(
            (task.state, task.reason.as_str()),
            (TaskState::Error, REASON)
        );
        assert_ne!(live_processes_in_group(group.0), Vec::<u32>::new());
    }
}
