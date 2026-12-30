//! Running the agent of a task (#18), with shell scripts as fake agents.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use nook_core::Error;
use nook_core::account::Accounts;
use nook_core::activity::Watch;
use nook_core::agent::{self, AgentRun, Ran, Ready};
use nook_core::config::{self, Failure, Kind, Sandbox};
use nook_core::environment::Environment;
use nook_core::event::{
    AgentExtended, AgentNote, AgentUnheard, Event, RecordedEvent, RefChange, RefsChanged,
    StateChanged, TaskCreated,
};
use nook_core::next_start::StartReason;
use nook_core::note::FORM;
use nook_core::operation::{Hooks, Message, RefWatch, Said};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::reach::{Reach, Reached};
use nook_core::store::{EventStore, Stores};
use nook_core::supervisor::Supervisor;
use nook_core::task::{Task, TaskState};
use nook_core::transition::Trigger;
use nook_core::usage::LimitKind;
use nook_test_support::{
    AgentScript, FakeAgent, OTHER_AGENT, Step, TempHome, TestRepo, kill_process_group,
    live_processes_in_group, waiter, write_executable,
};
use tokio::sync::Notify;
use tokio::time::timeout;

/// Longer than any test should take, so an agent that is not stopped for
/// another reason ends with a timeout and fails the test.
const LONG: Duration = Duration::from_secs(60);

struct Fixture {
    home: TempHome,
    supervisor: Supervisor,
    project: ProjectName,
    store: EventStore,
    task: Task,
    script: AgentScript,
    agent: config::Agent,
    logs: PathBuf,
    hooks: Arc<Hooks>,
    accounts: Accounts,
    look: Duration,
}

