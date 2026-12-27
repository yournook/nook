use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Stdio;

use nook_test_support::{
    TempHome, TestRepo, kill_process_group, live_processes_in_group, run_until_stopped,
};
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

use super::{REASON, boot_id, recover, recover_in, still_runs};
use crate::config::Failure;
use crate::event::{Event, ProcessGroupStarted, RefChange, RefsRead, StateChanged, TaskCreated};
use crate::operation::log;
use crate::paths::NookDir;
use crate::store::EventStore;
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
async fn what_an_earlier_daemon_used_to_look_at_a_worktree_is_deleted() {
    let home = TempHome::new();
    let (nook, store) = running_task(&home, 1, "another boot".to_owned());
    let (id, project) = (store.tasks().unwrap()[0].id, "app".parse().unwrap());
    let objects = nook.changes_objects(&project, id);
    std::fs::create_dir(&objects).unwrap();
    let left = [
        nook.task_index(&project, id),
        nook.changes_index(&project, id),
        objects.join("file"),
    ];
    for file in &left {
        std::fs::write(file, "").unwrap();
    }

    recover(&nook).await.unwrap();

    assert_eq!(left.map(|file| file.exists()), [false; 3]);
    assert!(!objects.exists());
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
