//! Detecting refs that change while an agent runs (#34), with shell scripts as
//! fake agents that the scheduler runs in real repositories.
//! They protect `docs/security-model.md#what-nook-protects`,
//! "A changed branch or tag needs a person." and
//! "Commits in another worktree do not need a person."

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskState};
use nook_core::repository::project::ProjectName;
use nook_core::run::worktree::{self, Outcome};
use nook_core::service::scheduler::{NewTask, Scheduler, Work};
use nook_core::system::environment::Environment;
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_protocol::event::{Event, RefChange, SignalKind, Subject, Verdict};
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, git, waiter};

const LONG: Duration = Duration::from_secs(60);

/// A `nook.toml` with two slots whose only gate runs `gate`.
fn config(gate: &str) -> String {
    config_with_slots(2, gate)
}

fn config_with_slots(slots: usize, gate: &str) -> String {
    format!(
        "max_parallel = {slots}\n\
         [[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", 'exec \"$(echo \"$1\" | head -n 1)\"', \"agent\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"{gate}\"\n"
    )
}

/// The project `app`, with two slots unless a test asks for another number. The
/// first line of the prompt of a task is the path of the script that its agent runs.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    project: ProjectName,
    store: EventStore,
    scheduler: Scheduler,
}

impl Fixture {
    fn new() -> Self {
        Self::with_gate("true")
    }

    /// `command` is that of the only gate.
    fn with_gate(command: &str) -> Self {
        Self::with_config(&config(command))
    }

    fn with_slots(slots: usize) -> Self {
        Self::with_config(&config_with_slots(slots, "true"))
    }