impl Fixture {
    /// A Preparing task with an empty repository as its worktree, and `agent`
    /// as `agent.sh`, which only the `PATH` of the agent's environment finds.
    fn new(agent: &FakeAgent) -> Self {
        let home = TempHome::new();
        let script = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("worktree"));
        let worktree = repo.path().to_owned();
        let project: ProjectName = "app".parse().unwrap();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::create(&nook, &project).unwrap();
        let task = store
            .create_task(|id| {
                TaskCreated::new(
                    Trigger::Run,
                    format!("nook/{id}"),
                    worktree,
                    "run".to_owned(),
                )
                .unwrap()
            })
            .unwrap();
        let logs = home.path().join("logs");
        Self {
            home,
            supervisor: Supervisor::with_program(waiter()),
            project,
            store,
            task,
            script,
            agent: config::Agent {
                name: "fake".to_owned(),
                kind: None,
                prompt: "{task}".to_owned(),
                command: "agent.sh".to_owned(),
                args: Vec::new(),
                interactive_args: None,
                sandbox: None,
                timeout: LONG,
                file: config::ConfigFile::Project,
            },
            logs,
            hooks: Arc::new(Hooks::new(&nook, Stores::new(nook.clone()))),
            accounts: Accounts::new(nook, Environment::default()),
            look: agent::LOOK,
        }
    }

    async fn run(&mut self, prompt: &str, cancel: impl Future<Output = ()>) -> Task {
        self.run_unless_unchanged(prompt, cancel, None).await
    }

    /// Runs the agent, which changed nothing if there is a trigger for that.
    async fn run_unless_unchanged(
        &mut self,
        prompt: &str,
        cancel: impl Future<Output = ()>,
        unchanged: Option<Trigger>,
    ) -> Task {
        let same = std::future::ready(Ok(RefsChanged::default()));
        self.run_and_compare(prompt, cancel, unchanged, same).await
    }

    /// Like [`run_unless_unchanged`](Self::run_unless_unchanged), with what the comparison of the
    /// refs and the Git settings finds.
    async fn run_and_compare(
        &mut self,
        prompt: &str,
        cancel: impl Future<Output = ()>,
        unchanged: Option<Trigger>,
        changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
    ) -> Task {
        let path = format!("{}:/usr/bin:/bin", self.home.path().display());
        let environment: Environment = [("PATH", path)].into_iter().collect();
        let mut run = AgentRun {
            task: &self.task,
            project: &self.project,
            repo: &self.task.worktree,
            agent: &self.agent,
            prompt: Some(prompt),
            conversation: None,
            if_gone: None,
            anew_because: None,
            environment: &environment,
            logs: &self.logs,
            hooks: &self.hooks,
            refs: &RefWatch::default(),
            watch: &Watch::default(),
            accounts: &self.accounts,
            during: None,
            look: self.look,
        };
        let mut cancel = std::pin::pin!(cancel);
        let (supervisor, store) = (&self.supervisor, &mut self.store);
        let look = || std::future::ready(Ok(()));
        let ready = agent::get_ready(supervisor, store, &mut run, false, cancel.as_mut(), look);
        let ready = timeout(LONG, ready).await.expect("it gets ready");
        let (given, ()) = ready.unwrap().unwrap();
        let ran = agent::run(
            supervisor,
            store,
            Ready { run, given },
            cancel,
            std::future::ready(true),
            std::future::ready(unchanged),
            changed_refs,
        );
        // Longer than the agent may run.
        let ran = timeout(LONG * 2, ran).await.expect("it ends");
        let Ran::Over { task: returned, .. } = ran.unwrap() else {
            panic!("it has no conversation to leave");
        };
        assert_eq!(self.store.task(self.task.id).unwrap(), *returned);
        *returned
    }

    /// Lets the agent, which is Claude Code from now on, read the new project `api`, and returns
    /// its repository.
    fn let_agent_read_api(&mut self) -> TestRepo {
        let api = TestRepo::init(self.home.path().join("api"));
        api.write("file", "").commit("a commit");
        self.home.register_project("api", api.path());
        let reached = |name: &str| Reached {
            name: name.parse().unwrap(),
            label: name.to_owned(),
        };
        self.task.reach = Some(Reach {
            group: Some("shop".parse().unwrap()),
            projects: ["app", "api"].map(reached).to_vec(),
        });
        self.agent.kind = Some(claude_code());
        api
    }

    /// Runs the agent with no cancel request.
    async fn run_to_end(&mut self) -> Task {
        self.run("a prompt", std::future::pending()).await
    }

    /// The last recorded change of the state.
    fn last_change(&self) -> StateChanged {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        let change = events.rev().find_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
        change.unwrap()
    }

    /// The notes recorded for the task.
    fn notes(&self) -> Vec<AgentNote> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::NoteLeft(note) => Some(note),
                _ => None,
            })
            .collect()
    }

    /// What was recorded that Nook added to the start of the agent.
    fn added(&self) -> Vec<AgentExtended> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::AgentExtended(added) => Some(added),
                _ => None,
            })
            .collect()
    }

    /// What was recorded about an agent that ran no hook.
    fn unheard(&self) -> Vec<AgentUnheard> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::AgentUnheard(unheard) => Some(unheard),
                _ => None,
            })
            .collect()
    }

    /// The process group recorded for the agent.
    fn pgid(&self) -> u32 {
        self.store
            .events(self.task.id)
            .unwrap()
            .into_iter()
            .find_map(|recorded| match recorded.event {
                Event::ProcessGroupStarted(started) => Some(started.pgid),
                _ => None,
            })
            .expect("the process group should be recorded")
    }

    /// Asserts that no process of the agent's group is left, and kills what is.
    fn assert_group_is_gone(&self) {
        let pgid = self.pgid();
        let left = live_processes_in_group(pgid);
        kill_process_group(pgid);
        assert_eq!(left, Vec::<u32>::new());
    }
}

#[tokio::test]
async fn the_prompt_reaches_the_agent_unchanged_in_each_argument() {
    let mut fixture = Fixture::new(&FakeAgent::new().step(Step::RecordArgs));
    fixture.agent.args = ["-p", "{prompt}", "--title={prompt}!", "two words", ""]
        .map(str::to_owned)
        .to_vec();
    let prompt = "fix \"it\" and 'that' $(touch pwned) `id` $HOME {prompt} \\\nsecond  line";

    fixture.run(prompt, std::future::pending()).await;

    let whole = format!("{prompt}\n\n{FORM}");
    assert_eq!(
        fixture.script.args(),
        ["-p", &whole, &format!("--title={whole}!"), "two words", ""]
    );
    // What was recorded is what the agent got.
    let events = fixture.store.events(fixture.task.id).unwrap();
    let recorded = events
        .into_iter()
        .find_map(|recorded| match recorded.event {
            Event::AgentPrompted(prompted) => Some(prompted.prompt),
            _ => None,
        });
    assert_eq!(recorded, Some(whole));
}

