use std::cell::Cell;
use std::fs;
use std::future::{pending, ready};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::pin::pin;
use std::time::Duration;

use nook_agent::Kind;
use nook_test_support::{
    AgentScript, FakeAgent, Step, TempHome, TestRepo, kill_process_group, run_until_stopped,
};
use tokio::time::{sleep, timeout};

use super::may_run;
use crate::Error;
use crate::account::Accounts;
use crate::agent::{AgentRun, LOOK, Left, Ran, Ready, converse, get_ready, run};
use crate::config::{Agent, ConfigFile};
use crate::environment::Environment;
use crate::event::{ProcessGroupStarted, RefsChanged, StateChanged, TaskCreated};
use crate::operation::{Hooks, RefWatch};
use crate::paths::NookDir;
use crate::reach::compare::{self, MAY_STILL_RUN};
use crate::reach::event::samples::sample_repos;
use crate::reach::{LIMIT, Reach, Reached};
use crate::recovery::boot_id;
use crate::recovery::event::Leader;
use crate::resume::Conversation;
use crate::step::{End, Ended};
use crate::store::fixture::created;
use crate::store::{EventStore, Stores};
use crate::supervisor::Supervisor;
use crate::task::history::History;
use crate::task::{Task, TaskState};
use crate::terminal::channel;
use crate::transition::Trigger;

/// How long something may take on a slow computer.
const DEADLINE: Duration = Duration::from_secs(60);

/// What the agent does in the clone of the other project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Nothing,
    /// It writes a file.
    Write,
    /// Git cannot read the clone anymore.
    Break,
}

/// An agent of this `kind`, with which the user talks or not.
#[derive(Debug, Clone, Copy)]
struct Case {
    kind: &'static str,
    talks: bool,
    does: Does,
    /// Whether it tells Nook something.
    is_heard: bool,
    /// Whether the user, who talks with it, sends it a message.
    is_told: bool,
    exit: i32,
    conversation: Which,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    New,
    /// It goes on in the one from before.
    Before,
    /// It is to go on in one that it does not know anymore, and then starts in a new one if the user
    /// does not talk to it.
    Lost,
}

const CLAUDE: Case = Case {
    kind: "claude-code",
    talks: false,
    does: Does::Nothing,
    is_heard: true,
    is_told: false,
    exit: 0,
    conversation: Which::New,
};

const SESSION: &str = "0a218508-f669-482b-ad25-ea58910aeb76";

impl Case {
    /// The task after the agent, and its history. If nothing changed in its own project, the agent
    /// left what `left` says, and `unchanged` is as for [`converse`].
    async fn ends(self, left: Left, unchanged: Option<Trigger>) -> (Task, History) {
        // In a box, because each test would hold a copy.
        Box::pin(self.works(left, unchanged)).await
    }

