//! Tests of `nook task recheck`, through the binary and the daemon.
//! They protect `docs/security-model.md#what-nook-protects`,
//! "A recheck does not hide a flaky check." and "More time comes only from a request."

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Output, Stdio};

use common::{LONG, StopDaemon, is_alive, pid_in_lock, project, task_id};
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::queue::Priority;
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskState};
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, git, live_processes_in_group, run_until_stopped,
    stderr_of, stdout_of, wait_until, wait_until_exists,
};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

/// A check that fails the first time and passes every time after, counting in a
/// file outside the worktree. It prints which time it is.
const FLAKY: &str = "n=$(cat '{counter}' 2>/dev/null || echo 0); echo $((n + 1)) > '{counter}'; \
                     echo \"attempt $n\"; test \"$n\" -ge 1";

/// A check that passes once `go` exists in the home directory, and until then
/// signals that it runs in its check directory and waits.
fn waits_for_go() -> String {
    let waits = wait_until_exists("'{go}'");
    format!("test -e '{{go}}' || touch \"$NOOK_CHECK_DIR/ready\"; {waits}")
}

/// The sentence of the signal for a check that failed first and passes now.
const CHANGED: &str =
    "the check \"test\" failed in run 1 and passed in this run, on the same commit";

/// The registered project `app`, whose agent adds a file.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: PathBuf,
    slots: usize,
}

impl Fixture {
    /// `gates` is as in [`write_config`](Self::write_config), whose `config` is empty.
    fn new(agent: &FakeAgent, gates: &str) -> Self {
        Self::in_home(TempHome::new(), agent, 3, gates, "")
    }

    fn in_home(home: TempHome, agent: &FakeAgent, slots: usize, gates: &str, config: &str) -> Self {
        let agent = agent.write_to(home.path()).path().to_path_buf();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let fixture = Self {
            home,
            repo,
            agent,
            slots,
        };
        fixture.write_config(gates, config);
        fixture.repo.commit("initial commit");
        fixture.home.register_project("app", fixture.repo.path());
        fixture
    }

    /// Writes `nook.toml` without committing it. `gates` is the text of the
    /// `[[gate]]` entries, and `config` what stands before them, after the agent.
    /// `{counter}` and `{go}` in either are the paths of files in the home directory.
    fn write_config(&self, gates: &str, config: &str) {
        let text = format!(
            "max_parallel = {}\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n{config}{gates}",
            self.slots,
            self.agent.display(),
        );
        let text = text
            .replace(
                "{counter}",
                &self.home.path().join("counter").to_string_lossy(),
            )
            .replace("{go}", &self.home.path().join("go").to_string_lossy());
        self.repo.write_nook_toml(&text);
    }

    /// Changes `nook.toml` on the base branch.
    fn change_config(&self, gates: &str, config: &str) {
        self.write_config(gates, config);
        self.repo
            .git(&["commit", "-q", "-a", "-m", "change nook.toml"]);
    }

    fn go(&self) -> PathBuf {
        self.home.path().join("go")
    }

    fn worktree(&self, id: u64) -> PathBuf {
        self.home
            .nook_dir()
            .join(format!("worktrees/app/nook-{id}"))
    }

    fn nook_output(&self, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .stdin(Stdio::null())
            .output()
            .expect("nook should run")
    }

    /// Runs `nook` with `args`, which must exit with `code`.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let output = self.nook_output(args);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    /// Runs the first task, or the next one, and waits for its end.
    #[track_caller]
    fn run(&self, code: i32) {
        self.nook(&["run", "a prompt", "--wait"], code);
    }

    /// Asks for a recheck of task `id`, which must be accepted, and waits until
    /// the task has ended again.
    #[track_caller]
    fn recheck(&self, id: u64) -> Value {
        let output = self.nook(&["task", "recheck", &id.to_string()], 0);
        assert_eq!(stdout_of(&output), format!("rechecking task {id}\n"));
        self.wait_until_ended(id);
        self.details(id)
    }

    /// Asks for a recheck of task `id`, which must be refused with a message that
    /// contains `reason`, and checks that nothing changed.
    #[track_caller]
    fn assert_refused(&self, id: u64, reason: &str) -> String {
        let (events, state) = (self.events(id), self.task(id).state);
        let output = self.nook(&["task", "recheck", &id.to_string()], 1);
        let message = stderr_of(&output);
        assert!(message.contains(reason), "{message}");
        assert_eq!(stdout_of(&output), "");
        assert_eq!(self.events(id), events);
        assert_eq!(self.task(id).state, state);
        message
    }

