use std::num::NonZeroUsize;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, slice};

use nook_protocol::dependency::Holder;
use nook_protocol::event::{
    AgentPrompted, CheckOutcome, CheckResult, CheckStarted, CommitRecorded, CopiedFile,
    DiffSummary, Event, FileChange, HeardOfRefs, RefChange, RefsChanged, SharedLink, TaskCreated,
    WorktreePrepared,
};
use tokio::sync::watch;

use super::fixture::{Fixture, change, created};
use super::{EVENTS_OF_TASK, EventStore, SCHEMA, Stores, VERSION};
use crate::Error;
use crate::records::config::OnFail;
use crate::records::hold::Limits;
use crate::records::issue::event::samples::sample_blockers;
use crate::records::queue::{Priority, Reschedule};
use crate::records::stop::StoppedBy;
use crate::records::task::{TaskId, TaskState};
use crate::system::error::describe;

const ONE_SLOT: &Limits = &Limits::new(NonZeroUsize::MIN);

fn check(name: &str, outcome: CheckOutcome) -> CheckResult {
    CheckResult {
        name: name.to_owned(),
        on_fail: OnFail::Fail,
        outcome,
        exit_code: match outcome {
            CheckOutcome::Passed => Some(0),
            CheckOutcome::Failed => Some(1),
            CheckOutcome::TimedOut => None,
        },
        duration: Duration::from_millis(1234),
        commit: "c0ffee".to_owned(),
        config_commit: "ba5e".to_owned(),
        env_hash: "e1".to_owned(),
        timeout: Duration::from_secs(60),
        taken_from: None,
        went_on: false,
        ran_no_test: false,
    }
}

fn started(name: &str, number: u32, total: u32) -> CheckStarted {
    CheckStarted {
        name: name.to_owned(),
        number,
        total,
    }
}

#[test]
fn task_ids_are_sequential_and_name_their_branches() {
    let fixture = Fixture::new();
    // Two connections, as the daemon and the CLI would have.
    let spawn = |mut store: EventStore| {
        std::thread::spawn(move || {
            for _ in 0..10 {
                store
                    .create_task(|id| created(&format!("nook/{id}")))
                    .unwrap();
            }
            store
        })
    };
    let first = spawn(fixture.open());
    let second = spawn(fixture.open());
    let store = first.join().unwrap();
    second.join().unwrap();

    let tasks = store.tasks().unwrap();
    let ids: Vec<u64> = tasks.iter().map(|task| task.id.get()).collect();
    assert_eq!(ids, (1..=20).collect::<Vec<_>>());
    for task in tasks {
        assert_eq!(task.branch, format!("nook/{}", task.id));
        assert_eq!(
            task.worktree,
            PathBuf::from(format!("/n/worktrees/app/nook-{}", task.id))
        );
    }
}

#[test]
fn non_utf8_worktree_is_rejected() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut bad = created("nook/1");
    bad.worktree = PathBuf::from(OsStr::from_bytes(b"/n/\xff"));
    let error = store.create_task(|_| bad).unwrap_err();
    assert_eq!(error.to_string(), "the path /n/\u{fffd} is not valid UTF-8");
    assert_eq!(store.tasks().unwrap(), []);
}

#[test]
fn task_maps_its_id_to_its_branch_and_worktree() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let task = store.create_task(|_| created("feature/login")).unwrap();
    drop(store);

    let store = fixture.open();
    let found = store.task(task.id).unwrap();
    assert_eq!(found, task);
    assert_eq!(found.branch, "feature/login");
    assert_eq!(
        found.worktree,
        PathBuf::from("/n/worktrees/app/feature-login")
    );
    assert_eq!(found.state, TaskState::Preparing);
    assert_eq!(found.reason, "started");
}

#[test]
fn state_changes_update_the_current_state() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    store
        .change_state(
            id,
            change(TaskState::Preparing, TaskState::Running, "ready"),
        )
        .unwrap();
    let task = store
        .change_state(
            id,
            change(TaskState::Running, TaskState::Error, "agent timed out"),
        )
        .unwrap();
    assert_eq!(task.state, TaskState::Error);
    assert_eq!(task.reason, "agent timed out");
    assert_eq!(store.task(id).unwrap(), task);
}

