//! The migrations of the schema of the event store.

/// The schema migrations, in order. Migration `n` (from 0) takes the database
/// from `user_version` `n` to `n + 1`. Never edit or remove a migration that
/// has been released; add a new one instead. A new kind of event needs a new
/// migration too, even an empty one; see [`crate::event`].
///
/// Each has one line here, which names a file in `migrations/` that begins with the
/// `user_version` it leads to. A new file says what it is for in an SQL comment, and one
/// for a kind of event that changes no table has nothing else. For the older ones it is
/// said here, because not one byte of their text may change. Those that are empty have no
/// file.
///
/// Two branches that each add a migration conflict at the end of this list. That is wanted,
/// because they have to agree on the order. The one that is merged last goes last and takes
/// the next number.
pub(super) const MIGRATIONS: &[&str] = &[
    include_str!("migrations/0001-events-and-tasks.sql"),
    // The `process_group_started` event.
    "",
    // The `worktree_prepared` event.
    "",
    // The `refs_changed` event.
    "",
    // `config_commit` instead of `base_commit` in the `check_result` event.
    "",
    // The `check_started` event, and what a client that follows the project
    // shows: the prompt, when the state began, and the check that runs.
    include_str!("migrations/0006-check-started.sql"),
    // The `agent_prompted` event.
    "",
    // The `signals_found` event and the state `needs_review`.
    "",
    // The state before the current one, which a client that follows the
    // project shows.
    include_str!("migrations/0009-previous-state.sql"),
    // The `config_recorded` event and the signal `no_gate`.
    "",
    // The signal `gate_not_passed`.
    "",
    // The signal `protected_file_changed`.
    "",
    // The `risk_judged` event and the signal `high_risk`.
    "",
    // The signal `result_changed`.
    "",
    // `interactive` in the `task_created` event, which an older nook would
    // ignore and run the agent without a terminal.
    "",
    // The `scope` in the `task_created` event, which an older nook would ignore.
    "",
    // The `worktree_created` event and `retry` in the `state_changed` event. An
    // older nook would create a worktree for a retry.
    "",
    // The signals `test_weakened` and `tests_not_compared`.
    "",
    // The signal `ref_changed`.
    "",
    // Whether the user talks to the agent, which a client that follows the project
    // shows.
    include_str!("migrations/0020-interactive.sql"),
    // The `pull_request_recorded` event, and what decides whether a pull request
    // can be opened. A last diff without files means that nothing changed.
    include_str!("migrations/0021-pull-request.sql"),
    // `interactive` in the `retry` of the `state_changed` event, and one that moves
    // a task that has ended to Running. An older nook would not know that the user
    // talks to the agent.
    "",
    // The state `dropped`, whose tasks hold no branch and no worktree either.
    include_str!("migrations/0023-dropped.sql"),
    // The `issue` in the `task_created` event, which an older nook would ignore.
    include_str!("migrations/0024-issue.sql"),
    // The `pull_request_observed` and `pull_request_unreachable` events, and the state
    // `merged`, whose tasks hold no branch and no worktree either.
    include_str!("migrations/0025-pull-request-status.sql"),
    // The `push_failed` event.
    include_str!("migrations/0026-push-failed.sql"),
    // `fix` in the `retry` of the `state_changed` event, and one that moves a task from
    // Passed to Preparing. An older nook would push no other pull request for it.
    "",
    // The `title` in the `task_created` event, which an older nook would ignore.
    include_str!("migrations/0028-title.sql"),
    // The `note_left` event and the signal `note_left`.
    include_str!("migrations/0029-note.sql"),
    // The `check_waiting` event, and `exclusive` in the gates of the `config_recorded`
    // event.
    include_str!("migrations/0030-waiting-check.sql"),
    // The `checks_planned` event.
    "",
];

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::MIGRATIONS;
    use crate::config::OnFail;
    use crate::event::{CheckWaiting, ChecksPlanned, Event, OtherTask, PlannedCheck, from_millis};
    use crate::pull_request::{Readiness, Rules};
    use crate::store::EventStore;
    use crate::store::fixture::{Fixture, change, created, note};
    use crate::subscription::TaskOverview;
    use crate::task::{TaskId, TaskState};

    #[test]
    fn a_database_at_the_previous_schema_version_gets_the_prompt_and_the_state_start() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        for migration in &MIGRATIONS[..4] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", 4).unwrap();
        let insert_event = |task: u64, kind: &str, data: &str, recorded_at: i64| {
            old.execute(
                "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![task, kind, data, recorded_at],
            )
            .unwrap();
        };
        let created = |id: u64, state: &str, prompt: &str| {
            format!(
                r#"{{"branch":"b{id}","worktree":"/w{id}","state":"{state}","reason":"r"{prompt}}}"#
            )
        };
        insert_event(
            1,
            "task_created",
            &created(1, "preparing", r#","prompt":"do it""#),
            1000,
        );
        insert_event(
            1,
            "commit_recorded",
            r#"{"commit":"c0ffee","created":true}"#,
            1500,
        );
        insert_event(
            1,
            "state_changed",
            r#"{"from":"preparing","to":"running","reason":"ready"}"#,
            2000,
        );
        insert_event(2, "task_created", &created(2, "queued", ""), 3000);
        for (id, state, reason, created_at) in
            [(1, "running", "ready", 1000), (2, "queued", "r", 3000)]
        {
            old.execute(
                "INSERT INTO tasks (id, branch, worktree, state, reason, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    id,
                    format!("b{id}"),
                    format!("/w{id}"),
                    state,
                    reason,
                    created_at
                ],
            )
            .unwrap();
        }
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].prompt.as_deref(), Some("do it"));
        assert_eq!(tasks[0].state_since, from_millis(2000));
        assert_eq!(tasks[0].running_check, None);
        assert_eq!(tasks[1].prompt, None);
        assert_eq!(tasks[1].state_since, from_millis(3000));
        // The migrated rows are what replaying the events gives.
        store.rebuild().unwrap();
        let rebuilt = store.tasks().unwrap();
        assert_eq!(rebuilt[0].prompt, tasks[0].prompt);
        assert_eq!(rebuilt[0].state_since, tasks[0].state_since);
        assert_eq!(rebuilt[1].state_since, tasks[1].state_since);
    }

    /// The task changed nothing and passed, which it would not do today.
    #[test]
    fn a_database_from_before_needs_review_keeps_its_tasks_and_events() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let path = fixture.nook.database(&fixture.project);
        let old = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..7] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", 7).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b1","worktree":"/w1","state":"preparing","reason":"r","prompt":"do it"}', 1000),
