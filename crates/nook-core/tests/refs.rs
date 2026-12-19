//! Detecting refs that change while an agent runs (#34), with shell scripts as
//! fake agents that the scheduler runs in real repositories.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_core::environment::Environment;
use nook_core::event::{Event, RefChange};
use nook_core::paths::NookDir;
use nook_core::project::{ProjectName, register};
use nook_core::scheduler::Scheduler;
use nook_core::store::EventStore;
use nook_core::supervisor::Supervisor;
use nook_core::task::{Task, TaskState};
use nook_core::worktree::{self, Outcome};
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, git};

const LONG: Duration = Duration::from_secs(60);

/// The project `app` with two slots. The prompt of a task is the path of the
/// script that its agent runs.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    project: ProjectName,
    store: EventStore,
    scheduler: Scheduler,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write_nook_toml(
            "max_parallel = 2\n\
             [[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\nargs = [\"{prompt}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        );
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        register(&nook, project.clone(), repo.path()).unwrap();
        let store = EventStore::open(&nook, &project).unwrap();
        let path = std::env::var("PATH").unwrap();
        let environment: Environment = [("PATH", path)].into_iter().collect();
        let scheduler = Scheduler::new(nook, Arc::new(Supervisor::new()), environment);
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
        let dir = self.home.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        let prompt = agent.write_to(&dir).path().to_str().unwrap().to_owned();
        self.scheduler
            .request(self.project.clone(), None, None, prompt)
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

    /// Checks that `task` is an Error because of exactly one changed ref, that
    /// its reason names the ref with both values, and that no check ran.
    fn assert_changed(&self, task: &Task, name: &str, old: Option<&str>, new: Option<&str>) {
        assert_eq!(
            self.changes(task),
            [RefChange {
                name: name.to_owned(),
                old: old.map(str::to_owned),
                new: new.map(str::to_owned),
            }]
        );
        assert_eq!(task.state, TaskState::Error);
        for part in [Some(name), old, new].into_iter().flatten() {
            assert!(task.reason.contains(part), "{part}: {}", task.reason);
        }
        assert_eq!(self.check_results(task), 0);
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

fn run_git(args: &[&str]) -> Step {
    Step::Git(args.iter().map(|&arg| arg.to_owned()).collect())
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
async fn an_agent_that_moves_main_makes_the_task_an_error() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let agent = committing().step(run_git(&["update-ref", "refs/heads/main", "HEAD"]));

    let task = fixture.run(agent, TaskState::Error).await;

    let new = head(&task.worktree);
    assert_ne!(old, new);
    fixture.assert_changed(&task, "refs/heads/main", Some(&old), Some(&new));
}

#[tokio::test]
async fn an_agent_that_creates_a_branch_makes_the_task_an_error() {
    let fixture = Fixture::new();
    let commit = fixture.repo.head();
    let agent = FakeAgent::new().step(run_git(&["branch", "other"]));

    let task = fixture.run(agent, TaskState::Error).await;

    fixture.assert_changed(&task, "refs/heads/other", None, Some(&commit));
}

#[tokio::test]
async fn an_agent_that_deletes_a_branch_makes_the_task_an_error() {
    let fixture = Fixture::new();
    let commit = fixture.repo.head();
    fixture.repo.git(&["branch", "other"]);
    let agent = FakeAgent::new().step(run_git(&["branch", "--quiet", "-D", "other"]));

    let task = fixture.run(agent, TaskState::Error).await;

    fixture.assert_changed(&task, "refs/heads/other", Some(&commit), None);
}

#[tokio::test]
async fn an_agent_that_creates_a_tag_makes_the_task_an_error() {
    let fixture = Fixture::new();
    let commit = fixture.repo.head();
    let agent = FakeAgent::new().step(run_git(&["tag", "v1"]));

    let task = fixture.run(agent, TaskState::Error).await;

    fixture.assert_changed(&task, "refs/tags/v1", None, Some(&commit));
}

#[tokio::test]
async fn an_agent_that_moves_a_tag_makes_the_task_an_error() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    fixture.repo.git(&["tag", "v1"]);
    let agent = committing().step(run_git(&["tag", "--force", "v1"]));

    let task = fixture.run(agent, TaskState::Error).await;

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
        .step(run_git(&[
            "symbolic-ref",
            "refs/heads/main",
            "refs/heads/nook/1",
        ]))
        .write("added", "x\n");

    let task = fixture.run(agent, TaskState::Error).await;

    let new = "ref: refs/heads/nook/1";
    fixture.assert_changed(&task, "refs/heads/main", Some(&old), Some(new));
    assert_eq!(fixture.repo.git(&["rev-parse", "refs/heads/main"]), old);
}

/// The reverse alias: the commit that nook makes would move `main`.
#[tokio::test]
async fn an_agent_that_makes_its_branch_an_alias_of_main_cannot_move_main() {
    let fixture = Fixture::new();
    let main = fixture.repo.head();
    let agent = FakeAgent::new()
        .step(run_git(&[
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

    let task = fixture.wait_for(&task, TaskState::Error).await;
    fixture.assert_changed(&task, "refs/heads/main", Some(&old), Some(&new));
}

#[tokio::test]
async fn a_failed_agent_keeps_its_reason_and_its_ref_changes_are_recorded() {
    let fixture = Fixture::new();
    let agent = FakeAgent::new().step(run_git(&["tag", "v1"])).exit(7);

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
    fixture.wait_for(&earlier, TaskState::Passed).await;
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
    let cleaned = worktree::clean(&mut fixture.store, &lock, repo, earlier.id, "main").unwrap();
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    gate.open();

    let waiting = fixture.wait_for(&waiting, TaskState::Passed).await;
    assert_eq!(fixture.changes(&waiting), []);
}

#[tokio::test]
async fn an_agent_that_moves_the_branch_of_a_finished_task_makes_its_task_an_error() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    let finished = fixture.start("finished", FakeAgent::new()).await;
    fixture.wait_for(&finished, TaskState::Passed).await;
    let agent = committing().step(run_git(&["update-ref", "refs/heads/nook/1", "HEAD"]));

    let task = fixture.run(agent, TaskState::Error).await;

    let new = head(&task.worktree);
    fixture.assert_changed(&task, "refs/heads/nook/1", Some(&old), Some(&new));
}