#[test]
fn state_change_from_a_stale_state_is_rejected() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let error = store
        .change_state(
            id,
            change(TaskState::Running, TaskState::Verifying, "exited"),
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "task 1 is preparing, not running");
    assert_eq!(store.events(id).unwrap().len(), 1);
}

/// The change is made before the worktree is removed, and meanwhile another task can end.
#[test]
fn a_pending_task_is_given_up_from_the_state_that_it_has_by_then() {
    use TaskState::{Cleaned, Dropped, Passed, Preparing, Queued, Waiting};
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let needed = store.create_task(|_| created("nook/1")).unwrap().id;
    let mut pending = |state| {
        let queued = |id| TaskCreated {
            state: Queued,
            ..created(&format!("nook/{id}"))
        };
        let id = store.create_task(queued).unwrap().id;
        if state == Waiting {
            let after = Reschedule {
                after: [needed].into(),
                ..Reschedule::default()
            };
            store.reschedule(id, &after).unwrap();
        }
        assert_eq!(store.task(id).unwrap().state, state);
        id
    };
    let given_up = |id, from, to| fixture.open().change_state(id, change(from, to, "why"));
    for (was, is, to) in [
        (Queued, Waiting, Dropped),
        (Waiting, Queued, Dropped),
        (Queued, Waiting, Cleaned),
        (Waiting, Queued, Cleaned),
        (Queued, Queued, Dropped),
    ] {
        let task = given_up(pending(is), was, to).unwrap();
        assert_eq!((task.state, task.reason.as_str()), (to, "why"));
        assert_eq!(task.previous_state, Some(is), "{was} to {to}");
    }

    // Only that. Everything else was decided for the state that was read.
    let id = pending(Waiting);
    for (from, to) in [(Queued, Preparing), (Passed, Dropped)] {
        let error = given_up(id, from, to).unwrap_err().to_string();
        assert_eq!(error, format!("task {id} is waiting, not {from}"));
    }
    let error = given_up(needed, Queued, Dropped).unwrap_err().to_string();
    assert_eq!(error, "task 1 is preparing, not queued");
}

#[test]
fn events_for_a_missing_task_are_rejected() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let missing = TaskId::new(7).unwrap();
    assert!(matches!(
        store.change_state(
            missing,
            change(TaskState::Queued, TaskState::Preparing, "slot")
        ),
        Err(Error::TaskNotFound { .. })
    ));
    assert!(matches!(
        store.record_check(missing, check("test", CheckOutcome::Passed)),
        Err(Error::TaskNotFound { .. })
    ));
    assert!(matches!(
        store.task(missing),
        Err(Error::TaskNotFound { .. })
    ));
    assert_eq!(store.events(missing).unwrap(), []);
}

#[test]
fn active_branch_and_worktree_cannot_be_reused() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let first = store.create_task(|_| created("nook/x")).unwrap();

    let error = store.create_task(|_| created("nook/x")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the branch \"nook/x\" is already used by task 1"
    );
    let mut same_dir = created("nook-x");
    same_dir.worktree = first.worktree.clone();
    let error = store.create_task(|_| same_dir.clone()).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "the worktree {} is already used by task 1",
            first.worktree.display()
        )
    );
}

#[test]
fn cleaned_task_frees_its_branch_and_worktree() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let first = store.create_task(|_| created("nook/x")).unwrap();
    store
        .change_state(
            first.id,
            change(TaskState::Preparing, TaskState::Error, "setup failed"),
        )
        .unwrap();
    store
        .change_state(
            first.id,
            change(TaskState::Error, TaskState::Cleaned, "cleaned"),
        )
        .unwrap();
    let second = store.create_task(|_| created("nook/x")).unwrap();
    assert_eq!(second.id.get(), 2);
    assert_eq!(second.worktree, first.worktree);
    let error = store.create_task(|_| created("nook/x")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the branch \"nook/x\" is already used by task 2"
    );

    // The cleaned task cannot become active while the branch is taken.
    let error = store
        .change_state(
            first.id,
            change(TaskState::Cleaned, TaskState::Queued, "retried"),
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the branch \"nook/x\" is already used by task 2"
    );
}

