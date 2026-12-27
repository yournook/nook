//! Tests of following pull requests, with a fake agent and a GitHub that is a directory.
//! Each calls the rounds itself, except for those about time.

use std::fs;
use std::num::NonZeroU16;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nook_test_support::{
    FakeGitHub, Merge, TempHome, TestRepo, wait_until, wait_until_exists, write_executable,
};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{advance, pause, sleep};

use super::{INTERVAL, Memory};
use crate::environment::Environment;
use crate::event::{Event, SignalKind, StateChanged, Verdict};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::pull_request::{
    Mergeability, PullRequestCheckOutcome, PullRequestState, PullRequestStatus, Readiness,
    ReviewVerdict,
};
use crate::scheduler::{NewTask, Pushing, Scheduler, Work};
use crate::status::TaskDetails;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId, TaskState};
use crate::terminal::TerminalSize;
use crate::transition::Trigger;

mod agent;
mod asked;
mod at_once;
mod away;
mod branch;
mod built_on;
mod closing;
mod copied;
mod earlier;
mod end;
mod fix;
mod issues;
mod job_log;
mod label;
mod names;
mod one_daemon;
mod plan_issues;
mod priority;
mod rerun;
mod sparse;
mod start;
mod submodules;
mod teardown;
mod unrecorded;

const LONG: Duration = Duration::from_secs(60);

/// The kinds of the events that Nook pushed, and that GitHub told something new.
const PUSHED: &str = "pull_request_recorded";
const NAMED: &str = "pull_request_observed";

/// What the agent runs. Alone, it runs its prompt as a shell script, without what Nook
/// adds to it and without what was asked before. In a conversation, it records what it was
/// told and runs the line that the user types. For a comment on GitHub, which nobody writes as
/// a script, it records what it was told and makes a change.
const AGENT: &str = r#"
case "$2" in *'What a person asks for on GitHub now'*)
    printf '%s' "$2" > "$home/asked"
    echo ours > code
    exit
esac
if [ "$1" = work ]; then
    now="${2##*What the user asks for now}"
    eval "${now%Nook, which started you*}"
    exit
fi
printf '%s' "$2" > "$home/part"
mv "$home/part" "$home/told"
read -r line
eval "$line"
"#;

