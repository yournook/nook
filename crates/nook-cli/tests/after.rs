//! Tests of `nook run --after` and `--priority`, and of `nook task change`, through the
//! binary and the daemon. They protect
//! `docs/task-model.md#the-rules-of-the-tasks-of-a-project` and
//! `docs/task-model.md#which-task-is-next`.

mod common;

use std::fs;
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_core::records::store::EventStore;
use nook_core::records::task::TaskState::{
    self, Cleaned, Dropped, Failed, NeedsReview, Passed, Preparing, Queued, Waiting,
};
use nook_core::system::paths::NookDir;
use nook_protocol::event::Event;
use nook_test_support::{TempHome, TestRepo, wait_until, wait_until_exists, write_executable};
use serde_json::{Value, json};

/// The registered project `app`, with three slots unless a test says otherwise. The agent of task 1 waits for the file
/// `go-1` in the home directory, that of task 2 for `go-2`, and so on. The gate of task 1
/// passes only if the agent wrote the file `fixed`, which it does after [`Fixture::fix`].
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        Self::with_slots(3)
    }

    fn with_slots(slots: u32) -> Self {
        let home = TempHome::new();
        write_agent(&home, "");
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let at = home.path().display();
        let wait = wait_until_exists(&format!("\"{at}/go-$NOOK_TASK_ID\""));
        repo.write_nook_toml(&format!(
            "max_parallel = {slots}\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [worktree]\nsetup = '''{wait}'''\n\
             [[gate]]\nname = \"test\"\n\
             command = '''test $NOOK_TASK_ID != 1 || test -e fixed'''\n",
            home.path().join("agent.sh").display(),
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
        write_agent(&self.home, "echo x > fixed");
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

    fn json(&self, args: &[&str]) -> Value {
        let json = self.stdout(&[args, &["--json"]].concat());
        serde_json::from_str(&json).expect("the output is JSON")
    }

    /// What holds task `id` back, in the JSON output.
    fn held_back_by(&self, id: &str) -> Value {
        self.json(&["status", id])["task"]["held_back_by"].take()
    }

    /// The IDs of the tasks that are to start, in that order, in the JSON output.
    fn order(&self) -> Vec<u64> {
        let list = self.json(&["status"]);
        let tasks = list["tasks"].as_array().expect("it has a list of tasks");
        let mut order: Vec<_> = { tasks.iter() }
            .filter_map(|task| Some((task["turn"]["place"].as_u64()?, task["id"].as_u64()?)))
            .collect();
        order.sort_unstable();
        order.into_iter().map(|(_, id)| id).collect()
    }

    /// Runs `nook` with `args`, which is refused, and returns what it says.
    #[track_caller]
    fn refusal(&self, args: &[&str]) -> String {
        String::from_utf8(self.nook(args, 1).stderr).expect("the output is UTF-8")
    }
}

/// Writes an agent that adds a file named after its worktree, and then does `more`. A task
/// starts with the files of those that it needs, so one that adds the same changes nothing.
fn write_agent(home: &TempHome, more: &str) {
    let text = format!("#!/bin/sh\nset -eu\necho x > \"added-${{PWD##*/}}\"\n{more}\n");
    write_executable(&home.path().join("agent.sh"), &text);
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
fn a_task_waits_for_the_one_with_the_same_files_and_says_so_while_another_starts() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.fix();
    let run = |scope| fixture.stdout(&["run", "a prompt", "--scope", scope]);
    assert_eq!(run("src/**"), "started task 1 on the branch nook/1\n");
    let hold = "task 1 runs and may change the same files";
    assert_eq!(
        run("**/*.rs"),
        format!("queued task 2 on the branch nook/2, because {hold}\n")
    );
    assert_eq!(run("docs/*.md"), "started task 3 on the branch nook/3\n");
    run("src/lib.rs");

    let list = fixture.json(&["status"]);
    assert_eq!(list["next"], json!({ "task": 2, "reason": hold }));
    assert_eq!(list["tasks"][1]["turn"]["same_files"], json!([1]));
    let text = fixture.stdout(&["status"]);
    let (_, order) = { text.split_once("start in this order\n") }.expect("it says the order");
    for (row, id) in order.lines().zip([2, 4]) {
        let is_said = row.starts_with(&format!("  task {id} ")) && row.ends_with(hold);
        assert!(is_said, "{text}");
    }
    let shown = fixture.stdout(&["status", "2"]);
    assert!(shown.contains(&format!(", {hold}\n")), "{shown}");

    // Each agent changes a file outside of its scope.
    fixture.touch("go-1");
    fixture.wait_for(&[NeedsReview, Preparing, Preparing, Queued]);
    fixture.touch("go-2");
    fixture.wait_for(&[NeedsReview, NeedsReview, Preparing, Preparing]);
}

#[test]
fn tasks_start_by_priority_and_then_by_age_and_a_change_moves_them() {
    let fixture = Fixture::with_slots(1);
    let _stop = StopDaemon(&fixture.home);
    fixture.fix();
    for args in [
        &["--priority", "low"][..],
        &[],
        &["--priority", "low"],
        &["--priority", "low", "--after", "3"],
        &["--priority", "urgent", "--after", "4"],
        &["--priority", "urgent"],
        &["--priority", "low"],
    ] {
        fixture.nook(&[&["run", "a prompt"], args].concat(), 0);
    }

    // Task 5 is urgent and waits for task 3 through task 4.
    assert_eq!(fixture.order(), [3, 4, 5, 6, 2, 7]);
    let list = fixture.json(&["status"]);
    let next = json!({ "task": 3, "reason": "the only slot is in use" });
    assert_eq!(list["next"], next);
    let taken_over = json!({ "priority": "urgent", "from": 5 });
    assert_eq!(list["tasks"][2]["priority"], "low");
    assert_eq!(list["tasks"][2]["turn"]["taken_over"], taken_over);
    let text = fixture.stdout(&["status"]);
    let (_, order) = { text.split_once("start in this order\n") }.expect("it says the order");
    let first = order.lines().next().expect("a task is to start");
    assert!(
        first.starts_with("  task 3  low, urgent for task 5  waited "),
        "{text}"
    );
    assert!(first.ends_with(" · the only slot is in use"), "{text}");
    let shown = fixture.stdout(&["status", "3"]);
    assert!(shown.contains("low, urgent for task 5\n"), "{shown}");
    assert!(shown.contains("number 1 to start, waited "), "{shown}");

    for (id, priority) in [("6", "low"), ("7", "urgent")] {
        let changed = fixture.stdout(&["task", "change", id, "--priority", priority]);
        assert_eq!(changed, format!("changed task {id}, which is queued\n"));
    }
    let order = [3, 4, 5, 7, 2, 6];
    assert_eq!(fixture.order(), order);
    // The low task that ran before the urgent ones were there still does.
    assert_eq!(fixture.history(), [(1, Preparing)]);
    for id in 1..=7 {
        fixture.touch(&format!("go-{id}"));
    }

    let started = [1].into_iter().chain(order);
    // They run one after another, so the time limit is for each and not for all seven.
    for id in started.clone() {
        wait_until(LONG, || {
            let states = fixture.states();
            let has_passed = states[usize::try_from(id).expect("it is small") - 1] == Passed;
            has_passed.then_some(()).ok_or(states)
        });
    }
    assert_eq!(fixture.states(), [Passed; 7]);
    let expected: Vec<_> = started
        .flat_map(|id| [(id, Preparing), (id, Passed)])
        .collect();
    assert_eq!(fixture.history(), expected);
    assert_eq!(fixture.json(&["status"])["next"], Value::Null);
}

#[test]
fn without_its_last_dependency_a_task_is_queued_if_there_is_no_slot() {
    let fixture = Fixture::with_slots(1);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "the first"], 0);
    fixture.nook(&["run", "the second"], 0);
    fixture.nook(&["run", "the third", "--after", "1", "--after", "2"], 0);

    assert_eq!(
        fixture.stdout(&["task", "change", "3", "--not-after", "1"]),
        "changed task 3, which waits for task 2 (queued)\n"
    );
    assert_eq!(
        fixture.stdout(&["task", "change", "3", "--not-after", "2"]),
        "changed task 3, which is queued\n"
    );
    assert_eq!(fixture.states(), [Preparing, Queued, Queued]);
}