#[test]
fn an_event_that_cannot_be_read_refuses_only_its_own_task() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut unreadable = |kind: &str| {
        let id = store.create_task(|id| created(&format!("nook/{id}")));
        let id = id.unwrap().id;
        let sql = "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, '{}', 0)";
        store
            .conn
            .execute(sql, rusqlite::params![id.get(), kind])
            .unwrap();
        id
    };
    let ids = [unreadable("future_thing"), unreadable("state_changed")];

    for store in [store, fixture.open()] {
        for (id, seq) in ids.into_iter().zip([2, 4]) {
            let message = store.events(id).unwrap_err().to_string();
            let says = format!("event {seq} in ");
            assert!(message.starts_with(&says), "{message}");
            assert!(
                message.contains(" is not valid; to start again"),
                "{message}"
            );
        }
        // The state that is not known does not hold a slot, and says what is wrong.
        let snapshot = store.snapshot().unwrap();
        assert_eq!((snapshot.seq, snapshot.tasks.len()), (4, 2));
        assert_eq!(store.used_slots().unwrap(), 1);
        let [first, second] = ids.map(|id| store.task(id).unwrap());
        assert_eq!(first.state, TaskState::Preparing);
        assert_eq!(second.state, TaskState::Error);
        assert!(second.reason.starts_with("event 4 in "), "{second:?}");
    }
    let next = fixture.open().create_task(|_| created("nook/3")).unwrap();
    assert_eq!(next.id.get(), 3);
}

#[test]
fn stores_that_are_opened_together_know_what_the_others_recorded() {
    let fixture = Fixture::new();
    let stores = Stores::new(fixture.nook.clone());
    let open = || stores.create(&fixture.project).unwrap();
    let (mut one, other) = (open(), open());
    assert_eq!(other.tasks().unwrap(), []);
    let id = one.create_task(|_| created("nook/1")).unwrap().id;
    let ready = change(TaskState::Preparing, TaskState::Running, "ready");
    let task = one.change_state(id, ready.clone()).unwrap();
    assert_eq!(other.tasks().unwrap(), [task]);
    // Also what the store of another process recorded.
    let exited = change(TaskState::Running, TaskState::Verifying, "exited");
    let task = fixture.open().change_state(id, exited).unwrap();
    assert_eq!(other.task(id).unwrap(), task);
    assert!(one.change_state(id, ready).is_err());

    // The project was removed, and another one has its name.
    drop((one, other));
    std::fs::remove_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
    assert_eq!(open().tasks().unwrap(), []);
    assert_eq!(open().last_seq().unwrap(), 0);
    let task = open().create_task(|_| created("nook/new")).unwrap();
    assert_eq!(task.id.get(), 1);
    assert_eq!(open().tasks().unwrap(), [task]);
}

#[test]
fn events_are_read_back_in_order() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let other = store.create_task(|_| created("nook/2")).unwrap().id;
    let commit = CommitRecorded {
        commit: "c0ffee".to_owned(),
        created: true,
    };
    let diff = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: vec![
            FileChange {
                path: "src/lib.rs".to_owned(),
                is_new: false,
                added: Some(10),
                deleted: Some(2),
            },
            FileChange {
                path: "logo.png".to_owned(),
                is_new: true,
                added: None,
                deleted: None,
            },
        ],
    };
    store.record_commit(id, commit.clone()).unwrap();
    store.record_diff_summary(id, diff.clone()).unwrap();
    store
        .record_check(id, check("test", CheckOutcome::Failed))
        .unwrap();
    store
        .record_check(other, check("lint", CheckOutcome::Passed))
        .unwrap();
    store
        .record_check(id, check("lint", CheckOutcome::TimedOut))
        .unwrap();

    let recorded = store.events(id).unwrap();
    let events: Vec<Event> = recorded
        .iter()
        .map(|recorded| recorded.event.clone())
        .collect();
    assert_eq!(
        events,
        [
            Event::TaskCreated(created("nook/1")),
            Event::CommitRecorded(commit),
            Event::DiffSummaryRecorded(diff),
            Event::CheckResult(check("test", CheckOutcome::Failed)),
            Event::CheckResult(check("lint", CheckOutcome::TimedOut)),
        ]
    );
    let seqs: Vec<u64> = recorded.iter().map(|recorded| recorded.seq).collect();
    assert_eq!(seqs, [1, 3, 4, 5, 7]);
}

