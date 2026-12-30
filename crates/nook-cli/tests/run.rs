//! Tests of `nook run`, through the binary and the daemon that it starts.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use common::{LONG, StopDaemon, project};
use nook_core::records::next_start::{NextStart, StartReason};
use nook_core::records::note::FORM;
use nook_core::records::queue::Priority;
use nook_core::records::status::TaskReport;
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::repository::project::Registry;
use nook_core::service::protocol::{ErrorCode, ListedProject, PROTOCOL_VERSION, Request, Response};
use nook_core::system::paths::NookDir;
use nook_test_support::{
    AgentScript, FakeAgent, Step, TempHome, TestRepo, stderr_of, stdout_of, wait_until,
};
use rustix::process::{Pid, Signal, kill_process};

/// The registered project `app` with one slot.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: AgentScript,
}

impl Fixture {
    /// The checks are the command `check`, and `setup` runs before the agent
    /// unless it is empty.
    fn new(agent: &FakeAgent, setup: &str, check: &str) -> Self {
        let home = TempHome::new();
        let agent = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let setup = match setup {
            "" => String::new(),
            setup => format!("[worktree]\nsetup = \"{setup}\"\n"),
        };
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             {setup}\
             [[gate]]\nname = \"test\"\ncommand = \"{check}\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    /// `nook run "a prompt"` with `args`, in the repository.
    fn nook_run(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(["run", "a prompt"])
            .args(args)
            .current_dir(self.repo.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// `nook` with `args`, in the repository.
    fn nook(&self, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .output()
            .expect("nook should run")
    }

    fn output(&self, args: &[&str]) -> Output {
        self.nook_run(args).output().expect("nook should run")
    }

    fn store(&self) -> EventStore {
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open")
    }

    fn tasks(&self) -> Vec<Task> {
        self.store().tasks().expect("the tasks should be read")
    }

    fn wait_for_states(&self, expected: &[TaskState]) {
        wait_until(LONG, || {
            let tasks = self.tasks();
            let states = tasks.iter().map(|task| task.state);
            if states.eq(expected.iter().copied()) {
                Ok(())
            } else {
                Err(tasks)
            }
        });
    }
}

fn first_task() -> TaskId {
    TaskId::new(1).expect("1 is a task ID")
}

fn send_sigint(nook: &Child) {
    let pid = Pid::from_raw(nook.id().cast_signed()).expect("the pid is valid");
    kill_process(pid, Signal::INT).expect("SIGINT should be sent");
}

#[test]
fn without_wait_it_returns_while_the_agent_still_sleeps() {
    let agent = FakeAgent::new().step(Step::RunUntilStopped);
    let fixture = Fixture::new(&agent, "", "true");
    let _stop = StopDaemon(&fixture.home);

    let started = Instant::now();
    let output = fixture.output(&[]);
    let elapsed = started.elapsed();

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(stdout_of(&output), "started task 1 on the branch nook/1\n");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    fixture.wait_for_states(&[TaskState::Running]);
}

/// The worktree starts at `develop`, and `nook.toml` is read from `main`.
#[test]
fn the_status_names_the_commit_of_the_worktree_and_of_the_configuration() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), "", "true");
    let _stop = StopDaemon(&fixture.home);
    let develop = fixture.repo.head();
    fixture.repo.branch("develop");
    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(path).expect("nook.toml should be read");
    fixture
        .repo
        .write_nook_toml(&format!("{text}[worktree]\nbase = \"develop\"\n"));
    let main = fixture.repo.commit("start from develop");

    let output = fixture.output(&["--wait"]);
    assert!(output.status.success(), "{}", stderr_of(&output));
    let status = fixture
        .home
        .command(env!("CARGO_BIN_EXE_nook"))
        .args(["status", "1", "--json"])
        .current_dir(fixture.repo.path())
        .output()
        .expect("nook should run");

    let json: serde_json::Value =
        serde_json::from_slice(&status.stdout).expect("the output should be JSON");
    let task = &json["task"];
    assert_eq!(task["checks"][0]["config_commit"], *main);
    assert_eq!(task["checks"][0].get("base_commit"), None);
    assert_eq!(task["diff"]["base_commit"], *develop);
}