#[tokio::test]
async fn an_agent_of_another_kind_gets_what_its_adapter_adds_and_the_user_can_see_it() {
    let agent = FakeAgent::new()
        .step(Step::RecordArgs)
        .step(Step::RecordEnv);
    let mut fixture = Fixture::new(&agent);
    fixture.agent.kind = Some(Kind::new(&OTHER_AGENT));
    fixture.agent.args = ["--settings", "mine {prompt}", "--", "{prompt}"]
        .map(str::to_owned)
        .to_vec();

    let task = fixture.run_to_end().await;

    assert_eq!(task.state, TaskState::Verifying);
    let hooks = fixture.logs.join("agent.files/hooks");
    let nook = std::env::current_exe().unwrap();
    assert_eq!(
        std::fs::read_to_string(&hooks).unwrap(),
        format!("{} hook other-agent\n", nook.display())
    );
    // The adapter gets the arguments as they are in nook.toml, and what it adds stays so.
    let added = ["--settings", "mine {prompt}+nook", hooks.to_str().unwrap()];
    let whole = format!("a prompt\n\n{FORM}");
    assert_eq!(
        fixture.script.args(),
        [&added[..], &["--", whole.as_str()]].concat()
    );
    let worktree = fixture.task.worktree.display();
    assert_eq!(
        fixture.script.env()["OTHER_CONFIG"],
        format!("none+nook in {worktree}")
    );
    let expected = AgentExtended {
        args: added.map(str::to_owned).to_vec(),
        variables: ["NOOK_HOOK_DIR", "NOOK_HOOK_SECRET", "OTHER_CONFIG"]
            .map(str::to_owned)
            .to_vec(),
        sandbox: None,
    };
    assert_eq!(fixture.added(), [expected]);
}