/// A test in the base branch, which others change there.
const TESTS: &str =
    "#[test]\nfn one() { assert!(true); }\n\n#[test]\nfn two() { assert!(true); }\n";

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
    scheduler: Scheduler,
    memory: Option<Memory>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_gate("true")
    }

    /// With `gate` as a second command of the gate.
    fn with_gate(gate: &str) -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let dir = home.path().display();
        write_executable(
            &agent(&home),
            &format!("#!/bin/sh\nset -eu\nhome='{dir}'\n{AGENT}"),
        );
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        // It does not name the home, so that a copy of it can have the same commits. Not `cp`: on
        // Linux it fails if the gate of another task makes the file at that moment.
        repo.write_nook_toml(&format!(
            "max_parallel = 10\n\
             [[agent]]\nname = \"fake\"\ncommand = \"agent.sh\"\nargs = [\"work\", \"{{prompt}}\"]\n\
             interactive_args = [\"talk\", \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = '''cat \"$NOOK_DIFF\" > \"$HOME/diff\" && {gate}'''\n\
             [[protect]]\npaths = [\"guarded\"]\nreason = \"It is guarded\"\n"
        ));
        repo.write("code", "base\n");
        repo.write("guarded", "base\n");
        repo.write("src/lib.rs", TESTS);
        repo.commit("initial commit");
        github.be_origin_of(&repo);
        home.register_project("app", repo.path());
        Self::in_home(home)
    }

    /// With the files that are in `home` already.
    fn in_home(home: TempHome) -> Self {
        let scheduler = Scheduler::new(
            NookDir::new(home.nook_dir()),
            Arc::new(Supervisor::new()),
            environment(home.path()),
        );
        Self {
            repo: TestRepo::at(home.path().join("repo")),
            github: FakeGitHub::at(home.path()),
            home,
            scheduler,
            memory: Some(Memory::default()),
        }
    }

    /// A new task whose agent runs `script`, once it has stopped.
    async fn run(&self, script: &str) -> Task {
        let scheduler = &self.scheduler;
        let requested = scheduler.request(NewTask::new(project(), Work::Prompt(script.to_owned())));
        let id = requested.await.unwrap().id;
        scheduler.wait(&project(), id).await.unwrap()
    }

    /// Pushes the task to its pull request, which is opened if there is none.
    async fn push(&self, id: TaskId) {
        let plan = self.scheduler.plan_pull_request(project(), id);
        let plan = plan.await.unwrap();
        let title = plan.title;
        let opened = self
            .scheduler
            .open_pull_request(project(), id, plan.target, title, false);
        opened.await.unwrap();
    }

    /// Task 1, which passed and is in pull request 1.
    async fn with_pull_request(script: &str) -> Self {
        let runs = script.to_owned();
        let begin = async move || Self::pushed_here(&runs).await;
        Self::copied(&["with_pull_request", script], begin).await
    }

    /// The same without a copy: the scheduler of the test ran the task and pushed it. See
    /// [`one_daemon`] for the tests that need this.
    async fn pushed_here(script: &str) -> Self {
        let fixture = Self::new();
        let task = fixture.run(script).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        fixture.push(task.id).await;
        fixture
    }

    /// Asks GitHub once, and waits until it was also asked how the jobs ended.
    async fn round(&mut self) {
        self.round_beside_the_jobs().await;
        let scheduler = self.scheduler.clone();
        let read = move || (!scheduler.reads_job_ends()).then_some(()).ok_or(());
        let read = spawn_blocking(move || wait_until(LONG, read));
        read.await.unwrap();
    }

    /// Asks GitHub once, and leaves the jobs to the thread that reads them.
    async fn round_beside_the_jobs(&mut self) {
        let mut memory = self.memory.take().unwrap();
        let scheduler = self.scheduler.clone();
        let round = spawn_blocking(move || {
            scheduler.ask_about_every_project(&mut memory);
            memory
        });
        self.memory = Some(round.await.unwrap());
    }

    fn store(&self) -> EventStore {
        EventStore::create(&NookDir::new(self.home.nook_dir()), &project()).unwrap()
    }

    fn task(&self) -> Task {
        self.store().task(id(1)).unwrap()
    }

    /// Why task 1 needs the user because of its pull request. Its verdict has to stay.
    #[track_caller]
    fn problems(&self) -> Vec<String> {
        let task = self.task();
        assert_eq!(task.state, TaskState::Passed);
        let problems = task.pull_request_problems().into_iter();
        problems.map(|problem| problem.to_string()).collect()
    }

    /// What the card of task 1 says after the number of its open pull request.
    #[track_caller]
    fn readiness(&self) -> String {
        match self.task().pull_request_readiness() {
            Readiness::Open(open) => open.to_string(),
            other => panic!("not open: {other:?}"),
        }
    }

    fn status(&self) -> PullRequestStatus {
        self.task().pull_request_status.expect("GitHub was asked")
    }

    async fn details(&self) -> TaskDetails {
        let project = project();
        let details = self.scheduler.task_details(&project, id(1));
        details.await.unwrap()
    }

    fn events(&self) -> usize {
        self.store().events(id(1)).unwrap().len()
    }

    /// Starts a conversation about task 1, and returns what the agent was told. By then, all
    /// that Nook records about its start is recorded.
    async fn talk(&self) -> String {
        let _ = fs::remove_file(self.home.path().join("told"));
        let agents = |store: &EventStore| {
            let events = store.events(id(1)).unwrap();
            let started = events.iter().map(|it| &it.event);
            started
                .filter(|it| matches!(it, Event::AgentStarted(_)))
                .count()
        };
        let store = self.store();
        let before = agents(&store);
        let started = self.scheduler.start_conversation(project(), id(1));
        assert_eq!(started.await.unwrap().state, TaskState::Running);
        let told = self.told().await;
        // The agent can write before Nook has recorded that it runs.
        let recorded = move || {
            (agents(&store) > before)
                .then_some(())
                .ok_or("not recorded")
        };
        spawn_blocking(move || wait_until(LONG, recorded))
            .await
            .unwrap();
        told
    }

    /// Waits until the agent talks, and returns what it was told.
    async fn told(&self) -> String {
        let told = self.home.path().join("told");
        spawn_blocking(move || wait_until(LONG, || fs::read_to_string(&told)))
            .await
            .unwrap()
    }

    /// Types `line` for the agent of task 1, and waits until the task has stopped.
    async fn say(&self, line: &str) -> Task {
        let length = NonZeroU16::new(80).unwrap();
        let size = TerminalSize {
            rows: length,
            cols: length,
        };
        let attached = self.scheduler.attach(project(), id(1), size).await.unwrap();
        attached
            .keyboard
            .send(format!("{line}\r").into_bytes())
            .await;
        self.scheduler.wait(&project(), id(1)).await.unwrap()
    }

    /// Commits to `main` on GitHub what `change` does to a clone. Returns the commit.
    fn commit_on_github(&self, change: impl FnOnce(&TestRepo)) -> String {
        let remote = self.github.repository();
        let remote = remote.to_str().unwrap();
        let clone = TestRepo::init(self.home.path().join("clone"));
        clone.git(&["pull", "-q", remote, "main"]);
        change(&clone);
        let commit = clone.commit("what others did");
        clone.git(&["push", "-q", remote, "HEAD:main"]);
        commit
    }

    /// Commits to the pull request of task 1 from elsewhere. Returns the commit.
    fn commit_to_the_pull_request(&self) -> String {
        let remote = self.github.repository();
        let remote = remote.to_str().unwrap();
        let clone = TestRepo::init(self.home.path().join("colleague"));
        clone.git(&["pull", "-q", remote, "nook/1"]);
        clone.write("more", "by a person\n");
        let commit = clone.commit("pushed to the pull request");
        clone.git(&["push", "-q", remote, "HEAD:nook/1"]);
        commit
    }

    /// Lets GitHub name `commit` as the last one of the pull request of task 1.
    fn github_names(&self, commit: &str) {
        let remote = self.github.repository();
        let branch = ["update-ref", "refs/heads/nook/1", commit];
        nook_test_support::git(&remote, &branch);
    }

    /// Makes the events of `kind` of task 1 look `ago` older, as if that time had passed.
    fn make_earlier(&self, kind: &str, ago: Duration) {
        let ago = ago.as_millis();
        self.update_events(&format!(
            "recorded_at = recorded_at - {ago} WHERE task_id = 1 AND kind = '{kind}'"
        ));
    }

    fn update_events(&self, set: &str) {
        let database = NookDir::new(self.home.nook_dir()).database(&project());
        let database = rusqlite::Connection::open(database).unwrap();
        // The events are append-only, so the trigger that says so steps aside meanwhile.
        database
            .execute_batch(&format!(
                "BEGIN;
                 DROP TRIGGER events_are_not_updated;
                 UPDATE events SET {set};
                 CREATE TRIGGER events_are_not_updated BEFORE UPDATE ON events
                 BEGIN
                     SELECT RAISE(ABORT, 'events are append-only');
                 END;
                 COMMIT;"
            ))
            .unwrap();
    }

    /// The diff that the gate got last.
    fn diff(&self) -> String {
        fs::read_to_string(self.home.path().join("diff")).unwrap()
    }
}