#[test]
fn renaming_the_project_while_a_task_runs_moves_nothing() {
    let agent = FakeAgent::new()
        .write("ready", "")
        .step(Step::WaitForFile(PathBuf::from("gate")))
        .write("added", "x\n");
    let fixture = Fixture::new(&agent, "", "true");
    let _stop = StopDaemon(&fixture.home);
    let nook = fixture.home.nook_dir();
    let worktree = nook.join("worktrees/app/nook-1");
    let logs = nook.join("projects/app/logs/1");
    let database = nook.join("projects/app/nook.db");
    fixture.output(&[]);
    wait_until(LONG, || {
        if worktree.join("ready").exists() {
            Ok(())
        } else {
            Err(fixture.tasks())
        }
    });

    let renamed = fixture.nook(&["project", "rename", "Shop API"]);
    assert!(renamed.status.success(), "{}", stderr_of(&renamed));
    assert_eq!(
        stdout_of(&renamed),
        "renamed the project \"app\" to \"Shop API\"\n"
    );
    fixture.wait_for_states(&[TaskState::Running]);
    // The agent goes on, and the task is found under the new name.
    let json: serde_json::Value =
        serde_json::from_slice(&fixture.nook(&["status", "--json"]).stdout)
            .expect("the output is JSON");
    assert_eq!(json["project"], "app");
    assert_eq!(json["project_name"], "Shop API");
    assert_eq!(json["tasks"][0]["state"], "running");

    fs::write(worktree.join("gate"), "").expect("the gate should be opened");
    fixture.wait_for_states(&[TaskState::Passed]);

    let status = fixture.nook(&["status", "1", "--json"]);
    let json: serde_json::Value =
        serde_json::from_slice(&status.stdout).expect("the output is JSON");
    assert_eq!(json["project"], "app");
    assert_eq!(json["task"]["state"], "passed");
    assert_eq!(json["task"]["worktree"], worktree.to_str().expect("UTF-8"));
    assert!(worktree.join("added").is_file());
    assert!(logs.join("agent.stdout").is_file());
    assert!(logs.join("check-1.stdout").is_file());
    assert!(database.is_file());
    for parent in ["projects", "worktrees"] {
        let entries: Vec<_> = fs::read_dir(nook.join(parent))
            .expect("the directory should be read")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(entries, ["app"], "{parent}");
    }
}

#[test]
fn with_wait_the_exit_code_tells_the_outcome() {
    let changing = || FakeAgent::new().write("added", "x\n");
    let cases = [
        (changing(), "true", 0, "task 1 passed: every check passed\n"),
        (
            changing(),
            "exit 9",
            4,
            "task 1 failed: checks failed: \"test\" exited with code 9\n",
        ),
        (
            changing().exit(7),
            "true",
            5,
            "task 1 ended in an error: the agent exited with code 7\n",
        ),
    ];
    for (agent, check, code, result) in cases {
        let fixture = Fixture::new(&agent, "", check);
        let _stop = StopDaemon(&fixture.home);

        let output = fixture.output(&["--wait"]);

        assert_eq!(output.status.code(), Some(code), "{}", stderr_of(&output));
        assert_eq!(
            stdout_of(&output),
            format!("started task 1 on the branch nook/1\n{result}")
        );
    }
}

#[test]
fn with_wait_the_exit_code_tells_that_the_task_needs_review() {
    let fixture = Fixture::new(&FakeAgent::new(), "", "true");
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["--wait"]);

    assert_eq!(output.status.code(), Some(6), "{}", stderr_of(&output));
    assert_eq!(
        stdout_of(&output),
        format!(
            "started task 1 on the branch nook/1\n\
             task 1 needs review: every check passed, but nothing changed compared to \
             the base commit {}\n",
            fixture.repo.head()
        )
    );
}