#[tokio::test]
async fn an_agent_of_another_kind_asks_in_its_own_form_as_long_as_it_runs() {
    let agent = FakeAgent::new().step(Step::RecordEnv).write("asks", "");
    let mut fixture = Fixture::new(&agent.step(Step::RunUntilStopped));
    // It is started as its template says.
    let kind = Kind::new(&OTHER_AGENT);
    let template = kind.template(&["cargo test"], &Sandbox::default());
    let template: toml::Table = template.parse().unwrap();
    let template = &template["agent"][0];
    assert_eq!(template["kind"].as_str(), Some(kind.name()));
    assert_eq!(template["command"].as_str(), Some(kind.program()));
    fixture.agent.kind = Some(kind);
    fixture.agent.command = kind.program().to_owned();
    let program = fixture.home.path().join(kind.program());
    write_executable(&program, "#!/bin/sh\nexec agent.sh \"$@\"\n");

    let hook = kind.hook().unwrap();
    let message = (hook.read)(br#"{"kind":"command","command":"ls"}"#).unwrap();
    let (hooks, script) = (Arc::clone(&fixture.hooks), fixture.script.clone());
    let asks = fixture.task.worktree.join("asks");
    let while_it_runs = async {
        while !asks.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let answer = hooks.hear(&script.env()["NOOK_HOOK_SECRET"], message.clone());
        assert_eq!(
            (hook.tell)(&answer.unwrap()).stdout,
            r#"{"answer":"allow"}"#
        );
    };
    fixture.run("a prompt", while_it_runs).await;
    assert_eq!(fixture.unheard(), []);

    let env = fixture.script.env();
    assert_eq!(
        env["NOOK_HOOK_DIR"],
        fixture.home.nook_dir().to_str().unwrap()
    );
    let ended = { fixture.hooks }.hear(&env["NOOK_HOOK_SECRET"], message.clone());
    assert_eq!(
        ended.unwrap_err().to_string(),
        "no agent that runs now has this secret"
    );
}

#[tokio::test]
async fn an_agent_is_refused_a_change_in_a_repository_that_it_only_reads() {
    let agent = FakeAgent::new().step(Step::RecordEnv).write("asks", "");
    let mut fixture = Fixture::new(&agent.step(Step::RunUntilStopped));
    let api = fixture.let_agent_read_api();
    let (hooks, script) = (Arc::clone(&fixture.hooks), fixture.script.clone());
    let worktree = fixture.task.worktree.clone();
    let hook = claude_code().hook().unwrap();
    let while_it_runs = async {
        while !worktree.join("asks").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for (tool, dir, is_refused) in [
            ("Write", api.path(), true),
            ("Read", api.path(), false),
            ("Write", worktree.as_path(), false),
        ] {
            let asks = serde_json::json!({
                "session_id": "s", "cwd": worktree, "hook_event_name": "PreToolUse",
                "tool_name": tool, "tool_input": { "file_path": dir.join("file") },
            });
            let message = (hook.read)(asks.to_string().as_bytes()).unwrap();
            let answer = hooks.hear(&script.env()["NOOK_HOOK_SECRET"], message);
            let answer = format!("{:?}", answer.unwrap());
            let refuses = answer.contains("repository of another project");
            assert_eq!(refuses, is_refused, "{tool} {}: {answer}", dir.display());
        }
    };

    let task = fixture.run("a prompt", while_it_runs).await;

    assert!(task.reason.contains("interrupted"), "{}", task.reason);
}

/// To look at a large repository on a slow disk takes a while.
#[tokio::test]
async fn an_agent_that_is_stopped_before_it_has_its_repositories_does_not_start() {
    for (by_user, reason) in [
        (true, "the agent was interrupted by the user"),
        (false, "the daemon is stopping"),
    ] {
        let mut fixture = Fixture::new(&FakeAgent::new().write("started", ""));
        fixture.let_agent_read_api();

        let task = if by_user {
            fixture.run("a prompt", std::future::ready(())).await
        } else {
            fixture.supervisor.shutdown().await.unwrap();
            fixture.run("a prompt", std::future::pending()).await
        };

        assert_eq!(task.state, TaskState::Error);
        assert!(task.reason.contains(reason), "{}", task.reason);
        let events = fixture.store.events(fixture.task.id).unwrap();
        let got = |recorded: &RecordedEvent| {
            matches!(
                recorded.event,
                Event::ReposGiven(_) | Event::AgentPrompted(_)
            )
        };
        assert!(!events.iter().any(got), "{events:?}");
        assert!(!fixture.task.worktree.join("started").exists());
    }
}

#[tokio::test]
async fn an_agent_that_its_adapter_does_not_start_moves_the_task_to_error() {
    let mut fixture = Fixture::new(&FakeAgent::new().write("started", ""));
    fixture.agent.kind = Some(Kind::new(&OTHER_AGENT));
    fixture.agent.args = vec!["--settings".to_owned()];

    let task = fixture.run_to_end().await;

    assert_eq!(task.state, TaskState::Error);
    assert_eq!(
        task.reason,
        "the agent cannot start: --settings has no value"
    );
    assert!(!task.worktree.join("started").exists());
}

#[tokio::test]
async fn nothing_is_added_to_an_agent_without_a_kind() {
    let agent = FakeAgent::new()
        .step(Step::RecordArgs)
        .step(Step::RecordEnv);
    let mut fixture = Fixture::new(&agent);
    fixture.agent.args = vec!["--settings".to_owned(), "{}".to_owned()];

    fixture.run_to_end().await;

    assert_eq!(fixture.script.args(), ["--settings", "{}"]);
    assert!(!fixture.script.env().contains_key("NOOK_HOOK_SECRET"));
    assert_eq!(fixture.added(), []);
    assert!(!fixture.logs.join("agent.files").exists());
}

/// The last message of an agent, with a note.
const WITH_NOTE: &str = "Done.\n<nook-note>\nThe docs are wrong.\n</nook-note>\n";

/// What [`WITH_NOTE`] leaves.
fn note() -> AgentNote {
    AgentNote {
        text: "The docs are wrong.".to_owned(),
        is_cut: false,
        is_complete: true,
        before_sent_back: false,
    }
}

#[tokio::test]
async fn a_note_is_recorded_however_the_agent_ends() {
    let says = || FakeAgent::new().step(Step::Stdout(WITH_NOTE.to_owned()));
    let hangs = says().step(Step::RunUntilStopped);
    for (agent, agent_ends, state) in [
        (says(), true, TaskState::Verifying),
        (says().exit(7), true, TaskState::Error),
        (hangs, false, TaskState::Error),
    ] {
        let mut fixture = Fixture::new(&agent);
        // One that hangs is interrupted once its whole message is in the log.
        let log = fixture.logs.join("agent.stdout");
        let said = async {
            while std::fs::read_to_string(&log).unwrap_or_default() != WITH_NOTE {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if agent_ends {
                std::future::pending::<()>().await;
            }
        };

        let task = fixture.run("a prompt", said).await;

        assert_eq!(task.state, state);
        assert_eq!(fixture.notes(), [note()]);
        assert_eq!(task.note.as_deref(), Some("The docs are wrong."));
    }
}

#[tokio::test]
async fn an_agent_that_prints_its_prompt_leaves_no_note_with_it() {
    let agent = FakeAgent::new().step(Step::RecordArgs).exit(0);
    let mut fixture = Fixture::new(&agent);
    fixture.agent.command = "/bin/echo".to_owned();
    fixture.agent.args = vec!["{prompt}".to_owned()];

    let task = fixture
        .run(&format!("Explain:\n{WITH_NOTE}"), std::future::pending())
        .await;

    assert_eq!(task.state, TaskState::Verifying);
    let printed = std::fs::read_to_string(fixture.logs.join("agent.stdout")).unwrap();
    assert!(printed.contains(FORM), "{printed}");
    assert_eq!(fixture.notes(), []);
}

#[tokio::test]
async fn a_task_that_would_be_passed_again_is_verified_if_the_agent_left_a_note() {
    for (says, instead, state) in [
        ("Done.", Trigger::NothingChanged, TaskState::Passed),
        (WITH_NOTE, Trigger::NothingChanged, TaskState::Verifying),
        (WITH_NOTE, Trigger::NothingFixed, TaskState::Failed),
    ] {
        let mut fixture = Fixture::new(&FakeAgent::new().step(Step::Stdout(says.to_owned())));

        let task = fixture
            .run_unless_unchanged("a prompt", std::future::pending(), Some(instead))
            .await;

        assert_eq!(task.state, state, "{instead} after {says:?}");
    }
}

#[tokio::test]
async fn an_agent_that_ran_no_hook_is_recorded_however_it_ends_if_it_started() {
    for (exit_code, state) in [(0, TaskState::Verifying), (7, TaskState::Error)] {
        let mut fixture = Fixture::new(&FakeAgent::new().exit(exit_code));
        fixture.agent.kind = Some(Kind::new(&OTHER_AGENT));
        let never = std::future::pending();

        // A task that is Passed again would hide it.
        let task = fixture
            .run_unless_unchanged("a prompt", never, Some(Trigger::NothingChanged))
            .await;

        assert_eq!(task.state, state);
        let unheard = AgentUnheard {
            agent: "The Other Agent".to_owned(),
            advice: Some("Turn its hooks on".to_owned()),
        };
        assert_eq!(fixture.unheard(), [unheard]);
    }

    let mut fixture = Fixture::new(&FakeAgent::new());
    fixture.agent.kind = Some(Kind::new(&OTHER_AGENT));
    fixture.agent.command = "/gone".to_owned();
    assert_eq!(fixture.run_to_end().await.state, TaskState::Error);
    assert_eq!(fixture.unheard(), []);
}

#[tokio::test]
async fn the_agent_runs_in_the_worktree_with_the_task_variables() {
    let agent = FakeAgent::new().step(Step::RecordCwd).step(Step::RecordEnv);
    let mut fixture = Fixture::new(&agent);

    fixture.run_to_end().await;

    let worktree = &fixture.task.worktree;
    assert_eq!(fixture.script.cwd(), worktree.canonicalize().unwrap());
    let env = fixture.script.env();
    assert_eq!(env["NOOK_TASK_ID"], "1");
    assert_eq!(PathBuf::from(&env["NOOK_WORKTREE"]), *worktree);
    assert_eq!(env["NOOK_PROJECT"], "app");
    assert_eq!(env["NOOK_BRANCH"], "nook/1");
}

#[tokio::test]
async fn exit_code_0_moves_the_task_to_verifying() {
    let mut fixture = Fixture::new(&FakeAgent::new().exit(0));

    let task = fixture.run_to_end().await;

    assert_eq!(task.state, TaskState::Verifying);
    let states: Vec<(TaskState, TaskState)> = fixture
        .store
        .events(task.id)
        .unwrap()
        .into_iter()
        .filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some((change.from, change.to)),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        [
            (TaskState::Preparing, TaskState::Running),
            (TaskState::Running, TaskState::Verifying),
        ]
    );
}

#[tokio::test]
async fn another_exit_code_moves_the_task_to_error_with_the_code() {
    let mut fixture = Fixture::new(&FakeAgent::new().exit(7));

    let task = fixture.run_to_end().await;

    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("code 7"), "{}", task.reason);
}

