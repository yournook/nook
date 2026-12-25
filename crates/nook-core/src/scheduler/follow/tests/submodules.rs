//! Tests of what happens to a submodule in each way in which a task can end.

use std::path::PathBuf;

use nook_test_support::git;

use super::*;

const ALLOW_FILES: [&str; 2] = ["-c", "protocol.file.allow=always"];

/// The task 1 in a pull request, whose agent has filled in the submodule `sub` and has named a
/// program in its settings.
struct WithSubmodule {
    fixture: Fixture,
    worktree: PathBuf,
    sub: PathBuf,
}

impl WithSubmodule {
    async fn new() -> Self {
        let fixture = Fixture::new();
        let library = TestRepo::init(fixture.home.path().join("library"));
        library.write("file", "x\n").commit("a library");
        let library = library.path().to_str().unwrap();
        let add = ["submodule", "--quiet", "add", library, "sub"];
        fixture.repo.git(&[&ALLOW_FILES[..], &add].concat());
        fixture.repo.commit("add a submodule");
        let task = fixture.run("echo mine > code").await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        fixture.push(task.id).await;

        let worktree = task.worktree.clone();
        let fill_in = ["submodule", "--quiet", "update", "--init"];
        git(&worktree, &[&ALLOW_FILES[..], &fill_in].concat());
        let sub = worktree.join("sub");
        let program = fixture.home.path().join("filter");
        let ran = fixture.home.path().join("ran");
        let script = format!("#!/bin/sh\ntouch '{}'\ncat\n", ran.display());
        write_executable(&program, &script);
        git(
            &sub,
            &["config", "filter.agent.clean", program.to_str().unwrap()],
        );
        let task = Self {
            fixture,
            worktree,
            sub,
        };
        let info = task.git_dir().join("info");
        fs::create_dir_all(&info).unwrap();
        fs::write(info.join("attributes"), "* filter=agent\n").unwrap();
        task
    }

    fn git_dir(&self) -> PathBuf {
        git(&self.sub, &["rev-parse", "--absolute-git-dir"]).into()
    }

    /// Whether the program ran since this was asked last.
    fn has_run(&self) -> bool {
        fs::remove_file(self.fixture.home.path().join("ran")).is_ok()
    }

    /// Cleans and drops the task, and returns why neither worked. The program may not run.
    async fn refused(&self) -> [String; 2] {
        self.has_run();
        let scheduler = &self.fixture.scheduler;
        let cleaned = scheduler.clean(project(), id(1)).await;
        assert!(!self.has_run(), "a clean runs it");
        let dropped = scheduler.drop_task(project(), id(1), None).await;
        assert!(!self.has_run(), "a drop runs it");
        assert_eq!(self.fixture.task().state, TaskState::Passed);
        [cleaned.unwrap_err(), dropped.unwrap_err()].map(|error| crate::error::describe(&error))
    }
}

/// Git needs the filter for a file that still has its size, but not its times.
#[tokio::test]
async fn what_is_in_a_submodule_keeps_the_worktree_and_no_program_of_it_runs() {
    let task = WithSubmodule::new().await;
    let file = task.sub.join("file");

    fs::write(&file, "x\n").unwrap();
    for error in task.refused().await {
        assert!(error.contains("whose commits would be lost"), "{error}");
    }

    fs::write(&file, "y\n").unwrap();
    for error in task.refused().await {
        assert!(error.contains("uncommitted changes"), "{error}");
        assert!(error.ends_with("\n M sub/file"), "{error}");
    }

    git(&task.sub, &["add", "file"]);
    fs::write(&file, "x\n").unwrap();
    for error in task.refused().await {
        assert!(error.ends_with("\nM  sub/file"), "{error}");
    }
    assert_eq!(git(&task.sub, &["show", ":file"]), "y");
    git(&task.sub, &["reset", "--quiet"]);

    let new = task.sub.join("new");
    fs::write(&new, "z\n").unwrap();
    for error in task.refused().await {
        assert!(error.ends_with("\n?? sub/new"), "{error}");
    }
    assert_eq!(fs::read_to_string(&new).unwrap(), "z\n");
    fs::remove_file(&new).unwrap();

    let git_dir = task.git_dir();
    let aside = git_dir.with_extension("aside");
    fs::rename(&git_dir, &aside).unwrap();
    for error in task.refused().await {
        assert!(
            error.contains("was not removed, because the submodule sub "),
            "{error}"
        );
        assert!(error.contains(" could not be compared: "), "{error}");
    }
    fs::rename(&aside, &git_dir).unwrap();

    fs::write(&file, "y\n").unwrap();
    git(&task.worktree, &["status"]);
    assert!(task.has_run(), "git alone runs it");
}