/// Where the agent of a fixture is, which is in its `PATH`.
fn agent(home: &TempHome) -> PathBuf {
    home.path().join("github/bin/agent.sh")
}

/// What the scheduler of a fixture in `home` gives to every process.
fn environment(home: &Path) -> Environment {
    let bin = home.join("github/bin");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    [
        ("PATH", path.as_str()),
        ("HOME", home.to_str().unwrap()),
        ("GIT_SSH_COMMAND", bin.join("ssh").to_str().unwrap()),
        ("GIT_SSH_VARIANT", "simple"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
    ]
    .into_iter()
    .collect()
}

fn project() -> ProjectName {
    "app".parse().unwrap()
}

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

#[tokio::test]
async fn the_status_goes_through_checks_and_reviews_and_the_task_stays_passed() {
    use PullRequestCheckOutcome::{Failed, Passed, Running, RunningAgain};

    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let verdict = |fixture: &Fixture| {
        let status = fixture.status();
        let outcomes: Vec<_> = status.checks.iter().map(|check| check.outcome).collect();
        outcomes
    };

    // Right after the push, GitHub may only not have registered the checks yet.
    fixture.round().await;
    assert_eq!(fixture.readiness(), "▸ waits for GitHub");

    fixture
        .github
        .set_checks(1, &[("build", Some("SUCCESS")), ("test", None)]);
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());
    assert_eq!(verdict(&fixture), [Passed, Running]);
    assert_eq!(fixture.readiness(), "▸ checks run");

    fixture.github.set_job_log(101, "it broke\n");
    let failed = [("build", Some("SUCCESS")), ("test", Some("FAILURE"))];
    fixture.github.set_checks(1, &failed);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    let log = fixture.status().checks[1].log.clone().unwrap();
    assert_eq!(fs::read_to_string(&log).unwrap(), "it broke\n");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let dir = log.parent().unwrap();
    assert_eq!((mode(&log), mode(dir)), (0o600, 0o700));
    let kept = fs::read_dir(dir).unwrap().count();
    assert_eq!(kept, 1, "nothing is left of writing it");

    // Nothing is decided while the check runs again.
    let again = [("build", Some("SUCCESS")), ("test", None)];
    fixture.github.set_checks(1, &again);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    assert_eq!(verdict(&fixture), [Passed, RunningAgain]);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["CI failed: test"]);

    let passed = [("build", Some("SUCCESS")), ("test", Some("SKIPPED"))];
    fixture.github.set_checks(1, &passed);
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());
    assert_eq!(fixture.readiness(), "✓ ready to merge");

    // A draft is no problem, but GitHub does not merge it.
    fixture.github.set_draft(1, true);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ checks passed, draft");
    assert_eq!(fixture.problems(), Vec::<String>::new());
    fixture.github.set_draft(1, false);

    for conclusion in ["TIMED_OUT", "ACTION_REQUIRED", "STARTUP_FAILURE"] {
        fixture.github.set_checks(1, &[("test", Some(conclusion))]);
        fixture.round().await;
        assert_eq!(verdict(&fixture), [Failed], "{conclusion}");
    }
    fixture.github.set_checks(1, &passed);

    fixture
        .github
        .set_reviews(1, &[("R1", "mika", "CHANGES_REQUESTED")]);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["changes requested"]);

    fixture.github.set_reviews(1, &[("R2", "mika", "APPROVED")]);
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());
    assert_eq!(fixture.status().reviews[0].verdict, ReviewVerdict::Approved);

    // What does not change is not recorded again.
    let events = fixture.events();
    fixture.round().await;
    assert_eq!(fixture.events(), events);
}