    #[track_caller]
    fn wait_until_ended(&self, id: u64) -> TaskState {
        wait_until(LONG, || {
            let state = self.task(id).state;
            state.is_finished().then_some(state).ok_or(state)
        })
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
        self.store()
            .task(task_id(id))
            .expect("the task should be read")
    }

    fn events(&self, id: u64) -> Vec<Event> {
        let events = self.store().events(task_id(id));
        events
            .expect("the events should be read")
            .into_iter()
            .map(|recorded| recorded.event)
            .collect()
    }

    /// The process groups that task `id` started.
    fn process_groups(&self, id: u64) -> Vec<u32> {
        self.events(id)
            .into_iter()
            .filter_map(|event| match event {
                Event::ProcessGroupStarted(started) => Some(started.pgid),
                _ => None,
            })
            .collect()
    }

    #[track_caller]
    fn assert_no_process_left(&self, id: u64) {
        let groups = self.process_groups(id);
        assert!(!groups.is_empty(), "no process was started");
        for pgid in groups {
            assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
        }
    }

    /// Waits until the check of the run `run` of task `id` is waiting for `go`.
    #[track_caller]
    fn wait_until_waiting(&self, id: u64, run: u32) {
        let dir = if run == 1 {
            "check-1.files".to_owned()
        } else {
            format!("run-{run}/check-1.files")
        };
        let ready = self
            .home
            .nook_dir()
            .join(format!("projects/app/logs/{id}/{dir}/ready"));
        wait_until(LONG, || {
            ready.exists().then_some(()).ok_or_else(|| self.events(id))
        });
    }

    /// A project whose agent changes nothing, and whose check is
    /// [`waits_for_go`].
    fn waiting() -> Self {
        let waits = waits_for_go();
        let gate = format!("[[gate]]\nname = \"test\"\ncommand = \"\"\"{waits}\"\"\"\n");
        Self::new(&FakeAgent::new(), &gate)
    }

    /// Runs the first task of [`waiting`](Self::waiting) to Needs review. Its
    /// check passes because `go` exists. Then `go` is removed, so the next run
    /// waits.
    #[track_caller]
    fn run_then_hold_back(&self) {
        fs::write(self.go(), "").expect("the file should be written");
        self.run(6);
        fs::remove_file(self.go()).expect("the file should be removed");
    }
}

fn flaky() -> String {
    format!("[[gate]]\nname = \"test\"\ncommand = '''{FLAKY}'''\n")
}

fn failing() -> &'static str {
    "[[gate]]\nname = \"test\"\ncommand = \"exit 9\"\n"
}

fn adds_a_file() -> FakeAgent {
    FakeAgent::new().write("added", "x\n")
}

/// The `kind` and the `detail` of each signal in `details`.
fn signals(details: &Value) -> Vec<(String, String)> {
    let signals = details["signals"].as_array().expect("signals is an array");
    signals
        .iter()
        .map(|signal| {
            let text = |field: &str| signal[field].as_str().expect("a string").to_owned();
            (text("kind"), text("detail"))
        })
        .collect()
}

/// The `name` and the `outcome` of each check of `run`.
fn outcomes(details: &Value, run: u64) -> Vec<(String, String)> {
    let checks = details["checks"].as_array().expect("checks is an array");
    checks
        .iter()
        .filter(|check| check["run"] == run)
        .map(|check| {
            let text = |field: &str| check[field].as_str().expect("a string").to_owned();
            (text("name"), text("outcome"))
        })
        .collect()
}