    #[expect(
        clippy::too_many_lines,
        reason = "it has everything that an agent needs"
    )]
    async fn works(self, left: Left, unchanged: Option<Trigger>) -> (Task, History) {
        let home = TempHome::new();
        let (nook, project) = (NookDir::new(home.nook_dir()), "app".parse().unwrap());
        let mut store = EventStore::create(&nook, &project).unwrap();
        let own = TestRepo::init(home.path().join("own"));
        let api = TestRepo::init(home.path().join("api"));
        api.write("file", "old\n").commit("a commit");
        home.register_project("api", api.path());
        let task = store.create_task(|_| TaskCreated {
            worktree: own.path().to_owned(),
            interactive: self.talks,
            prompt: Some("a".to_owned()),
            reach: Some(Reach {
                group: None,
                projects: vec![Reached {
                    name: "api".parse().unwrap(),
                    label: "api".to_owned(),
                }],
            }),
            ..created("nook/1")
        });
        let task = task.unwrap();
        let script = self.script(&home, &api);
        let kind: Kind = self.kind.parse().unwrap();
        // Codex can write in the directory for temporary files otherwise, where this test is.
        let args: &[&str] = match self.kind {
            "codex" => &["-s", "read-only", "--", "{prompt}"],
            _ => &["{prompt}"],
        };
        let args: Vec<_> = args.iter().map(|&arg| arg.to_owned()).collect();
        let agent = Agent {
            name: "fake".to_owned(),
            kind: Some(kind),
            prompt: "{task}".to_owned(),
            command: script.path().display().to_string(),
            args: args.clone(),
            interactive_args: Some(args),
            sandbox: None,
            timeout: DEADLINE,
            file: ConfigFile::Project,
        };
        let record = own.path().join("record");
        // Codex needs the first line, and Claude Code the second one.
        let said =
            format!("{{\"type\":\"session_meta\",\"id\":\"{SESSION}\"}}\n{{\"type\":\"user\"}}\n");
        fs::write(&record, said).unwrap();
        let conversation = Conversation {
            agent: agent.name.clone(),
            kind: Some(kind),
            session: SESSION.to_owned(),
            transcript: Some(record),
            account: None,
        };
        let is_lost = self.conversation == Which::Lost;
        let (host, _terminal) = channel();
        let watch = host.watch.clone();
        let hooks = Hooks::new(&nook, Stores::new(nook.clone()));
        let mut agent_run = AgentRun {
            task: &task,
            project: &project,
            repo: &task.worktree,
            agent: &agent,
            prompt: Some("a"),
            conversation: (self.conversation != Which::New).then_some(&conversation),
            if_gone: (is_lost && !self.talks).then_some("anew"),
            anew_because: None,
            environment: &Environment::from_iter([("PATH", "/usr/bin:/bin")]),
            logs: &nook.task_logs(&project, task.id),
            hooks: &hooks,
            refs: &RefWatch::default(),
            watch: &watch,
            accounts: &Accounts::new(nook.clone(), Environment::default()),
            during: None,
            look: LOOK,
        };
        let supervisor = Supervisor::new();
        let mut host = self.talks.then_some(host);
        let left_changes = matches!(left, Left::Changes);
        let mut left = Some(left);
        let looks = Cell::new(0);
        let works = async {
            loop {
                let look = || {
                    looks.set(looks.get() + 1);
                    // The first of the two for an agent waits for the lock of the project, while a
                    // person works in the clone.
                    if looks.get() % 2 == 1 {
                        api.write("of a person", looks.get().to_string());
                    }
                    ready(Ok(()))
                };
                let to_start = get_ready(
                    &supervisor,
                    &mut store,
                    &mut agent_run,
                    self.talks,
                    pending(),
                    look,
                );
                let (given, ()) = to_start.await.unwrap().unwrap();
                let to_start = Ready {
                    run: agent_run.clone(),
                    given,
                };
                let unchanged = ready(unchanged);
                if let Some(host) = host.take() {
                    let left = left.take().unwrap();
                    let left = |may_go_back: bool| {
                        ready(match left {
                            Left::Back(_) if !may_go_back => Left::ToCheck {
                                nothing_happened: true,
                            },
                            left => left,
                        })
                    };
                    let ended = converse(
                        &supervisor,
                        &mut store,
                        to_start,
                        host,
                        pending(),
                        left,
                        unchanged,
                    );
                    return ended.await.unwrap().task;
                }
                let ran = run(
                    &supervisor,
                    &mut store,
                    to_start,
                    pending(),
                    ready(left_changes),
                    unchanged,
                    ready(Ok(RefsChanged::default())),
                );
                match ran.await.unwrap() {
                    Ran::Over { task, .. } => return *task,
                    Ran::Anew(reason) => assert!(agent_run.start_anew(&reason)),
                }
            }
        };
        let works = async { timeout(DEADLINE, works).await.expect("the agent ends") };
        let mut works = Box::pin(works);
        let ended = if self.is_heard {
            tokio::select! {
                ended = &mut works => panic!("nobody heard it: {}", ended.reason),
                () = hear(&hooks, kind, &script, own.path(), || {
                    if self.is_told {
                        watch.in_session(|session, now| session.typed(b"yes\r", now));
                    }
                }) => works.await,
            }
        } else {
            works.await
        };
        let history = store.history(ended.id).unwrap();
        let repos = history.agent_runs[0].repositories.as_ref().unwrap();
        assert_eq!((repos.given.len(), &repos.missing), (1, &Vec::new()));
        (ended, history)
    }

    fn script(self, home: &TempHome, api: &TestRepo) -> AgentScript {
        let mut agent = FakeAgent::new();
        if self.is_heard {
            agent = { agent.step(Step::RecordEnv).write("asks", "") }
                .step(Step::WaitForFile("heard".into()));
        }
        let at = |name: &str| api.path().join(name).display().to_string();
        agent = match self.does {
            Does::Nothing => agent,
            Does::Write => agent.write(&at("file"), "new\n"),
            Does::Break => agent.step(Step::delete(&at(".git/HEAD"))),
        };
        if self.conversation == Which::Lost {
            let unknown = format!("No conversation found with session ID: {SESSION}\n");
            agent = agent.step(Step::Stderr(unknown));
        }
        agent.exit(self.exit).write_to(home.path())
    }
}

/// Takes in one message of the agent, which waits for that. `meanwhile` is called before it goes on.
async fn hear(
    hooks: &Hooks,
    kind: Kind,
    script: &AgentScript,
    worktree: &Path,
    meanwhile: impl FnOnce(),
) {
    while !worktree.join("asks").exists() {
        sleep(Duration::from_millis(5)).await;
    }
    let asks = serde_json::json!({
        "session_id": SESSION, "cwd": worktree, "hook_event_name": "PreToolUse",
        "tool_name": "Read", "tool_input": { "file_path": worktree.join("asks") },
    });
    let message = (kind.hook().unwrap().read)(asks.to_string().as_bytes()).unwrap();
    hooks
        .hear(&script.env()["NOOK_HOOK_SECRET"], message)
        .unwrap();
    meanwhile();
    fs::write(worktree.join("heard"), "").unwrap();
}