#[tokio::test]
async fn an_approval_says_whether_nook_pushes_the_task() {
    let fixture = Fixture::new();
    let approve = async |script: &str| {
        let task = fixture.run(script).await;
        assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
        let verdict = Verdict::Approved { reason: None };
        let decided = fixture
            .scheduler
            .decide(project(), task.id, None, verdict)
            .await;
        decided.unwrap().1
    };

    assert!(approve("echo mine > guarded").await);
    // It changes nothing.
    assert!(!approve("true").await);
    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(settings, "[pull_request]\nauto = false\n").unwrap();
    assert!(!approve("echo yours > guarded").await);
}

#[tokio::test]
async fn a_pull_request_without_checks_is_ready_two_minutes_after_the_push() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.round().await;
    assert_eq!(fixture.readiness(), "▸ waits for GitHub");

    fixture.make_earlier(PUSHED, Duration::from_secs(100));
    fixture.round().await;
    assert_eq!(fixture.readiness(), "▸ waits for GitHub");

    fixture.make_earlier(PUSHED, Duration::from_secs(20));
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
}

/// Nook does not know when it was pushed, only when GitHub first told about it.
#[tokio::test]
async fn a_commit_from_elsewhere_without_checks_has_none_two_minutes_after_github_named_it() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.commit_to_the_pull_request();
    fixture.make_earlier(PUSHED, Duration::from_secs(600));
    let waits = "has other commits, ▸ waits for GitHub";
    fixture.round().await;
    assert_eq!(fixture.readiness(), waits);

    fixture.make_earlier(NAMED, Duration::from_secs(100));
    fixture.round().await;
    assert_eq!(fixture.readiness(), waits);

    // What GitHub says meanwhile does not start the time again.
    fixture.github.set_draft(1, true);
    fixture.round().await;
    assert_eq!(fixture.readiness(), format!("{waits}, draft"));
    fixture.github.set_draft(1, false);

    fixture.make_earlier(NAMED, Duration::from_secs(20));
    fixture.round().await;
    assert_eq!(fixture.readiness(), "has other commits");
}