#[test]
fn events_of_one_task_are_read_through_the_index() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let plan: String = store
        .conn
        .query_row(
            &format!("EXPLAIN QUERY PLAN {EVENTS_OF_TASK}"),
            [1],
            |row| row.get(3),
        )
        .unwrap();
    assert!(plan.contains("events_by_task"), "{plan}");
}

#[test]
fn events_are_stored_with_stable_kinds_and_fields() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    store
        .record_check(id, check("test", CheckOutcome::TimedOut))
        .unwrap();
    let prepared = WorktreePrepared {
        copied: vec![CopiedFile {
            path: ".env".into(),
            sha256: "5ec2e7".to_owned(),
        }],
        shared: vec![SharedLink {
            path: "target".into(),
            target: "/repo/target".into(),
        }],
        ..WorktreePrepared::default()
    };
    store.record_prepared(id, prepared).unwrap();
    let changed = RefsChanged {
        changes: vec![RefChange {
            name: "refs/heads/main".to_owned(),
            old: Some("ba5e".to_owned()),
            new: None,
        }],
        pulled: Vec::new(),
        heard: HeardOfRefs::NoChange,
    };
    store.record_refs_changed(id, changed).unwrap();
    let prompted = AgentPrompted {
        agent: "claude".to_owned(),
        prompt: "/skill fix it".to_owned(),
        anew_because: None,
    };
    store.record_agent_prompt(id, prompted).unwrap();
    store
        .record_check_started(id, started("test", 1, 2))
        .unwrap();
    let rows: Vec<(String, String)> = store
        .conn
        .prepare("SELECT kind, data FROM events ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let data =
        |index: usize| -> serde_json::Value { serde_json::from_str(&rows[index].1).unwrap() };
    assert_eq!(rows[0].0, "task_created");
    assert_eq!(
        data(0),
        serde_json::json!({
            "branch": "nook/1",
            "worktree": "/n/worktrees/app/nook-1",
            "state": "preparing",
            "reason": "started",
            "agent": "fake",
        })
    );
    assert_eq!(rows[1].0, "check_result");
    assert_eq!(
        data(1),
        serde_json::json!({
            "name": "test",
            "on_fail": "fail",
            "outcome": "timed_out",
            "exit_code": null,
            "duration_ms": 1234,
            "commit": "c0ffee",
            "config_commit": "ba5e",
            "env_hash": "e1",
            "timeout_ms": 60000,
        })
    );
    assert_eq!(rows[2].0, "worktree_prepared");
    assert_eq!(
        data(2),
        serde_json::json!({
            "copied": [{ "path": ".env", "sha256": "5ec2e7" }],
            "shared": [{ "path": "target", "target": "/repo/target" }],
        })
    );
    assert_eq!(rows[3].0, "refs_changed");
    assert_eq!(
        data(3),
        serde_json::json!({
            "changes": [{ "name": "refs/heads/main", "old": "ba5e", "new": null }],
            "pulled": [],
            "heard": "no_change",
        })
    );
    assert_eq!(rows[4].0, "agent_prompted");
    assert_eq!(
        data(4),
        serde_json::json!({ "agent": "claude", "prompt": "/skill fix it" })
    );
    assert_eq!(rows[5].0, "check_started");
    assert_eq!(
        data(5),
        serde_json::json!({ "name": "test", "number": 1, "total": 2 })
    );
}

#[test]
fn events_cannot_be_updated_or_deleted() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.create_task(|_| created("nook/1")).unwrap();
    for sql in ["UPDATE events SET data = '{}'", "DELETE FROM events"] {
        let error = store.conn.execute(sql, []).unwrap_err();
        assert!(error.to_string().contains("append-only"), "{sql}: {error}");
    }
    assert_eq!(store.events(TaskId::new(1).unwrap()).unwrap().len(), 1);
}

