//! Protects `docs/task-model.md#updating-the-base-branch-here`. Whole updates are in
//! `service/scheduler/base/tests/update.rs`.

use std::sync::Arc;

use nook_protocol::base::WhyNotUpdated;
use nook_test_support::{TempHome, TestRepo, run_until_stopped, write_executable};
use tokio::task::spawn_blocking;

use super::*;
use crate::system::room::tests::Fake;

/// `main` is checked out. The commit `to` changes `code`, and adds `new`.
pub(super) struct Fixture {
    pub(super) supervisor: Arc<Supervisor>,
    pub(super) home: TempHome,
    pub(super) repo: TestRepo,
    pub(super) from: String,
    pub(super) to: String,
}

impl Fixture {
    pub(super) fn new() -> Self {
        Self::with_more(|_| {}, |_| {})
    }

    /// What else is in `main`, and what else the commit `to` does.
    pub(super) fn with_more(ours: fn(&TestRepo), theirs: fn(&TestRepo)) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "ours\n").write("other", "ours\n");
        ours(&repo);
        let from = repo.commit("ours");
        repo.git(&["checkout", "-q", "-b", "theirs"]);
        theirs(&repo);
        let to = repo.write("code", "theirs\n").write("new", "").commit("to");
        repo.git(&["checkout", "-q", "main"]);
        Self {
            supervisor: Arc::default(),
            home,
            repo,
            from,
            to,
        }
    }

    /// Runs the `script` once Git has written the files and is about to move `main`.
    pub(super) fn before_it_moves(&self, script: &str) {
        let hook = self.repo.path().join(".git/hooks/reference-transaction");
        let text = format!(
            "#!/bin/sh\nif test \"$1\" = prepared && grep -q refs/heads/main\nthen\n{script}\nfi\n"
        );
        write_executable(&hook, &text);
    }

    pub(super) async fn with<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce(Update<'_>, &str) -> T + Send + 'static,
    ) -> T {
        let (repo, to) = (self.repo.path().to_owned(), self.to.clone());
        let (dir, supervisor) = (self.dir(), Arc::clone(&self.supervisor));
        let path = ("PATH", std::env::var("PATH").unwrap());
        let environment = Environment::from_iter([path]);
        let work = move || {
            let update = Update {
                repo: &repo,
                tasks: &[],
                environment: &environment,
                supervisor: &supervisor,
                dir: &dir,
                limit,
            };
            work(update, &to)
        };
        spawn_blocking(work).await.unwrap()
    }

    pub(super) async fn moves(&self, limit: Duration) -> Option<WhyNotUpdated> {
        let moves = self.with(limit, |update, to| move_to(update, "main", to));
        moves.await.unwrap()
    }

    /// As the next daemon does.
    pub(super) async fn finish(&self) -> Option<Left> {
        let finished = self.with(LIMIT, |update, _| update.finish_earlier());
        finished.await.unwrap()
    }

    pub(super) async fn leaves(&self) -> Left {
        let why = self.moves(LIMIT).await;
        let Some(WhyNotUpdated::Unfinished { left, .. }) = why else {
            panic!("{why:?}");
        };
        assert_eq!(left_in(&self.dir()).unwrap().as_ref(), Some(&left));
        left
    }

    pub(super) fn dir(&self) -> PathBuf {
        self.home.path().join("update")
    }

    /// The branch, the files, and the index are as before, and no copy is left.
    pub(super) fn is_as_before(&self) {
        assert_eq!(
            (self.main(), self.status()),
            (self.from.clone(), String::new())
        );
        assert_eq!(self.read("code"), "ours\n");
        assert!(!self.dir().exists());
    }

    pub(super) fn status(&self) -> String {
        self.repo.git(&["status", "--porcelain"])
    }

    pub(super) fn main(&self) -> String {
        self.repo.git(&["rev-parse", "main"])
    }

    pub(super) fn read(&self, file: &str) -> String {
        fs::read_to_string(self.repo.path().join(file)).unwrap()
    }
}

