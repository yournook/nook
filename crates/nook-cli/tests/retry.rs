//! Tests of `nook task retry`, through the binary and the daemon.
//! Those of the judgment and of the worktree protect `docs/security-model.md#what-nook-protects`,
//! "A retry is judged as a whole."

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Output, Stdio};

use common::{LONG, StopDaemon, is_alive, pid_in_lock, project};
use nook_core::event::{Event, TaskCreated};
use nook_core::note::FORM;
use nook_core::paths::NookDir;
use nook_core::queue::Priority;
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskId, TaskState};
use nook_test_support::{
    AgentScript, FakeAgent, Step, TempHome, TestRepo, git, stderr_of, stdout_of, wait_until,
    write_executable,
};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

/// A check that passes if the file `code` says `good`.
const GOOD: &str = "[[gate]]\nname = \"test\"\ncommand = \"grep -qx good code\"\n";

/// The registered project `app`. Its agent `fake` does something else each time
/// it runs, over all tasks.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agents: Vec<AgentScript>,
    slots: usize,
}

impl Fixture {
    /// `agents` are the runs of the agent, in order, and `config` is what follows
    /// the agents in `nook.toml`. `{home}` in it is the home directory.
    fn new(agents: &[FakeAgent], config: &str) -> Self {
        Self::in_home(TempHome::new(), agents, 3, config)
    }

    fn in_home(home: TempHome, agents: &[FakeAgent], slots: usize, config: &str) -> Self {
        let agents = (1..)
            .zip(agents)
            .map(|(number, agent)| agent.write_to(&home.path().join(format!("agent-{number}"))))
            .collect();
        let script = format!(
            "#!/bin/sh\nhome='{}'\nn=$(($(cat \"$home/agent-runs\" 2>/dev/null || echo 0) + 1))\n\
             echo $n > \"$home/agent-runs\"\nexec \"$home/agent-$n/agent.sh\" \"$@\"\n",
            home.path().display()
        );
        write_executable(&home.path().join("agent.sh"), &script);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write("tests/a", "a test\n");
        let fixture = Self {
            home,
            repo,
            agents,
            slots,
        };
        fixture.write_config(config);
        fixture.repo.commit("initial commit");
        fixture.home.register_project("app", fixture.repo.path());
        // Some tests commit to the base branch between two runs, and look at what the task changed
        // since it started.
        let settings = fixture.home.nook_dir().join("nook.toml");
        fs::write(settings, "[worktree]\ntake_in_base = false\n").expect("it is written");
        fixture
    }

    /// Writes `nook.toml` without committing it.
    fn write_config(&self, config: &str) {
        let home = self.home.path().to_string_lossy();
        let text = format!(
            "max_parallel = {}\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{home}/agent.sh\"\nargs = [\"{{prompt}}\"]\n\
             [[agent]]\nname = \"other\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", \"echo good > code\", \"{{prompt}}\"]\n{}",
            self.slots,
            config.replace("{home}", &home),
        );
        self.repo.write_nook_toml(&text);
    }

    /// Changes `nook.toml` on the base branch.
    fn change_config(&self, config: &str) {
        self.write_config(config);
        self.repo
            .git(&["commit", "-q", "-a", "-m", "change nook.toml"]);
    }

    fn worktree(&self, id: u64) -> PathBuf {
        self.home
            .nook_dir()
            .join(format!("worktrees/app/nook-{id}"))
    }

    /// Runs `nook` with `args`, which must exit with `code`.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let output = self
            .home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .stdin(Stdio::null())
            .output()
            .expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    /// Runs the next task and waits for its end.
    #[track_caller]
    fn run(&self, code: i32) {
        self.nook(&["run", "a prompt", "--wait"], code);
    }

    /// Retries task 1 with `options`, which must start, and waits until it has
    /// ended again.
    #[track_caller]
    fn retry(&self, options: &[&str]) -> Value {
        let args = [&["task", "retry", "1"], options].concat();
        let output = self.nook(&args, 0);
        assert_eq!(stdout_of(&output), "retrying task 1\n");
        self.wait_until_ended(1);
        self.details(1)
    }