#[test]
fn a_check_that_passes_the_second_time_needs_review_and_names_both_outcomes() {
    let fixture = Fixture::new(&adds_a_file(), &flaky());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    assert_eq!(fixture.details(1)["state"], "failed");

    let details = fixture.recheck(1);

    assert_eq!(details["state"], "needs_review");
    assert_eq!(details["runs"], 2);
    assert_eq!(
        details["signals"],
        json!([{
            "kind": "result_changed",
            "subject": { "type": "check", "name": "test" },
            "detail": CHANGED,
        }])
    );
    assert_eq!(
        details["reason"],
        format!("every check passed, but {CHANGED}")
    );
    assert_eq!(
        outcomes(&details, 1),
        [("test".to_owned(), "failed".to_owned())]
    );
    assert_eq!(
        outcomes(&details, 2),
        [("test".to_owned(), "passed".to_owned())]
    );
    // The commit is the one that the first run checked.
    assert_eq!(
        details["checks"][0]["commit"],
        details["checks"][1]["commit"]
    );
    assert_eq!(details["checks"][1]["commit"], details["commit"]);

    // Passing again does not make the check reliable.
    let details = fixture.recheck(1);

    assert_eq!(details["state"], "needs_review");
    assert_eq!(details["runs"], 3);
    assert_eq!(
        outcomes(&details, 3),
        [("test".to_owned(), "passed".to_owned())]
    );
    assert_eq!(
        signals(&details),
        [("result_changed".to_owned(), CHANGED.to_owned())]
    );
}

#[test]
fn a_check_that_always_fails_stays_failed_without_the_signal() {
    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);

    let details = fixture.recheck(1);

    assert_eq!(details["state"], "failed");
    assert_eq!(
        details["reason"],
        "checks failed: \"test\" exited with code 9"
    );
    assert_eq!(details["signals"], json!([]));
    assert_eq!(details["runs"], 2);
    assert_eq!(
        outcomes(&details, 2),
        [("test".to_owned(), "failed".to_owned())]
    );
}

#[test]
fn a_fixed_command_runs_and_the_earlier_result_does_not_count() {
    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture.change_config("[[gate]]\nname = \"test\"\ncommand = \"true\"\n", "");

    let details = fixture.recheck(1);

    assert_eq!(details["state"], "passed");
    assert_eq!(details["reason"], "every check passed");
    assert_eq!(details["signals"], json!([]));
    assert_eq!(
        outcomes(&details, 1),
        [("test".to_owned(), "failed".to_owned())]
    );
    assert_eq!(
        outcomes(&details, 2),
        [("test".to_owned(), "passed".to_owned())]
    );
    // The result belongs to the new commit of the settings.
    assert_ne!(
        details["checks"][0]["config_commit"],
        details["checks"][1]["config_commit"]
    );
}

#[test]
fn an_unrelated_commit_on_the_base_branch_does_not_hide_a_changed_result() {
    let fixture = Fixture::new(&adds_a_file(), &flaky());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture.repo.write("unrelated", "x\n");
    fixture.repo.commit("an unrelated change");

    let details = fixture.recheck(1);

    assert_eq!(details["state"], "needs_review");
    assert_eq!(
        signals(&details),
        [("result_changed".to_owned(), CHANGED.to_owned())]
    );
    assert_ne!(
        details["checks"][0]["config_commit"],
        details["checks"][1]["config_commit"]
    );
}

#[test]
fn a_renamed_gate_with_the_same_command_still_gets_the_signal() {
    let fixture = Fixture::new(&adds_a_file(), &flaky());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture.change_config(&flaky().replace("\"test\"", "\"unit\""), "");

    let details = fixture.recheck(1);

    assert_eq!(details["state"], "needs_review");
    assert_eq!(
        signals(&details),
        [(
            "result_changed".to_owned(),
            "the check \"unit\" failed in run 1 and passed in this run, on the same commit"
                .to_owned()
        )]
    );
}

#[test]
fn a_renamed_gate_that_keeps_its_changed_result_still_gets_the_signal() {
    let slow = slow_and_fast();
    let (_, slow) = slow.split_once("\n[[gate]]\n").expect("two gates");
    let gates = format!("{}[[gate]]\non_fail = \"review\"\n{slow}", flaky());
    let fixture = Fixture::new(&adds_a_file(), &gates);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    assert_eq!(fixture.recheck(1)["state"], "needs_review");
    fixture.change_config(&gates.replace("\"test\"", "\"unit\""), "");

    fixture.nook(&["task", "recheck", "1", "--limit", "slow=30s"], 0);
    fixture.wait_until_ended(1);

    let details = fixture.details(1);
    assert_eq!(
        signals(&details),
        [(
            "result_changed".to_owned(),
            "the check \"unit\" failed in run 1 and passed in this run, on the same commit"
                .to_owned()
        )]
    );
    assert_eq!(details["state"], "needs_review");
}

