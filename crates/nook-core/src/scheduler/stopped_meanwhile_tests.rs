//! Projects that are stopped while an agent gets ready, and in which a person changes something
//! before they start them again. The agent is not to blame for that, and it finds what is there
//! then.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_test_support::{SilentFile, TempHome, TestRepo, write_executable};

use super::fixture::{App, until};
use super::restarted_checks_tests::{kill, restart};
use crate::config::Failure;
use crate::event::{Event, Retry, SessionReported, SignalKind, StateChanged, TaskCreated, Verdict};
use crate::lock::ProjectLock;
use crate::reach::{Reach, Reached};
use crate::store::fixture::created;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

pub(super) const SESSION: &str = "0a218508-f669-482b-ad25-ea58910aeb76";

/// The account of the agent, as in the file with all of them.
const ACCOUNT: &str = "[chosen]\nclaude-code = \"0000000a\"\n\
                       [[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";

/// The files for which Git waits in the other project, and the agent in its last conversation.
pub(super) const DISK: &str = "disk";
const AGENT: &str = "agent";
/// The same for the end of any other agent and for the gate, which go on if it is not there.
pub(super) const STAYS: &str = "stays";
pub(super) const GATE: &str = "gate";

/// What the start of the agent waits for when the project is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// The disk of the other project that it reads.
    Look,
    /// Its account, which is being removed.
    Account,
    /// The lock of the project, to look at the branches and the settings.
    Snapshot,
    /// An agent that is about to say that it does not know its last conversation.
    Anew,
}

/// The project `app`, whose agent reads the project `api` and is a script that notes in `started`
/// that it has begun.
pub(super) struct Fixture {
    /// What the script and Git in `api` wait for, by the name of the file. They are dropped first,
    /// so nothing waits for them longer than the test.
    silent: RefCell<BTreeMap<&'static str, SilentFile>>,
    pub(super) app: App,
    pub(super) api: TestRepo,
    pub(super) id: TaskId,
}

impl Fixture {
    /// Its task has no worktree yet, and starts with a retry.
    pub(super) fn new() -> Self {
        Self::with_task(false)
    }

    /// The same with a task that is a conversation if it is `interactive`.
    fn with_task(interactive: bool) -> Self {
        let home = TempHome::new();
        let at = |name: &str| format!("'{}'", home.path().join(name).display());
        let waits = |name| format!("echo > {}; cat {}", at(&format!("{name}-waits")), at(name));
        let waits_if_there = |name| format!("if [ -e {} ]; then {}; fi", at(name), waits(name));
        let agent = format!(
            "#!/bin/sh\ncase \"$*\" in *--resume*)\n{}\n\
             echo 'No conversation found with session ID: {SESSION}' >&2\nexit 1;; esac\n\
             echo x >> {}\n[ ! -e {} ] || echo new >> {}\n{}\n[ ! -e {} ]\n",
            waits(AGENT),
            at("started"),
            at("writes"),
            at("api/file"),
            waits_if_there(STAYS),
            at("fails"),
        );
        for (name, text) in [
            ("agent.sh", agent),
            ("gate.sh", format!("#!/bin/sh\n{}\n", waits_if_there(GATE))),
        ] {
            write_executable(&home.path().join(name), &text);
        }
        // The scripts are named as the worktree sees them, because the path of the home must not be
        // in a commit, see `TempHome::copy_of`.
        let toml = "[retry]\nmax = 1\nwait = \"1h\"\n\
             [[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"../../../../agent.sh\"\n\
             args = [\"--\", \"{prompt}\"]\ninteractive_args = [\"--\", \"{prompt}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"../../../../gate.sh\"\n";
        // Git compares its files only once it may go on.
        let api = TestRepo::init(home.path().join("api"));
        api.write("file", "api\n").commit("a commit");
        let filter = format!("{}; cat", waits_if_there(DISK));
        api.git(&["config", "filter.waits.clean", &filter]);
        fs::write(api.path().join(".git/info/attributes"), "* filter=waits\n").unwrap();

        let app = App::in_home(home, toml);
        app.home.register_project("api", api.path());
        let reached = |name: &str| Reached {
            name: name.parse().unwrap(),
            label: name.to_owned(),
        };
        let mut store = app.open_store();
        let task = store.create_task(|_| TaskCreated {
            worktree: app.nook.worktrees(&app.project).join("nook-1"),
            prompt: Some("Do it.".to_owned()),
            interactive,
            reach: Some(Reach {
                group: None,
                projects: ["app", "api"].map(reached).to_vec(),
            }),
            ..created("nook/1")
        });
        let id = task.unwrap().id;
        let crashed = Trigger::DaemonCrashed;
        let crashed = StateChanged::new(TaskState::Preparing, crashed, "test".to_owned());
        store.change_state(id, crashed.unwrap()).unwrap();
        Self::with_app(app, id)
    }

