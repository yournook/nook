//! Tests of what happens to a submodule in each way in which a task can end.

use std::path::PathBuf;

use nook_test_support::git;

use super::*;
use crate::Error;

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
    let scheduler = &task.fixture.scheduler;
    let dropped = scheduler.drop_task(project(), id(1), None).await;
    let error = dropped.unwrap_err();
    assert!(matches!(error, Error::Refused { .. }), "{error:?}");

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

/// Nook does not commit in a submodule, so no later try would do it.
#[tokio::test]
async fn what_is_in_a_submodule_leaves_a_drop_by_a_rule_to_a_person_and_nothing_changes() {
    type Changes = fn(&WithSubmodule);
    let cases: [(&str, Changes); 4] = [
        ("whose commits would be lost", |_| {}),
        (" M sub/file", |task| {
            fs::write(task.sub.join("file"), "y\n").unwrap();
        }),
        // It cannot be compared, but it is filled in for certain.
        ("whose commits would be lost", |task| {
            fs::write(task.git_dir().join("index"), "broken").unwrap();
        }),
        // Nothing else keeps the worktree.
        ("?? sub/new", |task| {
            fs::remove_dir_all(task.git_dir().parent().unwrap()).unwrap();
            fs::remove_dir_all(&task.sub).unwrap();
            fs::create_dir(&task.sub).unwrap();
            fs::write(task.sub.join("new"), "z\n").unwrap();
        }),
    ];
    for (why, change) in cases {
        let mut task = WithSubmodule::new().await;
        task.fixture.close_on_github().await;
        task.fixture.leave_something();
        change(&task);
        task.fixture.assert_refused_and_untouched(why).await;
    }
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
    let way_out = "; delete the directory yourself if you need nothing in it";
    assert!(error.ends_with(way_out), "{error}");
    assert!(task.worktree.join("code").exists());
    fs::write(&pointer, own).unwrap();
    fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert!(!task.worktree.exists());
}

/// It is what the error of the clean says a person can do.
#[tokio::test]
async fn a_task_whose_worktree_a_person_deleted_can_be_cleaned() {
    let fixture = Fixture::new();
    let task = fixture.run("echo mine > code").await;
    fs::write(task.worktree.join(".git"), "gitdir: nowhere\n").unwrap();
    fixture.scheduler.clean(project(), id(1)).await.unwrap_err();

    fs::remove_dir_all(&task.worktree).unwrap();

    fixture.scheduler.clean(project(), id(1)).await.unwrap();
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

/// Everything that Nook does with the worktree of a task, from its first commit to its end. The
/// agent changes the times of a file in each submodule, so Git needs the filter to compare it.
#[tokio::test]
async fn no_program_of_a_submodule_runs_in_the_life_of_a_task() {
    let fixture = Fixture::new();
    let home = fixture.home.path();
    let library = |name: &str| TestRepo::init(home.join(name));
    let (inner, outer) = (library("inner"), library("outer"));
    let add = |repo: &TestRepo, library: &TestRepo, path: &str| {
        let library = library.path().to_str().unwrap();
        let add = ["submodule", "--quiet", "add", library, path];
        repo.git(&[&ALLOW_FILES[..], &add].concat());
        repo.commit("add a submodule");
    };
    inner.write("file", "x\n").commit("a library");
    outer.write("file", "x\n");
    add(&outer, &inner, "inner");
    add(&fixture.repo, &outer, "sub");
    let (filter, ran) = (home.join("filter"), home.join("ran"));
    let script = format!("#!/bin/sh\ntouch '{}'\ncat\n", ran.display());
    write_executable(&filter, &script);
    let plant = format!(
        "git -c protocol.file.allow=always submodule --quiet update --init --recursive\n\
         for sub in sub sub/inner; do\n\
         git -C $sub config filter.agent.clean '{}'\n\
         info=$(git -C $sub rev-parse --absolute-git-dir)/info\n\
         mkdir -p $info\n\
         echo '* filter=agent' > $info/attributes\n\
         echo x > $sub/file\n\
         done\n",
        filter.display()
    );
    let silent = |step: &str| assert!(!ran.exists(), "{step}");
    let scheduler = &fixture.scheduler;
    // Only what a person has to look at can be checked again.
    let ended = async || {
        let task = scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    };

    let first = format!("{plant}echo mine > code");
    fixture.pass_after(&[], &first).await;
    // Only a task that did not pass can be retried.
    let second = format!("{plant}echo more > added; exit 1");
    fixture.request_after(&[1], &second).await;
    let second = scheduler.wait(&project(), id(2)).await.unwrap();
    assert_eq!(second.state, TaskState::Error, "{}", second.reason);
    let worktree = fixture.store().task(id(2)).unwrap().worktree;
    silent("the commit, the checks, and the details");

    let again = Some("echo again > guarded".to_owned());
    let retry = scheduler.retry(project(), id(2), again, None);
    retry.await.unwrap();
    ended().await;
    silent("a retry");

    let recheck = scheduler.recheck(project(), id(2), Vec::new());
    recheck.await.unwrap();
    ended().await;
    silent("a recheck");

    fixture.talk().await;
    let first = fixture.say("echo better > code").await;
    assert_eq!(first.state, TaskState::Passed, "{}", first.reason);
    silent("a conversation");

    scheduler.update(project(), id(2)).await.unwrap();
    ended().await;
    let code = fs::read_to_string(worktree.join("code")).unwrap();
    assert_eq!(code, "better\n");
    silent("an update");

    let dropped = scheduler.drop_task(project(), id(2), None).await;
    let error = dropped.unwrap_err().to_string();
    assert!(error.contains("whose commits would be lost"), "{error}");
    silent("a drop");

    git(&worktree, &["status"]);
    assert!(ran.exists(), "git alone runs it");
}