    /// Asks for a retry of task `id`, which must be refused with a message that
    /// contains `reason`, and checks that nothing changed.
    #[track_caller]
    fn assert_refused(&self, id: u64, options: &[&str], reason: &str) {
        let (events, state) = (self.events(id), self.task(id).state);
        let id_text = id.to_string();
        let args = [&["task", "retry", &*id_text], options].concat();
        let output = self.nook(&args, 1);
        let message = stderr_of(&output);
        assert!(message.contains(reason), "{message}");
        assert_eq!(stdout_of(&output), "");
        assert_eq!(self.events(id), events);
        assert_eq!(self.task(id).state, state);
    }

    #[track_caller]
    fn wait_until_ended(&self, id: u64) {
        wait_until(LONG, || {
            let state = self.task(id).state;
            state.is_finished().then_some(()).ok_or(state)
        });
    }

    #[track_caller]
    fn wait_for_state(&self, id: u64, wanted: TaskState) {
        wait_until(LONG, || {
            let state = self.task(id).state;
            (state == wanted).then_some(()).ok_or(state)
        });
    }

    /// The `task` of `nook status <id> --json`.
    #[track_caller]
    fn details(&self, id: u64) -> Value {
        let output = self.nook(&["status", &id.to_string(), "--json"], 0);
        let mut json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        json["task"].take()
    }

    fn store(&self) -> EventStore {
        EventStore::create(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open")
    }

    fn task(&self, id: u64) -> Task {
        let id = TaskId::new(id).expect("the ID is valid");
        self.store().task(id).expect("the task should be read")
    }

    fn events(&self, id: u64) -> Vec<Event> {
        let id = TaskId::new(id).expect("the ID is valid");
        let events = self.store().events(id).expect("the events should be read");
        events.into_iter().map(|recorded| recorded.event).collect()
    }

    /// The subjects of the commits that task 1 added to `base`, oldest first.
    fn commits_since(&self, base: &str) -> Vec<String> {
        let range = format!("{base}..nook/1");
        let log = self
            .repo
            .git(&["log", "--reverse", "--format=%s", "--first-parent", &range]);
        log.lines().map(str::to_owned).collect()
    }
}

fn bad() -> FakeAgent {
    FakeAgent::new().write("code", "bad\n")
}

fn good() -> FakeAgent {
    FakeAgent::new().write("code", "good\n")
}

/// The paths in the diff of `details`.
fn changed(details: &Value) -> Vec<&str> {
    let files = details["diff"]["files"].as_array().expect("an array");
    files
        .iter()
        .map(|file| file["path"].as_str().expect("a string"))
        .collect()
}

#[test]
fn a_retry_that_fixes_the_check_passes_with_the_commits_of_both_runs() {
    let first = bad().commit("the first run").write("first", "left\n");
    let second = good().step(Step::RecordArgs).commit("the second run");
    let fixture = Fixture::new(&[first, second], GOOD);
    let _stop = StopDaemon(&fixture.home);
    let base = fixture.repo.head();
    fixture.run(4);

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "passed", "{details:#}");
    assert_eq!(details["branch"], "nook/1");
    assert_eq!(details["runs"], 2);
    assert_eq!(
        fixture.commits_since(&base),
        ["the first run", "a prompt", "the second run"]
    );
    assert_eq!(details["diff"]["base_commit"], base);
    assert_eq!(changed(&details), ["code", "first"]);
    assert_eq!(fixture.agents[1].args(), [format!("a prompt\n\n{FORM}")]);

    // Everything about the first run is still there.
    let logs = details["logs"].as_array().expect("an array");
    let steps: Vec<_> = logs.iter().map(|log| &log["step"]).collect();
    assert_eq!(steps, ["agent", "check-1", "run-2/agent", "run-2/check-1"]);
    let outcomes: Vec<_> = details["checks"]
        .as_array()
        .expect("an array")
        .iter()
        .map(|check| (&check["run"], &check["outcome"]))
        .collect();
    assert_eq!(
        outcomes,
        [(&json!(1), &json!("failed")), (&json!(2), &json!("passed"))]
    );
    // Nook tries to push it on its own, which fails without a remote. The rows
    // are the same before that and after.
    let status = || stdout_of(&fixture.nook(&["status", "1"], 0));
    let text = status();
    assert_eq!(fact(&text, "runs"), Some("2"), "{text}");
    assert!(text.contains("\n  agent (run 2)  "), "{text}");
    wait_until(LONG, || fixture.task(1).push_failed.ok_or("no push yet"));
    let text = status();
    assert_eq!(fact(&text, "runs"), Some("2"), "{text}");
    let failed = fact(&text, "no pull request").unwrap_or_default();
    assert!(failed.starts_with("the repository has no remote"), "{text}");
}