    /// With the task `id` and the files that are in the home of `app` already.
    fn with_app(app: App, id: TaskId) -> Self {
        let api = TestRepo::at(app.home.path().join("api"));
        // Git reads a file again to compare it if it has another time.
        let file = fs::File::open(api.path().join("file")).unwrap();
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        file.set_modified(long_ago).unwrap();
        let fixture = Self {
            silent: RefCell::default(),
            app,
            api,
            id,
        };
        fixture.silence(AGENT);
        fixture.silence(DISK);
        fixture
    }

    /// Its task ran once to its end and [had a conversation](Self::had_a_conversation), and a person
    /// has approved it if `is_approved`. This is a copy, so another daemon did that. The tests of
    /// this file do both in one daemon.
    pub(super) async fn after_a_run(is_approved: bool) -> Self {
        let begin = async move || {
            let fixture = Self::new();
            fixture.run_once(false).await;
            fixture.had_a_conversation();
            if is_approved {
                fixture.decide(&Verdict::Approved { reason: None }).await;
            }
            let task = fixture.task();
            let state = if is_approved {
                TaskState::Passed
            } else {
                TaskState::NeedsReview
            };
            assert_eq!(task.state, state, "{}", task.reason);
            for name in [AGENT, DISK] {
                fixture.go_on(name);
                fs::remove_file(fixture.at(name)).unwrap();
            }
            // The time of the file is from this fixture, and not from Nook.
            fixture.api.git(&["update-index", "--refresh"]);
            fixture.app
        };
        let begins = ["after_a_run", &is_approved.to_string()];
        let app = App::copied(&begins, begin).await;
        Self::with_app(app, TaskId::new(1).unwrap())
    }

    /// Lets whoever reads the file `name` wait, until this [lets it go on](Self::go_on).
    pub(super) fn silence(&self, name: &'static str) {
        let file = SilentFile::new(self.at(name));
        self.silent.borrow_mut().insert(name, file);
    }

    pub(super) fn go_on(&self, name: &str) {
        self.silent.borrow_mut().remove(name);
    }

    pub(super) fn at(&self, name: &str) -> PathBuf {
        self.app.home.path().join(name)
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.at(name).exists()
    }

    /// Lets the task run once to its end. The agent changes nothing, and fails if it `fails`.
    pub(super) async fn run_once(&self, fails: bool) -> Task {
        self.go_on(DISK);
        if fails {
            fs::write(self.at("fails"), "").unwrap();
        }
        self.retry().await;
        let ended = self.app.end(self.id).await;
        for name in [DISK, "disk-waits", "started"] {
            fs::remove_file(self.at(name)).unwrap();
        }
        let _ = fs::remove_file(self.at("fails"));
        self.silence(DISK);
        ended
    }

    async fn retry(&self) {
        let retry = { &self.app.scheduler }.retry(self.app.project.clone(), self.id, None, None);
        retry.await.unwrap();
    }

    /// Lets the agent have a conversation in which nobody says a word.
    async fn talk(&self) -> Task {
        let scheduler = &self.app.scheduler;
        let talk = scheduler.start_conversation(self.app.project.clone(), self.id);
        talk.await.unwrap();
        self.app.end(self.id).await
    }

    pub(super) async fn decide(&self, verdict: &Verdict) -> Task {
        let (scheduler, project) = (&self.app.scheduler, self.app.project.clone());
        let decided = scheduler.decide(project, self.id, None, verdict.clone());
        decided.await.unwrap().0
    }

    /// How many clones of other projects hold the task, as its last checks say.
    pub(super) fn signals(&self) -> usize {
        let history = self.app.open_store().history(self.id).unwrap();
        let signals = history.found.signals.iter();
        signals
            .filter(|signal| signal.kind == SignalKind::OtherRepositoryChanged)
            .count()
    }