#[test]
fn tasks_are_the_same_for_a_store_that_reads_every_event_again() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let first = store.create_task(|_| created("nook/1")).unwrap().id;
    let second = store.create_task(|_| created("nook/2")).unwrap().id;
    let third = store
        .create_task(|_| TaskCreated {
            prompt: Some("a prompt".to_owned()),
            ..created("nook/3")
        })
        .unwrap()
        .id;
    store
        .change_state(
            first,
            change(TaskState::Preparing, TaskState::Running, "ready"),
        )
        .unwrap();
    store
        .change_state(
            first,
            change(TaskState::Running, TaskState::Verifying, "agent exited"),
        )
        .unwrap();
    store
        .record_check_started(first, started("test", 1, 1))
        .unwrap();
    store
        .record_check(first, check("test", CheckOutcome::Passed))
        .unwrap();
    for (from, to) in [
        (TaskState::Preparing, TaskState::Running),
        (TaskState::Running, TaskState::Verifying),
    ] {
        store
            .change_state(third, change(from, to, "moved"))
            .unwrap();
    }
    store
        .record_check_started(third, started("lint", 2, 3))
        .unwrap();
    store
        .change_state(
            first,
            change(TaskState::Verifying, TaskState::Passed, "all checks passed"),
        )
        .unwrap();
    store
        .change_state(
            second,
            change(TaskState::Preparing, TaskState::Error, "setup failed"),
        )
        .unwrap();
    let before = store.tasks().unwrap();
    assert_eq!(before[0].running_check, None, "the result ended the check");
    assert_eq!(before[2].running_check, Some(started("lint", 2, 3)));
    assert_eq!(before[2].prompt.as_deref(), Some("a prompt"));

    assert_eq!(fixture.open().tasks().unwrap(), before);
}

#[test]
fn a_task_whose_issue_is_blocked_waits_from_the_start_and_knows_why() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let blocked_by = sample_blockers();
    let made = store.request_blocked_task(
        ONE_SLOT,
        false,
        &[],
        &blocked_by[1..],
        &[],
        |id, trigger, _| {
            let worktree = PathBuf::from(format!("/w/{id}"));
            TaskCreated::new(trigger, format!("nook/{id}"), worktree, "new".to_owned())
        },
    );
    let made = made.unwrap();
    assert_eq!(
        (made.state, &made.blocked_by[..]),
        (TaskState::Waiting, &blocked_by[1..])
    );
}

#[test]
fn what_holds_tasks_back_is_the_same_for_a_store_that_reads_every_event_again() {
    use TaskState::{Dropped, Error, Preparing};
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let first = store.create_task(|_| created("nook/1")).unwrap().id;
    let new = |id: TaskId, trigger, _| {
        let worktree = PathBuf::from(format!("/w/{id}"));
        TaskCreated::new(trigger, format!("nook/{id}"), worktree, "new".to_owned())
    };
    let mut request = |after: &[TaskId]| {
        let task = store.request_task(ONE_SLOT, false, after, &[], new);
        task.unwrap().id
    };
    let waits = request(&[first]);
    let (queued, urgent) = (request(&[]), request(&[]));
    let is_urgent = Reschedule {
        priority: Some(Priority::Urgent),
        ..Reschedule::default()
    };
    store.reschedule(urgent, &is_urgent).unwrap();
    // The store has read one event at a time, and the other one reads them all at once.
    let same = |store: &EventStore| {
        let tasks = store.tasks().unwrap();
        assert_eq!(fixture.open().tasks().unwrap(), tasks);
        tasks
    };

    let tasks = same(&store);
    let place = |id: TaskId| {
        let task = tasks.iter().find(|task| task.id == id).unwrap();
        task.turn.as_ref().unwrap().place
    };
    let places = [urgent, waits, queued].map(place);
    assert_eq!(places, [Some(1), Some(2), Some(3)]);

    let fails = change(Preparing, Error, "it failed");
    store.change_state(first, fails).unwrap();
    let held = |state| [Holder { task: first, state }];
    assert_eq!(same(&store)[1].held_back_by, held(Error));

    let dropped = change(Error, Dropped, "the user dropped it");
    store.change_state(first, dropped).unwrap();
    let tasks = same(&store);
    assert_eq!(tasks[1].held_back_by, held(Dropped));
    let turn = tasks[1].turn.as_ref().unwrap();
    assert_eq!(
        (turn.place, &turn.stuck_behind[..]),
        (None, &held(Dropped)[..])
    );
}

