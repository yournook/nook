//! Tests of `nook run --after`, through the binary and the daemon.

mod common;

use std::fs;
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::TaskState::{self, Cleaned, Dropped, Failed, Passed, Preparing, Waiting};
use nook_test_support::{FakeAgent, TempHome, TestRepo, wait_until, wait_until_exists};
use serde_json::{Value, json};

/// The registered project `app` with three slots. The agent of task 1 waits for the file
/// `go-1` in the home directory, that of task 2 for `go-2`, and so on. The gate of task 1
/// passes only if the agent wrote the file `fixed`, which it does after [`Fixture::fix`].
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new().write("added", "x\n").write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        let at = home.path().display();
        let wait = wait_until_exists(&format!("\"{at}/go-$NOOK_TASK_ID\""));
        repo.write_nook_toml(&format!(
            "max_parallel = 3\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [worktree]\nsetup = '''{wait}'''\n\
             [[gate]]\nname = \"test\"\n\
             command = '''test $NOOK_TASK_ID != 1 || test -e fixed'''\n",
            agent.path().display(),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(self.repo.path()).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    #[track_caller]
    fn stdout(&self, args: &[&str]) -> String {
        String::from_utf8(self.nook(args, 0).stdout).expect("the output is UTF-8")
    }

    /// Lets the agent of every later run also write the file `fixed`.
    fn fix(&self) {
        let agent = FakeAgent::new().write("added", "x\n").write("fixed", "x\n");
        let _ = agent.write_to(self.home.path());
    }

    /// Makes the file `name` in the home directory.
    fn touch(&self, name: &str) {
        fs::write(self.home.path().join(name), "").expect("the file is written");
    }

    fn store(&self) -> EventStore {
        let project = "app".parse().expect("the name is valid");
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project)
            .expect("the store should open")
    }

    fn states(&self) -> Vec<TaskState> {
        let tasks = self.store().tasks().expect("the tasks should be read");
        tasks.into_iter().map(|task| task.state).collect()
    }

    #[track_caller]
    fn wait_for(&self, expected: &[TaskState]) {
        wait_until(LONG, || {
            let states = self.states();
            (states == expected).then_some(()).ok_or(states)
        });
    }

    /// Which tasks were Preparing and which passed, in the order in which they were.
    fn history(&self) -> Vec<(u64, TaskState)> {
        let store = self.store();
        let tasks = store.tasks().expect("the tasks should be read");
        let events = tasks
            .iter()
            .flat_map(|task| store.events(task.id).expect("the events should be read"));
        let mut entered: Vec<_> = events
            .filter_map(|recorded| {
                let state = match recorded.event {
                    Event::TaskCreated(created) => created.state,
                    Event::StateChanged(change) => change.to,
                    _ => return None,
                };
                Some((recorded.seq, recorded.task.get(), state))
            })
            .collect();
        entered.sort_unstable_by_key(|&(seq, ..)| seq);
        let entered = entered.into_iter().map(|(_, task, state)| (task, state));
        entered
            .filter(|(_, state)| matches!(state, Preparing | Passed))
            .collect()
    }

    /// What holds task `id` back, in the JSON output.
    fn held_back_by(&self, id: &str) -> Value {
        let json = self.stdout(&["status", id, "--json"]);
        let mut json: Value = serde_json::from_str(&json).expect("the output is JSON");
        json["task"]["held_back_by"].take()
    }
}