#[test]
fn a_gate_that_asks_for_review_and_changes_its_result_needs_review_for_that() {
    let gates = format!(
        "[[gate]]\nname = \"fmt\"\ncommand = \"true\"\n\
         [[gate]]\nname = \"test\"\non_fail = \"review\"\ncommand = '''{FLAKY}'''\n"
    );
    let fixture = Fixture::new(&adds_a_file(), &gates);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(6);
    let first = fixture.details(1);
    assert_eq!(signals(&first)[0].0, "gate_not_passed");

    let details = fixture.recheck(1);

    assert_eq!(details["state"], "needs_review");
    assert_eq!(
        signals(&details),
        [("result_changed".to_owned(), CHANGED.to_owned())]
    );
    assert_eq!(details["checks"][3]["on_fail"], "review");
}

#[test]
fn the_logs_of_both_runs_can_be_read_afterwards() {
    let fixture = Fixture::new(&adds_a_file(), &flaky());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture.recheck(1);

    let log = |step: &str| stdout_of(&fixture.nook(&["task", "log", "1", step], 0));

    // A name is the latest run that has it. An ID names one step.
    assert_eq!(log("test"), "attempt 1\n");
    assert_eq!(log("check-1"), "attempt 0\n");
    assert_eq!(log("run-2/check-1"), "attempt 1\n");
    let listed = stdout_of(&fixture.nook(&["task", "log", "1"], 0));
    assert!(listed.contains("test (check-1)\n"), "{listed}");
    assert!(listed.contains("test (run-2/check-1)\n"), "{listed}");
    let details = fixture.details(1);
    let steps: Vec<(&str, u64)> = details["logs"]
        .as_array()
        .expect("logs is an array")
        .iter()
        .map(|log| {
            (
                log["step"].as_str().expect("a string"),
                log["run"].as_u64().expect("a number"),
            )
        })
        .collect();
    assert_eq!(steps, [("agent", 1), ("check-1", 1), ("run-2/check-1", 2)]);
    assert!(details["logs"][2]["ended"].as_bool().expect("a boolean"));
    let checks: Vec<&str> = details["checks"]
        .as_array()
        .expect("checks is an array")
        .iter()
        .map(|check| check["step"].as_str().expect("a string"))
        .collect();
    assert_eq!(checks, ["check-1", "run-2/check-1"]);

    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    assert!(text.contains("\n  runs      2\n"), "{text}");
    assert!(
        text.contains("\nchecks of run 1\n  test  failed with exit code 1 after"),
        "{text}"
    );
    assert!(
        text.contains("\nchecks of run 2\n  test  passed in "),
        "{text}"
    );
    assert!(
        text.contains(", see ") && text.contains("run-2/check-1.{stdout,stderr}"),
        "{text}"
    );
}

#[test]
fn a_task_with_one_run_is_shown_as_before() {
    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);

    let text = stdout_of(&fixture.nook(&["status", "1"], 0));

    assert!(!text.contains("runs"), "{text}");
    assert!(
        text.contains("\nchecks\n  test  failed with exit code 9 after"),
        "{text}"
    );
    assert_eq!(fixture.details(1)["runs"], 1);
}

#[test]
fn a_task_without_a_recorded_commit_is_refused() {
    let fixture = Fixture::new(&FakeAgent::new().exit(7), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(5);

    fixture.assert_refused(1, "task 1 has no recorded commit");
}

#[test]
fn a_task_in_any_other_state_is_refused() {
    use nook_core::event::TaskCreated;

    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["daemon", "start"], 0);
    let nook = NookDir::new(fixture.home.nook_dir());
    let states = [
        TaskState::Queued,
        TaskState::Preparing,
        TaskState::Running,
        TaskState::Verifying,
        TaskState::Passed,
        TaskState::Cleaned,
    ];
    for state in states {
        let created = |id| {
            let branch = format!("nook/{id}");
            TaskCreated {
                worktree: nook.worktrees(&project()).join(branch.replace('/', "-")),
                branch,
                state,
                reason: "recorded by the test".to_owned(),
                prompt: Some("a prompt".to_owned()),
                agent: Some("fake".to_owned()),
                scope: Vec::new(),
                interactive: false,
                issue: None,
                title: None,
                by_label: false,
                after: Vec::new(),
                blocked_by: Vec::new(),
                priority: Priority::Normal,
                from_file: None,
                reach: None,
            }
        };
        let id = fixture
            .store()
            .create_task(created)
            .expect("the task should be created")
            .id
            .get();

        let message = fixture.assert_refused(id, &format!("task {id} is {state}"));

        assert!(message.contains("can be rechecked"), "{message}");
    }
}