    /// Lets the last agent have a conversation that it does not know anymore when it is to go on.
    pub(super) fn had_a_conversation(&self) {
        let record = self.at("record");
        fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
        let session = SessionReported {
            session: SESSION.to_owned(),
            transcript: Some(record),
        };
        let mut store = self.app.open_store();
        store.record_session(self.id, session).unwrap();
    }

    /// Lets Nook retry the task by itself now, in the conversation of its last agent.
    async fn retry_by_itself(&self) {
        self.had_a_conversation();
        let mut store = self.app.open_store();
        let reason = "nook retried the task by itself".to_owned();
        let retried = StateChanged::new(TaskState::Error, Trigger::AutoRetryAtLimit, reason);
        let retried = StateChanged {
            retry: Some(Retry {
                prompt: None,
                agent: "fake".to_owned(),
                interactive: false,
                fix: Vec::new(),
            }),
            resumes: true,
            auto_retry: true,
            ..retried.unwrap()
        };
        store.change_state(self.id, retried).unwrap();
        let start = self.app.scheduler.start_project(self.app.project.clone());
        start.await.unwrap();
    }

    /// Lets the agent get ready, stops the project while that waits for what `at` says, and lets it
    /// go on. The user talks to the agent if `talks`, after an earlier run. Returns once the
    /// task waits for the start of its project.
    async fn stop_at(&self, at: At, talks: bool) {
        let (scheduler, project) = (&self.app.scheduler, &self.app.project);
        if talks {
            let ended = self.run_once(false).await;
            assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
        } else if at == At::Anew {
            let ended = self.run_once(true).await;
            assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
        }
        let mut removal = None;
        if at == At::Account {
            let id = "0000000a".to_owned().try_into().unwrap();
            fs::create_dir_all(self.app.nook.account_home(id)).unwrap();
            let file = format!("{ACCOUNT}unfinished = \"removing\"\n");
            fs::write(self.app.nook.accounts_file(), file).unwrap();
            removal = Some(scheduler.0.accounts.unfinished());
        }
        if matches!(at, At::Account | At::Anew) {
            self.go_on(DISK);
        }
        let followers = scheduler.0.accounts.followers();
        if talks {
            let talk = scheduler.start_conversation(project.clone(), self.id);
            talk.await.unwrap();
        } else if at == At::Anew {
            self.retry_by_itself().await;
        } else {
            self.retry().await;
        }
        let mut lock = None;
        match at {
            At::Look => until("Git waits", || self.has("disk-waits")).await,
            At::Account => {
                let waits = || scheduler.0.accounts.followers() > followers;
                until("the agent waits for its account", waits).await;
            }
            At::Snapshot => {
                until("Git waits", || self.has("disk-waits")).await;
                lock = Some(ProjectLock::acquire(&self.app.nook.project_lock(project)).unwrap());
                self.go_on(DISK);
                // That is just before.
                let has_account = || scheduler.0.accounts.users() > 0;
                until("the agent has its account", has_account).await;
            }
            At::Anew => until("the agent works", || self.has("agent-waits")).await,
        }
        let stop = scheduler.stop_project(project.clone(), None, false);
        stop.await.unwrap();

        self.go_on(DISK);
        self.go_on(AGENT);
        if removal.is_some() {
            fs::write(self.app.nook.accounts_file(), ACCOUNT).unwrap();
        }
        drop((removal, lock));
        let room = scheduler.supervisor().room();
        until("the task waits", || !room.is_at_work()).await;
        assert!(!self.has("started"), "{at:?} {talks}");
        // Whoever sees that a task is Running can rely on what Nook compares it with later.
        let has_begun = talks || at == At::Anew;
        let state = if has_begun {
            TaskState::Running
        } else {
            TaskState::Preparing
        };
        assert_eq!(self.task().state, state, "{at:?} {talks}");
    }

    /// What a person can do in a stopped project: change a setting of Git, make a branch, write
    /// into the worktree, and work in the other project.
    fn change(&self) {
        let repo = &self.app.repo;
        repo.git(&["config", "core.hooksPath", "hooks"]);
        repo.git(&["branch", "other"]);
        fs::write(self.task().worktree.join("new"), "").unwrap();
        self.api.git(&["switch", "-q", "-c", "feature"]);
    }

    pub(super) fn task(&self) -> Task {
        self.app.open_store().task(self.id).unwrap()
    }

    /// The texts that were for an agent.
    pub(super) fn texts(&self) -> Vec<String> {
        let events = self.app.open_store().events(self.id).unwrap().into_iter();
        let texts = events.filter_map(|recorded| match recorded.event {
            Event::AgentPrompted(prompted) => Some(prompted.prompt),
            _ => None,
        });
        texts.collect()
    }