#[test]
fn what_needs_a_failed_task_starts_in_order_once_that_passes() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    for id in 2..=4 {
        fixture.touch(&format!("go-{id}"));
    }
    fixture.nook(&["run", "the first"], 0);
    assert_eq!(
        fixture.stdout(&["run", "the second", "--after", "1"]),
        "created task 2 on the branch nook/2, which waits for task 1 (preparing)\n"
    );
    fixture.nook(&["run", "the third", "--after", "2"], 0);
    fixture.nook(&["run", "alone", "--wait"], 0);
    fixture.touch("go-1");

    fixture.wait_for(&[Failed, Waiting, Waiting, Passed]);

    let held = json!([{ "task": 1, "state": "failed" }]);
    assert_eq!(fixture.held_back_by("2"), held);
    let listed = fixture.stdout(&["status"]);
    assert!(
        listed.contains("2   waiting  nook/2  waits for task 1 (failed)\n"),
        "{listed}"
    );
    assert!(
        listed.contains("3   waiting  nook/3  waits for task 2 (waiting)\n"),
        "{listed}"
    );
    let shown = fixture.stdout(&["status", "2"]);
    assert!(
        shown.contains("waiting  waits for task 1 (failed)\n"),
        "{shown}"
    );
    assert!(!shown.contains("worktree"), "{shown}");

    fixture.fix();
    fixture.nook(&["task", "retry", "1"], 0);

    fixture.wait_for(&[Passed; 4]);
    assert_eq!(
        fixture.history(),
        [
            (1, Preparing),
            (4, Preparing),
            (4, Passed),
            (1, Preparing),
            (1, Passed),
            (2, Preparing),
            (2, Passed),
            (3, Preparing),
            (3, Passed),
        ]
    );
    assert_eq!(fixture.held_back_by("2"), json!([]));
}

#[test]
fn a_task_that_needs_two_starts_after_the_second_also_with_another_daemon() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.fix();
    fixture.touch("go-1");
    fixture.touch("go-3");
    fixture.nook(&["run", "the first", "--wait"], 0);
    fixture.nook(&["run", "the second"], 0);
    let created = fixture.stdout(&["run", "both", "--after", "1", "--after", "2"]);
    assert!(
        created.starts_with("created task 3 on the branch nook/3, which waits for task 2 ("),
        "{created}"
    );

    fixture.nook(&["daemon", "stop"], 0);
    fixture.nook(&["daemon", "start"], 0);

    // The daemon that stopped ended the task that ran.
    let held = json!([{ "task": 2, "state": "error" }]);
    assert_eq!(fixture.held_back_by("3"), held);
    fixture.touch("go-2");
    fixture.nook(&["task", "retry", "2"], 0);
    fixture.wait_for(&[Passed; 3]);
    let history = fixture.history();
    assert_eq!(
        history[history.len() - 3..],
        [(2, Passed), (3, Preparing), (3, Passed)]
    );
}

#[test]
fn a_task_that_does_not_exist_or_is_the_new_one_cannot_be_needed() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "the first"], 0);

    for (after, says) in [
        ("9", "task 9"),
        (
            "2",
            "the tasks would wait for each other in a circle: task 2 needs task 2",
        ),
    ] {
        let refused = fixture.nook(&["run", "a prompt", "--after", "1", "--after", after], 1);
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(stderr.contains(says), "{stderr}");
        assert_eq!(fixture.states().len(), 1);
    }
}

#[test]
fn a_task_behind_a_cleaned_one_says_that_it_waits_for_nothing_that_can_happen() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.touch("go-1");
    fixture.nook(&["run", "the first", "--wait"], 4);
    fixture.nook(&["run", "the second", "--after", "1"], 0);

    fixture.nook(&["task", "clean", "1"], 0);

    assert_eq!(fixture.states(), [Cleaned, Waiting]);
    let listed = fixture.stdout(&["status"]);
    let says = "waits for task 1 (cleaned, so it never passes)";
    assert!(listed.contains(says), "{listed}");
}

#[test]
fn a_task_runs_at_once_if_all_that_it_needs_is_done() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.fix();
    fixture.touch("go-1");
    fixture.nook(&["run", "the first", "--wait"], 0);

    let created = fixture.stdout(&["run", "the second", "--after", "1"]);

    assert_eq!(created, "started task 2 on the branch nook/2\n");
}

#[test]
fn a_retry_of_a_task_says_what_it_waits_for() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.fix();
    fixture.touch("go-1");
    fixture.touch("go-2");
    fixture.nook(&["run", "the first", "--wait"], 0);
    fixture.nook(&["run", "the second", "--after", "1", "--wait"], 0);
    for id in ["1", "2"] {
        fixture.nook(&["task", "drop", id], 0);
    }

    assert_eq!(
        fixture.stdout(&["task", "retry", "2"]),
        "task 2 waits for task 1 (dropped), and then runs again\n"
    );
    assert_eq!(fixture.states(), [Dropped, Waiting]);
}