#[test]
fn a_rejected_task_is_refused() {
    let fixture = Fixture::new(
        &FakeAgent::new(),
        "[[gate]]\nname = \"test\"\ncommand = \"true\"\n",
    );
    let _stop = StopDaemon(&fixture.home);
    fixture.run(6);
    fixture.nook(&["task", "reject", "1", "--reason", "not wanted"], 0);
    assert_eq!(fixture.details(1)["state"], "failed");

    fixture.assert_refused(1, "task 1 was rejected by the user");
}

#[test]
fn a_task_whose_worktree_is_gone_is_refused() {
    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    let worktree = fixture.worktree(1);

    fs::remove_dir_all(&worktree).expect("the worktree should be removed");
    let message = fixture.assert_refused(1, &worktree.display().to_string());
    assert!(message.contains("is gone"), "{message}");

    fixture.repo.git(&["worktree", "prune"]);
    fixture.assert_refused(1, &worktree.display().to_string());
}

#[test]
fn a_worktree_with_changes_is_refused() {
    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    let worktree = fixture.worktree(1);

    fs::write(worktree.join("untracked"), "x\n").expect("the file should be written");
    let message = fixture.assert_refused(1, "does not match the commit");
    assert!(message.contains("?? untracked"), "{message}");
    fs::remove_file(worktree.join("untracked")).expect("the file should be removed");

    fs::write(worktree.join("added"), "changed\n").expect("the file should be written");
    let message = fixture.assert_refused(1, "does not match the commit");
    assert!(message.contains(" M added"), "{message}");
    fs::write(worktree.join("added"), "x\n").expect("the file should be written");

    // What was checked is what the worktree holds again.
    assert_eq!(fixture.recheck(1)["state"], "failed");
}

#[test]
fn a_task_branch_that_moved_or_is_gone_is_refused() {
    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    let checked = fixture.details(1)["commit"]
        .as_str()
        .expect("a commit")
        .to_owned();
    let worktree = fixture.worktree(1);
    git(&worktree, &["commit", "--allow-empty", "-q", "-m", "after"]);
    let current = git(&worktree, &["rev-parse", "HEAD"]);

    let message = fixture.assert_refused(1, "so the task was not rechecked");

    assert!(
        message.contains(&checked) && message.contains(&current),
        "{message}"
    );
    git(&worktree, &["reset", "-q", "--hard", &checked]);

    git(&worktree, &["update-ref", "-d", "refs/heads/nook/1"]);
    fixture.assert_refused(1, "the local branch \"nook/1\" does not exist");
}

#[test]
fn a_worktree_whose_git_directory_was_replaced_is_refused() {
    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    fixture
        .repo
        .git(&["worktree", "add", "-q", "-b", "other", "../other"]);
    let dot_git = fixture.worktree(1).join(".git");
    let original = fs::read_to_string(&dot_git).expect(".git is a file");
    let repository = fixture.repo.path().join(".git");
    let other = fs::read_to_string(fixture.home.path().join("other/.git")).expect(".git is a file");
    let message = "is no longer a worktree of this repository";

    // A copy of the repository, which has the branch and the commit.
    fs::remove_file(&dot_git).expect(".git should be removed");
    let copied = std::process::Command::new("cp")
        .arg("-R")
        .arg(&repository)
        .arg(&dot_git)
        .status()
        .expect("cp should run");
    assert!(copied.success());
    fixture.assert_refused(1, message);
    fs::remove_dir_all(&dot_git).expect("the copy should be removed");

    // The repository itself, and the Git directory of another worktree.
    for replacement in [format!("gitdir: {}\n", repository.display()), other] {
        fs::write(&dot_git, replacement).expect(".git should be written");
        fixture.assert_refused(1, message);
    }

    fs::write(&dot_git, original).expect(".git should be written");
    assert_eq!(fixture.recheck(1)["state"], "failed");
}