#[test]
fn a_task_knows_the_state_before_its_current_one() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    assert_eq!(store.task(id).unwrap().previous_state, None);

    for (from, to) in [
        (TaskState::Preparing, TaskState::Running),
        (TaskState::Running, TaskState::Verifying),
        (TaskState::Verifying, TaskState::Error),
    ] {
        let task = store.change_state(id, change(from, to, "moved")).unwrap();
        assert_eq!(task.previous_state, Some(from));
    }
    store
        .record_check(id, check("test", CheckOutcome::Passed))
        .unwrap();
    assert_eq!(
        store.task(id).unwrap().previous_state,
        Some(TaskState::Verifying),
        "an event that is not a change of state leaves it"
    );
}

#[test]
fn events_after_gives_the_next_events_oldest_first_up_to_the_limit() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let first = store.create_task(|_| created("nook/1")).unwrap().id;
    let second = store.create_task(|_| created("nook/2")).unwrap().id;
    for id in [first, second, first, second] {
        store
            .record_check(id, check("test", CheckOutcome::Passed))
            .unwrap();
    }
    let seqs = |events: Vec<nook_protocol::event::RecordedEvent>| -> Vec<u64> {
        events.iter().map(|recorded| recorded.seq).collect()
    };

    assert_eq!(store.last_seq().unwrap(), 6);
    assert_eq!(
        seqs(store.events_after(0, 100).unwrap()),
        [1, 2, 3, 4, 5, 6]
    );
    assert_eq!(seqs(store.events_after(0, 2).unwrap()), [1, 2]);
    assert_eq!(seqs(store.events_after(2, 3).unwrap()), [3, 4, 5]);
    assert_eq!(seqs(store.events_after(5, 100).unwrap()), [6]);
    assert_eq!(store.events_after(6, 100).unwrap(), vec![]);
    let all = store.events_after(0, 100).unwrap();
    let by_task: Vec<_> = [first, second]
        .into_iter()
        .flat_map(|id| store.events(id).unwrap())
        .collect();
    assert_eq!(all.len(), by_task.len());
    for recorded in by_task {
        assert!(all.contains(&recorded), "{recorded:?}");
    }
}

#[test]
fn a_snapshot_has_the_last_event_and_the_tasks_as_of_it() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let empty = store.snapshot().unwrap();
    assert_eq!((empty.seq, empty.tasks), (0, vec![]));

    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    store
        .change_state(
            id,
            change(TaskState::Preparing, TaskState::Running, "ready"),
        )
        .unwrap();
    store.create_task(|_| created("nook/2")).unwrap();

    let snapshot = store.snapshot().unwrap();

    assert_eq!(snapshot.seq, 3);
    let states: Vec<_> = { snapshot.tasks.iter() }
        .map(|overview| (overview.id.get(), overview.state))
        .collect();
    assert_eq!(states, [(1, TaskState::Running), (2, TaskState::Preparing)]);
    assert_eq!(store.used_slots().unwrap(), 2);
}

#[test]
fn every_committed_event_signals_and_a_failed_change_does_not() {
    let fixture = Fixture::new();
    let stores = Stores::new(fixture.nook.clone());
    let mut recorded = stores.subscribe();
    let mut store = stores.create(&fixture.project).unwrap();
    assert!(!recorded.has_changed().unwrap(), "opening records nothing");
    let signalled = |recorded: &mut watch::Receiver<()>| {
        let changed = recorded.has_changed().unwrap();
        recorded.borrow_and_update();
        changed
    };

    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    assert!(signalled(&mut recorded), "a created task");
    store
        .change_state(
            id,
            change(TaskState::Preparing, TaskState::Running, "ready"),
        )
        .unwrap();
    assert!(signalled(&mut recorded), "a changed state");
    store
        .record_check(id, check("test", CheckOutcome::Passed))
        .unwrap();
    assert!(signalled(&mut recorded), "a recorded event");
    store
        .change_state(
            id,
            change(TaskState::Preparing, TaskState::Error, "outdated"),
        )
        .unwrap_err();
    assert!(!signalled(&mut recorded), "a refused change");
    assert_eq!(store.start_next(ONE_SLOT).unwrap(), None);
    assert!(!signalled(&mut recorded), "no task to start");
}

