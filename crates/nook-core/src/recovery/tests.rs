use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Stdio;

use nook_test_support::{
    TempHome, TestRepo, kill_process_group, live_processes_in_group, run_until_stopped,
};
use rusqlite::Connection;
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
use tokio::task::spawn_blocking;

use super::event::Leader;
use super::{REASON, boot_id, ensure_over, recover, recover_in};
use crate::config::Failure;
use crate::event::{Event, ProcessGroupStarted, RefChange, RefsRead, StateChanged, TaskCreated};
use crate::left::group::started;
use crate::operation::log;
use crate::paths::NookDir;
use crate::store::EventStore;
use crate::store::fixture::created;
use crate::task::samples::task;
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
    let mut store = EventStore::create(&nook, &project).unwrap();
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

/// What a trial left is kept until the next daemon, because its names would be written there.
#[tokio::test]
async fn a_project_whose_disk_is_away_is_left_alone_and_the_others_are_recovered() {
    let home = TempHome::new();
    let (nook, store) = running_task(&home, of_another_boot());
    let away = "web".parse().unwrap();
    let repo = TestRepo::init(home.path().join("web"));
    home.register_project("web", repo.path());
    let place = home.path().join("place");
    std::fs::create_dir(&place).unwrap();
    symlink(&place, nook.project_dir(&away)).unwrap();
    let trial = nook.trial(&away);
    std::fs::create_dir_all(trial.root()).unwrap();

    recover(&nook).await.unwrap();

    assert_eq!(store.tasks().unwrap()[0].state, TaskState::Error);
    assert_eq!(std::fs::read_dir(&place).unwrap().count(), 0);
    assert!(trial.root().exists());

    std::fs::remove_file(nook.project_dir(&away)).unwrap();
    recover(&nook).await.unwrap();
    assert!(!trial.root().exists());
    assert!(!nook.database(&away).exists());
}

/// They are large in a large repository.
#[tokio::test]
async fn what_git_needed_only_while_a_task_was_active_is_deleted() {
    let home = TempHome::new();
    let (nook, store) = running_task(&home, of_another_boot());
    let project = "app".parse().unwrap();
    let id = store.tasks().unwrap()[0].id;
    let index = nook.task_index(&project, id);
    let changes = nook.changes_index(&project, id);
    let objects = nook.changes_objects(&project, id);
    std::fs::create_dir_all(objects.join("ab")).unwrap();
    for file in [&index, &changes] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "x").unwrap();
    }

    recover(&nook).await.unwrap();

    for path in [index, changes, objects] {
        assert!(!path.exists(), "{}", path.display());
    }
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
async fn what_an_earlier_daemon_used_to_look_at_a_worktree_is_deleted() {
    let home = TempHome::new();
    let (nook, store) = running_task(&home, of_another_boot());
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

/// Whatever the task waited for: the daemon can have been killed while it stopped the last agent.
#[tokio::test]
async fn a_run_is_not_over_while_a_process_of_its_last_group_may_run() {
    // As the scheduler asks, where it may block.
    let why_not = async |started: Option<ProcessGroupStarted>| {
        let asked = spawn_blocking(move || ensure_over(&task(TaskState::Error), started));
        asked.await.unwrap().err().map(|error| error.to_string())
    };
    let group = group_of_one();
    let recorded = group.recorded(&boot_id().unwrap()).await;
    let with_start = |leader_started| ProcessGroupStarted {
        leader_started,
        ..recorded.clone()
    };
    let beside = of_another_boot();
    let beside = ProcessGroupStarted {
        boot_id: boot_id().unwrap(),
        beside: Some(group.0),
        beside_started: recorded.leader_started.clone(),
        ..beside
    };
    let says = Some(format!("its process group {} may still run", group.0));

    assert_eq!(why_not(Some(recorded.clone())).await, says);
    assert_eq!(why_not(Some(with_start(None))).await, says, "nobody knows");
    assert_eq!(why_not(Some(beside)).await, says);
    let another = with_start(Some("long ago".to_owned()));
    assert_eq!(why_not(Some(another)).await, None, "its ID was given again");
    let earlier = group.recorded("another boot").await;
    assert_eq!(why_not(Some(earlier)).await, None);
    assert_eq!(why_not(None).await, None);
    assert!(group.runs(), "nothing is stopped");
}
