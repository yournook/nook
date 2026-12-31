use std::fs::{self, File};
use std::process::Command;
use std::thread;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo, run_until_stopped};
use tokio::task::spawn_blocking;
use tokio::time::{advance, pause, resume, sleep};

use super::*;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::TaskState;
use crate::records::task::samples::task;
use crate::repository::task_git::TaskGit;
use crate::system::supervisor::Supervisor;

#[test]
fn what_git_does_not_remove_on_purpose_stays() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x").commit("a commit");
    let locked = home.path().join("locked");
    repo.git(&["worktree", "add", "-q", locked.to_str().unwrap()]);
    repo.git(&["worktree", "lock", locked.to_str().unwrap()]);
    let unknown = home.path().join("unknown");
    fs::create_dir(&unknown).unwrap();
    fs::write(unknown.join("file"), "x").unwrap();

    for worktree in [locked, unknown] {
        remove_listed(repo.path(), &["--force"], &worktree, None).unwrap_err();
        assert!(worktree.join("file").exists(), "{}", worktree.display());
    }
}

/// The project has to wait meanwhile. Usually the files were moved away, so only the entry is left.
#[tokio::test]
async fn git_has_more_than_a_minute_to_remove_a_worktree_only_if_its_files_are_there() {
    for (has_files, limit) in [(false, "1m"), (true, "1h")] {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let repo = TestRepo::init(home.path().join("repo"));
        let created = fixture.open().create_task(|_| created("nook/1"));
        let id = created.unwrap().id;
        let [worktree, hangs] = ["worktree", "hangs"].map(|name| home.path().join(name));
        if has_files {
            fs::create_dir(&worktree).unwrap();
        }
        let alias = format!("alias.hangs=!touch {hangs:?}; exec {}", run_until_stopped());
        let removal = git(repo.path(), ["-c", &alias, "hangs"]);
        let (nook, project) = (fixture.nook.clone(), fixture.project.clone());
        let removed = spawn_blocking(move || {
            let keeper = Keeper {
                nook: &nook,
                project: &project,
                id,
                runs: 1,
                supervisor: &Supervisor::new(),
            };
            remove_within(&worktree, keeper, move || removal.run())
        });
        while !hangs.exists() {
            sleep(Duration::from_millis(10)).await;
        }

        pause();
        advance(Duration::from_hours(1)).await;
        resume();

        let error = removed.await.unwrap().unwrap_err().to_string();
        let says = format!(" in {limit}, so nook stopped it");
        assert!(error.ends_with(&says), "{error}");
    }
}

/// A repository with another worktree, and the file of that which Git creates and then writes.
fn with_another_worktree(home: &TempHome) -> (TestRepo, PathBuf) {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x").commit("a commit");
    repo.git(&["worktree", "add", "-q", "--detach", "../other"]);
    let half_made = repo.path().join(".git/worktrees/other/commondir");
    (repo, half_made)
}

/// The files of other worktrees can take long, and nobody has to wait for them.
#[test]
fn the_main_worktree_is_known_while_another_one_is_half_made() {
    let home = TempHome::new();
    let (repo, half_made) = with_another_worktree(&home);
    let git_dir = repo.path().join(".git").canonicalize().unwrap();
    let listed = repo.git(&["worktree", "list", "--porcelain"]);
    fs::write(half_made, "").unwrap();

    let found = main_worktree(&home.path().join("lock"), &git_dir).unwrap();

    let first = listed.lines().next().unwrap();
    assert_eq!(first, format!("worktree {}", found.display()));
}

#[test]
fn git_is_asked_for_the_main_worktree_only_under_the_lock() {
    let home = TempHome::new();
    let (repo, _) = with_another_worktree(&home);
    // Its place does not say where the main worktree is.
    let git_dir = home.path().join("elsewhere");
    let moved = ["init", "-q", "--separate-git-dir", "../elsewhere"];
    repo.git(&moved);
    let path = home.path().join("lock");
    let lock = ProjectLock::acquire(&path).unwrap();

    let found = thread::scope(|scope| {
        let found = scope.spawn(|| main_worktree(&path, &git_dir));
        // Without the lock, it would be known within this time.
        thread::sleep(Duration::from_millis(300));
        assert!(!found.is_finished());
        drop(lock);
        found.join().unwrap()
    });

    let first = format!("worktree {}\n", found.unwrap().display());
    let listed = git(&git_dir, ["worktree", "list", "--porcelain"]).text();
    assert!(listed.unwrap().starts_with(&first), "{first}");
}

/// No lock of nook keeps a person or an agent from adding one.
#[test]
fn what_reads_all_worktrees_goes_on_if_somebody_else_is_just_adding_one() {
    let home = TempHome::new();
    let (repo, half_made) = with_another_worktree(&home);
    repo.git(&["switch", "-q", "--detach"]);
    let left = repo.write("file", "y").commit("on no branch");
    repo.git(&["switch", "-q", "main"]);
    let whole = fs::read(&half_made).unwrap();
    let meanwhile = |look: &dyn Fn()| {
        // Git waits here for the writer, and then finds nothing.
        fs::remove_file(&half_made).unwrap();
        let mut pipe = Command::new("mkfifo");
        let made = crate::system::spawn::output(pipe.arg(&half_made)).unwrap();
        assert!(made.status.success());
        thread::scope(|scope| {
            scope.spawn(|| {
                let writer = File::options().write(true).open(&half_made).unwrap();
                let file = home.path().join("whole");
                fs::write(&file, &whole).unwrap();
                fs::rename(&file, &half_made).unwrap();
                drop(writer);
            });
            look();
        });
    };

    meanwhile(&|| assert_eq!(worktrees_on(repo.path(), "main").unwrap().len(), 1));
    let index = home.path().join("index");
    let git = TaskGit::open(repo.path(), index).unwrap();
    meanwhile(&|| assert_eq!(unsaved::left_commit(&git).unwrap().as_ref(), Some(&left)));
    let mut task = task(TaskState::Queued);
    task.worktree = home.path().join("new");
    let lock = home.path().join("lock");
    meanwhile(&|| {
        create(&lock, repo.path(), &task, "main").unwrap();
    });
    assert!(task.worktree.join("file").exists());
}
