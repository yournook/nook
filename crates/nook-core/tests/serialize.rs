//! Operations that change a repository's metadata run one at a time per
//! project, against real git. Commits inside a worktree do not wait.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::thread;
use std::time::Duration;

use nook_core::records::store::EventStore;
use nook_core::records::task::Task;
use nook_core::records::transition::Trigger;
use nook_core::repository::branch;
use nook_core::repository::project::ProjectName;
use nook_core::run::worktree::{self, Outcome};
use nook_core::system::lock::ProjectLock;
use nook_core::system::paths::NookDir;
use nook_protocol::event::{StateChanged, TaskCreated, WorktreeCreated};
use nook_test_support::{TempHome, TestRepo, git, wait_until, wait_until_exists, worktree_paths};

const BASE: &str = "main";
const TO_PASSED: [Trigger; 3] = [
    Trigger::PreparationSucceeded,
    Trigger::AgentSucceeded,
    Trigger::ChecksPassed,
];

struct Fixture {
    home: TempHome,
    nook: NookDir,
    project: ProjectName,
    store: EventStore,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let store = EventStore::create(&nook, &project).unwrap();
        Self {
            home,
            nook,
            project,
            store,
        }
    }

    fn lock(&self) -> PathBuf {
        self.nook.project_lock(&self.project)
    }

    fn repo(&self, name: &str) -> TestRepo {
        let repo = TestRepo::init(self.home.path().join("work").join(name));
        repo.write("README.md", "hello\n");
        repo.commit("initial commit");
        repo
    }

    fn task(&mut self, repo: &TestRepo, branch: &str) -> Task {
        let branch = branch::parse(repo.path(), branch).unwrap();
        let worktree = self.nook.task_worktree(&self.project, &branch);
        self.store
            .create_task(|_| {
                TaskCreated::new(
                    Trigger::Run,
                    branch.as_str().to_owned(),
                    worktree,
                    "run".to_owned(),
                )
                .unwrap()
            })
            .unwrap()
    }

    fn pass(&mut self, task: &Task) {
        let mut current = self.store.task(task.id).unwrap();
        for trigger in TO_PASSED {
            let change = StateChanged::new(current.state, trigger, "test".to_owned()).unwrap();
            current = self.store.change_state(task.id, change).unwrap();
        }
    }
}

struct Gate {
    dir: PathBuf,
}

impl Gate {
    fn new(home: &Path) -> Self {
        let dir = home.join("gate");
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn install(&self, repo: &TestRepo) {
        let hooks = self.dir.join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        let script = format!(
            "#!/bin/sh\ntouch '{gate}/entered-'$(basename \"$PWD\")\n{waits}\n",
            gate = self.dir.display(),
            waits = wait_until_exists(&format!("'{}/release'", self.dir.display()))
        );
        let hook = hooks.join("post-checkout");
        fs::write(&hook, script).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        repo.git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
    }

    fn entered(&self, task: &Task) -> bool {
        self.dir
            .join(format!(
                "entered-{}",
                task.worktree.file_name().unwrap().to_str().unwrap()
            ))
            .exists()
    }

    fn wait_entered(&self, task: &Task) {
        wait_until(Duration::from_secs(30), || {
            if self.entered(task) {
                Ok(())
            } else {
                Err("not entered yet")
            }
        });
    }

    fn release(&self) {
        fs::write(self.dir.join("release"), "").unwrap();
    }
}

struct ReleaseOnDrop<'a>(&'a Gate);

impl Drop for ReleaseOnDrop<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// The sleep only gives a broken implementation the chance to show. The pass
/// does not depend on it.
#[test]
fn a_second_worktree_add_waits_while_the_first_is_held_in_the_same_project() {
    let mut fixture = Fixture::new();
    let repo = fixture.repo("repo");
    let lock = fixture.lock();
    let gate = Gate::new(fixture.home.path());
    gate.install(&repo);
    let task_a = fixture.task(&repo, "nook/a");
    let task_b = fixture.task(&repo, "nook/b");

    thread::scope(|scope| {
        let _release = ReleaseOnDrop(&gate);
        let a = scope.spawn(|| worktree::create(&lock, repo.path(), &task_a, BASE));
        gate.wait_entered(&task_a);
        let b = scope.spawn(|| worktree::create(&lock, repo.path(), &task_b, BASE));
        thread::sleep(Duration::from_millis(300));

        assert!(!gate.entered(&task_b));
        assert!(!b.is_finished());
        assert!(ProjectLock::try_acquire(&lock).unwrap().is_none());

        gate.release();
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
        assert!(gate.entered(&task_b));
    });

    let listed = worktree_paths(repo.path());
    assert!(listed.contains(&task_a.worktree.canonicalize().unwrap()));
    assert!(listed.contains(&task_b.worktree.canonicalize().unwrap()));
}