fn passed() -> StateChanged {
    let reason = "every check passed".to_owned();
    StateChanged::new(TaskState::Verifying, Trigger::ChecksPassed, reason).unwrap()
}

/// Its own project is as it was, so nothing else would lead a person there.
#[tokio::test]
async fn a_task_does_not_pass_again_if_the_repository_of_another_project_changed() {
    for talks in [false, true] {
        for (does, state) in [
            (Does::Nothing, TaskState::Passed),
            (Does::Write, TaskState::Verifying),
            (Does::Break, TaskState::Verifying),
        ] {
            let case = Case {
                talks,
                does,
                ..CLAUDE
            };
            let unchanged = Some(Trigger::NothingChanged);
            let (task, history) = case.ends(Left::Changes, unchanged).await;
            assert_eq!(task.state, state, "{case:?}: {}", task.reason);
            let count = usize::from(does != Does::Nothing);
            assert_eq!(history.others_changed.len(), count, "{case:?}");
        }
    }
}

#[tokio::test]
async fn a_conversation_without_a_word_goes_back_only_if_the_other_projects_are_as_before() {
    for (does, state) in [
        (Does::Nothing, TaskState::Passed),
        (Does::Write, TaskState::Verifying),
        (Does::Break, TaskState::Verifying),
    ] {
        for exit in [0, 1] {
            let case = Case {
                talks: true,
                does,
                exit,
                ..CLAUDE
            };
            let back = Left::Back(Box::new(Ok(passed())));
            let (task, _) = case.ends(back, None).await;
            assert_eq!(task.state, state, "{case:?}: {}", task.reason);
            let says = task
                .reason
                .starts_with("another repository may have changed");
            assert_eq!(says, does != Does::Nothing, "{case:?}: {}", task.reason);
        }
    }
}

/// Whether anything changed says nothing then: the person asked for something and got an answer.
#[tokio::test]
async fn a_conversation_with_a_word_does_not_go_back_although_nothing_changed() {
    let case = Case {
        talks: true,
        is_told: true,
        ..CLAUDE
    };
    let back = Left::Back(Box::new(Ok(passed())));

    let (task, history) = case.ends(back, None).await;

    assert_eq!(task.state, TaskState::Verifying, "{}", task.reason);
    assert_eq!(history.undelivered.prompts(), Vec::<&str>::new());
}

/// A person can have saved a file in another clone while Codex could not log in, and Codex often
/// cannot say whether it got the prompt. Only what happened in its own worktree shows that.
#[tokio::test]
async fn an_agent_that_failed_gets_its_prompt_again_although_another_repository_changed() {
    for talks in [false, true] {
        for does in [Does::Nothing, Does::Write, Does::Break] {
            let case = Case {
                kind: "codex",
                talks,
                does,
                is_heard: false,
                exit: 1,
                ..CLAUDE
            };
            for (left, undelivered) in [(Left::NothingKnown, &["a"][..]), (Left::Changes, &[])] {
                let (task, history) = case.ends(left, None).await;
                assert_eq!(task.state, TaskState::Error, "{}", task.reason);
                assert_eq!(history.undelivered.prompts(), undelivered, "{case:?}");
            }
        }
    }
}

/// The checks run only because of the other project, so the state of the task does not say that
/// nothing came of the prompt.
#[tokio::test]
async fn a_prompt_of_which_nothing_came_stays_also_if_the_checks_run_because_of_another_project() {
    let (claude, codex) = ("claude-code", "codex");
    for (kind, is_heard, conversation, nothing_happened, stays_after) in [
        // Nobody goes on in a new conversation in which nothing happened.
        (claude, true, Which::New, true, &[0, 1][..]),
        (claude, true, Which::New, false, &[]),
        (claude, true, Which::Before, true, &[]),
        // It probably did not begin.
        (claude, false, Which::New, true, &[0, 1]),
        (claude, false, Which::New, false, &[0, 1]),
        (claude, false, Which::Before, true, &[0, 1]),
        (claude, false, Which::Before, false, &[0, 1]),
        // It often cannot say whether it began.
        (codex, false, Which::New, true, &[0, 1]),
        (codex, false, Which::Before, true, &[1]),
        (codex, false, Which::New, false, &[1]),
    ] {
        for exit in [0, 1] {
            let case = Case {
                kind,
                talks: true,
                does: Does::Write,
                is_heard,
                is_told: false,
                exit,
                conversation,
            };
            let left = Left::ToCheck { nothing_happened };
            let (task, history) = case.ends(left, None).await;
            assert_eq!(task.state, TaskState::Verifying, "{}", task.reason);
            let expected: &[&str] = if stays_after.contains(&exit) {
                &["a"]
            } else {
                &[]
            };
            let left = history.undelivered.prompts();
            assert_eq!(left, expected, "{case:?} {nothing_happened}");
        }
    }
}

