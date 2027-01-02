//! Protects `docs/task-model.md#updating-the-base-branch-here`. Whole updates are in
//! `service/scheduler/base/tests/update.rs`.

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::time::SystemTime;

use nook_protocol::base::WhyNotUpdated;
use nook_test_support::{TempHome, TestRepo, run_until_stopped, write_executable};
use tokio::task::spawn_blocking;

use super::*;
use crate::system::room::tests::Fake;

mod earlier;
mod put_back;

/// `main` is checked out. The commit `to` changes `code`, and adds `new`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    from: String,
    to: String,
    room: Room,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "ours\n").write("other", "ours\n");
        let from = repo.commit("ours");
        repo.git(&["checkout", "-q", "-b", "theirs"]);
        let to = repo.write("code", "theirs\n").write("new", "").commit("to");
        repo.git(&["checkout", "-q", "main"]);
        Self {
            home,
            repo,
            from,
            to,
            room: Room::default(),
        }
    }

    /// `main` has what `ours` makes, and the commit `to` what `theirs` makes of that. Both are
    /// scripts.
    fn with(ours: &str, theirs: &str) -> Self {
        let mut fixture = Self::new();
        let repo = &fixture.repo;
        let run = |script: &str| {
            let script = format!("alias.does=!set -e\n{script}");
            repo.git(&["-c", &script, "does"]);
            repo.git(&["add", "-A"]);
            repo.git(&["commit", "-q", "--allow-empty", "-m", "a script"]);
        };
        run(ours);
        fixture.from = repo.head();
        repo.git(&["checkout", "-q", "-B", "theirs"]);
        run(theirs);
        fixture.to = repo.head();
        repo.git(&["checkout", "-q", "main"]);
        fixture
    }

    fn dir(&self) -> PathBuf {
        self.home.path().join("update")
    }

    fn path(&self, file: &str) -> PathBuf {
        self.repo.path().join(file)
    }

    /// Runs the `script` once Git has written the files and is about to move `main`.
    fn before_it_moves(&self, script: &str) {
        let hook = self.repo.path().join(".git/hooks/reference-transaction");
        let text = format!(
            "#!/bin/sh\nif test \"$1\" = prepared && grep -q refs/heads/main\nthen\n{script}\nfi\n"
        );
        write_executable(&hook, &text);
    }

    async fn works<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce(Update<'_>, &str) -> T + Send + 'static,
    ) -> T {
        let (repo, to) = (self.repo.path().to_owned(), self.to.clone());
        let (dir, room) = (self.dir(), self.room.clone());
        let path = ("PATH", std::env::var("PATH").unwrap());
        let environment = Environment::from_iter([path]);
        let work = move || {
            let update = Update {
                repo: &repo,
                tasks: &[],
                environment: &environment,
                dir: &dir,
                room: &room,
                limit,
            };
            work(update, &to)
        };
        spawn_blocking(work).await.unwrap()
    }

    async fn moves(&self, limit: Duration) -> Option<WhyNotUpdated> {
        let moves = self.works(limit, |update, to| move_to(update, "main", to));
        moves.await.unwrap()
    }

    fn status(&self) -> String {
        self.repo.git(&["status", "--porcelain"])
    }

    /// Nothing of an update that failed is in the clone, or kept of it.
    #[track_caller]
    fn assert_as_before(&self) {
        assert_eq!(
            (self.main(), self.status()),
            (self.from.clone(), String::new())
        );
        assert!(!self.dir().exists());
        let git = fs::read_dir(self.path(".git")).unwrap();
        let names = git.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let locks: Vec<_> = names.filter(|name| name.ends_with(".lock")).collect();
        assert_eq!(locks, Vec::<String>::new());
    }

    fn main(&self) -> String {
        self.repo.git(&["rev-parse", "main"])
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.path(file)).unwrap()
    }
}

/// With what Git said.
#[track_caller]
fn left_by(why: Option<WhyNotUpdated>) -> (Option<String>, Vec<String>) {
    let Some(WhyNotUpdated::Unfinished { said, left }) = why else {
        panic!("{why:?}");
    };
    let files = left.files.into_iter().map(|file| file.path);
    (said, files.collect())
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
    let why = fixture.moves(LIMIT).await;
    let files = left_by(why).1;
    assert_eq!(files, ["code"]);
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
    let why = fixture.moves(LIMIT).await;
    let files = left_by(why).1;
    assert_eq!(files, ["other"]);
    assert_eq!(fixture.read("other/mine"), "mine\n");
    assert_eq!(fixture.read("code"), "ours\n");
}

/// Then the index has something of theirs, which nobody else has.
#[tokio::test]
async fn what_somebody_stages_meanwhile_is_not_lost() {
    let fixture = Fixture::new();
    fixture.before_it_moves("echo mine > other; git add other; exit 1");
    let why = fixture.moves(LIMIT).await;
    let files = left_by(why).1;
    assert_eq!(files, ["code", "new"]);
    let staged = fixture.repo.git(&["diff", "--cached", "--name-only"]);
    assert_eq!(staged, "code\nnew\nother");
}

#[tokio::test]
async fn a_branch_that_is_checked_out_only_now_is_not_moved_instead() {
    let fixture = Fixture::new();
    fixture.repo.git(&["checkout", "-q", "-b", "mine"]);
    let place = fixture.repo.path().to_owned();
    let why = fixture.works(LIMIT, move |update, to| {
        private::create_dir(update.dir).unwrap();
        update.merge(&place, "main", to).unwrap()
    });
    let why = why.await;
    assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
    assert_eq!(fixture.repo.git(&["rev-parse", "mine"]), fixture.from);
}