#[test]
fn a_worktree_add_in_another_project_does_not_wait() {
    let mut fixture = Fixture::new();
    let repo_a = fixture.repo("repo-a");
    let repo_b = fixture.repo("repo-b");
    let lock = fixture.lock();
    let lock_b = fixture.nook.project_lock(&"other".parse().unwrap());
    let gate = Gate::new(fixture.home.path());
    gate.install(&repo_a);
    gate.install(&repo_b);
    let task_a = fixture.task(&repo_a, "nook/a");
    let task_b = fixture.task(&repo_b, "nook/b");

    thread::scope(|scope| {
        let _release = ReleaseOnDrop(&gate);
        let a = scope.spawn(|| worktree::create(&lock, repo_a.path(), &task_a, BASE));
        gate.wait_entered(&task_a);
        let b = scope.spawn(|| worktree::create(&lock_b, repo_b.path(), &task_b, BASE));
        gate.wait_entered(&task_b);

        assert!(!a.is_finished());

        gate.release();
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
    });
}

#[test]
fn eight_threads_create_and_clean_worktrees_without_a_failure() {
    const TASKS: usize = 8;
    let mut fixture = Fixture::new();
    let repo = fixture.repo("repo");
    let lock = fixture.lock();
    let main_worktree = vec![repo.path().canonicalize().unwrap()];

    for round in 0..2 {
        let tasks: Vec<Task> = (0..TASKS)
            .map(|index| fixture.task(&repo, &format!("nook/{round}-{index}")))
            .collect();

        let barrier = Barrier::new(TASKS);
        let commits: Vec<String> = thread::scope(|scope| {
            let handles: Vec<_> = tasks
                .iter()
                .map(|task| {
                    scope.spawn(|| {
                        barrier.wait();
                        worktree::create(&lock, repo.path(), task, BASE)
                    })
                })
                .collect();
            let created = handles.into_iter().map(|handle| handle.join().unwrap());
            created.map(Result::unwrap).collect()
        });
        assert_eq!(worktree_paths(repo.path()).len(), TASKS + 1);

        for (task, base_commit) in tasks.iter().zip(commits) {
            let created = WorktreeCreated {
                base_commit,
                contains: Vec::new(),
                from_github: None,
            };
            let store = &mut fixture.store;
            store.record_worktree_created(task.id, created).unwrap();
            fixture.pass(task);
        }
        let barrier = Barrier::new(TASKS);
        thread::scope(|scope| {
            let handles: Vec<_> = tasks
                .iter()
                .map(|task| {
                    let (nook, project) = (&fixture.nook, &fixture.project);
                    let (barrier, repo, lock) = (&barrier, &repo, &lock);
                    scope.spawn(move || {
                        let mut store = EventStore::open(nook, project).unwrap();
                        barrier.wait();
                        let index = nook.task_index(project, task.id);
                        worktree::clean(&mut store, lock, repo.path(), index, task.id, BASE, None)
                    })
                })
                .collect();
            for handle in handles {
                let cleaned = handle.join().unwrap().unwrap();
                assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
            }
        });
        assert_eq!(worktree_paths(repo.path()), main_worktree, "round {round}");
    }
}

#[test]
fn a_commit_in_a_worktree_completes_while_the_project_lock_is_held() {
    let mut fixture = Fixture::new();
    let repo = fixture.repo("repo");
    let lock = fixture.lock();
    let task = fixture.task(&repo, "nook/1");
    let base_commit = worktree::create(&lock, repo.path(), &task, BASE).unwrap();

    let _lock = ProjectLock::acquire(&lock).unwrap();
    fs::write(task.worktree.join("change.txt"), "change\n").unwrap();
    git(&task.worktree, &["add", "-A"]);
    git(&task.worktree, &["commit", "-q", "-m", "change"]);

    assert!(ProjectLock::try_acquire(&lock).unwrap().is_none());
    let moved = repo.git(&["rev-parse", "refs/heads/nook/1"]);
    assert_ne!(moved, base_commit);
    assert_eq!(moved, git(&task.worktree, &["rev-parse", "HEAD"]));
}