    /// Whether the task is as it was before the last run, because nothing happened in that.
    fn went_back(&self) -> bool {
        let events = self.app.open_store().events(self.id).unwrap().into_iter();
        let mut changes = events.rev().filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
        changes.next().unwrap().back_from.is_some()
    }

    /// The names of the refs and settings that changed in the last run, as Nook recorded it, and
    /// what changed in the other project in any run.
    pub(super) fn blamed_for(&self) -> Vec<String> {
        let history = self.app.open_store().history(self.id).unwrap();
        let changes = { history.runs.last().unwrap().ref_changes.iter() }
            .flat_map(|found| found.changes.iter().map(|change| change.name.clone()));
        let others = history.others_changed.iter();
        let others = others.map(|(run, repo)| repo.describe(*run));
        changes.chain(others).collect()
    }
}

fn rejected() -> Verdict {
    let reason = "the change is wrong".to_owned();
    Verdict::Rejected { reason }
}

/// Lets the project be stopped at `at` and a person change what they want, and checks that the
/// agent starts after that, is told what is there by then, and is not blamed.
async fn starts_after_a_stop(at: At, talks: bool) {
    let fixture = Fixture::new();
    fixture.stop_at(at, talks).await;

    fixture.change();
    let start = { &fixture.app.scheduler }.start_project(fixture.app.project.clone());
    start.await.unwrap();
    let ended = fixture.app.end(fixture.id).await;

    assert_eq!(fixture.blamed_for(), Vec::<String>::new(), "{at:?} {talks}");
    // Its checks pass, and only that it ran no hook needs a person.
    assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
    // Nobody wrote anything in the conversation, and the file of the person is no change by it.
    assert_eq!(fixture.went_back(), talks, "{}", ended.reason);
    let started = fs::read_to_string(fixture.at("started")).unwrap();
    assert_eq!(started, "x\n", "{at:?} {talks}");
    let texts = fixture.texts();
    let last = texts.last().unwrap();
    assert!(last.contains("on the branch feature"), "{last}");
    // Also if the project was stopped since the last conversation was found to be gone.
    let history = fixture.app.open_store().history(fixture.id).unwrap();
    let compared = &history.agent_runs.last().unwrap().repositories_changed;
    assert_eq!(*compared, Some(Vec::new()), "{at:?} {talks}");
    let began = history.began_again();
    let says = "its conversation could not go on, so the agent started a new one: ";
    let is_said = began.iter().any(|why| why.starts_with(says));
    assert_eq!(is_said, at == At::Anew, "{at:?} {talks}: {began:?}");
}

#[tokio::test]
async fn an_agent_does_not_start_if_its_project_is_stopped_during_the_look_at_the_others() {
    starts_after_a_stop(At::Look, false).await;
}

#[tokio::test]
async fn no_conversation_starts_if_the_project_is_stopped_during_the_look_at_the_others() {
    starts_after_a_stop(At::Look, true).await;
}

/// Its task is stopped then too.
#[tokio::test]
async fn a_look_at_the_others_ends_if_the_project_is_stopped_with_what_runs() {
    let fixture = Fixture::new();
    fixture.retry().await;
    until("Git waits", || fixture.has("disk-waits")).await;

    let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
    // As `stop_project` with `now`, but that would also wait for a task that never ends.
    let stop = scheduler.stop_project(project.clone(), None, false);
    stop.await.unwrap();
    let interrupt = scheduler.interrupt(project.clone(), fixture.id);
    interrupt.await.unwrap();
    let ended = fixture.app.end(fixture.id).await;

    assert_eq!(ended.state, TaskState::Error);
    assert_eq!(ended.reason, "the agent was interrupted by the user");
    assert!(!fixture.has("started"));
}

/// Nothing happened in the conversation, so it is as if there had been none.
#[tokio::test]
async fn a_conversation_that_waits_for_the_start_of_its_project_goes_back_if_it_is_stopped() {
    let fixture = Fixture::new();
    fixture.stop_at(At::Look, true).await;

    let stop = { &fixture.app.scheduler }.interrupt(fixture.app.project.clone(), fixture.id);
    stop.await.unwrap();
    let ended = fixture.app.end(fixture.id).await;

    assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
    assert!(fixture.went_back(), "{}", ended.reason);
    assert!(!fixture.has("started"));
}