#[test]
fn a_check_can_read_the_diff_of_the_task() {
    let agent = FakeAgent::new().write("added", "new\n");
    let fixture = Fixture::new(&agent, "", "echo $NOOK_DIFF; cat $NOOK_DIFF");
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["--wait"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr_of(&output));
    let nook = NookDir::new(fixture.home.nook_dir());
    let log = nook
        .task_logs(&project(), first_task())
        .join("check-1.stdout");
    let log = std::fs::read_to_string(log).expect("the log should be read");
    let (path, diff) = log.split_once('\n').expect("the check prints the path");
    let path = Path::new(path);
    assert!(path.is_absolute(), "{log}");
    assert!(!path.starts_with(fixture.repo.path()), "{log}");
    assert!(!path.starts_with(&fixture.tasks()[0].worktree), "{log}");
    assert!(diff.contains("+++ b/added\n@@ -0,0 +1 @@\n+new\n"), "{log}");
}

/// The first task runs without any configuration of the user, the second with
/// settings that change what Git prints.
#[test]
fn the_diff_does_not_depend_on_the_git_configuration_of_the_user() {
    let agent = FakeAgent::new()
        .write("edited", "1\n\ntwo\n")
        .write("\u{e9}", "x\n");
    let fixture = Fixture::new(&agent, "", "true");
    fixture.repo.write("edited", "1\n\n2\n");
    fixture.repo.commit("add a file to edit");
    let _stop = StopDaemon(&fixture.home);
    let config = fixture.home.path().join(".gitconfig");
    let run = || {
        let output = fixture
            .nook_run(&["--wait"])
            .env("GIT_CONFIG_GLOBAL", &config)
            .output()
            .expect("nook should run");
        assert_eq!(output.status.code(), Some(0), "{}", stderr_of(&output));
    };

    run();
    let attributes = fixture.home.path().join("attributes");
    std::fs::write(&attributes, "edited -diff\n").expect("the file should be written");
    std::fs::write(
        &config,
        format!(
            "[diff]\n\
             noprefix = true\n\
             mnemonicPrefix = true\n\
             external = false\n\
             suppressBlankEmpty = true\n\
             [core]\n\
             abbrev = 10\n\
             quotePath = false\n\
             attributesFile = {}\n",
            attributes.display()
        ),
    )
    .expect("the file should be written");
    run();

    let nook = NookDir::new(fixture.home.nook_dir());
    let [first, second] = [1, 2].map(|id| {
        let id = TaskId::new(id).expect("the ID is valid");
        std::fs::read_to_string(nook.task_diff(&project(), id)).expect("the diff should be read")
    });
    assert!(first.contains("\n-2\n+two\n"), "{first}");
    assert_eq!(first, second);
}

/// The daemon keeps the default branch, but not longer than the configuration of the user
/// says the same, also if that did not exist at first.
#[test]
fn the_next_task_starts_at_the_default_branch_that_the_user_sets_meanwhile() {
    let fixture = Fixture::new(&FakeAgent::new(), "", "true");
    for branch in ["one", "two"] {
        fixture.repo.git(&["branch", branch]);
        fixture.repo.git(&["switch", "-q", branch]);
        fixture.repo.write("file", branch).commit(branch);
        fixture.repo.git(&["switch", "-q", "main"]);
    }
    let _stop = StopDaemon(&fixture.home);
    let config = fixture.home.path().join(".gitconfig");

    for (number, branch) in ["main", "one", "two"].iter().enumerate() {
        if number > 0 {
            let content = format!("[init]\ndefaultBranch = {branch}\n");
            fs::write(&config, content).expect("the file should be written");
        }
        let output = fixture
            .nook_run(&["--wait"])
            .env("GIT_CONFIG_GLOBAL", &config)
            .output()
            .expect("nook should run");

        // The agent changed nothing, so the branch of the task is where it started.
        assert_eq!(output.status.code(), Some(6), "{}", stderr_of(&output));
        let task = format!("nook/{}", number + 1);
        assert_eq!(
            fixture.repo.git(&["rev-parse", &task]),
            fixture.repo.git(&["rev-parse", branch])
        );
    }
}

#[test]
fn the_help_documents_the_exit_codes() {
    let home = TempHome::new();
    let output = home
        .command(env!("CARGO_BIN_EXE_nook"))
        .args(["run", "--help"])
        .output()
        .expect("nook should run");

    let help = stdout_of(&output);
    for line in [
        "0  The task passed",
        "4  With --wait: the task failed",
        "5  With --wait: the task ended in an error",
        "6  With --wait: no check failed, but the task needs review",
    ] {
        assert!(help.contains(line), "{help}");
    }
}