#[test]
fn a_store_without_a_database_is_empty_and_refuses_to_record() {
    let fixture = Fixture::new();
    let (stores, project) = (Stores::new(fixture.nook.clone()), &fixture.project);

    let mut store = stores.open(project).unwrap();
    assert_eq!(store.tasks().unwrap(), []);
    assert_eq!(store.stop().unwrap(), None);
    let first = TaskId::new(1).unwrap();
    let ready = change(TaskState::Preparing, TaskState::Running, "ready");
    // Whoever asks for a task hears that there is none, and nothing about the database.
    for unknown in [store.task(first), store.change_state(first, ready)] {
        let unknown = unknown.unwrap_err();
        assert!(matches!(unknown, Error::TaskNotFound { .. }), "{unknown:?}");
    }
    store.start_project().unwrap();
    store.stop_project(StoppedBy::User, None).unwrap_err();
    store.create_task(|_| created("nook/1")).unwrap_err();

    // What is only tried is gone with the store, also for the others of the same daemon.
    let mut tried = stores.open_to_check(project).unwrap();
    tried.create_task(|_| created("nook/1")).unwrap();
    assert_eq!(tried.tasks().unwrap().len(), 1);
    assert!(!fixture.nook.project_dir(project).exists());
    let mut store = stores.create(project).unwrap();
    assert_eq!(store.tasks().unwrap(), []);

    // From the first task on, all of them have the same one.
    let task = store.create_task(|_| created("nook/1")).unwrap();
    for store in [stores.open(project), stores.open_to_check(project)] {
        assert_eq!(store.unwrap().tasks().unwrap(), slice::from_ref(&task));
    }
}

#[test]
fn a_database_that_another_connection_made_meanwhile_is_kept() {
    let fixture = Fixture::new();
    let task = fixture.open().create_task(|_| created("nook/1")).unwrap();
    let stores = Stores::new(fixture.nook.clone());

    stores.create_file(&fixture.project).unwrap();

    let store = stores.open(&fixture.project).unwrap();
    assert_eq!(store.task(task.id).unwrap().id, task.id);
}

#[test]
fn a_database_that_cannot_be_made_is_named() {
    let fixture = Fixture::new();
    let (nook, project) = (&fixture.nook, &fixture.project);
    let dir = nook.project_dir(project);
    fs::create_dir_all(&dir).unwrap();
    let mode = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    let created = Stores::new(nook.clone()).create(project);
    mode(0o700);

    let error = describe(&created.unwrap_err());
    let database = nook.database(project);
    let told = format!("could not create {}", database.display());
    assert!(error.contains(&told), "{error}");
    assert!(!database.exists());
}

/// A disk that is not mounted leaves its place behind, where a new database could be made.
#[test]
fn no_database_is_made_where_a_link_leads_to_a_disk_that_is_away() {
    for (is_directory, leads_to_place) in [(true, true), (true, false), (false, false)] {
        let fixture = Fixture::new();
        let (nook, project) = (&fixture.nook, &fixture.project);
        let task = fixture.open().create_task(|_| created("nook/1")).unwrap();
        let link = if is_directory {
            nook.project_dir(project)
        } else {
            nook.database(project)
        };
        let [aside, disk] = ["aside", "disk"].map(|name| nook.root().join(name));
        fs::rename(&link, &aside).unwrap();
        fs::create_dir(&disk).unwrap();
        let place = if leads_to_place {
            disk.clone()
        } else {
            disk.join("away")
        };
        symlink(&place, &link).unwrap();
        let stores = Stores::new(nook.clone());

        for opened in [
            stores.open(project),
            stores.open_to_check(project),
            stores.create(project),
        ] {
            let error = opened.map(|_| ()).unwrap_err();
            assert!(matches!(error, Error::EventStore { .. }), "{error:?}");
            let error = describe(&error);
            assert!(error.contains(link.to_str().unwrap()), "{error}");
            assert!(error.contains("or delete the link"), "{error}");
        }
        // As if the disk went away right after the look.
        stores.open_file(project).map(|_| ()).unwrap_err();
        assert_eq!(fs::read_dir(&disk).unwrap().count(), 0);

        fs::remove_file(&link).unwrap();
        fs::rename(&aside, &link).unwrap();
        assert_eq!(fixture.open().tasks().unwrap(), [task]);
    }
}