/// Nobody wrote anything in the conversation, so a task that was dropped is dropped again, and its
/// worktree is removed. A person can have worked in the other project, which is kept for later.
#[tokio::test]
async fn a_dropped_task_is_dropped_again_also_if_another_project_changed_meanwhile() {
    for writes in [false, true] {
        let fixture = Fixture::with_task(true);
        let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
        fixture.run_once(false).await;
        let dropped = scheduler.drop_task(project.clone(), fixture.id, None).await;
        dropped.unwrap();
        fixture.go_on(DISK);
        if writes {
            fs::write(fixture.at("writes"), "").unwrap();
        }
        fixture.retry().await;
        let ended = fixture.app.end(fixture.id).await;

        assert!(fixture.has("started"), "{}", ended.reason);
        assert_eq!(ended.state, TaskState::Dropped, "{}", ended.reason);
        assert!(!ended.worktree.exists(), "{}", ended.reason);
        assert_eq!(fixture.blamed_for().len(), usize::from(writes));
    }
}

/// A person saves a file in the other project while a conversation is open in which nobody says a
/// word. The task stays where it was, and its next checks have the change. But if it was Passed, or
/// a person could let it pass without other checks, the checks run at once.
#[tokio::test]
async fn a_change_in_another_project_during_a_silent_conversation_is_seen_before_the_task_passes() {
    for before in [
        TaskState::Error,
        TaskState::Failed,
        TaskState::NeedsReview,
        TaskState::Passed,
    ] {
        let fixture = Fixture::new();
        let ended = fixture.run_once(before == TaskState::Error).await;
        let was = match before {
            TaskState::Failed => fixture.decide(&rejected()).await,
            TaskState::Passed => fixture.decide(&Verdict::Approved { reason: None }).await,
            _ => ended,
        };
        assert_eq!(was.state, before, "{}", was.reason);
        fixture.go_on(DISK);

        fs::write(fixture.at("writes"), "").unwrap();
        let talked = fixture.talk().await;
        fs::remove_file(fixture.at("writes")).unwrap();
        assert_eq!(fixture.blamed_for().len(), 1, "{before}");
        let goes_back = matches!(before, TaskState::Error | TaskState::Failed);
        assert_eq!(fixture.went_back(), goes_back, "{before}");
        if goes_back {
            assert_eq!((talked.state, &talked.reason), (before, &was.reason));
            assert_eq!(fixture.signals(), 0, "{before}");
            fixture.retry().await;
            fixture.app.end(fixture.id).await;
        }
        let task = fixture.task();
        assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
        assert_eq!(fixture.signals(), 1, "{before}: {}", task.reason);
    }
}

/// A person rejects the task and resumes it. Its conversation is gone, but the other project changed
/// before that was known. Going back to the rejection is no decision about that change.
#[tokio::test]
async fn a_change_after_a_rejection_is_not_forgotten_when_the_task_goes_back_to_that() {
    let fixture = Fixture::new();
    let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
    fixture.run_once(false).await;
    fixture.decide(&rejected()).await;
    fixture.had_a_conversation();
    fixture.go_on(DISK);
    let resume = scheduler.resume(project.clone(), fixture.id, None, false);
    resume.await.unwrap();
    until("the agent works", || fixture.has("agent-waits")).await;
    fixture.api.write("file", "new\n");
    fixture.go_on(AGENT);
    let gone = fixture.app.end(fixture.id).await;
    assert_eq!(gone.state, TaskState::Failed, "{}", gone.reason);
    assert_eq!(fixture.blamed_for().len(), 1);

    let talked = fixture.talk().await;
    assert!(fixture.went_back(), "{}", talked.reason);
    assert_eq!(talked.state, TaskState::Failed, "{}", talked.reason);
    assert_eq!(fixture.blamed_for().len(), 1);

    // A task that was rejected gets other checks only with another agent.
    fixture.retry().await;
    let ended = fixture.app.end(fixture.id).await;
    assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
    assert_eq!(fixture.signals(), 1, "{}", ended.reason);
}

#[tokio::test]
async fn an_agent_is_not_blamed_for_a_person_if_the_project_is_stopped_while_it_waits_for_its_account()
 {
    starts_after_a_stop(At::Account, false).await;
    starts_after_a_stop(At::Account, true).await;
}