#[test]
fn sigint_cancels_a_queued_task_and_leaves_the_running_one() {
    let agent = FakeAgent::new().step(Step::RunUntilStopped);
    let fixture = Fixture::new(&agent, "", "true");
    let _stop = StopDaemon(&fixture.home);
    let first = fixture.output(&[]);
    assert!(first.status.success(), "{}", stderr_of(&first));
    let nook = fixture
        .nook_run(&["--wait"])
        .spawn()
        .expect("nook should run");
    fixture.wait_for_states(&[TaskState::Running, TaskState::Queued]);

    send_sigint(&nook);
    let output = nook.wait_with_output().expect("nook should finish");

    assert_eq!(output.status.code(), Some(5), "{}", stderr_of(&output));
    assert_eq!(
        stdout_of(&output),
        "queued task 2 on the branch nook/2\n\
         task 2 was removed: cancelled by the user while queued\n"
    );
    fixture.wait_for_states(&[TaskState::Running, TaskState::Cleaned]);
}

/// The task that a fake daemon runs.
fn preparing_task() -> TaskReport {
    TaskReport {
        id: first_task(),
        branch: "nook/1".to_owned(),
        state: TaskState::Preparing,
        reason: "a slot was free".to_owned(),
        waiting_check: None,
        held_back_by: Vec::new(),
        blocked_by: Vec::new(),
        about_earlier: None,
        priority: Priority::Normal,
        turn: None,
        activity: None,
        starts: Box::default(),
        from_file: None,
        by_hand: None,
        needs_you: None,
    }
}

/// A daemon that finds the project of `fixture` and accepts a task. `answer` gives what it answers
/// to a request to wait for the task or to interrupt it, which can take a while. It names each
/// request that it has answered or left without an answer, and `None` for each connection that a
/// client has closed.
fn fake_daemon(
    fixture: &Fixture,
    answer: impl Fn(&Request) -> Option<Response> + Send + Sync + 'static,
) -> mpsc::Receiver<Option<Request>> {
    let nook = NookDir::new(fixture.home.nook_dir());
    let registry = Registry::load(&nook).expect("the registry should load");
    let project = registry.find_by_name(&project()).expect("it is registered");
    let found = Response::Project(ListedProject {
        label: project.name.to_string(),
        project,
    });
    let listener = UnixListener::bind(nook.socket()).expect("the socket should bind");
    let (sender, requests) = mpsc::channel();
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.expect("a client should connect"));
            let (sender, found, answer) = (sender.clone(), found.clone(), Arc::clone(&answer));
            thread::spawn(move || {
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
                    let request: Request =
                        serde_json::from_str(&line).expect("the request should be valid");
                    line.clear();
                    let response = match &request {
                        Request::Hello { .. } => Some(Response::Welcome {
                            protocol: PROTOCOL_VERSION,
                            version: "test".to_owned(),
                        }),
                        Request::FindProject { .. } => Some(found.clone()),
                        Request::Run { .. } => Some(Response::Task(preparing_task())),
                        other => answer(other),
                    };
                    if let Some(response) = response {
                        let mut out = serde_json::to_vec(&response).expect("a response serializes");
                        out.push(b'\n');
                        // The client does not have to be there anymore.
                        let _ = reader.get_mut().write_all(&out);
                    }
                    let _ = sender.send(Some(request));
                }
                let _ = sender.send(None);
            });
        }
    });
    requests
}

/// Waits until a fake daemon says what is `expected`.
#[track_caller]
fn next_is(
    requests: &mpsc::Receiver<Option<Request>>,
    expected: impl Fn(Option<&Request>) -> bool,
) {
    loop {
        let next = requests.recv_timeout(LONG).expect("a request should come");
        if expected(next.as_ref()) {
            return;
        }
    }
}

fn is_wait(request: Option<&Request>) -> bool {
    matches!(request, Some(Request::Wait { .. }))
}