#[test]
fn create_makes_a_private_database() {
    let fixture = Fixture::new();
    drop(fixture.open());

    let path = fixture.nook.database(&fixture.project);
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&fixture.nook.project_dir(&fixture.project)), 0o700);

    let mut store = fixture.open();
    store.create_task(|_| created("nook/1")).unwrap();
    drop(store);
    assert_eq!(fixture.open().tasks().unwrap().len(), 1);
}

/// The error of opening a database that `content` made, whose directory stays as it was.
fn refused(content: &str) -> String {
    let fixture = Fixture::new();
    let path = fixture.nook.database(&fixture.project);
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let other = rusqlite::Connection::open(&path).unwrap();
    other.execute_batch(content).unwrap();
    drop(other);
    let files = || -> Vec<(PathBuf, Vec<u8>)> {
        let entries = std::fs::read_dir(dir).unwrap();
        let files = entries.map(|entry| entry.unwrap().path());
        files
            .map(|file| (file.clone(), std::fs::read(file).unwrap()))
            .collect()
    };
    let before = files();

    let error = EventStore::open(&fixture.nook, &fixture.project).unwrap_err();

    assert!(files() == before, "the directory has changed");
    error.to_string().replace(dir.to_str().unwrap(), "DIR")
}

const START_AGAIN: &str = "; to start again without its tasks, run `nook daemon stop` and \
                           move away or delete the directory DIR; the branches and the pull \
                           requests of the tasks stay";

#[test]
fn a_database_from_another_version_of_nook_is_refused() {
    // The one before this one, and the first one, in the mode that Nook gives a database and
    // in another one.
    for (version, mode) in [(VERSION - 1, "wal"), (1, "delete")] {
        let old =
            format!("PRAGMA journal_mode = {mode}; {SCHEMA} PRAGMA user_version = {version};");
        let says = "the database DIR/nook.db was made by an older version of nook, and this \
                    one cannot read or convert it";
        assert_eq!(refused(&old), format!("{says}{START_AGAIN}"));
    }
    let (newer, supported) = (VERSION + 1, VERSION);
    let new = format!("{SCHEMA} PRAGMA user_version = {newer};");
    let says = format!(
        "the database DIR/nook.db has schema version {newer}, but this nook supports up to \
         {supported}; upgrade nook"
    );
    assert_eq!(refused(&new), says);
}

#[test]
fn a_queued_task_waits_again_while_one_that_it_needs_runs_again() {
    use TaskState::{Passed, Preparing, Queued, Running, Waiting};
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let first = store.create_task(|_| created("nook/1")).unwrap().id;
    let passes = change(Preparing, Passed, "it passed");
    store.change_state(first, passes).unwrap();
    // It has the only slot.
    store.create_task(|_| created("nook/2")).unwrap();
    let new = |id: TaskId, trigger, _| {
        let worktree = PathBuf::from(format!("/w/{id}"));
        TaskCreated::new(trigger, format!("nook/{id}"), worktree, "new".to_owned())
    };
    let task = store.request_task(ONE_SLOT, false, &[first], &[], new);
    let task = task.unwrap();
    assert_eq!(task.state, Queued);

    let talks = change(Passed, Running, "the user started a conversation");
    store.change_state(first, talks).unwrap();

    let waits = store.task(task.id).unwrap();
    assert_eq!(waits.state, Waiting);
    let held = Holder {
        task: first,
        state: Running,
    };
    assert_eq!(waits.held_back_by, [held]);

    let passes = change(Running, Passed, "nothing changed");
    store.change_state(first, passes).unwrap();
    assert_eq!(store.task(task.id).unwrap().state, Queued);
}

#[test]
fn the_tasks_after_an_event_leave_out_what_came_later() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let first = store.create_task(|_| created("nook/1")).unwrap();
    let seq = store.last_seq().unwrap();
    let reason = "agent started";
    let change = change(TaskState::Preparing, TaskState::Running, reason);
    store.change_state(first.id, change).unwrap();
    store.create_task(|_| created("nook/2")).unwrap();

    let tasks = store.tasks_after(seq).unwrap();

    assert_eq!(tasks.into_values().collect::<Vec<_>>(), [first]);
}

#[test]
fn a_database_of_another_program_is_refused() {
    let says = "the database DIR/nook.db was not made by nook";
    let songs = "CREATE TABLE songs (name)";
    assert_eq!(refused(songs), format!("{says}{START_AGAIN}"));
}