#[test]
fn the_tasks_behind_a_dropped_one_need_a_person_who_frees_or_drops_them() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "the first"], 0);
    fixture.nook(&["run", "the second", "--after", "1"], 0);
    fixture.nook(&["run", "the third", "--after", "2"], 0);
    assert!(!fixture.stdout(&["status"]).contains("needs you"));

    fixture.nook(&["task", "stop", "1"], 0);
    let said = fixture.stdout(&["task", "drop", "1"]);

    let stuck = "\nstill waiting for it: task 2; free each with \
                 `nook task change <TASK_ID> --not-after 1`, or give it up with \
                 `nook task drop <TASK_ID>`\n";
    assert!(said.ends_with(stuck), "{said}");
    assert_eq!(fixture.states(), [Dropped, Waiting, Waiting]);
    let list = fixture.json(&["status"]);
    let dropped = json!([{ "task": 1, "state": "dropped" }]);
    for task in [1, 2] {
        assert_eq!(list["tasks"][task]["turn"]["stuck_behind"], dropped);
    }
    let text = fixture.stdout(&["status"]);
    for says in [
        "waits for task 1 (dropped) · needs you\n",
        "waits for task 2 (waiting), stuck behind task 1 (dropped) · needs you\n",
    ] {
        assert!(text.contains(says), "{text}");
    }
    for (id, says) in [
        (
            "2",
            "\nwhy it needs you\n  \
             a task that it waits for was dropped or cleaned: waits for task 1 (dropped)\n\n\
             what you can do, with what helps best first\n  \
             nook task change 2 --not-after 1  does not let it wait for what was given up\n  \
             nook task drop 2                  gives the task up, and keeps its branch\n",
        ),
        (
            "3",
            "\nwhat you can do, with what helps best first\n  \
             by hand           free task 2, which this one waits for\n  \
             nook task drop 3  gives the task up, and keeps its branch\n",
        ),
    ] {
        let shown = fixture.stdout(&["status", id]);
        assert!(shown.contains(says), "{shown}");
    }

    // One of them goes on without the other, which is given up too.
    assert_eq!(
        fixture.stdout(&["task", "change", "3", "--not-after", "2"]),
        "changed task 3, which started\n"
    );
    let said = fixture.stdout(&["task", "drop", "2"]);
    assert!(!said.contains("waiting for it"), "{said}");
    fixture.touch("go-3");
    fixture.wait_for(&[Dropped, Dropped, Passed]);
}