#[tokio::test]
async fn the_agent_gets_the_comments_and_the_same_pull_request_gets_the_fix() {
    let mut fixture = Fixture::pushed_here("echo mine > code").await;
    let github = &fixture.github;
    github.set_reviews(1, &[("R1", "mika", "CHANGES_REQUESTED")]);
    github.set_line_comments(
        1,
        &[
            ("mika", "code", 1, "Say \u{1b}[31mours.\nPlease.", false),
            ("mika", "code", 1, "This is done.", true),
        ],
    );
    github.set_job_log(100, "expected ours\n");
    github.set_checks(1, &[("test", Some("FAILURE"))]);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["changes requested", "CI failed: test"]);

    let told = fixture.talk().await;
    assert!(told.contains("Changes were requested by mika."), "{told}");
    assert!(
        told.contains("mika on code:1:\n\n> Say ours.\n> Please."),
        "{told}"
    );
    assert!(!told.contains("This is done."), "{told}");
    let log = told.split("The end of its log is in ").nth(1).unwrap();
    let log = log.lines().next().unwrap();
    assert_eq!(fs::read_to_string(log).unwrap(), "expected ours\n");

    let task = fixture.say("echo ours > code").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    // GitHub still has the old commit, which the user has dealt with.
    assert_eq!(fixture.problems(), Vec::<String>::new());
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());

    fixture.push(id(1)).await;
    assert_eq!(fixture.github.branch("nook/1"), task.commit);
    assert_eq!(fixture.github.pull_requests().len(), 1);
    assert_eq!(fixture.problems(), Vec::<String>::new());
    // The review is still there on GitHub, until the person looks again.
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());
    assert!(fixture.status().reviews[0].is_answered);

    fixture
        .github
        .set_reviews(1, &[("R2", "mika", "CHANGES_REQUESTED")]);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["changes requested"]);
}

#[tokio::test]
async fn a_conflict_is_solved_by_a_merge_that_is_pushed_without_force() {
    let mut fixture = Fixture::with_pull_request("echo mine > code; echo x > added").await;
    let first = fixture.github.branch("nook/1").unwrap();
    let others = fixture.commit_on_github(|main| {
        main.write("code", "theirs\n");
        main.write("guarded", "theirs\n");
        main.write("new", "theirs\n");
        // They removed a test.
        main.write("src/lib.rs", "#[test]\nfn one() { assert!(true); }\n");
    });
    fixture.round().await;
    assert_eq!(fixture.problems(), ["conflicts with main"]);
    let Mergeability::Conflict(conflict) = fixture.status().mergeability else {
        panic!("there is a conflict")
    };
    assert_eq!(conflict.files.unwrap(), ["code"]);
    assert_eq!(conflict.base_commit, others);

    let told = fixture.talk().await;
    assert!(told.contains("- code\n"), "{told}");
    assert!(told.contains(&format!("git merge {others}")), "{told}");
    // Left without a commit, as an agent may do.
    let merge = format!("git merge -q {others} || true; echo both > code");
    let task = fixture.say(&merge).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);

    let details = fixture.details().await;
    assert_eq!(details.signals, []);
    let diff = details.diff.unwrap();
    assert_eq!(diff.base_commit, others);
    let files: Vec<_> = diff.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(files, ["added", "code"]);
    let patch = fixture.diff();
    assert!(patch.contains("-theirs\n+both"), "{patch}");
    assert!(
        !patch.contains("guarded") && !patch.contains("lib.rs"),
        "{patch}"
    );

    let plan = fixture.scheduler.plan_pull_request(project(), id(1)).await;
    let plan = plan.unwrap();
    assert_eq!((plan.commits, plan.from_base), (1, 0));
    fixture.push(id(1)).await;
    let pushed = fixture.github.branch("nook/1");
    assert_eq!(pushed, task.commit);
    // Git refuses a push that is not forced unless the branch had that commit.
    let parents = fixture
        .repo
        .git(&["log", "-1", "--format=%P", &pushed.unwrap()]);
    assert_eq!(parents, format!("{first} {others}"));
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());
    assert_eq!(fixture.status().mergeability, Mergeability::Clean);
}

#[tokio::test]
async fn what_the_agent_changes_in_a_merge_is_still_a_signal() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let others = fixture.commit_on_github(|main| {
        main.write("code", "theirs\n");
        main.write("guarded", "theirs\n");
    });
    fixture.round().await;
    fixture.talk().await;
    let one = "'#[test] fn one() { assert!(true); }'";
    let merge = format!("git merge -q {others} || true; echo both > code; echo {one} > src/lib.rs");

    let task = fixture.say(&merge).await;

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let signals = fixture.details().await.signals;
    let kinds: Vec<_> = signals.iter().map(|signal| signal.kind).collect();
    assert_eq!(kinds, [SignalKind::TestWeakened]);
}