(1, 'state_changed', '{"from":"preparing","to":"running","reason":"ready"}', 2000),
(1, 'state_changed', '{"from":"running","to":"verifying","reason":"exited"}', 3000),
(1, 'diff_summary_recorded', '{"base_commit":"ba5e","files":[]}', 4000),
(1, 'state_changed', '{"from":"verifying","to":"passed","reason":"every check passed"}', 5000),
(2, 'task_created', '{"branch":"b2","worktree":"/w2","state":"queued","reason":"full"}', 6000);
INSERT INTO tasks VALUES
(1, 'b1', '/w1', 'passed', 'every check passed', 1000, 'do it', 5000, NULL),
(2, 'b2', '/w2', 'queued', 'full', 6000, NULL, 6000, NULL);
"#,
        )
        .unwrap();
        let rows = |conn: &Connection| -> Vec<Vec<rusqlite::types::Value>> {
            // The columns that the old database has.
            [
                "SELECT * FROM events ORDER BY seq",
                "SELECT id, branch, worktree, state, reason, created_at, prompt, state_since, \
                 running_check FROM tasks ORDER BY id",
            ]
            .into_iter()
            .flat_map(|query| {
                let mut statement = conn.prepare(query).unwrap();
                let columns = statement.column_count();
                let rows = statement
                    .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
                    .unwrap();
                rows.collect::<Result<Vec<_>, _>>().unwrap()
            })
            .collect()
        };
        let before = rows(&old);
        drop(old);

        let mut store = fixture.open();

        assert_eq!(rows(&store.conn), before);
        let tasks = store.tasks().unwrap();
        let states: Vec<TaskState> = tasks.iter().map(|task| task.state).collect();
        assert_eq!(states, [TaskState::Passed, TaskState::Queued]);
        assert_eq!(store.events(tasks[0].id).unwrap().len(), 5);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
    }

    #[test]
    fn tasks_that_were_cleaned_before_tasks_could_be_dropped_are_still_closed() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = 22;
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b","worktree":"/n/worktrees/app/b","state":"queued","reason":"r"}', 1000),
(1, 'state_changed', '{"from":"queued","to":"cleaned","reason":"cleaned by the user"}', 2000),
(2, 'task_created', '{"branch":"b","worktree":"/n/worktrees/app/b","state":"queued","reason":"r"}', 3000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since) VALUES
(1, 'b', '/n/worktrees/app/b', 'cleaned', 'cleaned by the user', 1000, 2000),
(2, 'b', '/n/worktrees/app/b', 'queued', 'r', 3000, 3000);
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let closed = |store: &EventStore| -> Vec<(u64, String)> {
            let tasks = store.tasks().unwrap().into_iter();
            tasks
                .filter(|task| task.state.is_closed())
                .map(|task| (task.id.get(), task.reason))
                .collect()
        };
        let expected = [(1, "cleaned by the user".to_owned())];
        assert_eq!(closed(&store), expected);
        store.rebuild().unwrap();
        assert_eq!(closed(&store), expected);
        // A dropped task frees its branch, as a cleaned one does.
        let dropped = change(TaskState::Queued, TaskState::Dropped, "no");
        store
            .change_state(TaskId::new(2).unwrap(), dropped)
            .unwrap();
        store.create_task(|_| created("b")).unwrap();
    }

    #[test]
    fn an_older_database_gets_the_previous_state_and_whether_the_user_talks_to_the_agent() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = 8;
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        let insert_event = |task: u64, kind: &str, data: &str| {
            old.execute(
                "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, 1000)",
                rusqlite::params![task, kind, data],
            )
            .unwrap();
        };
        let created = |id: u64| {
            format!(r#"{{"branch":"b{id}","worktree":"/w{id}","state":"preparing","reason":"r"}}"#)
        };
        let moved =
            |from: &str, to: &str| format!(r#"{{"from":"{from}","to":"{to}","reason":"r"}}"#);
        insert_event(1, "task_created", &created(1));
        insert_event(1, "state_changed", &moved("preparing", "running"));
        insert_event(1, "state_changed", &moved("running", "verifying"));
        insert_event(1, "state_changed", &moved("verifying", "error"));
        let interactive = created(2).replace('}', r#","interactive":true}"#);
        insert_event(2, "task_created", &interactive);
        for (id, state) in [(1, "error"), (2, "preparing")] {
            old.execute(
                "INSERT INTO tasks (id, branch, worktree, state, reason, created_at) \
                 VALUES (?1, ?2, ?3, ?4, 'r', 1000)",
                rusqlite::params![id, format!("b{id}"), format!("/w{id}"), state],
            )
            .unwrap();
        }
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].previous_state, Some(TaskState::Verifying));
        assert_eq!(tasks[1].previous_state, None);
        assert_eq!([tasks[0].interactive, tasks[1].interactive], [false, true]);
        store.rebuild().unwrap();
        let rebuilt = store.tasks().unwrap();
        assert_eq!(rebuilt[0].previous_state, tasks[0].previous_state);
        assert_eq!(rebuilt[1].previous_state, tasks[1].previous_state);
        assert_eq!(
            [rebuilt[0].interactive, rebuilt[1].interactive],
            [false, true]
        );
    }

    #[test]
    fn a_database_before_pull_requests_were_followed_can_close_a_merged_task() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("pull_request_status"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b","worktree":"/w","state":"queued","reason":"r"}', 1000),
(1, 'state_changed', '{"from":"verifying","to":"passed","reason":"r"}', 2000),
(1, 'pull_request_recorded', '{"number":40,"url":"u","title":"t","commit":"c0ffee"}', 3000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since, pull_request)
VALUES (1, 'b', '/w', 'passed', 'r', 1000, 2000,
    '{"number":40,"url":"u","title":"t","commit":"c0ffee"}');
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let id = TaskId::new(1).unwrap();
        let task = store.task(id).unwrap();
        assert_eq!(task.pull_request.unwrap().number, 40);
        assert_eq!(task.pull_request_status, None);
        assert_eq!(task.pull_request_unreachable, None);
        let merged = change(TaskState::Passed, TaskState::Merged, "PR #40");
        store.change_state(id, merged).unwrap();
        // A merged task frees its branch, as a dropped one does.
        store.create_task(|_| created("b")).unwrap();
        store.rebuild().unwrap();
        assert_eq!(store.task(id).unwrap().state, TaskState::Merged);
    }

    /// A status of a pull request from before Nook asked whether it is a draft, whether a
    /// rule stops it, and whether its checks are registered. It waits for the next answer.
    #[test]
    fn a_status_from_before_drafts_and_rules_waits_for_github() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        for migration in MIGRATIONS {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", MIGRATIONS.len())
            .unwrap();
        let status = r#"{"state":"open","commit":"c0ffee","base":"main","base_commit":null,
            "mergeability":{"state":"clean"},"checks":[],"reviews":[],"comments":[],
            "has_more":false}"#;
        let pull_request = r#"{"number":40,"url":"u","title":"t","commit":"c0ffee"}"#;
        old.execute_batch(&format!(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{{"branch":"b","worktree":"/w","state":"queued","reason":"r"}}', 1000),
(1, 'state_changed', '{{"from":"verifying","to":"passed","reason":"r"}}', 2000),
(1, 'pull_request_recorded', '{pull_request}', 3000),
(1, 'pull_request_observed', '{status}', 4000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since, pull_request,
    pull_request_status)
VALUES (1, 'b', '/w', 'passed', 'r', 1000, 2000, '{pull_request}', '{status}');
"#
        ))
        .unwrap();
        drop(old);

        let mut store = fixture.open();
        let id = TaskId::new(1).unwrap();
        for _ in 0..2 {
            let status = store.task(id).unwrap().pull_request_status.unwrap();
            assert_eq!(
                (status.is_draft, status.rules, status.checks_registered),
                (false, Rules::Unknown, false)
            );
            let overview = TaskOverview::new(store.task(id).unwrap(), 1);
            let Readiness::Open(open) = overview.pull_request_readiness() else {
                panic!("the pull request should be open");
            };
            assert_eq!(open.to_string(), "▸ waits for GitHub");
            store.rebuild().unwrap();
        }
    }

    /// What tells whether a pull request can be opened, for a task with a commit, one
    /// that changed nothing after all, and one without a commit.
    #[test]
    fn a_database_before_pull_requests_gets_the_commit_from_the_last_diff() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("commit_hash"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        let commit = |hash: &str| format!(r#"{{"commit":"{hash}","created":true}}"#);
        let file = r#"{"path":"a","added":1,"deleted":0}"#;
        let diff = |files: &str| format!(r#"{{"base_commit":"ba5e","files":[{files}]}}"#);
        for (id, events) in [
            (
                1,
                vec![
                    ("commit_recorded", commit("c1")),
                    ("diff_summary_recorded", diff(file)),
                ],
            ),
            (
                2,
                vec![
                    ("commit_recorded", commit("c1")),
                    ("diff_summary_recorded", diff(file)),
                    ("commit_recorded", commit("c2")),
                    ("diff_summary_recorded", diff("")),
                ],
            ),
            (3, vec![]),
        ] {
            let created = format!(
                r#"{{"branch":"b{id}","worktree":"/w{id}","state":"preparing","reason":"r"}}"#
            );
            for (kind, data) in std::iter::once(("task_created", created)).chain(events) {
                old.execute(
                    "INSERT INTO events (task_id, kind, data, recorded_at) \
                     VALUES (?1, ?2, ?3, 1000)",
                    rusqlite::params![id, kind, data],
                )
                .unwrap();
            }
            old.execute(
                "INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since) \
                 VALUES (?1, ?2, ?3, 'preparing', 'r', 1000, 1000)",
                rusqlite::params![id, format!("b{id}"), format!("/w{id}")],
            )
            .unwrap();
        }
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        let commits: Vec<_> = tasks.iter().map(|task| task.commit.as_deref()).collect();
        assert_eq!(commits, [Some("c1"), None, None]);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
    }

    #[test]
    fn a_database_from_before_notes_keeps_its_tasks_and_can_record_one() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("COLUMN note"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b1","worktree":"/w1","state":"running","reason":"r"}', 1000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since) VALUES
(1, 'b1', '/w1', 'running', 'r', 1000, 1000);
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].note, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
        store.record_note(tasks[0].id, note("look")).unwrap();
        let task = store.task(tasks[0].id).unwrap();
        assert_eq!(task.note.as_deref(), Some("look"));
    }

    #[test]
    fn a_database_from_before_exclusive_checks_keeps_its_tasks_and_can_record_a_wait() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("COLUMN waiting_check"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b1","worktree":"/w1","state":"verifying","reason":"r"}', 1000),
(1, 'check_started', '{"name":"test","number":1,"total":2}', 1000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since, running_check)
VALUES (1, 'b1', '/w1', 'verifying', 'r', 1000, 1000, '{"name":"test","number":1,"total":2}');
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].running_check.as_ref().unwrap().name, "test");
        assert_eq!(tasks[0].waiting_check, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);

        let waiting = CheckWaiting {
            name: "mutants".to_owned(),
            number: 2,
            total: 2,
            waits_for: OtherTask {
                project: Some("web".parse().unwrap()),
                task: TaskId::new(19).unwrap(),
            },
        };
        let id = tasks[0].id;
        store.record_check_waiting(id, waiting.clone()).unwrap();
        let task = store.task(id).unwrap();
        assert_eq!(task.waiting_check.as_deref(), Some(&waiting));
        store.rebuild().unwrap();
        assert_eq!(store.task(id).unwrap(), task);
    }

    #[test]
    fn a_database_from_before_the_names_of_the_checks_keeps_its_tasks_and_can_record_them() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        // The change before this one added the gates that wait.
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("COLUMN waiting_check"))
            .unwrap()
            + 1;
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b1","worktree":"/w1","state":"verifying","reason":"r"}', 1000),
(1, 'check_started', '{"name":"test","number":1,"total":2}', 1000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since, running_check)
VALUES (1, 'b1', '/w1', 'verifying', 'r', 1000, 1000, '{"name":"test","number":1,"total":2}');
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].running_check.as_ref().unwrap().name, "test");
        let id = tasks[0].id;
        let logs = fixture.nook.task_logs(&fixture.project, id);
        let details = crate::status::details(&store, &logs, id).unwrap();
        assert_eq!(details.unfinished_checks, []);

        let planned = ChecksPlanned {
            checks: vec![PlannedCheck {
                name: "mutants".to_owned(),
                on_fail: OnFail::Review,
            }],
        };
        store.record_checks_planned(id, planned.clone()).unwrap();
        let last = store.events(id).unwrap().pop().unwrap();
        assert_eq!(last.event, Event::ChecksPlanned(planned));
        // What runs stays as it is.
        assert_eq!(store.tasks().unwrap(), tasks);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
    }

    /// The first task ran a second time from the queue, had a conversation in which nothing
    /// happened, was rechecked, and has another conversation now. The others ran once.
    #[test]
    fn a_database_from_before_the_board_knew_the_runs_has_those_of_the_status() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("COLUMN waiting_check"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        let insert_event = |task: u64, kind: &str, data: &str| {
            old.execute(
                "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, 1000)",
                rusqlite::params![task, kind, data],
            )
            .unwrap();
        };
        let retry = r#","retry":{"prompt":"p","agent":"plain"}"#;
        let talk = r#","retry":{"agent":"plain","interactive":true}"#;
        let ran_often = [
            ("preparing", "running", ""),
            ("running", "verifying", ""),
            ("verifying", "failed", ""),
            ("failed", "queued", retry),
            ("queued", "preparing", ""),
            ("preparing", "running", ""),
            ("running", "verifying", ""),
            ("verifying", "needs_review", ""),
            ("needs_review", "running", talk),
            ("running", "needs_review", r#","back_from":"verifying""#),
            ("needs_review", "verifying", ""),
            ("verifying", "passed", ""),
            ("passed", "running", talk),
        ];
        // It was decided and closed, which starts no run.
        let ran_once = [
            ("preparing", "running", ""),
            ("running", "verifying", ""),
            ("verifying", "needs_review", ""),
            ("needs_review", "passed", ""),
            ("passed", "cleaned", ""),
        ];
        let tasks = [
            (1_u64, "running", &ran_often[..]),
            (2, "cleaned", &ran_once[..]),
            (3, "preparing", &[][..]),
        ];
        for (id, state, changes) in tasks {
            let created = format!(
                r#"{{"branch":"b{id}","worktree":"/w{id}","state":"preparing","reason":"r"}}"#
            );
            insert_event(id, "task_created", &created);
            for (from, to, more) in changes {
                let change = format!(r#"{{"from":"{from}","to":"{to}","reason":"r"{more}}}"#);
                insert_event(id, "state_changed", &change);
            }
            old.execute(
                "INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since) \
                 VALUES (?1, ?2, ?3, ?4, 'r', 1000, 1000)",
                rusqlite::params![id, format!("b{id}"), format!("/w{id}"), state],
            )
            .unwrap();
        }
        drop(old);

        let store = fixture.open();

        let on_the_board: Vec<(u64, u32)> = { store.snapshot().unwrap().tasks.into_iter() }
            .map(|(task, runs)| (task.id.get(), TaskOverview::new(task, runs).runs))
            .collect();
        assert_eq!(on_the_board, [(1, 5), (2, 1), (3, 1)]);
        for (id, runs) in on_the_board {
            let id = TaskId::new(id).unwrap();
            let logs = fixture.nook.task_logs(&fixture.project, id);
            let details = crate::status::details(&store, &logs, id).unwrap();
            assert_eq!(details.runs, runs, "task {id}");
        }
    }
}