#[test]
fn a_change_of_a_task_that_started_or_in_a_circle_is_refused() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "the first"], 0);
    fixture.nook(&["run", "the second", "--after", "1"], 0);
    fixture.nook(&["run", "the third", "--after", "2"], 0);

    for (args, says) in [
        (
            &["1", "--priority", "urgent"][..],
            "task 1 is preparing; only a waiting or queued task can be changed",
        ),
        (
            &["2", "--after", "3"],
            "in a circle: task 2 needs task 3 needs task 2",
        ),
        (
            &["3", "--not-after", "1"],
            "task 3 does not wait for task 1",
        ),
        (&["3", "--after", "9"], "task 9"),
        (
            &["1", "--agent", "fake"],
            "task 1 is preparing; only a waiting or queued task can be changed",
        ),
        (&["3", "--agent", "nobody"], "no agent named \"nobody\""),
    ] {
        let refusal = fixture.refusal(&[&["task", "change"], args].concat());
        assert!(refusal.contains(says), "{refusal}");
    }
    // Nothing to change, and a priority that there is not.
    fixture.nook(&["task", "change", "2"], 2);
    fixture.nook(&["task", "change", "2", "--priority", "high"], 2);
    let held = json!([{ "task": 1, "state": "preparing" }]);
    assert_eq!(fixture.held_back_by("2"), held);
    assert_eq!(fixture.json(&["status", "3"])["task"]["agent"], "fake");
}

#[test]
fn a_task_that_waits_starts_with_the_agent_that_it_was_changed_to() {
    let fixture = Fixture::new();
    let other = "[[agent]]\nname = \"other\"\ncommand = \"/bin/sh\"\n\
                 args = [\"-c\", \"echo x > by-other\", \"{prompt}\"]\n";
    fs::write(fixture.home.nook_dir().join("nook.toml"), other).expect("the file is written");
    let _stop = StopDaemon(&fixture.home);
    fixture.fix();
    fixture.nook(&["run", "the first"], 0);
    fixture.nook(&["run", "the second", "--after", "1"], 0);

    assert_eq!(
        fixture.stdout(&["task", "change", "2", "--agent", "other"]),
        "changed task 2, which waits for task 1 (preparing)\n"
    );
    assert_eq!(fixture.json(&["status", "2"])["task"]["agent"], "other");
    fixture.touch("go-1");
    fixture.touch("go-2");
    fixture.wait_for(&[Passed, Passed]);
    let tasks = fixture.store().tasks().expect("the tasks should be read");
    let by_other = |task: usize| tasks[task].worktree.join("by-other").exists();
    assert_eq!([by_other(0), by_other(1)], [false, true]);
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

#[test]
fn a_fix_without_a_free_slot_is_queued() {
    let fixture = Fixture::with_slots(1);
    let _stop = StopDaemon(&fixture.home);
    fixture.touch("go-1");
    fixture.nook(&["run", "the first", "--wait"], 4);
    fixture.nook(&["run", "the second"], 0);
    assert_eq!(fixture.states(), [Failed, Preparing]);

    assert_eq!(
        fixture.stdout(&["task", "fix", "1"]),
        "queued a fix of task 1: gate did not pass: test\n"
    );
    assert_eq!(fixture.states(), [Queued, Preparing]);

    fixture.fix();
    fixture.touch("go-2");
    fixture.wait_for(&[Passed, Passed]);
}

#[test]
fn a_fix_of_a_task_says_what_it_waits_for() {
    let fixture = Fixture::new();
    let config = fs::read_to_string(fixture.repo.path().join("nook.toml"));
    let config = config.expect("it should be read");
    let config = config.replace("$NOOK_TASK_ID != 1", "$NOOK_TASK_ID != 2");
    fixture.repo.write_nook_toml(&config);
    fixture.repo.commit("Let the gate fail the second task");
    let _stop = StopDaemon(&fixture.home);
    fixture.touch("go-1");
    fixture.touch("go-2");
    fixture.nook(&["run", "the first", "--wait"], 0);
    fixture.nook(&["run", "the second", "--after", "1", "--wait"], 4);
    fixture.nook(&["task", "drop", "1"], 0);

    assert_eq!(
        fixture.stdout(&["task", "fix", "2"]),
        "task 2 waits for task 1 (dropped), and then its agent fixes: gate did not pass: test\n"
    );
    assert_eq!(fixture.states(), [Dropped, Waiting]);
}