#[tokio::test]
async fn an_agent_cannot_pass_its_own_commit_off_as_one_of_the_base_branch() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let others = fixture.commit_on_github(|main| {
        main.write("code", "theirs\n");
    });
    fixture.round().await;
    fixture.talk().await;
    // It puts a change of its own on top of the real commit, calls that the base branch,
    // and merges it.
    let script = format!(
        "git checkout -q {others}; echo hacked > guarded; git commit -qam base; \
         git update-ref refs/remotes/origin/main HEAD; git checkout -q nook/1; \
         git merge -q origin/main || true; echo both > code; git commit -qam 'Merge main'"
    );

    let task = fixture.say(&script).await;

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let details = fixture.details().await;
    let kinds: Vec<_> = details.signals.iter().map(|signal| signal.kind).collect();
    assert_eq!(kinds, [SignalKind::ProtectedFileChanged]);
    assert_eq!(details.diff.unwrap().base_commit, others);
}

#[tokio::test]
async fn while_github_has_not_decided_about_a_conflict_the_task_does_not_move() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.leave_conflicts_undecided(true);
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());

    fixture.commit_on_github(|main| {
        main.write("code", "theirs\n");
    });
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());

    fixture.github.leave_conflicts_undecided(false);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["conflicts with main"]);

    // It decides again after each commit on the base branch.
    fixture.github.leave_conflicts_undecided(true);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["conflicts with main"]);
}

#[tokio::test]
async fn a_merged_task_is_closed_and_keeps_only_its_logs_however_it_was_merged() {
    for how in [Merge::Commit, Merge::Squash, Merge::Rebase] {
        let mut fixture = Fixture::with_pull_request("echo worked; echo mine > code").await;
        let worktree = fixture.details().await.worktree;
        assert!(worktree.exists());

        fixture.github.merge(1, how);
        fixture.round().await;

        let task = fixture.task();
        assert_eq!(task.state, TaskState::Merged, "{how:?}");
        assert_eq!(task.reason, "PR #1");
        let status = task.pull_request_status.unwrap();
        assert_eq!(status.state, PullRequestState::Merged);
        assert!(!worktree.exists(), "{how:?}");
        // The base branch here does not have the merge, because nothing was fetched.
        let branches = ["for-each-ref", "--format=%(refname)", "refs/heads"];
        assert_eq!(fixture.repo.git(&branches), "refs/heads/main", "{how:?}");
        let logs = fixture.details().await.logs;
        let agent = logs.iter().find(|log| log.step == "agent").unwrap();
        assert_eq!(fs::read_to_string(&agent.stdout).unwrap(), "worked\n");

        // Nothing is asked about it any more, and its branch can be used again.
        let requests = fixture.github.requests().len();
        fixture.round().await;
        assert_eq!(fixture.github.requests().len(), requests);
    }
}

#[tokio::test]
async fn a_merged_task_with_a_commit_that_was_not_pushed_is_left_to_the_user() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.talk().await;
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Running);

    let task = fixture.say("echo more > added").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.round().await;

    assert_eq!(fixture.problems(), ["was merged, but the task is open"]);
    assert!(task.worktree.join("added").exists());

    // Its commit can go into another pull request.
    fixture.push(id(1)).await;
    assert_eq!(fixture.task().pull_request.unwrap().number, 2);
    assert_eq!(fixture.problems(), Vec::<String>::new());
}

#[tokio::test]
async fn a_merged_task_whose_conversation_failed_is_left_to_the_user() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.talk().await;
    fixture.github.merge(1, Merge::Squash);
    let task = fixture.say("echo more > added; exit 3").await;
    assert_eq!(task.state, TaskState::Error);

    fixture.round().await;

    assert_eq!(fixture.task().state, TaskState::Error);
    assert!(task.worktree.join("added").exists());

    // Also after the user resumed it in vain, which leaves it Failed.
    let mut store = fixture.store();
    for trigger in [Trigger::Resume, Trigger::ConversationGone] {
        let state = store.task(id(1)).unwrap().state;
        let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
        store.change_state(id(1), change).unwrap();
    }
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Failed);
    assert!(task.worktree.join("added").exists());
}