#[test]
fn a_recheck_is_refused_while_every_slot_is_taken_and_goes_on_once_one_is_free() {
    let home = TempHome::new();
    let hold = home.path().join("hold");
    let agent = FakeAgent::new()
        .step(Step::WaitForFile(hold.clone()))
        .write("added", "x\n");
    let fixture = Fixture::in_home(home, &agent, 1, failing(), "");
    let _stop = StopDaemon(&fixture.home);
    fs::write(&hold, "").expect("the file should be written");
    fixture.run(4);
    fs::remove_file(&hold).expect("the file should be removed");
    fixture.nook(&["run", "a second prompt"], 0);
    wait_until(LONG, || {
        let state = fixture.task(2).state;
        (state == TaskState::Running).then_some(()).ok_or(state)
    });

    let message =
        fixture.assert_refused(1, "the only slot is in use, so the task was not rechecked");

    assert!(
        message.contains("try again when that has changed"),
        "{message}"
    );
    assert_eq!(fixture.task(2).state, TaskState::Running);
    fs::write(&hold, "").expect("the file should be written");
    fixture.wait_until_ended(2);

    assert_eq!(fixture.recheck(1)["state"], "failed");
}

#[test]
fn files_that_were_copied_into_the_worktree_do_not_block_a_recheck() {
    let copy = "[worktree]\ncopy = [\".env\"]\n";
    let fixture = Fixture::in_home(TempHome::new(), &adds_a_file(), 3, failing(), copy);
    let _stop = StopDaemon(&fixture.home);
    // Not committed, so that the worktree gets a copy that git does not ignore.
    fixture.repo.write(".env", "SECRET=1\n");
    fixture.run(4);
    assert!(fixture.worktree(1).join(".env").exists());

    assert_eq!(fixture.recheck(1)["state"], "failed");

    // The base branch no longer copies it, but the worktree was prepared with it.
    fixture.change_config(failing(), "");
    let details = fixture.recheck(1);

    assert_eq!(details["state"], "failed");
    assert_eq!(details["runs"], 3);
    assert!(fixture.worktree(1).join(".env").exists());
}

/// The step `step` among the logs in `details`.
fn log_of<'a>(details: &'a Value, step: &str) -> &'a Value {
    let logs = details["logs"].as_array().expect("logs is an array");
    logs.iter()
        .find(|log| log["step"] == step)
        .unwrap_or_else(|| panic!("no log {step}: {logs:?}"))
}

#[test]
fn the_daemon_that_is_killed_during_a_recheck_leaves_it_to_the_next_one() {
    let fixture = Fixture::waiting();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_then_hold_back();
    fixture.nook(&["task", "recheck", "1"], 0);
    fixture.wait_until_waiting(1, 2);
    let daemon = pid_in_lock(&fixture.home).expect("a daemon should run");

    kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
    wait_until(LONG, || {
        (!is_alive(daemon)).then_some(()).ok_or("still alive")
    });
    let interrupted = *fixture.process_groups(1).last().expect("a check ran");
    // Starts a new daemon, which runs the check again.
    let details = fixture.details(1);

    assert_eq!(details["state"], "verifying");
    let why = "daemon stopped unexpectedly, so the checks run again on the same commit (1 of 3)";
    assert_eq!(details["reason"], why);
    assert_eq!(details["began_again"], json!([why]));
    assert_eq!(details["runs"], 2);
    assert_eq!(live_processes_in_group(interrupted), Vec::<u32>::new());
    assert_eq!(outcomes(&details, 2), []);

    fs::write(fixture.go(), "").expect("the file should be written");
    fixture.wait_until_ended(1);

    let details = fixture.details(1);
    assert_eq!(details["runs"], 2);
    // Only because the task changed nothing.
    assert_eq!(details["state"], "needs_review");
    let kinds: Vec<_> = { signals(&details).into_iter() }
        .map(|(kind, _)| kind)
        .collect();
    assert_eq!(kinds, ["nothing_changed"]);
    let passed = [("test".to_owned(), "passed".to_owned())];
    assert_eq!(outcomes(&details, 2), passed);
    // The one that was cut short is not listed.
    let logs = details["logs"].as_array().expect("logs is an array");
    let steps: Vec<_> = { logs.iter().map(|log| &log["step"]) }
        .filter(|step| step.as_str().is_some_and(|step| step.starts_with("run-2/")))
        .collect();
    assert_eq!(steps, ["run-2/pass-2/check-1"]);
    fixture.assert_no_process_left(1);
}