#[tokio::test]
async fn a_hook_that_goes_on_for_too_long_is_stopped_and_the_branch_decides() {
    let fixture = Fixture::new();
    fixture.before_it_moves(&run_until_stopped());
    let why = fixture.moves(Duration::from_secs(1)).await;
    let said = "it took longer than 1 s".to_owned();
    assert_eq!(why, Some(WhyNotUpdated::Git { said }));
    assert_eq!(
        (fixture.main(), fixture.status()),
        (fixture.from.clone(), String::new())
    );

    fixture.before_it_moves("exit 0");
    let hook = fixture.repo.path().join(".git/hooks/post-merge");
    write_executable(&hook, &format!("#!/bin/sh\n{}\n", run_until_stopped()));
    assert_eq!(fixture.moves(Duration::from_secs(1)).await, None);
    assert_eq!(
        (fixture.main(), fixture.status()),
        (fixture.to.clone(), String::new())
    );
}

#[tokio::test]
async fn a_file_that_somebody_else_changes_meanwhile_stays_and_is_named() {
    let fixture = Fixture::new();
    fixture.before_it_moves("echo mine > code; exit 1");
    let left = fixture.leaves().await;
    assert_eq!(left.files, ["code"]);
    assert_eq!(fixture.read("code"), "mine\n");
    assert_eq!(fixture.status(), "M code", "the rest is as before");
}

#[tokio::test]
async fn what_somebody_puts_into_a_new_directory_meanwhile_stays() {
    let mut fixture = Fixture::new();
    let repo = &fixture.repo;
    repo.git(&["checkout", "-q", "theirs"]);
    repo.git(&["rm", "-q", "other"]);
    fixture.to = repo.write("other/file", "").commit("a directory");
    repo.git(&["checkout", "-q", "main"]);
    fixture.before_it_moves("echo mine > other/mine; exit 1");
    let left = fixture.leaves().await;
    assert_eq!(left.files, ["other"]);
    assert_eq!(fixture.read("other/mine"), "mine\n");
    assert_eq!(fixture.read("code"), "ours\n");
}

/// Then the index has something of theirs, which nobody else has.
#[tokio::test]
async fn what_somebody_stages_meanwhile_is_not_lost() {
    let fixture = Fixture::new();
    fixture.before_it_moves("echo mine > other; git add other; exit 1");
    let left = fixture.leaves().await;
    assert_eq!(left.files, ["code", "new"]);
    let staged = fixture.repo.git(&["diff", "--cached", "--name-only"]);
    assert_eq!(staged, "code\nnew\nother");
}

#[tokio::test]
async fn a_branch_that_is_checked_out_only_now_is_not_moved_instead() {
    let fixture = Fixture::new();
    fixture.repo.git(&["checkout", "-q", "-b", "mine"]);
    let place = fixture.repo.path().to_owned();
    let why = fixture.with(LIMIT, move |update, to| {
        update.merge(&place, "main", to).unwrap()
    });
    let why = why.await;
    assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
    assert_eq!(fixture.repo.git(&["rev-parse", "mine"]), fixture.from);
}

#[tokio::test]
async fn without_a_program_that_starts_git_nothing_is_left() {
    let mut fixture = Fixture::new();
    let nook = fixture.home.path().join("gone");
    fixture.supervisor = Arc::new(Supervisor::with_program(nook));
    let moves = fixture.with(LIMIT, |update, to| move_to(update, "main", to));
    assert!(moves.await.is_err());
    fixture.is_as_before();
}

#[tokio::test]
async fn without_room_on_the_disk_nothing_changes() {
    let fixture = Fixture::new();
    let measured = Fake::new();
    measured.says().free = 1000;
    fixture.supervisor.room().measure_with(measured.clone());
    let why = fixture.moves(LIMIT).await;
    assert!(
        matches!(why, Some(WhyNotUpdated::NoRoom { free: 1000, .. })),
        "{why:?}"
    );
    fixture.is_as_before();

    measured.says().free = 100_000_000;
    assert_eq!(fixture.moves(LIMIT).await, None);
}
