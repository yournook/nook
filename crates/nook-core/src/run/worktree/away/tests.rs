use std::path::PathBuf;

use nook_protocol::project::ProjectName;
use nook_protocol::task::TaskId;
use nook_test_support::{TempHome, TestRepo};
use tokio::task::spawn_blocking;

use super::*;
use crate::records::store::EventStore;
use crate::run::worktree::clean::is_listed;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    worktree: PathBuf,
    nook: NookDir,
    project: ProjectName,
    supervisor: Supervisor,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "x\n").commit("one");
        let worktree = home.path().join("worktree");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        EventStore::create(&nook, &project).unwrap();
        let fixture = Self {
            home,
            repo,
            worktree,
            nook,
            project,
            supervisor: Supervisor::new(),
        };
        fixture.add();
        fixture
    }

    fn add(&self) {
        let worktree = self.worktree.to_str().unwrap();
        self.repo
            .git(&["worktree", "add", "-q", "--detach", worktree]);
    }

    fn keeper(&self) -> Keeper<'_> {
        Keeper {
            nook: &self.nook,
            project: &self.project,
            id: TaskId::new(1).unwrap(),
            runs: 1,
            supervisor: &self.supervisor,
        }
    }

    /// As nook does it, see [`remove`].
    fn move_away(&self) -> PathBuf {
        let keeper = self.keeper();
        task_dir::take_in(keeper.nook, keeper.project, keeper.id, &self.worktree).unwrap()
    }

    fn make_again(&self) {
        fs::create_dir(&self.worktree).unwrap();
        fs::write(self.worktree.join("other"), "theirs").unwrap();
    }

    fn assert_other_stays(&self) {
        let other = fs::read_to_string(self.worktree.join("other"));
        assert_eq!(other.unwrap(), "theirs");
    }

    fn forget_if_replaced(&self) -> Result<bool, Error> {
        forget_if_replaced(self.repo.path(), &self.worktree, self.keeper())
    }

    fn is_listed(&self) -> bool {
        is_listed(self.repo.path(), &self.worktree).unwrap()
    }
}

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[tokio::test]
async fn a_directory_that_is_made_again_meanwhile_does_not_keep_the_worktree() {
    let remove = || {
        let fixture = Fixture::new();
        let moved = fixture.move_away();
        fixture.make_again();

        let (repo, worktree) = (fixture.repo.path(), &fixture.worktree);
        let left = forget(repo, worktree, fixture.keeper(), &["--force"], &moved).unwrap();

        assert_eq!(left, Some(not_known(worktree)));
        fixture.assert_other_stays();
        assert!(!fixture.is_listed());
        assert!(!moved.exists());
    };
    spawn_blocking(remove).await.unwrap();
}

#[test]
fn git_forgets_a_worktree_that_was_moved_away_only_if_something_else_is_there() {
    let fixture = Fixture::new();
    let moved = fixture.move_away();
    assert!(!fixture.forget_if_replaced().unwrap());
    assert!(fixture.is_listed());

    for make in [
        |fixture: &Fixture| fixture.make_again(),
        // Another repository.
        |fixture: &Fixture| {
            TestRepo::init(&fixture.worktree).write("other", "theirs");
        },
    ] {
        make(&fixture);
        // The next one has the same Git directory.
        let git_dir = fixture.repo.path().join(".git/worktrees/worktree");
        assert!(git_dir.exists());

        assert!(fixture.forget_if_replaced().unwrap());

        fixture.assert_other_stays();
        assert!(!fixture.is_listed());
        assert!(!git_dir.exists());
        assert!(moved.join("code").exists());
        assert!(!fixture.forget_if_replaced().unwrap());

        fs::remove_dir_all(&fixture.worktree).unwrap();
        fixture.add();
        // What is left of an earlier one does not count while the worktree is there.
        assert!(!fixture.forget_if_replaced().unwrap());
        assert!(fixture.is_listed());
        fs::remove_dir_all(&fixture.worktree).unwrap();
    }
}

#[test]
fn a_worktree_that_nook_did_not_move_away_is_not_forgotten() {
    let fixture = Fixture::new();
    let elsewhere = fixture.home.path().join("elsewhere");
    fs::rename(&fixture.worktree, &elsewhere).unwrap();
    fixture.make_again();
    assert!(!fixture.forget_if_replaced().unwrap());

    // Something of another worktree, which nook could not delete.
    fs::remove_dir_all(&fixture.worktree).unwrap();
    fs::create_dir(&fixture.worktree).unwrap();
    let pointer = fixture.worktree.join(".git");
    let other = fixture.repo.path().join(".git/worktrees/other");
    fs::write(pointer, format!("gitdir: {}\n", other.display())).unwrap();
    fixture.move_away();
    fixture.make_again();
    assert!(!fixture.forget_if_replaced().unwrap());

    assert!(fixture.is_listed());
}

#[test]
fn a_locked_worktree_is_not_forgotten() {
    let fixture = Fixture::new();
    let worktree = fixture.worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);
    fixture.move_away();
    fixture.make_again();

    let error = fixture.forget_if_replaced().unwrap_err().to_string();
    assert!(error.contains(IS_LOCKED), "{error}");
    assert!(fixture.is_listed());

    fixture.repo.git(&["worktree", "unlock", worktree]);
    assert!(fixture.forget_if_replaced().unwrap());
}