/// A changed setting, as a comparison finds it.
fn changed_setting() -> RefsChanged {
    RefsChanged {
        changes: vec![RefChange {
            name: "config core.hookspath".to_owned(),
            old: None,
            new: Some("sha256:1".to_owned()),
        }],
        ..RefsChanged::default()
    }
}

#[tokio::test]
async fn a_failure_is_recorded_only_after_what_the_run_changed() {
    let mut fixture = Fixture::new(&FakeAgent::new().exit(7));
    let nook = NookDir::new(fixture.home.nook_dir());
    let (store, id) = (
        EventStore::open(&nook, &fixture.project).unwrap(),
        fixture.task.id,
    );
    let compares = async {
        assert_eq!(store.task(id).unwrap().state, TaskState::Running);
        Ok(changed_setting())
    };

    let never = std::future::pending();
    let task = fixture
        .run_and_compare("a prompt", never, None, compares)
        .await;

    assert_eq!(task.reason, "the agent exited with code 7");
    let events = store.events(id).unwrap().into_iter();
    let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
    let [.., Event::RefsChanged(changed), Event::StateChanged(stop)] = &events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(*changed, changed_setting());
    assert_eq!(stop.failure, Some(Failure::Agent));
}

#[tokio::test]
async fn no_failure_is_recorded_if_nobody_knows_what_the_run_changed() {
    let mut fixture = Fixture::new(&FakeAgent::new().exit(7));
    let unknown = Error::Other {
        text: "the disk is full".to_owned(),
        source: None,
    };
    let (never, compares) = (std::future::pending(), std::future::ready(Err(unknown)));

    let task = fixture
        .run_and_compare("a prompt", never, None, compares)
        .await;

    assert_eq!(task.state, TaskState::Error);
    assert_eq!(
        task.reason,
        "the agent exited with code 7; could not find out whether Git settings changed: the disk \
         is full"
    );
    assert_eq!(fixture.last_change().failure, None);
}

