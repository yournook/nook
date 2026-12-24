//! Running the agent of a task (#18), with shell scripts as fake agents.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use nook_core::agent::{self, AgentRun};
use nook_core::config::{self, Kind, Sandbox};
use nook_core::environment::Environment;
use nook_core::event::{AgentExtended, AgentNote, AgentUnheard, Event, TaskCreated};
use nook_core::note::FORM;
use nook_core::operation::{Hooks, RefWatch};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::store::{EventStore, Stores};
use nook_core::supervisor::Supervisor;
use nook_core::task::{Task, TaskState};
use nook_core::transition::Trigger;
use nook_test_support::{
    AgentScript, FakeAgent, OTHER_AGENT, Step, TempHome, TestRepo, kill_process_group,
    live_processes_in_group, write_executable,
};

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
        let mut store = EventStore::open(&nook, &project).unwrap();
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
            supervisor: Supervisor::new(),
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
        let path = format!("{}:/usr/bin:/bin", self.home.path().display());
        let environment: Environment = [("PATH", path)].into_iter().collect();
        let returned = agent::run(
            &self.supervisor,
            &mut self.store,
            AgentRun {
                task: &self.task,
                project: &self.project,
                agent: &self.agent,
                prompt: Some(prompt),
                environment: &environment,
                logs: &self.logs,
                hooks: &self.hooks,
                refs: &RefWatch::default(),
            },
            cancel,
            std::future::ready(unchanged),
        )
        .await
        .unwrap();
        assert_eq!(self.store.task(self.task.id).unwrap(), returned);
        returned
    }

    /// Runs the agent with no cancel request.
    async fn run_to_end(&mut self) -> Task {
        self.run("a prompt", std::future::pending()).await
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
