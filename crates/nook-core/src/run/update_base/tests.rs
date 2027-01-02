//! Protects `docs/task-model.md#updating-the-base-branch-here`. Whole updates are in
//! `service/scheduler/base/tests/update.rs`.

use std::sync::Arc;

use nook_protocol::base::WhyNotUpdated;
use nook_test_support::{
    TempHome, TestRepo, run_until_stopped, wait_until, wait_until_exists, write_executable,
};
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::*;

mod halfway;

/// `main` is checked out. The commit `to` changes `code`, and adds `new`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    from: String,
    to: String,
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
        let dir = self.dir();
        let path = std::env::var("PATH").unwrap();
        // The tests can put a `git` of their own there.
        let path = (
            "PATH",
            format!("{}:{path}", self.home.path().join("bin").display()),
        );
        let environment = Environment::from_iter([path]);
        let work = move || {
            let update = Update {
                repo: &repo,
                tasks: &[],
                environment: &environment,
                dir: &dir,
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

    fn main(&self) -> String {
        self.repo.git(&["rev-parse", "main"])
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.path(file)).unwrap()
    }
}

#[tokio::test]
async fn a_hook_that_goes_on_for_too_long_is_stopped_and_the_branch_decides() {
    let fixture = Fixture::new();
    fixture.before_it_moves(&run_until_stopped());
    let why = fixture.moves(Duration::from_secs(1)).await;
    let said = "it took longer than 1 s".to_owned();
    assert_eq!(why, Some(WhyNotUpdated::Git { said }));
    assert_eq!(fixture.main(), fixture.from);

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

/// Git that is killed leaves half of the files.
#[test]
fn git_goes_on_if_the_daemon_stops() {
    let fixture = Arc::new(Fixture::new());
    let (runs, go) = (
        fixture.home.path().join("runs"),
        fixture.home.path().join("go"),
    );
    let stays = wait_until_exists(&format!("'{}'", go.display()));
    fixture.before_it_moves(&format!(": > '{}'\n{stays}", runs.display()));
    // As that of the daemon.
    let mut daemon = tokio::runtime::Builder::new_current_thread();
    let daemon = daemon.enable_all().build().unwrap();
    daemon.block_on(async {
        let moves = Arc::clone(&fixture);
        tokio::spawn(async move { moves.moves(LIMIT).await });
        while !runs.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    });
    daemon.shutdown_background();

    let wait = |what: &dyn Fn() -> bool| {
        wait_until(LIMIT, || what().then_some(()).ok_or("not yet"));
    };
    fs::write(go, "").unwrap();
    wait(&|| fixture.main() == fixture.to);
    wait(&|| fixture.status().is_empty());
    assert_eq!(fixture.read("code"), "theirs\n");
}

#[test]
fn the_reason_is_the_first_thing_that_git_said_about_it() {
    let fixture = Fixture::new();
    let update = Update {
        repo: fixture.repo.path(),
        tasks: &[],
        environment: &Environment::from_iter([("PATH", "")]),
        dir: &fixture.dir(),
        limit: LIMIT,
    };
    for (said, reason) in [
        ("a hook\nerror: no\nfatal: then no\n", "no"),
        ("\n  \n  a hook says no.\nmore\n", "a hook says no"),
        ("\n", "it gave no reason"),
    ] {
        let ended = Ended {
            said: said.to_owned(),
            is_too_late: false,
        };
        assert_eq!(update.reason(&ended), reason);
    }
}