#[tokio::test]
async fn a_task_that_the_user_stops_while_its_run_is_compared_has_no_failure() {
    let mut fixture = Fixture::new(&FakeAgent::new().exit(7));
    let stop = Notify::new();
    let compares = async {
        stop.notify_one();
        std::future::pending().await
    };

    let task = fixture
        .run_and_compare("a prompt", stop.notified(), None, compares)
        .await;

    assert_eq!(task.state, TaskState::Error);
    let says = "the agent exited with code 7; the user stopped the task";
    assert_eq!(task.reason, says);
    assert_eq!(fixture.last_change().failure, None);
}

/// What Claude Code wrote at a limit into the file of its conversation.
const LIMIT: &str = include_str!("fixtures/claude-limit.jsonl");

/// Runs an agent of `kind` that exits with `code`, and tells Nook before that these files are
/// the one of its conversation, one after the other. `None` stands for a message without one.
async fn end_with_transcripts(
    kind: Option<Kind>,
    code: i32,
    transcripts: &[Option<&Path>],
) -> Task {
    let (_, task) =
        run_with_transcripts(kind, vec![Step::Exit(code)], agent::LOOK, transcripts).await;
    task
}

/// Like [`end_with_transcripts`], for an agent that then does `steps`, and at which Nook looks every
/// `look`.
async fn run_with_transcripts(
    kind: Option<Kind>,
    steps: Vec<Step>,
    look: Duration,
    transcripts: &[Option<&Path>],
) -> (Fixture, Task) {
    let agent = FakeAgent::new().step(Step::RecordEnv).write("asks", "");
    let agent = agent.step(Step::WaitForFile("heard".into()));
    let mut fixture = Fixture::new(&steps.into_iter().fold(agent, FakeAgent::step));
    fixture.look = look;
    if let Some(kind) = kind {
        fixture.agent.kind = Some(kind);
        kind.program().clone_into(&mut fixture.agent.command);
        let program = fixture.home.path().join(kind.program());
        write_executable(&program, "#!/bin/sh\nexec agent.sh \"$@\"\n");
    }
    let (hooks, script) = (Arc::clone(&fixture.hooks), fixture.script.clone());
    let worktree = fixture.task.worktree.clone();
    let while_it_runs = async {
        while !worktree.join("asks").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Only an agent with a kind has a secret.
        if kind.is_some() {
            let secret = script.env()["NOOK_HOOK_SECRET"].clone();
            for transcript in transcripts {
                let message = Message {
                    session: None,
                    transcript: transcript.map(Path::to_owned),
                    text: None,
                    said: Said::Started,
                };
                hooks.hear(&secret, message).unwrap();
            }
        }
        std::fs::write(worktree.join("heard"), "").unwrap();
        std::future::pending::<()>().await;
    };
    let task = fixture.run("a prompt", while_it_runs).await;
    (fixture, task)
}