#[tokio::test]
async fn a_merged_task_with_a_change_in_a_submodule_stays_and_no_program_of_it_runs() {
    let mut task = WithSubmodule::new().await;
    let file = task.sub.join("file");
    fs::write(&file, "y\n").unwrap();
    task.fixture.github.merge(1, Merge::Squash);
    task.has_run();

    task.fixture.round().await;

    assert!(!task.has_run());
    assert_eq!(task.fixture.task().state, TaskState::Passed);
    assert_eq!(fs::read_to_string(&file).unwrap(), "y\n");

    // Nothing else keeps it.
    fs::remove_dir_all(task.git_dir().parent().unwrap()).unwrap();
    fs::remove_dir_all(&task.sub).unwrap();
    fs::create_dir(&task.sub).unwrap();
    task.fixture.round().await;
    assert_eq!(task.fixture.task().state, TaskState::Merged);
    assert!(!task.worktree.exists());
}

/// An agent can make the repository of a person look like the worktree, in which nothing changed.
#[tokio::test]
async fn a_worktree_that_now_says_it_is_another_repository_is_not_cleaned() {
    let fixture = Fixture::new();
    let task = fixture.run("echo mine > code").await;
    let pointer = task.worktree.join(".git");
    let own = fs::read_to_string(&pointer).unwrap();
    let other = TestRepo::init(fixture.home.path().join("other"));
    other.write("file", "x\n").commit("another one");
    let other = other.path().join(".git");
    fs::write(&pointer, format!("gitdir: {}\n", other.display())).unwrap();

    let error = fixture.scheduler.clean(project(), id(1)).await.unwrap_err();

    let error = error.to_string();
    assert!(
        error.contains("no longer a worktree of this repository"),
        "{error}"
    );
    assert!(task.worktree.join("code").exists());
    fs::write(&pointer, own).unwrap();
    fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert!(!task.worktree.exists());
}

/// Nook puts it there also if the submodule is not filled in. The checks then refuse the worktree,
/// so all that a person can do is to close the task.
#[tokio::test]
async fn a_copy_of_nook_in_an_empty_submodule_does_not_keep_the_worktree() {
    let fixture = Fixture::new();
    let library = TestRepo::init(fixture.home.path().join("library"));
    library.write("file", "x\n").write(".gitignore", "local\n");
    library.commit("a library");
    let library = library.path().to_str().unwrap();
    let add = ["submodule", "--quiet", "add", library, "sub"];
    fixture.repo.git(&[&ALLOW_FILES[..], &add].concat());
    fixture.repo.write("sub/local", "TOKEN=1\n");
    let settings = fixture.repo.git(&["show", "main:nook.toml"]);
    let copy = "[worktree]\ncopy = [\"sub/local\"]\n";
    fixture.repo.write_nook_toml(&format!("{settings}\n{copy}"));
    fixture.repo.commit("add a submodule");

    for is_dropped in [true, false] {
        let task = fixture.run("echo mine > code").await;
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let copy = task.worktree.join("sub/local");
        let close = async || {
            if is_dropped {
                let dropped = fixture.scheduler.drop_task(project(), task.id, None);
                dropped.await.map(|_| ())
            } else {
                let cleaned = fixture.scheduler.clean(project(), task.id);
                cleaned.await.map(|_| ())
            }
        };
        fs::write(&copy, "TOKEN=2\n").unwrap();
        let error = close().await.unwrap_err().to_string();
        assert!(error.contains("sub/local"), "{error}");
        assert_eq!(fs::read_to_string(&copy).unwrap(), "TOKEN=2\n");

        fs::write(&copy, "TOKEN=1\n").unwrap();
        close().await.unwrap();
        assert!(!task.worktree.exists());
    }
}