#[test]
fn a_task_is_stopped_during_a_recheck() {
    let fixture = Fixture::waiting();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_then_hold_back();
    fixture.nook(&["task", "recheck", "1"], 0);
    fixture.wait_until_waiting(1, 2);
    assert_eq!(fixture.task(1).state, TaskState::Verifying);
    assert_eq!(log_of(&fixture.details(1), "run-2/check-1")["ended"], false);

    let output = fixture.nook(&["task", "stop", "1"], 0);

    assert_eq!(
        stdout_of(&output),
        "stopped task 1: the check \"test\" was interrupted by the user\n"
    );
    let details = fixture.details(1);
    assert_eq!(details["state"], "error");
    assert_eq!(details["runs"], 2);
    assert_eq!(log_of(&details, "run-2/check-1")["ended"], true);
    fixture.assert_no_process_left(1);
}

#[test]
fn a_recheck_does_not_hide_a_ref_that_changed_in_an_earlier_run() {
    let agent = adds_a_file().step(Step::git(&["tag", "v1"]));
    let gate = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
    let fixture = Fixture::new(&agent, gate);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(6);

    let details = fixture.recheck(1);

    let commit = fixture.repo.head();
    let detail = format!(
        "refs/tags/v1 was created at {commit} while the task ran, by the agent, by you, or by \
         another program: Nook does not know what the agent ran"
    );
    assert_eq!(details["state"], "needs_review");
    assert_eq!(
        details["signals"],
        json!([{
            "kind": "ref_changed",
            "subject": { "type": "ref", "name": "refs/tags/v1", "old": null, "new": commit },
            "detail": detail,
        }])
    );
}

/// A gate that counts its runs in `{counter}`, and one with a limit of 1 s that goes on
/// from where it stopped: it waits to be stopped, unless the stopped run left its mark.
/// Then it writes the directory of that run into `{go}` and passes.
fn slow_and_fast() -> String {
    let runs = run_until_stopped();
    let slow = format!(
        "if [ -e \"${{NOOK_STOPPED_CHECK_DIR:-/none}}/stopped-here\" ]; then \
         echo \"$NOOK_STOPPED_CHECK_DIR\" > '{{go}}'; \
         else touch \"$NOOK_CHECK_DIR/stopped-here\"; exec {runs}; fi"
    );
    format!(
        "[[gate]]\nname = \"fast\"\ncommand = \"echo ran >> '{{counter}}'\"\n\
         [[gate]]\nname = \"slow\"\ntimeout = \"1s\"\ncommand = '''{slow}'''\n"
    )
}

/// The name of each check of `run`, with its `field`.
fn of_checks(details: &Value, run: u64, field: &str) -> Vec<(String, Value)> {
    let checks = details["checks"].as_array().expect("checks is an array");
    checks
        .iter()
        .filter(|check| check["run"] == run)
        .map(|check| {
            let name = check["name"].as_str().expect("a string").to_owned();
            (name, check[field].clone())
        })
        .collect()
}

#[test]
fn the_name_of_a_gate_cannot_control_the_terminal() {
    let gates = slow_and_fast().replace("name = \"slow\"", "name = \"slow\\u202e\"");
    let fixture = Fixture::new(&adds_a_file(), &gates);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);

    let output = fixture.nook(&["task", "recheck", "1", "--limit", "slow\u{202e}=30s"], 0);

    assert_eq!(
        stdout_of(&output),
        "rechecking task 1 with more time: slow\\u{202e} 30s\n"
    );
}