fn claude_code() -> Kind {
    "claude-code".parse().unwrap()
}

#[tokio::test]
async fn an_agent_that_failed_at_a_limit_says_so_and_when_it_ends() {
    let home = TempHome::new();
    let limit = home.path().join("limit.jsonl");
    std::fs::write(&limit, LIMIT).unwrap();
    // What is not of the conversation can be long.
    let more = home.path().join("more.jsonl");
    let system = serde_json::json!({ "type": "system", "text": "x".repeat(100_000) });
    std::fs::write(&more, format!("{}\n{system}\n", LIMIT.trim_end())).unwrap();
    // A message without a file changes nothing about the one before.
    for transcripts in [
        &[Some(&*limit)][..],
        &[Some(&*more)],
        &[Some(&*limit), None],
        &[Some(Path::new("/none")), Some(&*limit)],
    ] {
        let task = end_with_transcripts(Some(claude_code()), 1, transcripts).await;

        assert_eq!(task.state, TaskState::Error);
        assert_eq!(task.reason, "usage limit");
        let stop = task.stopped_at_limit.unwrap();
        assert_eq!(stop.limit.kind, LimitKind::FiveHours);
        let ends_at = stop.limit.ends_at.unwrap();
        let ends_at = ends_at.duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(ends_at.as_secs(), 1_793_595_600);
        assert_eq!(stop.at, task.state_since);
    }
}

/// Claude Code waits for a command that it had started in the background, also at a limit.
#[tokio::test]
async fn an_agent_that_does_not_end_at_its_limit_is_stopped_and_waits_for_the_end_of_that() {
    let home = TempHome::new();
    let limit = home.path().join("limit.jsonl");
    std::fs::write(&limit, LIMIT).unwrap();
    let waits = vec![
        Step::Background(vec![Step::RunUntilStopped]),
        Step::RunUntilStopped,
    ];
    let look = Duration::from_millis(20);

    let told = [Some(&*limit)];
    let run = run_with_transcripts(Some(claude_code()), waits, look, &told);
    let (fixture, task) = run.await;

    assert_eq!(task.state, TaskState::Error);
    let says = "usage limit; nook stopped the agent and what it still ran";
    assert_eq!(task.reason, says);
    let resumes = task.next_start().expect("a resume is planned");
    assert_eq!(resumes.why, StartReason::LimitOver);
    let at = resumes.at.duration_since(UNIX_EPOCH).unwrap();
    assert_eq!(at.as_secs(), 1_793_595_660);
    assert_eq!(fixture.last_change().failure, None);
    fixture.assert_group_is_gone();
}

#[tokio::test]
async fn codex_that_failed_at_a_limit_says_so_too() {
    let home = TempHome::new();
    let transcript = home.path().join("rollout.jsonl");
    let window = |percent: u32, minutes: u32, ends_at: u64| {
        serde_json::json!({
            "used_percent": percent, "window_minutes": minutes, "resets_at": ends_at,
        })
    };
    let limits = serde_json::json!({
        "primary": window(12, 300, 1_793_500_000),
        "secondary": window(100, 10_080, 1_793_595_600),
    });
    let error = serde_json::json!({ "codex_error_info": "usage_limit_exceeded" });
    let lines = [
        serde_json::json!({ "type": "token_count", "rate_limits": limits }),
        serde_json::json!({ "type": "task_complete", "error": error }),
    ];
    let lines = lines.map(|payload| {
        serde_json::json!({ "type": "event_msg", "payload": payload }).to_string() + "\n"
    });
    std::fs::write(&transcript, lines.concat()).unwrap();
    let codex: Kind = "codex".parse().unwrap();

    let task = end_with_transcripts(Some(codex), 1, &[Some(&*transcript)]).await;

    assert_eq!(task.reason, "usage limit");
    let limit = task.stopped_at_limit.unwrap().limit;
    assert_eq!((limit.agent, limit.kind), (codex, LimitKind::Week));
    let ends_at = limit.ends_at.unwrap().duration_since(UNIX_EPOCH).unwrap();
    assert_eq!(ends_at.as_secs(), 1_793_595_600);
}