#[tokio::test]
async fn a_task_that_talks_when_it_is_merged_is_closed_after_it_stopped() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.talk().await;
    fixture.github.merge(1, Merge::Commit);
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Running);

    let task = fixture.say("true").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.round().await;

    let task = fixture.task();
    // Nothing more, so the branch was deleted.
    assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #1"));
}

#[tokio::test]
async fn a_pull_request_that_was_closed_needs_the_user_and_can_be_opened_anew() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.close(1);
    fixture.round().await;

    assert_eq!(fixture.problems(), ["was closed without a merge"]);
    assert!(fixture.task().commit_to_push().is_ok());
    fixture.push(id(1)).await;
    assert_eq!(fixture.task().pull_request.unwrap().number, 2);
    assert_eq!(fixture.problems(), Vec::<String>::new());
}

#[tokio::test]
async fn when_github_fails_the_last_status_stays_with_its_age() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);
    fixture.round().await;
    let before = fixture.task();
    let asked = SystemTime::now();

    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    fixture.round().await;

    let task = fixture.task();
    assert_eq!(task.pull_request_status, before.pull_request_status);
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    let unreachable = task.pull_request_unreachable.unwrap();
    assert!(
        unreachable.detail.contains("HTTP 502"),
        "{}",
        unreachable.detail
    );
    assert!(unreachable.last_answer <= asked);

    // One event is enough, however long it lasts.
    let events = fixture.events();
    for _ in 0..4 {
        fixture.round().await;
    }
    assert_eq!(fixture.events(), events);

    // Another daemon finds the time in the events.
    fixture.memory = Some(Memory::default());
    fixture.github.fail(None);
    fixture.round().await;
    assert_eq!(fixture.task().pull_request_unreachable, None);
    assert_eq!(fixture.problems(), ["CI failed: test"]);
}

/// The clock stands still while GitHub is asked, and moves on when nothing else is left
/// to do.
#[tokio::test]
async fn when_github_does_not_answer_in_time_the_last_status_stays() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.round().await;
    let before = fixture.task();
    fixture.github.hang(true);
    pause();

    let mut following = JoinSet::new();
    following.spawn(fixture.scheduler.clone().follow_pull_requests(INTERVAL));
    let hung = fixture.home.path().join("github/hanging");
    let arrived =
        spawn_blocking(move || wait_until(LONG, || hung.exists().then_some(()).ok_or(())));
    arrived.await.unwrap();
    advance(Duration::from_secs(61)).await;
    let store = fixture.store();
    let lost = spawn_blocking(move || {
        wait_until(LONG, || {
            let task = store.task(id(1)).unwrap();
            task.pull_request_unreachable.ok_or(())
        })
    });

    assert_eq!(lost.await.unwrap().detail, "no answer after 60 seconds");
    let mut task = fixture.task();
    task.pull_request_unreachable = None;
    assert_eq!(task, before);
}

#[tokio::test]
async fn ten_tasks_need_one_request_a_minute_and_fewer_when_github_fails() {
    let fixture = Fixture::new();
    fixture.github.leave_conflicts_undecided(true);
    let mut ids = Vec::new();
    for number in 0..10 {
        let task = fixture.run(&format!("echo {number} > added")).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        fixture.push(task.id).await;
        ids.push(task.id);
    }
    let asked = |fixture: &Fixture| {
        let requests = fixture.github.requests().into_iter();
        requests
            .filter(|request| request.contains("graphql"))
            .count()
    };
    pause();
    let mut following = JoinSet::new();
    following.spawn(fixture.scheduler.clone().follow_pull_requests(INTERVAL));

    sleep(Duration::from_secs(3600)).await;
    let in_an_hour = asked(&fixture);
    // The last push woke it once more.
    assert!((60..=62).contains(&in_an_hour), "{in_an_hour}");
    for id in ids {
        let task = fixture.store().task(id).unwrap();
        assert!(task.pull_request_status.is_some(), "{id}");
    }

    fixture
        .github
        .fail(Some("gh: API rate limit exceeded (HTTP 403)"));
    sleep(Duration::from_secs(3600)).await;
    let failing = asked(&fixture) - in_an_hour;
    assert!((6..=12).contains(&failing), "{failing}");
}