/// The value of the row `name` in the first table of `nook status <id>`.
fn fact<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let rows = text
        .lines()
        .skip(1)
        .map_while(|line| line.strip_prefix("  "));
    rows.filter_map(|row| row.split_once("  "))
        .find(|(found, _)| *found == name)
        .map(|(_, value)| value.trim_start())
}

#[test]
fn a_test_that_the_first_run_deleted_still_needs_review() {
    let protect = "[[protect]]\npaths = [\"tests\"]\nreason = \"people write the tests\"\n";
    let first = bad().step(Step::delete("tests/a"));
    let fixture = Fixture::new(&[first, good()], &format!("{protect}{GOOD}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "needs_review");
    assert_eq!(details["signals"][0]["kind"], "protected_file_changed");
    assert_eq!(details["signals"][0]["subject"]["path"], "tests/a");
}

/// The whole text for the agent of the first retry of the task `a prompt`, with `added`.
fn after_the_first(added: &str) -> String {
    format!(
        "The user runs this task again and adds to what they asked for. The oldest part is \
         first, and what they ask for now is at the end. If two parts disagree, the later one \
         counts.\n\n\
         ## What the user asked for\n\na prompt\n\n\
         ## What the user asks for now\n\n{added}\n\n{FORM}"
    )
}

#[test]
fn a_rejected_task_is_retried_with_a_text_after_the_first_prompt() {
    let fixture = Fixture::new(
        &[
            FakeAgent::new(),
            good().step(Step::RecordArgs),
            good().step(Step::RecordArgs),
        ],
        "[[gate]]\nname = \"test\"\ncommand = \"test ! -e stop\"\n",
    );
    let _stop = StopDaemon(&fixture.home);
    fixture.run(6);
    fixture.assert_refused(1, &[], "task 1 is needs_review");
    fixture.nook(&["task", "reject", "1", "--reason", "nothing changed"], 0);
    fixture.assert_refused(1, &["--prompt", " "], "the prompt is empty");

    let details = fixture.retry(&["--prompt", "change something"]);

    assert_eq!(details["state"], "passed");
    let whole = after_the_first("change something");
    assert_eq!(fixture.agents[1].args(), [&*whole]);
    assert_eq!(details["agent_prompt"], whole);
    assert_eq!(details["prompt"], "change something");
    let prompts: Vec<_> = details["agent_runs"]
        .as_array()
        .expect("an array")
        .iter()
        .map(|run| &run["prompt"])
        .collect();
    assert_eq!(prompts, ["a prompt", "change something"]);
    // The decision was about the change before the retry.
    assert_eq!(details["decision"], Value::Null);
    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    let asked = "\nasked by the user, for run 1\n  a prompt\n\n\
                 asked by the user, for run 2\n  change something\n";
    assert!(text.contains(asked), "{text}");
    // Only the whole text for the agent has it once more.
    assert_eq!(text.matches("\n  change something\n").count(), 2, "{text}");
}

#[test]
fn a_task_whose_setup_failed_runs_to_its_end_once_setup_is_fixed() {
    let config = |copy: &str, setup: &str| {
        format!("[worktree]\ncopy = [{copy}]\nshared = [\"deps\"]\nsetup = \"{setup}\"\n{GOOD}")
    };
    let fixture = Fixture::new(
        &[good()],
        &config("\".env\", \".secret\"", "touch half; exit 3"),
    );
    let _stop = StopDaemon(&fixture.home);
    // Not committed, so git does not ignore the copies.
    for name in [".env", ".secret"] {
        fixture.repo.write(name, "OLD=1\n");
    }
    fs::create_dir(fixture.repo.path().join("deps")).expect("the directory is created");
    let base = fixture.repo.head();
    fixture.run(5);
    let failed = fixture.details(1);
    assert_eq!(failed["reason"], "setup exited with code 3");
    assert_eq!(failed["commit"], Value::Null);

    fixture.repo.write(".env", "NEW=1\n");
    fixture.change_config(&config("\".env\"", "echo ready > setup"));
    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "passed", "{details:#}");
    assert_eq!(details["diff"]["base_commit"], base);
    // Neither the copies nor the link are committed, also not the copy that
    // `nook.toml` no longer names, and neither is what one of the setups made.
    assert_eq!(changed(&details), ["code"]);
    let made = json!([
        {"ignore": "/half", "as_a_whole": false},
        {"ignore": "/setup", "as_a_whole": false},
    ]);
    assert_eq!(details["made_by_setup"], made);
    let env = fs::read_to_string(fixture.worktree(1).join(".env")).expect("the copy is there");
    assert_eq!(env, "NEW=1\n");

    // They do not count as work of the agent.
    fixture.nook(&["task", "clean", "1"], 0);
    assert!(!fixture.worktree(1).exists());
}

#[test]
fn a_task_whose_branch_could_not_be_created_starts_over() {
    let fixture = Fixture::new(&[good()], GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.repo.git(&["branch", "taken"]);
    fixture.nook(&["run", "a prompt", "--branch", "taken", "--wait"], 5);
    assert!(
        fixture.task(1).reason.contains("already exists"),
        "{:?}",
        fixture.task(1)
    );
    fixture.repo.git(&["branch", "-D", "taken"]);

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "passed");
}

#[test]
fn changes_left_in_a_prepared_worktree_are_kept_and_setup_does_not_run_again() {
    let first = FakeAgent::new().write("partial", "by the agent\n").exit(7);
    let config =
        format!("[worktree]\ncopy = [\".env\"]\nsetup = \"echo run >> '{{home}}/setups'\"\n{GOOD}");
    let fixture = Fixture::new(&[first, good()], &config);
    let _stop = StopDaemon(&fixture.home);
    fixture.repo.write(".env", "A=1\n");
    let base = fixture.repo.head();
    fixture.run(5);
    fs::write(fixture.worktree(1).join("note"), "by a person\n").expect("written");
    fs::write(fixture.worktree(1).join(".env"), "A=2\n").expect("written");
    // The first run recorded no diff, so this must not become the base.
    fixture.repo.write("unrelated", "x\n");
    fixture.repo.git(&["add", "unrelated"]);
    fixture
        .repo
        .git(&["commit", "-q", "-m", "an unrelated change"]);

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "passed", "{details:#}");
    assert_eq!(details["diff"]["base_commit"], base);
    assert_eq!(changed(&details), ["code", "note", "partial"]);
    let setups = fs::read_to_string(fixture.home.path().join("setups")).expect("setup ran");
    assert_eq!(setups, "run\n");
    let env = fs::read_to_string(fixture.worktree(1).join(".env")).expect("the copy is there");
    assert_eq!(env, "A=2\n");
    // The edited copy is somebody's work.
    let refused = stderr_of(&fixture.nook(&["task", "clean", "1"], 1));
    assert!(refused.contains("?? .env"), "{refused}");
}