/// The end can come first, while the daemon has not answered whether the interrupt was in time.
#[test]
fn an_interrupt_is_answered_before_nook_ends_if_the_task_would_go_on_by_itself() {
    for goes_on in [true, false] {
        let fixture = Fixture::new(&FakeAgent::new(), "", "true");
        let mut ended = preparing_task();
        ended.state = TaskState::Error;
        ended.reason = "usage limit".to_owned();
        ended.starts.next_start = goes_on.then(|| NextStart {
            at: SystemTime::now() + LONG,
            why: StartReason::LimitOver,
        });
        let (interrupts, is_interrupted) = mpsc::channel();
        let (answers, may_answer) = mpsc::channel::<()>();
        let (is_interrupted, may_answer) = (Mutex::new(is_interrupted), Mutex::new(may_answer));
        let requests = fake_daemon(&fixture, move |request| match request {
            Request::Wait { .. } => {
                let interrupted = is_interrupted.lock().unwrap().recv_timeout(LONG);
                interrupted.expect("the task should be interrupted");
                Some(Response::Task(ended.clone()))
            }
            Request::Interrupt { .. } => {
                interrupts.send(()).unwrap();
                may_answer.lock().unwrap().recv_timeout(LONG).ok()?;
                Some(Response::Error {
                    code: ErrorCode::RequestFailed,
                    message: "it is too late".to_owned(),
                })
            }
            _ => None,
        });
        let mut nook = fixture
            .nook_run(&["--wait"])
            .spawn()
            .expect("nook should run");
        next_is(&requests, |request| {
            matches!(request, Some(Request::Run { .. }))
        });

        send_sigint(&nook);
        next_is(&requests, is_wait);
        if goes_on {
            // Nook has read the end once it has closed the connection.
            next_is(&requests, |request| request.is_none());
            answers.send(()).unwrap();
        }
        let has_ended = || nook.try_wait().unwrap().ok_or("it still waits");
        wait_until(LONG, has_ended);
        let output = nook.wait_with_output().expect("nook should finish");

        let says = "could not interrupt task 1: it is too late";
        let told = stderr_of(&output);
        assert_eq!(told.contains(says), goes_on, "{told}");
        let printed = stdout_of(&output);
        let end = "task 1 ended in an error: usage limit\n";
        assert!(printed.ends_with(end), "{printed}");
        assert_eq!(output.status.code(), Some(5), "{told}");
    }
}

#[test]
fn a_second_sigint_stops_waiting() {
    let fixture = Fixture::new(&FakeAgent::new(), "", "true");
    // It never says that the task has ended.
    let requests = fake_daemon(&fixture, |request| match request {
        Request::Interrupt { .. } => Some(Response::InterruptRequested),
        _ => None,
    });
    let nook = fixture
        .nook_run(&["--wait"])
        .spawn()
        .expect("nook should run");
    next_is(&requests, is_wait);

    send_sigint(&nook);
    next_is(&requests, |request| {
        matches!(request, Some(Request::Interrupt { .. }))
    });
    send_sigint(&nook);
    let output = nook.wait_with_output().expect("nook should finish");

    assert_eq!(output.status.code(), Some(1), "{}", stderr_of(&output));
    assert!(
        stderr_of(&output).contains("stopped waiting for task 1"),
        "{}",
        stderr_of(&output)
    );
}