#[tokio::test]
async fn a_failure_without_a_proof_of_a_limit_says_the_exit_code() {
    let home = TempHome::new();
    let file = |name: &str, text: &str| {
        let path = home.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let limit = file("limit.jsonl", LIMIT);
    let other = file("other.jsonl", "{\"type\":\"user\"}\n");
    let missing = home.path().join("missing.jsonl");
    let pipe = home.path().join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let claude = Some(claude_code());
    for (kind, transcripts) in [
        (claude, &[Some(&*other)][..]),
        (claude, &[Some(&*limit), Some(&*other)]),
        (claude, &[Some(&*missing)]),
        (claude, &[Some(&*pipe)]),
        (claude, &[None]),
        (Some(Kind::new(&OTHER_AGENT)), &[Some(&*limit)]),
        (None, &[]),
    ] {
        let task = end_with_transcripts(kind, 1, transcripts).await;

        assert_eq!(task.state, TaskState::Error);
        assert_eq!(task.reason, "the agent exited with code 1");
        assert_eq!(task.stopped_at_limit, None, "{transcripts:?}");
    }
}

#[tokio::test]
async fn an_agent_that_succeeds_did_not_stop_at_a_limit() {
    let home = TempHome::new();
    let limit = home.path().join("limit.jsonl");
    std::fs::write(&limit, LIMIT).unwrap();

    let task = end_with_transcripts(Some(claude_code()), 0, &[Some(&*limit)]).await;

    assert_eq!(task.state, TaskState::Verifying);
    assert_eq!(task.stopped_at_limit, None);
}

#[tokio::test]
async fn an_agent_that_cannot_be_started_moves_the_task_to_error() {
    let mut fixture = Fixture::new(&FakeAgent::new());
    fixture.agent.command = "no-such-agent".to_owned();

    let task = fixture.run_to_end().await;

    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("no-such-agent"), "{}", task.reason);
}

#[tokio::test]
async fn an_agent_whose_log_cannot_be_opened_does_not_start() {
    let mut fixture = Fixture::new(&FakeAgent::new().write("started", ""));
    std::fs::write(&fixture.logs, "not a directory").unwrap();

    let task = fixture.run_to_end().await;

    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("task log"), "{}", task.reason);
    assert!(!task.worktree.join("started").exists());
}

#[tokio::test]
async fn a_process_the_agent_leaves_behind_is_stopped_before_verifying() {
    let agent = FakeAgent::new()
        .step(Step::Background(vec![Step::RunUntilStopped]))
        .exit(0);
    let mut fixture = Fixture::new(&agent);

    let task = fixture.run_to_end().await;

    assert_eq!(task.state, TaskState::Verifying);
    assert_eq!(fixture.script.children().len(), 1);
    fixture.assert_group_is_gone();
}

/// An agent that ignores `SIGTERM`, as do its two background children, and
/// creates the file `ready` in its worktree once both are started.
fn stubborn_agent() -> FakeAgent {
    FakeAgent::new()
        .step(Step::IgnoreSigterm)
        .step(Step::Background(vec![Step::RunUntilStopped]))
        .step(Step::Background(vec![Step::RunUntilStopped]))
        .write("ready", "")
        .step(Step::RunUntilStopped)
}

#[tokio::test]
async fn a_timeout_stops_the_whole_group_and_moves_the_task_to_error() {
    let mut fixture = Fixture::new(&stubborn_agent());
    fixture.agent.timeout = Duration::from_secs(1);

    let task = fixture.run_to_end().await;

    assert_eq!(task.state, TaskState::Error);
    assert!(
        task.reason.contains("timed out after 1s"),
        "{}",
        task.reason
    );
    fixture.assert_group_is_gone();
}

#[tokio::test]
async fn a_cancel_request_stops_the_whole_group_and_moves_the_task_to_error() {
    let mut fixture = Fixture::new(&stubborn_agent());
    let ready = fixture.task.worktree.join("ready");
    let cancel = async {
        while !ready.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };

    let task = fixture.run("a prompt", cancel).await;

    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("interrupted"), "{}", task.reason);
    assert_eq!(fixture.script.children().len(), 2);
    fixture.assert_group_is_gone();
}