#[test]
fn a_copy_that_a_person_edited_after_setup_failed_is_kept() {
    let config =
        |setup: &str| format!("[worktree]\ncopy = [\".env\"]\nsetup = \"{setup}\"\n{GOOD}");
    let fixture = Fixture::new(&[good()], &config("exit 3"));
    let _stop = StopDaemon(&fixture.home);
    fixture.repo.write(".env", "A=1\n");
    fixture.run(5);
    fs::write(fixture.worktree(1).join(".env"), "A=2\n").expect("written");
    fixture.change_config(&config("grep -qx A=2 .env"));

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "passed", "{details:#}");
    assert_eq!(changed(&details), ["code"]);
    let refused = stderr_of(&fixture.nook(&["task", "clean", "1"], 1));
    assert!(refused.contains("?? .env"), "{refused}");
}

/// A fixture with one slot and a failed task 1. Task 2 runs until the returned
/// file exists.
fn with_full_slots(agents: &[FakeAgent]) -> (Fixture, PathBuf) {
    let home = TempHome::new();
    let hold = home.path().join("hold");
    let holding = good().step(Step::WaitForFile(hold.clone()));
    let agents = [&[bad(), holding], agents].concat();
    let fixture = Fixture::in_home(home, &agents, 1, GOOD);
    fixture.run(4);
    fixture.nook(&["run", "a second prompt"], 0);
    fixture.wait_for_state(2, TaskState::Running);
    (fixture, hold)
}