#[tokio::test]
async fn an_agent_does_not_start_if_its_project_is_stopped_while_its_own_repository_is_looked_at() {
    starts_after_a_stop(At::Snapshot, false).await;
    starts_after_a_stop(At::Snapshot, true).await;
}

#[tokio::test]
async fn an_agent_starts_in_a_new_conversation_only_after_the_start_of_its_project() {
    starts_after_a_stop(At::Anew, false).await;
}

/// The agent whose conversation was gone started, but it did not get anything.
#[tokio::test]
async fn what_the_user_wrote_stays_if_the_task_is_stopped_before_a_new_conversation_starts() {
    let fixture = Fixture::new();
    fixture.stop_at(At::Anew, false).await;

    let stop = { &fixture.app.scheduler }.interrupt(fixture.app.project.clone(), fixture.id);
    stop.await.unwrap();
    let ended = fixture.app.end(fixture.id).await;

    assert_eq!(ended.state, TaskState::Error);
    assert_eq!(ended.reason, "the agent was interrupted by the user");
    assert_eq!(ended.retries.failure(), None);
    let history = fixture.app.open_store().history(fixture.id).unwrap();
    assert_eq!(history.undelivered.prompts(), ["Do it."]);
    assert!(!fixture.has("started"));
}

/// The user writes a text for a resume, and wants a retry if that cannot be. The conversation turns
/// out to be gone, and the task `is_stopped` before the next agent of the run starts, or not.
#[tokio::test]
async fn a_text_for_a_conversation_that_is_gone_reaches_the_next_agent_once_and_is_asked_once() {
    const TEXT: &str = "Keep the old name.";
    for is_stopped in [false, true] {
        let fixture = Fixture::new();
        let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
        fixture.run_once(true).await;
        fixture.had_a_conversation();
        fixture.go_on(DISK);
        let before = fixture.texts().len();
        let resume = scheduler.resume(project.clone(), fixture.id, Some(TEXT.to_owned()), true);
        resume.await.unwrap();
        until("the agent works", || fixture.has("agent-waits")).await;
        if is_stopped {
            let stop = scheduler.stop_project(project.clone(), None, false);
            stop.await.unwrap();
        }
        fixture.go_on(AGENT);
        if is_stopped {
            let room = scheduler.supervisor().room();
            until("the task waits", || !room.is_at_work()).await;
            let stop = scheduler.interrupt(project.clone(), fixture.id);
            stop.await.unwrap();
            fixture.app.end(fixture.id).await;
            let history = fixture.app.open_store().history(fixture.id).unwrap();
            // The first agent failed without a word to Nook, so the first prompt is in doubt too.
            assert_eq!(history.undelivered.prompts(), ["Do it.", TEXT]);
            scheduler.start_project(project.clone()).await.unwrap();
            fixture.retry().await;
        }
        fixture.app.end(fixture.id).await;

        // One text for the agent whose conversation was gone, and one for the next one.
        let texts = fixture.texts().split_off(before);
        let counts: Vec<_> = texts.iter().map(|it| it.matches(TEXT).count()).collect();
        assert_eq!(counts, [1, 1], "{is_stopped}: {texts:?}");
        assert!(texts[1].contains("Do it."), "{}", texts[1]);
        assert_eq!(fs::read_to_string(fixture.at("started")).unwrap(), "x\n");
        let history = fixture.app.open_store().history(fixture.id).unwrap();
        assert_eq!(history.undelivered.prompts(), [""; 0]);
        let asked: Vec<_> = history
            .asked
            .iter()
            .map(|part| part.text.as_str())
            .collect();
        assert_eq!(asked, ["Do it.", TEXT], "{is_stopped}");
    }
}

#[tokio::test]
async fn what_a_person_changes_in_a_stopped_project_is_not_from_the_task_also_after_a_crash() {
    for at in [At::Snapshot, At::Anew] {
        let mut fixture = Fixture::new();
        fixture.stop_at(at, false).await;

        fixture.change();
        kill(&fixture.app).await;
        restart(&mut fixture.app).await;

        assert_eq!(fixture.task().state, TaskState::Error, "{at:?}");
        assert_eq!(fixture.blamed_for(), Vec::<String>::new(), "{at:?}");
        // Nook can retry the task only if it had an agent, also if that lost its conversation.
        let failure = (at == At::Anew).then_some(Failure::Agent);
        assert_eq!(fixture.task().retries.failure(), failure, "{at:?}");
    }
}