#[test]
fn a_gate_that_did_not_finish_goes_on_with_more_time_and_the_others_keep_their_results() {
    let fixture = Fixture::new(&adds_a_file(), &slow_and_fast());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);
    let details = fixture.details(1);
    assert_eq!(details["state"], "failed");
    assert_eq!(
        details["reason"],
        "checks failed: \"slow\" did not finish in 1s"
    );

    let more_time = ["task", "recheck", "1", "--more-time", "--limit", "slow=30s"];
    let output = fixture.nook(&more_time, 0);

    assert_eq!(
        stdout_of(&output),
        "rechecking task 1 with more time: slow 30s\n"
    );
    fixture.wait_until_ended(1);
    let details = fixture.details(1);
    assert_eq!(details["state"], "passed", "{details}");
    // Timed out and then passed with more time is no changed result.
    assert_eq!(details["signals"], json!([]));
    let (fast, slow) = ("fast".to_owned(), "slow".to_owned());
    assert_eq!(
        outcomes(&details, 2),
        [
            (fast.clone(), "passed".to_owned()),
            (slow.clone(), "passed".to_owned())
        ]
    );
    assert_eq!(
        of_checks(&details, 2, "taken_from"),
        [(fast.clone(), json!(1)), (slow.clone(), Value::Null)]
    );
    assert_eq!(
        of_checks(&details, 2, "timeout_ms"),
        [(fast, json!(600_000)), (slow, json!(30_000))]
    );
    assert_eq!(
        details["limits"],
        json!([{ "name": "slow", "timeout_ms": 30_000 }])
    );
    // Only the gate that did not finish ran again, with the files of its stopped run.
    let counter = fs::read_to_string(fixture.home.path().join("counter"));
    assert_eq!(counter.expect("fast should have run"), "ran\n");
    let stopped = fs::read_to_string(fixture.go()).expect("slow should have gone on");
    let expected = fixture
        .home
        .nook_dir()
        .join("projects/app/logs/1/check-2.files");
    assert_eq!(PathBuf::from(stopped.trim()), expected);

    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    for part in [" with the limit 30s that you gave\n", ", kept from run 1\n"] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn the_signal_of_a_gate_that_kept_its_result_names_the_log_of_the_run_that_ran_it() {
    let gates = slow_and_fast()
        + "[[gate]]\nname = \"audit\"\non_fail = \"review\"\ncommand = \"exit 3\"\n";
    let gates = gates.replace(
        "name = \"slow\"\n",
        "name = \"slow\"\non_fail = \"review\"\n",
    );
    let fixture = Fixture::new(&adds_a_file(), &gates);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(6);

    fixture.nook(&["task", "recheck", "1", "--limit", "slow=30s"], 0);
    fixture.wait_until_ended(1);

    let details = fixture.details(1);
    assert_eq!(
        of_checks(&details, 2, "step"),
        [
            ("fast".to_owned(), json!("check-1")),
            ("slow".to_owned(), json!("run-2/check-2")),
            ("audit".to_owned(), json!("check-3")),
        ]
    );
    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    let signal = text.lines().find(|line| line.contains("gate_not_passed"));
    let signal = signal.expect("the gate has a signal");
    assert!(signal.contains("logs/1/check-3."), "{signal}");
}

#[test]
fn a_gate_that_runs_out_of_time_again_can_get_more_time_again() {
    let runs = run_until_stopped();
    let gate =
        format!("[[gate]]\nname = \"slow\"\ntimeout = \"1s\"\ncommand = '''exec {runs}'''\n");
    let fixture = Fixture::new(&adds_a_file(), &gate);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);

    let output = fixture.nook(&["task", "recheck", "1", "--limit", "slow=2s"], 0);
    assert_eq!(
        stdout_of(&output),
        "rechecking task 1 with more time: slow 2s\n"
    );
    fixture.wait_until_ended(1);

    let details = fixture.details(1);
    assert_eq!(details["state"], "failed");
    assert_eq!(
        details["reason"],
        "checks failed: \"slow\" did not finish in 2s"
    );
    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    assert!(
        text.contains("slow  did not finish in 2s, the limit that you gave\n"),
        "{text}"
    );
    // It can go on again, and only the gate that did not finish gets more time.
    let refused = fixture.nook(&["task", "recheck", "1", "--limit", "fast=1m"], 1);
    let message = stderr_of(&refused);
    assert!(
        message.contains("the gate \"fast\" of task 1 did not run out of time; these did: slow"),
        "{message}"
    );
}

#[test]
fn a_task_whose_gates_all_finished_gets_no_more_time() {
    let fixture = Fixture::new(&adds_a_file(), failing());
    let _stop = StopDaemon(&fixture.home);
    fixture.run(4);

    let refused = fixture.nook(&["task", "recheck", "1", "--more-time"], 1);

    let message = stderr_of(&refused);
    assert!(
        message.contains("every gate of task 1 finished in the last run, so none gets more time"),
        "{message}"
    );
    assert_eq!(fixture.details(1)["runs"], 1);
}