#[test]
fn the_agent_gets_the_prompt_and_works_on_the_branch_that_was_asked_for() {
    let agent = FakeAgent::new()
        .step(Step::RecordArgs)
        .write("added", "x\n");
    let fixture = Fixture::new(&agent, "", "true");
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["--branch", "feature/x", "--wait"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(fixture.agent.args(), [format!("a prompt\n\n{FORM}")]);
    assert_eq!(fixture.tasks()[0].branch, "feature/x");
    assert_eq!(fixture.repo.git(&["show", "feature/x:added"]), "x");
}

#[test]
fn a_task_that_the_daemon_refuses_is_not_created() {
    let fixture = Fixture::new(&FakeAgent::new(), "", "true");
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["--branch", "a..b", "--wait"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr_of(&output).contains("\"a..b\" is not a valid branch name"),
        "{}",
        stderr_of(&output)
    );
    assert_eq!(fixture.tasks(), []);
}

#[test]
fn an_empty_prompt_starts_no_task() {
    let fixture = Fixture::new(&FakeAgent::new(), "", "true");
    let _stop = StopDaemon(&fixture.home);

    // Nothing at all is a wrong command line already.
    for prompt in [" ", " \n"] {
        let output = fixture.nook(&["run", prompt]);

        assert_eq!(output.status.code(), Some(1), "{prompt:?}: {output:?}");
        let why = stderr_of(&output);
        assert!(why.contains("the prompt is empty"), "{why}");
    }
    assert_eq!(fixture.tasks(), []);
}

#[test]
fn outside_a_project_it_says_how_to_add_one() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let repo = TestRepo::init(home.path().join("repo"));

    let output = home
        .command(env!("CARGO_BIN_EXE_nook"))
        .args(["run", "a prompt"])
        .current_dir(repo.path())
        .output()
        .expect("nook should run");

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr_of(&output).contains("run `nook init` in it"),
        "{}",
        stderr_of(&output)
    );
}

/// Two agents, of which only the first has a `prompt` of its own, with `{task}`
/// in the middle. Returns the scripts of both.
fn with_two_agents(fixture: &Fixture) -> [AgentScript; 2] {
    let scripts = ["first", "second"].map(|name| {
        let dir = fixture.home.path().join(name);
        std::fs::create_dir(&dir).expect("the directory should be created");
        FakeAgent::new()
            .step(Step::RecordArgs)
            .write("added", "x\n")
            .write_to(&dir)
    });
    let [first, second] = scripts.each_ref().map(|script| script.path().display());
    fixture.repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"first\"\ncommand = \"{first}\"\nargs = [\"--\", \"{{prompt}}\"]\n\
         prompt = \"/skill {{task}} (be brief)\"\n\
         [[agent]]\nname = \"second\"\ncommand = \"{second}\"\nargs = [\"{{prompt}}\"]\n\
         prompt = \"Please: {{task}}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
    ));
    fixture.repo.commit("configure two agents");
    scripts
}

#[test]
fn each_agent_gets_the_text_of_its_own_prompt_and_the_status_shows_both_texts() {
    let fixture = Fixture::new(&FakeAgent::new(), "", "true");
    let [first, second] = with_two_agents(&fixture);
    let _stop = StopDaemon(&fixture.home);
    let task = "fix {task} and {prompt} in \"a\" 'b'\n\n$(touch pwned) last  line";
    let nook = |args: &[&str]| {
        let output = fixture
            .home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(fixture.repo.path())
            .output()
            .expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        stdout_of(&output)
    };

    nook(&["run", task, "--wait"]);
    nook(&["run", task, "--wait", "--agent", "second"]);

    let first_text = format!("/skill {task} (be brief)\n\n{FORM}");
    let second_text = format!("Please: {task}\n\n{FORM}");
    assert_eq!(first.args(), ["--", &first_text]);
    assert_eq!(second.args(), [second_text.as_str()]);
    for (id, agent, whole) in [("1", "first", first_text), ("2", "second", second_text)] {
        let json: serde_json::Value =
            serde_json::from_str(&nook(&["status", id, "--json"])).expect("the output is JSON");
        assert_eq!(json["task"]["agent"], agent);
        assert_eq!(json["task"]["prompt"], task);
        assert_eq!(json["task"]["agent_prompt"], whole);
        let text = nook(&["status", id]);
        for shown in [task, &whole] {
            let shown = shown.replace('\n', "\n  ").replace("  \n", "\n");
            assert!(text.contains(&format!("\n  {shown}\n")), "{text}");
        }
    }
}

#[test]
fn an_agent_that_is_not_configured_is_refused_and_creates_no_task() {
    let fixture = Fixture::new(&FakeAgent::new(), "", "true");
    with_two_agents(&fixture);
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["--agent", "third"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = stderr_of(&output);
    assert!(
        stderr.contains("no agent named \"third\", only \"first\", \"second\""),
        "{stderr}"
    );
    assert_eq!(fixture.tasks(), []);
}