#[test]
fn a_retry_at_the_limit_waits_behind_the_tasks_that_were_queued_before() {
    // The third run is that of task 3, and the fourth the retry.
    let (fixture, hold) = with_full_slots(&[good(), good().step(Step::RecordArgs)]);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a third prompt"], 0);

    let output = fixture.nook(&["task", "retry", "1", "--prompt", "again"], 0);

    assert_eq!(stdout_of(&output), "queued task 1 for a retry\n");
    let details = fixture.details(1);
    assert_eq!(details["state"], "queued");
    assert_eq!(
        details["reason"],
        "the user asked for a retry, which waits for one of 1 slots"
    );
    assert_eq!(details["runs"], 2);
    fs::write(&hold, "").expect("the file should be written");
    for id in [2, 3, 1] {
        fixture.wait_until_ended(id);
        assert_eq!(fixture.task(id).state, TaskState::Passed, "task {id}");
    }
    assert_eq!(fixture.agents[3].args(), [after_the_first("again")]);
}

#[test]
fn a_task_that_is_queued_for_a_retry_is_cleaned_with_its_worktree() {
    let (fixture, hold) = with_full_slots(&[]);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["task", "retry", "1"], 0);
    fs::write(fixture.worktree(1).join("untracked"), "x\n").expect("written");
    let refused = stderr_of(&fixture.nook(&["task", "clean", "1"], 1));
    assert!(refused.contains("?? untracked"), "{refused}");
    assert_eq!(fixture.task(1).state, TaskState::Queued);
    fs::remove_file(fixture.worktree(1).join("untracked")).expect("removed");

    let output = stdout_of(&fixture.nook(&["task", "clean", "1"], 0));

    assert!(output.contains("kept the branch nook/1"), "{output}");
    assert_eq!(fixture.task(1).state, TaskState::Cleaned);
    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.repo.git(&["show", "nook/1:code"]), "bad");
    fs::write(&hold, "").expect("the file should be written");
    fixture.wait_until_ended(2);
    assert_eq!(fixture.task(1).state, TaskState::Cleaned);
}

#[test]
fn a_queued_retry_survives_the_daemon() {
    let (fixture, _hold) = with_full_slots(&[good()]);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["task", "retry", "1"], 0);
    let daemon = pid_in_lock(&fixture.home).expect("a daemon should run");

    kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
    wait_until(LONG, || {
        (!is_alive(daemon)).then_some(()).ok_or("still alive")
    });
    fixture.nook(&["daemon", "start"], 0);

    fixture.wait_until_ended(1);
    assert_eq!(fixture.task(1).state, TaskState::Passed);
    assert_eq!(fixture.task(2).state, TaskState::Error);
}

#[test]
fn a_task_in_any_other_state_is_refused() {
    let fixture = Fixture::new(&[], GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["daemon", "start"], 0);
    let nook = NookDir::new(fixture.home.nook_dir());
    for state in [
        TaskState::Queued,
        TaskState::Preparing,
        TaskState::Running,
        TaskState::Verifying,
        TaskState::NeedsReview,
        TaskState::Passed,
        TaskState::Cleaned,
    ] {
        let created = |id| {
            let branch = format!("nook/{id}");
            TaskCreated {
                worktree: nook.worktrees(&project()).join(branch.replace('/', "-")),
                branch,
                state,
                reason: "recorded by the test".to_owned(),
                prompt: Some("a prompt".to_owned()),
                agent: Some("fake".to_owned()),
                interactive: false,
                issue: None,
                title: None,
                by_label: false,
                after: Vec::new(),
                blocked_by: Vec::new(),
                priority: Priority::Normal,
                from_file: None,
                scope: Vec::new(),
                reach: None,
                by_lead: None,
            }
        };
        let task = fixture.store().create_task(created);
        let id = task.expect("the task should be created").id.get();

        fixture.assert_refused(
            id,
            &[],
            &format!("task {id} is {state}; only a task that failed"),
        );
    }
}