/// It could change the clone right after the look.
#[tokio::test]
async fn a_repository_is_not_looked_at_while_a_process_that_nobody_could_stop_may_change_it() {
    let ended = |stopped| Ended {
        end: Ok(End::TimedOut),
        duration: Duration::ZERO,
        daemon_stopping: false,
        stopped,
    };
    let is_left = Err(Error::other("a process is left"));
    for (ended, says) in [
        (Ok(ended(is_left)), &[MAY_STILL_RUN][..]),
        (Ok(ended(Ok(()))), &[]),
        // The command never ran.
        (Err(Error::other("no program")), &[]),
    ] {
        let home = TempHome::new();
        let (nook, project) = (NookDir::new(home.nook_dir()), "app".parse().unwrap());
        let mut store = EventStore::create(&nook, &project).unwrap();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let api = TestRepo::init(home.path().join("api"));
        api.write("file", "old\n").commit("a commit");
        home.register_project("api", api.path());
        let mut given = sample_repos().given;
        given[0].project.name = "api".parse().unwrap();
        given[0].dir = api.path().to_owned();
        let before = compare::read(&nook, given, LIMIT);

        let (supervisor, cancel) = (Supervisor::new(), pin!(pending()));
        let left = may_run(&ended);
        let changed = super::compare(&supervisor, &mut store, (nook, id), before, left, cancel);
        let changed = changed.await.unwrap();

        let why = changed.iter().map(|repo| repo.not_compared.as_deref());
        assert_eq!(why.map(Option::unwrap).collect::<Vec<_>>(), says);
        let recorded = store.history(id).unwrap().others_changed;
        assert_eq!(recorded.len(), says.len());
    }
}

/// The shutdown stops what runs beside the agent, which can still write until then.
#[tokio::test]
async fn a_daemon_that_stops_looks_only_once_nothing_of_the_agent_is_left() {
    let home = TempHome::new();
    let (nook, project) = (NookDir::new(home.nook_dir()), "app".parse().unwrap());
    let mut store = EventStore::create(&nook, &project).unwrap();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let api = TestRepo::init(home.path().join("api"));
    api.write("file", "old\n").commit("a commit");
    home.register_project("api", api.path());
    let mut given = sample_repos().given;
    given[0].project.name = "api".parse().unwrap();
    given[0].dir = api.path().to_owned();
    let before = compare::read(&nook, given, LIMIT);
    let mut left = std::process::Command::new("sh");
    left.args(["-c", &format!("exec {}", run_until_stopped())])
        .process_group(0);
    let mut left = crate::spawn::spawn_blocking(&mut left).unwrap();
    let leader = Leader {
        pgid: left.id(),
        started: None,
        mark: None,
    };
    let group = ProcessGroupStarted::new(leader, boot_id().unwrap(), None);
    store.record_process_group(id, group).unwrap();
    let supervisor = Supervisor::new();
    supervisor.shutdown().await.unwrap();

    let cancel = pin!(pending());
    let compared = super::compare(&supervisor, &mut store, (nook, id), before, false, cancel);
    let mut compared = pin!(compared);
    let early = timeout(Duration::from_millis(500), compared.as_mut()).await;
    api.write("file", "new\n");
    kill_process_group(left.id());
    left.wait().unwrap();

    early.expect_err("it still runs");
    let changed = timeout(DEADLINE, compared).await.expect("it is gone");
    let files: Vec<_> = changed
        .unwrap()
        .into_iter()
        .map(|repo| repo.files)
        .collect();
    assert_eq!(files, [["file"]]);
}

/// The second agent of the run is compared with what the first one left.
#[tokio::test]
async fn an_agent_whose_conversation_is_gone_is_compared_before_the_next_one_starts() {
    for talks in [false, true] {
        let case = Case {
            talks,
            does: Does::Write,
            is_heard: false,
            exit: 1,
            conversation: Which::Lost,
            ..CLAUDE
        };
        let (task, history) = case.ends(Left::Changes, None).await;
        assert_ne!(task.state, TaskState::Verifying, "{}", task.reason);
        let changed: Vec<_> = { history.others_changed.iter() }
            .map(|(run, repo)| (*run, repo.files.join(" ")))
            .collect();
        assert_eq!(changed, [(1, "file".to_owned())], "{case:?}");
        let last = history.agent_runs.last().unwrap();
        assert_eq!(last.repositories_changed.as_ref().unwrap().len(), 1);
        assert_eq!(history.uncompared, []);
    }
}