    fn with_config(config: &str) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(config);
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let store = EventStore::create(&nook, &project).unwrap();
        let path = std::env::var("PATH").unwrap();
        let environment: Environment = [("PATH", path)].into_iter().collect();
        let scheduler = Scheduler::new(
            nook,
            Arc::new(Supervisor::with_program(waiter())),
            environment,
        );
        Self {
            home,
            repo,
            project,
            store,
            scheduler,
        }
    }

    /// Starts a task that runs `agent`, whose script is kept in `name`.
    async fn start(&self, name: &str, agent: FakeAgent) -> Task {
        self.start_on(None, name, agent).await
    }

    /// Like [`start`](Self::start), with the name of the branch.
    async fn start_on(&self, branch: Option<&str>, name: &str, agent: FakeAgent) -> Task {
        let branch = branch.map(str::to_owned);
        let dir = self.home.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        let prompt = agent.write_to(&dir).path().to_str().unwrap().to_owned();
        self.scheduler
            .request(NewTask {
                branch,
                ..NewTask::new(self.project.clone(), Work::Prompt(prompt))
            })
            .await
            .unwrap()
    }

    async fn wait_for(&self, task: &Task, expected: TaskState) -> Task {
        let wait = async {
            while self.store.task(task.id).unwrap().state != expected {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let in_time = tokio::time::timeout(LONG, wait).await.is_ok();
        let task = self.store.task(task.id).unwrap();
        assert!(in_time, "expected {expected:?}, last saw {task:?}");
        task
    }

    /// Waits until `task` has ended in any state, so that a wrong one fails the test
    /// at once.
    async fn wait_for_end(&self, task: &Task) -> Task {
        let end = self.scheduler.wait(&self.project, task.id);
        let ended = tokio::time::timeout(LONG, end).await;
        ended.expect("the task ends").unwrap()
    }

    /// Runs `agent` in a task that must end in `expected`.
    async fn run(&self, agent: FakeAgent, expected: TaskState) -> Task {
        let task = self.start("agent", agent).await;
        self.wait_for(&task, expected).await
    }

    /// The ref changes recorded for `task`.
    fn changes(&self, task: &Task) -> Vec<RefChange> {
        let events = self.store.events(task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::RefsChanged(changed) => Some(changed.changes),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// What the signals of `task` about refs name.
    fn signals(&self, task: &Task) -> Vec<RefChange> {
        let events = self.store.events(task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::SignalsFound(found) => Some(found.signals),
                _ => None,
            })
            .flatten()
            .filter(|signal| signal.kind == SignalKind::RefChanged)
            .flat_map(|signal| match signal.subject {
                Some(Subject::Ref { name, old, new }) => vec![RefChange { name, old, new }],
                Some(Subject::Refs { refs }) => refs,
                subject => panic!("expected refs: {subject:?}"),
            })
            .collect()
    }

    /// Checks that `task` needs review because of exactly one changed ref, that
    /// its reason names the ref with both values, and that its check ran.
    fn assert_changed(&self, task: &Task, name: &str, old: Option<&str>, new: Option<&str>) {
        let change = RefChange {
            name: name.to_owned(),
            old: old.map(str::to_owned),
            new: new.map(str::to_owned),
        };
        assert_eq!(self.changes(task), std::slice::from_ref(&change));
        assert_eq!(self.signals(task), [change]);
        assert_eq!(task.state, TaskState::NeedsReview);
        for part in [Some(name), old, new].into_iter().flatten() {
            assert!(task.reason.contains(part), "{part}: {}", task.reason);
        }
        assert_eq!(self.check_results(task), 1);
    }

    fn check_results(&self, task: &Task) -> usize {
        let events = self.store.events(task.id).unwrap();
        events
            .iter()
            .filter(|recorded| matches!(recorded.event, Event::CheckResult(_)))
            .count()
    }

    fn gate(&self) -> Gate {
        Gate(self.home.path().join("gate"))
    }
}

/// A file that an agent waits for. It is created at the latest when the test
/// ends, even by a panic.
struct Gate(PathBuf);

impl Gate {
    fn step(&self) -> Step {
        Step::WaitForFile(self.0.clone())
    }

    fn open(&self) {
        std::fs::write(&self.0, "").unwrap();
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.0, "");
    }
}

/// An agent that commits a file to its own branch.
fn committing() -> FakeAgent {
    FakeAgent::new()
        .write("added", "x\n")
        .commit("by the agent")
}

fn head(worktree: &Path) -> String {
    git(worktree, &["rev-parse", "HEAD"])
}

#[tokio::test]
async fn an_agent_that_moves_main_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let agent = committing().step(Step::git(&["update-ref", "refs/heads/main", "HEAD"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let new = head(&task.worktree);
    assert_ne!(old, new);
    fixture.assert_changed(&task, "refs/heads/main", Some(&old), Some(&new));
}

#[tokio::test]
async fn what_the_agent_left_is_committed_even_if_main_moved() {
    let fixture = Fixture::with_gate("test -e left");
    let agent = committing()
        .step(Step::git(&["update-ref", "refs/heads/main", "HEAD"]))
        .write("left", "x\n");

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let left = format!("{}:left", task.branch);
    assert_eq!(fixture.repo.git(&["show", &left]), "x");
}

#[tokio::test]
async fn a_failing_check_fails_the_task_also_if_main_moved() {
    let fixture = Fixture::with_gate("false");
    let agent = committing().step(Step::git(&["update-ref", "refs/heads/main", "HEAD"]));

    let task = fixture.run(agent, TaskState::Failed).await;

    assert_eq!(fixture.changes(&task)[0].name, "refs/heads/main");
    assert_eq!(fixture.signals(&task), []);
}

#[tokio::test]
async fn a_created_tag_and_a_moved_branch_are_both_named() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    fixture.repo.git(&["branch", "other"]);
    let agent = committing()
        .step(Step::git(&["tag", "v1"]))
        .step(Step::git(&["update-ref", "refs/heads/other", "HEAD"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let new = head(&task.worktree);
    let change = |name: &str, old: Option<&String>| RefChange {
        name: name.to_owned(),
        old: old.cloned(),
        new: Some(new.clone()),
    };
    assert_eq!(
        fixture.signals(&task),
        [
            change("refs/heads/other", Some(&old)),
            change("refs/tags/v1", None),
        ]
    );
}

#[tokio::test]
async fn weaker_checks_that_the_agent_commits_to_main_do_not_reach_its_task() {
    let fixture = Fixture::with_gate("false");
    let agent = FakeAgent::new()
        .write("nook.toml", &config("true"))
        .commit("weaker")
        .step(Step::git(&["update-ref", "refs/heads/main", "HEAD"]))
        .step(Step::git(&["reset", "--quiet", "--hard", "HEAD~1"]))
        .write("added", "x\n");

    let task = fixture.run(agent, TaskState::Failed).await;

    assert_eq!(fixture.changes(&task)[0].name, "refs/heads/main");
    let main = fixture.repo.git(&["show", "refs/heads/main:nook.toml"]);
    assert_eq!(main, config("true").trim_end());
}

#[tokio::test]
async fn an_agent_that_creates_a_branch_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let commit = fixture.repo.head();
    let agent = FakeAgent::new().step(Step::git(&["branch", "other"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    fixture.assert_changed(&task, "refs/heads/other", None, Some(&commit));
}

#[tokio::test]
async fn an_agent_that_deletes_a_branch_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let commit = fixture.repo.head();
    fixture.repo.git(&["branch", "other"]);
    let agent = FakeAgent::new().step(Step::git(&["branch", "--quiet", "-D", "other"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    fixture.assert_changed(&task, "refs/heads/other", Some(&commit), None);
}

#[tokio::test]
async fn an_agent_that_creates_a_tag_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let commit = fixture.repo.head();
    let agent = FakeAgent::new().step(Step::git(&["tag", "v1"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    fixture.assert_changed(&task, "refs/tags/v1", None, Some(&commit));
}

#[tokio::test]
async fn an_agent_that_moves_a_tag_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    fixture.repo.git(&["tag", "v1"]);
    let agent = committing().step(Step::git(&["tag", "--force", "v1"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let new = head(&task.worktree);
    fixture.assert_changed(&task, "refs/tags/v1", Some(&old), Some(&new));
}

/// The alias holds the same commit as before, but would follow the task branch
/// when nook commits to it.
#[tokio::test]
async fn an_agent_that_makes_main_an_alias_of_its_branch_makes_the_task_an_error() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let agent = FakeAgent::new()
        .step(Step::git(&[
            "symbolic-ref",
            "refs/heads/main",
            "refs/heads/nook/1",
        ]))
        .write("added", "x\n");

    let task = fixture.run(agent, TaskState::Error).await;

    let alias = format!("refs/heads/main moved from {old} to ref: refs/heads/nook/1");
    assert!(task.reason.contains(&alias), "{}", task.reason);
    assert_eq!(fixture.check_results(&task), 0);
    assert_eq!(fixture.repo.git(&["rev-parse", "refs/heads/main"]), old);
}

/// The reverse alias: the commit that nook makes would move `main`.
#[tokio::test]
async fn an_agent_that_makes_its_branch_an_alias_of_main_cannot_move_main() {
    let fixture = Fixture::new();
    let main = fixture.repo.head();
    let agent = FakeAgent::new()
        .step(Step::git(&[
            "symbolic-ref",
            "refs/heads/nook/1",
            "refs/heads/main",
        ]))
        .write("added", "x\n");

    fixture.run(agent, TaskState::Error).await;

    assert_eq!(fixture.repo.git(&["rev-parse", "refs/heads/main"]), main);
}

#[tokio::test]
async fn an_agent_that_commits_only_to_its_branch_goes_on_to_the_checks() {
    let fixture = Fixture::new();

    let task = fixture.run(committing(), TaskState::Passed).await;

    assert_eq!(fixture.changes(&task), []);
    assert_eq!(fixture.check_results(&task), 1);
}

#[tokio::test]
async fn a_branch_moved_from_outside_the_agent_is_reported_the_same_way() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let gate = fixture.gate();
    let task = fixture
        .start("agent", FakeAgent::new().step(gate.step()))
        .await;
    fixture.wait_for(&task, TaskState::Running).await;

    fixture.repo.write("by-a-human", "x\n");
    let new = fixture.repo.commit("by a human");
    gate.open();

    let task = fixture.wait_for(&task, TaskState::NeedsReview).await;
    fixture.assert_changed(&task, "refs/heads/main", Some(&old), Some(&new));
}

#[tokio::test]
async fn a_failed_agent_keeps_its_reason_and_its_ref_changes_are_recorded() {
    let fixture = Fixture::new();
    let agent = FakeAgent::new().step(Step::git(&["tag", "v1"])).exit(7);

    let task = fixture.start("agent", agent).await;
    // The changes are recorded after the state, so wait for them.
    let wait = async {
        while fixture.changes(&task).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(LONG, wait).await.unwrap();

    let task = fixture.store.task(task.id).unwrap();
    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("code 7"), "{}", task.reason);
    assert_eq!(fixture.changes(&task)[0].name, "refs/tags/v1");
}

#[tokio::test]
async fn the_branches_of_tasks_that_run_or_are_cleaned_meanwhile_are_not_reported() {
    let mut fixture = Fixture::new();
    let earlier = fixture.start("earlier", FakeAgent::new()).await;
    fixture.wait_for(&earlier, TaskState::NeedsReview).await;
    let gate = fixture.gate();
    let waiting = fixture
        .start("waiting", committing().step(gate.step()))
        .await;
    fixture.wait_for(&waiting, TaskState::Running).await;

    let parallel = fixture.start("parallel", committing()).await;
    fixture.wait_for(&parallel, TaskState::Passed).await;
    let repo = fixture.repo.path();
    let nook = NookDir::new(fixture.home.nook_dir());
    let lock = nook.project_lock(&fixture.project);
    let (id, index) = (earlier.id, nook.task_index(&fixture.project, earlier.id));
    let cleaned = worktree::clean(&mut fixture.store, &lock, repo, index, id, "main", None);
    let cleaned = cleaned.unwrap();
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    gate.open();

    let waiting = fixture.wait_for(&waiting, TaskState::Passed).await;
    assert_eq!(fixture.changes(&waiting), []);
}

#[tokio::test]
async fn an_agent_that_moves_the_branch_of_a_finished_task_sends_its_task_to_review() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let finished = fixture.start("finished", FakeAgent::new()).await;
    fixture.wait_for(&finished, TaskState::NeedsReview).await;
    let agent = committing().step(Step::git(&["update-ref", "refs/heads/nook/1", "HEAD"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let new = head(&task.worktree);
    fixture.assert_changed(&task, "refs/heads/nook/1", Some(&old), Some(&new));
}

/// A decision runs nothing, so it moves no branch.
#[tokio::test]
async fn a_decision_about_a_task_does_not_hide_that_an_agent_moved_its_branch() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let decided = fixture.start("decided", FakeAgent::new()).await;
    fixture.wait_for(&decided, TaskState::NeedsReview).await;
    let gate = fixture.gate();
    let agent = committing().step(gate.step()).step(Step::git(&[
        "update-ref",
        "refs/heads/nook/1",
        "HEAD",
    ]));
    let task = fixture.start("agent", agent).await;
    fixture.wait_for(&task, TaskState::Running).await;

    let verdict = Verdict::Rejected {
        reason: "not needed".to_owned(),
    };
    let project = fixture.project.clone();
    let decision = fixture.scheduler.decide(project, decided.id, None, verdict);
    assert_eq!(decision.await.unwrap().0.state, TaskState::Failed);
    gate.open();

    let task = fixture.wait_for_end(&task).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let new = head(&task.worktree);
    fixture.assert_changed(&task, "refs/heads/nook/1", Some(&old), Some(&new));
}

#[tokio::test]
async fn an_agent_that_moves_the_branch_of_a_new_queued_task_sends_its_task_to_review() {
    let fixture = Fixture::with_slots(1);
    let old = fixture.repo.head();
    fixture.repo.git(&["branch", "nook/2"]);
    let gate = fixture.gate();
    let agent = committing().step(gate.step()).step(Step::git(&[
        "update-ref",
        "refs/heads/nook/2",
        "HEAD",
    ]));
    let task = fixture.start("agent", agent).await;
    fixture.wait_for(&task, TaskState::Running).await;

    let taken = Some("nook/2");
    let queued = fixture.start_on(taken, "queued", FakeAgent::new()).await;
    assert_eq!(queued.state, TaskState::Queued);
    gate.open();

    let task = fixture.wait_for_end(&task).await;
    let new = head(&task.worktree);
    fixture.assert_changed(&task, "refs/heads/nook/2", Some(&old), Some(&new));
    // It cannot create its branch. Waited for, so that nothing outlives the test.
    fixture.wait_for(&queued, TaskState::Error).await;
}

#[tokio::test]
async fn the_branch_of_a_task_that_ran_again_and_ended_meanwhile_is_not_reported() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let retried = fixture.start("retried", FakeAgent::new().exit(1)).await;
    fixture.wait_for(&retried, TaskState::Error).await;
    // The next run gets a new worktree, which the waiting task does not know.
    let project = fixture.project.clone();
    let dropped = fixture
        .scheduler
        .drop_task(project.clone(), retried.id, None);
    assert_eq!(dropped.await.unwrap().task.state, TaskState::Dropped);
    let _ = committing().write_to(&fixture.home.path().join("retried"));
    let gate = fixture.gate();
    let waiting = fixture
        .start("waiting", committing().step(gate.step()))
        .await;
    fixture.wait_for(&waiting, TaskState::Running).await;

    let retry = fixture.scheduler.retry(project, retried.id, None, None);
    retry.await.unwrap();
    fixture.wait_for(&retried, TaskState::Passed).await;
    let moved = fixture.repo.git(&["rev-parse", "refs/heads/nook/1"]);
    assert_ne!(moved, old);
    gate.open();

    let waiting = fixture.wait_for_end(&waiting).await;
    assert_eq!(waiting.state, TaskState::Passed, "{}", waiting.reason);
    assert_eq!(fixture.changes(&waiting), []);
}

/// It may have run since the other task started, so its branch may have moved.
#[tokio::test]
async fn the_branch_of_a_task_that_is_queued_for_a_retry_is_not_reported() {
    let fixture = Fixture::with_slots(1);
    let retried = fixture.start("retried", FakeAgent::new().exit(1)).await;
    fixture.wait_for(&retried, TaskState::Error).await;
    let gate = fixture.gate();
    let agent = committing().step(gate.step()).step(Step::git(&[
        "update-ref",
        "refs/heads/nook/1",
        "HEAD",
    ]));
    let task = fixture.start("agent", agent).await;
    fixture.wait_for(&task, TaskState::Running).await;

    let project = fixture.project.clone();
    let retry = fixture.scheduler.retry(project, retried.id, None, None);
    assert_eq!(retry.await.unwrap().state, TaskState::Queued);
    gate.open();

    let task = fixture.wait_for_end(&task).await;
    let moved = fixture.repo.git(&["rev-parse", "refs/heads/nook/1"]);
    assert_eq!(moved, head(&task.worktree));
    assert_eq!(fixture.changes(&task), []);
    assert_eq!(task.state, TaskState::Passed);
    // Waited for, so that nothing outlives the test.
    fixture.wait_for(&retried, TaskState::Error).await;
}

/// Checks out the new branch `name` in a worktree of its own.
fn add_worktree(fixture: &Fixture, name: &str) -> PathBuf {
    let path = fixture.home.path().join(name);
    fixture.repo.git(&[
        "worktree",
        "add",
        "--quiet",
        "-b",
        name,
        path.to_str().unwrap(),
    ]);
    path
}

/// Commits to what is checked out in `worktree` and returns the commit.
fn commit_in(worktree: &Path, message: &str) -> String {
    git(
        worktree,
        &["commit", "--quiet", "--allow-empty", "-m", message],
    );
    head(worktree)
}

#[tokio::test]
async fn commits_in_another_worktree_do_not_send_the_task_to_review() {
    let fixture = Fixture::new();
    let other = add_worktree(&fixture, "other");
    let gate = fixture.gate();
    let task = fixture.start("agent", committing().step(gate.step())).await;
    fixture.wait_for(&task, TaskState::Running).await;

    commit_in(&other, "one");
    commit_in(&other, "two");
    gate.open();

    let task = fixture.wait_for(&task, TaskState::Passed).await;
    assert_eq!(fixture.changes(&task), []);
}

#[tokio::test]
async fn commits_in_the_main_worktree_do_not_either_if_it_is_not_on_the_default_branch() {
    let fixture = Fixture::new();
    fixture.repo.git(&["switch", "--quiet", "-c", "feature"]);
    let gate = fixture.gate();
    let task = fixture.start("agent", committing().step(gate.step())).await;
    fixture.wait_for(&task, TaskState::Running).await;

    commit_in(fixture.repo.path(), "by a human");
    gate.open();

    let task = fixture.wait_for(&task, TaskState::Passed).await;
    assert_eq!(fixture.changes(&task), []);
}

#[tokio::test]
async fn an_agent_that_moves_the_branch_of_another_worktree_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    add_worktree(&fixture, "other");
    let agent = committing().step(Step::git(&["update-ref", "refs/heads/other", "HEAD"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let new = head(&task.worktree);
    fixture.assert_changed(&task, "refs/heads/other", Some(&old), Some(&new));
}

#[tokio::test]
async fn an_agent_that_moves_the_branch_of_the_main_worktree_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    fixture.repo.git(&["switch", "--quiet", "-c", "feature"]);
    let agent = committing().step(Step::git(&["update-ref", "refs/heads/feature", "HEAD"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let new = head(&task.worktree);
    fixture.assert_changed(&task, "refs/heads/feature", Some(&old), Some(&new));
}

#[tokio::test]
async fn a_commit_on_top_of_what_the_agent_moved_does_not_hide_it() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let other = add_worktree(&fixture, "other");
    let gate = fixture.gate();
    let moved = fixture.home.path().join("moved");
    let agent = committing()
        .step(Step::git(&["update-ref", "refs/heads/other", "HEAD"]))
        .write(moved.to_str().unwrap(), "")
        .step(gate.step());
    let task = fixture.start("agent", agent).await;
    let wait = async {
        while !moved.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(LONG, wait).await.unwrap();

    let new = commit_in(&other, "by a human");
    gate.open();

    let task = fixture.wait_for(&task, TaskState::NeedsReview).await;
    fixture.assert_changed(&task, "refs/heads/other", Some(&old), Some(&new));
}

#[tokio::test]
async fn an_agent_that_commits_to_another_branch_in_its_own_worktree_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    fixture.repo.git(&["branch", "other"]);
    let agent = FakeAgent::new()
        .step(Step::git(&["switch", "--quiet", "other"]))
        .write("added", "x\n")
        .commit("by the agent")
        .step(Step::git(&["switch", "--quiet", "nook/1"]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let new = fixture.repo.git(&["rev-parse", "refs/heads/other"]);
    fixture.assert_changed(&task, "refs/heads/other", Some(&old), Some(&new));
}

#[tokio::test]
async fn an_agent_that_commits_in_a_worktree_it_added_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    fixture.repo.git(&["branch", "other"]);
    let added = fixture.home.path().join("added");
    let added = added.to_str().unwrap();
    let agent = FakeAgent::new()
        .step(Step::git(&["worktree", "add", "--quiet", added, "other"]))
        .step(Step::git(&[
            "-C",
            added,
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "by the agent",
        ]));

    let task = fixture.run(agent, TaskState::NeedsReview).await;

    let new = fixture.repo.git(&["rev-parse", "refs/heads/other"]);
    fixture.assert_changed(&task, "refs/heads/other", Some(&old), Some(&new));
}

#[tokio::test]
async fn a_commit_to_the_default_branch_in_another_worktree_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    fixture.repo.git(&["switch", "--quiet", "-c", "feature"]);
    let other = fixture.home.path().join("other");
    fixture.repo.git(&[
        "worktree",
        "add",
        "--quiet",
        other.to_str().unwrap(),
        "main",
    ]);
    let gate = fixture.gate();
    let task = fixture.start("agent", committing().step(gate.step())).await;
    fixture.wait_for(&task, TaskState::Running).await;

    let new = commit_in(&other, "by a human");
    gate.open();

    let task = fixture.wait_for(&task, TaskState::NeedsReview).await;
    fixture.assert_changed(&task, "refs/heads/main", Some(&old), Some(&new));
}