#[test]
fn another_agent_runs_and_is_the_one_of_the_next_retry() {
    let fixture = Fixture::new(&[bad()], GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture.assert_refused(1, &["--agent", "nobody"], "no agent named \"nobody\"");

    let details = fixture.retry(&["--agent", "other"]);

    assert_eq!(details["state"], "passed");
    assert_eq!(details["agent"], "other");
    let agents = |details: &Value| {
        let runs = details["agent_runs"].as_array().expect("an array").clone();
        runs.iter()
            .map(|run| (run["run"].clone(), run["agent"].clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        agents(&details),
        [(json!(1), json!("fake")), (json!(2), json!("other"))]
    );
    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    assert!(
        text.contains("\nagents\n  run 1  fake\n  run 2  other\n"),
        "{text}"
    );
}

#[test]
fn the_agent_of_the_last_run_is_the_default() {
    let failing = "[[gate]]\nname = \"test\"\ncommand = \"false\"\n";
    let fixture = Fixture::new(&[bad()], failing);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture.retry(&["--agent", "other", "--prompt", "another prompt"]);

    let details = fixture.retry(&[]);

    assert_eq!(details["runs"], 3);
    assert_eq!(details["agent"], "other");
    // The prompt is the original one, and not that of the last run.
    assert_eq!(details["prompt"], "a prompt");
}

#[test]
fn a_worktree_that_is_gone_or_on_another_branch_is_refused() {
    let fixture = Fixture::new(&[bad()], GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    let worktree = fixture.worktree(1);

    git(&worktree, &["checkout", "-q", "--detach"]);
    fixture.assert_refused(1, &[], "the worktree is on a detached HEAD");
    git(&worktree, &["checkout", "-q", "nook/1"]);

    let head = git(&worktree, &["rev-parse", "HEAD"]);
    git(&worktree, &["update-ref", "-d", "refs/heads/nook/1"]);
    fixture.assert_refused(1, &[], "the local branch \"nook/1\" does not exist");
    git(&worktree, &["update-ref", "refs/heads/nook/1", &head]);

    fs::remove_dir_all(&worktree).expect("the worktree should be removed");
    fixture.assert_refused(1, &[], "is gone");
    fixture.repo.git(&["worktree", "prune"]);
    fixture.assert_refused(1, &[], "is gone");
}

#[test]
fn a_check_that_passes_on_the_same_commit_after_a_retry_needs_review() {
    let flaky = "[[gate]]\nname = \"test\"\n\
                 command = \"test -e '{home}/ran' || { touch '{home}/ran'; exit 1; }\"\n";
    let fixture = Fixture::new(&[good(), FakeAgent::new()], flaky);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "needs_review");
    assert_eq!(details["signals"][0]["kind"], "result_changed");
}

#[test]
fn a_recheck_does_not_take_the_commit_from_before_a_retry() {
    let failing = FakeAgent::new().write("code", "good\n").exit(7);
    let fixture = Fixture::new(&[bad(), failing], GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "error");
    assert_eq!(details["commit"], Value::Null);
    let message = stderr_of(&fixture.nook(&["task", "recheck", "1"], 1));
    assert!(message.contains("has no recorded commit"), "{message}");
}

#[test]
fn a_retry_is_no_changed_ref_for_a_task_that_runs_meanwhile() {
    let home = TempHome::new();
    let hold = home.path().join("hold");
    let holding = good().step(Step::WaitForFile(hold.clone()));
    let again = FakeAgent::new().write("code", "still bad\n");
    let fixture = Fixture::in_home(home, &[bad(), holding, again], 2, GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture.nook(&["run", "a second prompt"], 0);
    fixture.wait_for_state(2, TaskState::Running);
    // The agent has started once it has written its file, after the snapshot.
    wait_until(LONG, || {
        let code = fixture.worktree(2).join("code");
        code.exists().then_some(()).ok_or("no file yet")
    });
    let before = fixture.repo.git(&["rev-parse", "nook/1"]);

    // It ends in the state that it was in, on another commit.
    assert_eq!(fixture.retry(&[])["state"], "failed");

    assert_ne!(fixture.repo.git(&["rev-parse", "nook/1"]), before);
    fs::write(&hold, "").expect("the file should be written");
    fixture.wait_until_ended(2);
    let second = fixture.task(2);
    assert_eq!(second.state, TaskState::Passed, "{}", second.reason);
}

#[test]
fn the_scope_of_the_task_applies_to_the_changes_of_every_run() {
    let first = bad().write("outside", "x\n");
    let fixture = Fixture::new(&[first, good()], GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--scope", "code", "--wait"], 4);

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "needs_review");
    assert_eq!(details["signals"][0]["kind"], "high_risk");
    assert_eq!(details["signals"][0]["subject"]["path"], "outside");
}

#[test]
fn a_retry_does_not_hide_what_changed_while_an_earlier_agent_ran() {
    let failing = FakeAgent::new()
        .step(Step::git(&["tag", "v1"]))
        .step(Step::git(&["config", "core.hooksPath", "/nowhere"]))
        .exit(7);
    let gate = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
    let fixture = Fixture::new(&[failing, good()], gate);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(5);
    // The changed setting stopped the project.
    fixture.nook(&["project", "start"], 0);

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "needs_review", "{details}");
    let signals = details["signals"].as_array().expect("an array");
    let named: Vec<_> = signals
        .iter()
        .map(|signal| (&signal["kind"], &signal["subject"]["name"]))
        .collect();
    assert_eq!(
        named,
        [
            (&json!("ref_changed"), &json!("config core.hookspath")),
            (&json!("ref_changed"), &json!("refs/tags/v1")),
        ]
    );
}

#[test]
fn a_dropped_task_goes_on_from_its_branch_in_a_new_worktree() {
    let first = bad().commit("the first run").write("left", "uncommitted\n");
    let second = good()
        .step(Step::git(&["log", "--format=%s", "--output=seen"]))
        .commit("the second run");
    let fixture = Fixture::new(
        &[first.step(Step::Exit(1)), second],
        &format!("[worktree]\nsetup = \"echo run >> {{home}}/setups\"\n{GOOD}"),
    );
    let _stop = StopDaemon(&fixture.home);
    let base = fixture.repo.head();
    fixture.run(5);
    fixture.nook(&["task", "drop", "1"], 0);
    assert!(!fixture.worktree(1).exists());

    let details = fixture.retry(&[]);

    assert_eq!(details["state"], "passed", "{details:#}");
    assert_eq!(details["runs"], 2);
    assert_eq!(details["branch"], "nook/1");
    assert_eq!(details["diff"]["base_commit"], base);
    assert_eq!(
        fixture.commits_since(&base),
        ["the first run", "a prompt", "the second run"]
    );
    // What the agent of the second run found.
    let seen = fs::read_to_string(fixture.worktree(1).join("seen")).expect("the log is there");
    assert!(seen.contains("the first run\n"), "{seen}");
    let left = fs::read_to_string(fixture.worktree(1).join("left")).expect("the file is there");
    assert_eq!(left, "uncommitted\n");
    // The new worktree was prepared too.
    let setups = fs::read_to_string(fixture.home.path().join("setups")).expect("setup ran");
    assert_eq!(setups, "run\nrun\n");

    // It can be dropped again.
    fixture.nook(&["task", "drop", "1", "--note", "enough"], 0);
    assert_eq!(fixture.task(1).reason, "enough");
    assert!(!fixture.worktree(1).exists());
}

#[test]
fn a_dropped_task_without_its_branch_is_refused() {
    let fixture = Fixture::new(&[bad()], GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture.nook(&["task", "drop", "1"], 0);
    fixture.repo.git(&["branch", "-D", "nook/1"]);

    fixture.assert_refused(
        1,
        &[],
        "the branch \"nook/1\" of the dropped task 1 is gone",
    );
}
