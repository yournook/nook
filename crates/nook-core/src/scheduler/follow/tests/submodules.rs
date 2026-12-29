//! Tests of what happens to a submodule in each way in which a task can end.
//! They protect `docs/security-model.md#what-nook-protects`,
//! "What is not committed in a submodule keeps the worktree," and
//! "A commit that is only in a submodule keeps the worktree, too."

use std::path::{Path, PathBuf};

use nook_test_support::{git, isolate_git};

use super::closing::BY_LABEL;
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
        Self::with("").await
    }

    /// One whose teardown also does `more`, for which `~` is the directory of the test.
    async fn with(more: &'static str) -> Self {
        let begin = async move || Self::begin(more).await;
        Self::in_fixture(Fixture::copied(&["with_submodule", more], begin).await)
    }

    /// The same without a copy, see [`one_daemon`](super::one_daemon).
    async fn pushed_here() -> Self {
        Self::in_fixture(Self::begin("").await)
    }

    fn in_fixture(fixture: Fixture) -> Self {
        let worktree = fixture.task().worktree;
        let sub = worktree.join("sub");
        let program = fixture.home.path().join("filter");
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

    /// The same, before the submodule names the program.
    async fn begin(more: &str) -> Fixture {
        let fixture = Fixture::new();
        let library = TestRepo::init(fixture.home.path().join("library"));
        library.write("file", "x\n").commit("a library");
        let library = library.path().to_str().unwrap();
        let add = ["submodule", "--quiet", "add", library, "sub"];
        fixture.repo.git(&[&ALLOW_FILES[..], &add].concat());
        // Git goes by its settings and not by this file from now on. The path of the test must not
        // be in a commit, see `TempHome::copy_of`.
        let anywhere = ["submodule.sub.url", "https://example.com/library"];
        let anywhere = [&["config", "--file", ".gitmodules"][..], &anywhere].concat();
        fixture.repo.git(&anywhere);
        fixture.repo.commit("add a submodule");
        fixture.set_teardown(&format!("cp sub/file ~/seen{more}"));
        let task = fixture.run("echo mine > code").await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        fixture.push(task.id).await;

        let fill_in = ["submodule", "--quiet", "update", "--init"];
        git(&task.worktree, &[&ALLOW_FILES[..], &fill_in].concat());
        let program = fixture.home.path().join("filter");
        let ran = fixture.home.path().join("ran");
        let script = format!("#!/bin/sh\ntouch '{}'\ncat\n", ran.display());
        write_executable(&program, &script);
        fixture
    }

    fn git_dir(&self) -> PathBuf {
        git(&self.sub, &["rev-parse", "--absolute-git-dir"]).into()
    }

    /// Whether the program ran since this was asked last.
    fn has_run(&self) -> bool {
        fs::remove_file(self.fixture.home.path().join("ran")).is_ok()
    }

    /// Whether the teardown ran, which needs the files of the submodule.
    fn was_torn_down(&self) -> bool {
        self.fixture.home.path().join("seen").exists()
    }

    /// Cleans and drops the task, and returns why neither worked. The program may not run, and
    /// neither may the teardown.
    async fn refused(&self) -> [String; 2] {
        self.has_run();
        let scheduler = &self.fixture.scheduler;
        let cleaned = scheduler.clean(project(), id(1)).await;
        assert!(!self.has_run(), "a clean runs it");
        let dropped = scheduler.drop_task(project(), id(1), None).await;
        assert!(!self.has_run(), "a drop runs it");
        assert!(!self.was_torn_down());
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
    let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "mine"];
    let commit = git(&task.sub, &commit);
    git(&task.sub, &["branch", "mine", &commit]);
    for error in task.refused().await {
        let says = format!("because the submodule sub has the commit {commit}, ");
        assert!(error.contains(&says), "{error}");
    }
    let scheduler = &task.fixture.scheduler;
    let dropped = scheduler.drop_task(project(), id(1), None).await;
    let error = dropped.unwrap_err();
    assert!(matches!(error, Error::Refused { .. }), "{error:?}");
    git(&task.sub, &["branch", "--quiet", "-D", "mine"]);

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

/// Makes a commit in the submodule at `sub` that only a branch there has, and returns it.
fn commit_on_a_branch(sub: &Path) -> String {
    let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "mine"];
    let commit = git(sub, &commit);
    git(sub, &["branch", "mine", &commit]);
    commit
}

/// Nook does not commit in a submodule, so no later try would do it.
#[tokio::test]
async fn what_is_in_a_submodule_leaves_a_drop_by_a_rule_to_a_person_and_nothing_changes() {
    type Changes = fn(&WithSubmodule);
    let cases: [(&str, Changes); 6] = [
        ("because the submodule sub has the commit ", |task| {
            commit_on_a_branch(&task.sub);
        }),
        (" M sub/file", |task| {
            fs::write(task.sub.join("file"), "y\n").unwrap();
        }),
        // It cannot be compared, but it keeps the worktree for certain.
        ("it has no reflog", |task| {
            fs::write(task.git_dir().join("index"), "broken").unwrap();
            fs::remove_file(task.git_dir().join("logs/HEAD")).unwrap();
        }),
        // Nothing else keeps the worktree.
        ("?? sub/new", |task| {
            fs::remove_dir_all(task.git_dir().parent().unwrap()).unwrap();
            fs::remove_dir_all(&task.sub).unwrap();
            fs::create_dir(&task.sub).unwrap();
            fs::write(task.sub.join("new"), "z\n").unwrap();
        }),
        // The teardown could delete them.
        ("because the submodule sub needs the objects in ", |task| {
            let lent = task.git_dir().with_file_name("lent");
            fs::create_dir(&lent).unwrap();
            let borrowed = task.git_dir().join("objects/info/alternates");
            fs::write(borrowed, format!("{}\n", lent.display())).unwrap();
        }),
        // Only the commit of the drop would have the submodule, which is a repository of its own.
        ("because the submodule sub has the commit ", |task| {
            let modules = task.git_dir().parent().unwrap().to_owned();
            git(&task.worktree, &["rm", "--quiet", "--force", "sub"]);
            git(&task.worktree, &["commit", "--quiet", "-m", "without it"]);
            fs::remove_dir_all(modules).unwrap();
            let library = task.fixture.home.path().join("library");
            let clone = ["clone", "--quiet", library.to_str().unwrap(), "sub"];
            git(&task.worktree, &clone);
            commit_on_a_branch(&task.sub);
        }),
    ];
    for (why, change) in cases {
        let mut task = WithSubmodule::new().await;
        task.fixture.close_on_github().await;
        task.fixture.leave_something();
        change(&task);
        task.fixture.assert_refused_and_untouched(why).await;
        assert!(!task.was_torn_down(), "{why}");
    }
}

/// A Git that fails can work in a moment.
#[tokio::test]
async fn a_submodule_that_cannot_be_read_only_puts_a_drop_by_a_rule_off() {
    let mut task = WithSubmodule::new().await;
    task.fixture.close_on_github().await;
    task.fixture.leave_something();
    let index = task.git_dir().join("index");
    let own = fs::read(&index).unwrap();
    fs::write(&index, "broken").unwrap();
    task.fixture.label();
    let why = "everything in the submodule sub is somewhere else too: git diff-index ";
    task.fixture.assert_put_off(why).await;
    assert!(!task.was_torn_down());

    fs::write(&index, own).unwrap();
    task.fixture.round().await;
    task.fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_rule_drops_a_task_with_a_submodule_in_which_nothing_would_be_lost() {
    let mut task = WithSubmodule::new().await;
    let git_dir = task.git_dir();
    task.fixture.close_on_github().await;
    task.fixture.leave_something();
    // Git needs the filter to see that it is the same.
    fs::write(task.sub.join("file"), "x\n").unwrap();
    task.has_run();
    task.fixture.label();

    task.fixture.round().await;

    task.fixture.assert_dropped(1, BY_LABEL);
    assert!(!task.has_run());
    assert!(task.was_torn_down());
    assert!(!git_dir.exists());
    let left = task.fixture.repo.git(&["show", "nook/1:left"]);
    assert_eq!(left, "not committed");
}

/// The rule does not try it again, because that would run the teardown again.
#[tokio::test]
async fn a_late_commit_in_a_submodule_leaves_a_drop_by_a_rule_to_a_person_who_hears_of_both() {
    let mut task = WithSubmodule::with(WORKS_LATE).await;
    task.fixture.close_on_github().await;
    task.fixture.leave_something();
    let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "late"];
    let commit = git(&task.sub, &commit);
    fs::write(task.fixture.home.path().join("late"), &commit).unwrap();

    let why = format!("because the submodule sub has the commit {commit}, ");
    task.fixture.assert_refused(&why).await;

    let rules = task.fixture.rules().await;
    assert!(rules[0].contains("; the teardown has run already, "));
    let saved = task.fixture.repo.git(&["rev-parse", "nook/1"]);
    let says = format!("what was not committed is in commit {} on", &saved[..12]);
    assert!(rules[0].contains(&says), "{rules:?}");
    let runs = fs::read_to_string(task.fixture.home.path().join("runs")).unwrap();
    assert_eq!(runs, "ran\n");
    assert_eq!(git(&task.sub, &["rev-parse", "late"]), commit);

    // The person can still do it.
    let push = ["push", "--quiet", "origin", "late:refs/heads/theirs"];
    git(&task.sub, &push);
    task.close(TaskState::Dropped).await.unwrap();
}

/// Git itself would delete the repository of the submodule without a look.
#[tokio::test]
async fn a_commit_in_a_submodule_of_a_deleted_worktree_leaves_a_drop_by_a_rule_to_a_person() {
    let mut task = WithSubmodule::new().await;
    task.fixture.close_on_github().await;
    let commit = commit_on_a_branch(&task.sub);
    let git_dir = task.git_dir();
    fs::remove_dir_all(&task.worktree).unwrap();

    let why = format!(" of a submodule has the commit {commit}, ");
    task.fixture.assert_refused(&why).await;

    assert!(git_dir.exists());
}

/// Lets a task `end` that has a submodule in which nothing would be lost.
async fn goes_with_its_submodule(end: TaskState) {
    let mut task = WithSubmodule::pushed_here().await;
    let git_dir = task.git_dir();
    // Git needs the filter to see that it is the same.
    fs::write(task.sub.join("file"), "x\n").unwrap();
    task.has_run();

    task.close(end).await.unwrap();

    assert_eq!(task.fixture.task().state, end);
    assert!(!task.has_run());
    assert!(task.was_torn_down());
    assert!(!task.worktree.exists() && !git_dir.exists());
    let list = task.fixture.repo.git(&["worktree", "list", "--porcelain"]);
    assert_eq!(list.matches("worktree ").count(), 1, "{list}");
}

#[tokio::test]
async fn a_dropped_task_goes_with_a_submodule_in_which_nothing_would_be_lost() {
    goes_with_its_submodule(TaskState::Dropped).await;
}

#[tokio::test]
async fn a_cleaned_task_goes_with_a_submodule_in_which_nothing_would_be_lost() {
    goes_with_its_submodule(TaskState::Cleaned).await;
}

/// The commit that the repository names is not the tip of the branch of the library, so no
/// remote-tracking branch leads to it.
#[tokio::test]
async fn a_task_goes_with_a_shallow_submodule_that_its_setup_filled_in() {
    let fixture = Fixture::new();
    let library = TestRepo::init(fixture.home.path().join("library"));
    let pinned = library.write("file", "x\n").commit("a library");
    let url = format!("file://{}", library.path().display());
    let add = ["submodule", "--quiet", "add", &url, "sub"];
    fixture.repo.git(&[&ALLOW_FILES[..], &add].concat());
    let shallow = ["submodule.sub.shallow", "true"];
    let shallow = [&["config", "--file", ".gitmodules"][..], &shallow].concat();
    fixture.repo.git(&shallow);
    let settings = fixture.repo.git(&["show", "main:nook.toml"]);
    // Git also fetches the commit, and would start a process that packs the submodule.
    let fill_in = "git -c protocol.file.allow=always -c maintenance.auto=false \
                   submodule --quiet update --init";
    let setup = format!("[worktree]\nsetup = \"{fill_in}\"\n");
    let settings = format!("{settings}\n{setup}");
    fixture.repo.write_nook_toml(&settings);
    fixture.repo.commit("add a submodule");
    // The clone of the repository itself would have the commit, too.
    fs::remove_dir_all(fixture.repo.path().join(".git/modules")).unwrap();
    library.write("file", "y\n").commit("a later one");

    for (number, is_dropped, is_gone) in [
        (1, false, false),
        (2, false, true),
        (3, true, false),
        (4, true, true),
    ] {
        let task = fixture.run("echo mine > code").await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let close = async || {
            if is_dropped {
                let dropped = fixture.scheduler.drop_task(project(), id(number), None);
                dropped.await.map(|_| ())
            } else {
                let cleaned = fixture.scheduler.clean(project(), id(number));
                cleaned.await.map(|_| ())
            }
        };
        let sub = task.worktree.join("sub");
        assert_eq!(git(&sub, &["rev-parse", "HEAD"]), pinned);
        assert_eq!(git(&sub, &["branch", "--remotes", "--contains"]), "");
        let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "mine"];
        let commit = git(&sub, &commit);
        git(&sub, &["branch", "mine", &commit]);
        let error = close().await.unwrap_err().to_string();
        assert!(error.contains(&format!("the commit {commit}, ")), "{error}");
        git(&sub, &["branch", "--quiet", "-D", "mine"]);
        if is_gone {
            fs::remove_dir_all(&task.worktree).unwrap();
        }

        close().await.unwrap();

        assert!(!task.worktree.exists());
        let worktrees = fixture.repo.git(&["worktree", "list"]);
        assert_eq!(worktrees.lines().count(), 1, "{worktrees}");
        if !is_dropped {
            continue;
        }

        // The setup fills in the new worktree again, before the agent is in it.
        let scheduler = &fixture.scheduler;
        let retried = scheduler.retry(project(), id(number), None, None).await;
        retried.unwrap();
        scheduler.wait(&project(), id(number)).await.unwrap();
        assert_eq!(git(&sub, &["rev-parse", "HEAD"]), pinned);
        close().await.unwrap();
        assert!(!task.worktree.exists());
    }
}

/// Writes a file and deletes one. The first time, it also makes the commit in the submodule that
/// the file `late` names.
const WORKS_LATE: &str = "; echo ran >> ~/runs; echo left > left; rm -f code; \
                          test ! -e ~/late || { \
                          git -C sub update-ref refs/heads/late $(cat ~/late); rm ~/late; }";

impl WithSubmodule {
    /// Lets the task end as `end`, a merged one in the next try of Nook. Returns why it did not, which
    /// this does not say of a merged one.
    async fn close(&mut self, end: TaskState) -> Result<(), String> {
        let scheduler = &self.fixture.scheduler;
        let closed = match end {
            TaskState::Cleaned => scheduler.clean(project(), id(1)).await.map(drop),
            TaskState::Dropped => {
                let dropped = scheduler.drop_task(project(), id(1), None);
                dropped.await.map(drop)
            }
            _ => {
                self.fixture.next_try().await;
                let is_closed = self.fixture.task().state == end;
                return is_closed.then_some(()).ok_or_else(String::new);
            }
        };
        closed.map_err(|error| crate::error::describe(&error))
    }
}

/// Somebody makes a commit in the submodule while the teardown runs. The teardown does not run
/// again before that commit is safe, and Nook changes nothing in the worktree.
#[tokio::test]
async fn a_late_commit_in_a_submodule_keeps_the_task_open_until_it_is_safe() {
    for end in [TaskState::Cleaned, TaskState::Dropped, TaskState::Merged] {
        let mut task = WithSubmodule::with(WORKS_LATE).await;
        let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "late"];
        let commit = git(&task.sub, &commit);
        fs::write(task.fixture.home.path().join("late"), &commit).unwrap();
        let head = task.fixture.repo.git(&["rev-parse", "nook/1"]);
        if end == TaskState::Merged {
            task.fixture.github.merge(1, Merge::Squash);
        }
        let runs = |task: &WithSubmodule| {
            fs::read_to_string(task.fixture.home.path().join("runs")).unwrap()
        };
        let says = format!("because the submodule sub has the commit {commit}, ");
        let has_run_already = "; the teardown has run already, ";
        task.has_run();

        let error = task.close(end).await.unwrap_err();

        assert!(!task.has_run());
        if end != TaskState::Merged {
            assert!(error.contains(&says), "{error}");
            assert!(error.contains(has_run_already), "{error}");
        }
        assert_eq!(task.fixture.task().state, TaskState::Passed);
        assert_eq!(task.fixture.repo.git(&["rev-parse", "nook/1"]), head);
        let left = task.worktree.join("left");
        assert!(left.exists() && !task.worktree.join("code").exists());

        for _ in 0..2 {
            let error = task.close(end).await.unwrap_err();
            assert_eq!(runs(&task), "ran\n", "{end}: {error}");
            assert_eq!(task.fixture.task().state, TaskState::Passed);
            assert_eq!(git(&task.sub, &["rev-parse", "late"]), commit);
            assert!(!error.contains(has_run_already), "{error}");
        }
        if end == TaskState::Merged {
            // This is how a person gets to know why it is still open.
            let error = task.close(TaskState::Dropped).await.unwrap_err();
            assert!(error.contains(&says), "{error}");
            assert_eq!(runs(&task), "ran\n");
        }

        if end == TaskState::Cleaned {
            git(&task.sub, &["branch", "--quiet", "-D", "late"]);
            let error = task.close(end).await.unwrap_err();
            assert!(error.contains("uncommitted changes"), "{error}");
            assert_eq!(runs(&task), "ran\n");
            fs::remove_file(&left).unwrap();
            git(&task.worktree, &["checkout", "--quiet", "--", "code"]);
        } else {
            let push = ["push", "--quiet", "origin", "late:refs/heads/theirs"];
            git(&task.sub, &push);
        }
        task.close(end).await.unwrap();

        assert_eq!(runs(&task), "ran\nran\n");
        assert_eq!(task.fixture.task().state, end);
        assert!(!task.worktree.exists());
        let saved = ["log", "--format=%H", "nook/1", "--", "left"];
        let saved = task.fixture.repo.git(&saved);
        assert_eq!(saved.is_empty(), end == TaskState::Cleaned, "{saved}");
    }
}

/// Nook is killed while Git deletes one file of the repositories after the other.
#[tokio::test]
async fn a_task_can_be_closed_after_nook_was_killed_while_git_removed_its_worktree() {
    for end in [TaskState::Cleaned, TaskState::Dropped] {
        let mut task = WithSubmodule::new().await;
        fs::remove_dir_all(task.git_dir().join("refs")).unwrap();
        fs::remove_dir_all(&task.worktree).unwrap();

        let mut remove = String::new();
        for error in task.refused().await {
            let says = "because nobody can tell whether everything in the repository ";
            assert!(error.contains(says), "{error}");
            let way_out = "; if you need nothing that only the worktree has, such as changes that \
                           are not committed, remove it with ";
            let (_, command) = error.split_once(way_out).expect(&error);
            command
                .strip_suffix(", without the teardown")
                .expect(&error)
                .clone_into(&mut remove);
        }

        // It works wherever the person is.
        let mut shell = std::process::Command::new("/bin/sh");
        shell.args(["-c", &remove]).current_dir("/");
        let output = crate::spawn::output(isolate_git(&mut shell)).unwrap();
        assert!(output.status.success(), "{remove}: {output:?}");
        task.close(end).await.unwrap();
        assert_eq!(task.fixture.task().state, end);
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
    fs::write(&file, "x\n").unwrap();
    task.fixture.next_try().await;
    assert!(!task.has_run());
    assert!(task.was_torn_down());
    assert_eq!(task.fixture.task().state, TaskState::Merged);
    assert!(!task.worktree.exists());
}

/// An agent can make the repository of a person look like the worktree, in which nothing changed.
#[tokio::test]
async fn a_worktree_that_now_says_it_is_another_repository_is_not_cleaned() {
    let fixture = Fixture::with_first().await;
    let task = fixture.task();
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
    let fixture = Fixture::with_first().await;
    let task = fixture.task();
    fs::write(task.worktree.join(".git"), "gitdir: nowhere\n").unwrap();
    fixture.scheduler.clean(project(), id(1)).await.unwrap_err();

    fs::remove_dir_all(&task.worktree).unwrap();

    fixture.scheduler.clean(project(), id(1)).await.unwrap();
}

/// Git itself would delete the repository of the submodule without a look.
#[tokio::test]
async fn a_commit_in_a_submodule_is_kept_although_a_person_deleted_the_worktree() {
    let task = WithSubmodule::new().await;
    let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "mine"];
    let commit = git(&task.sub, &commit);
    git(&task.sub, &["branch", "mine", &commit]);
    let git_dir = task.git_dir();
    fs::remove_dir_all(&task.worktree).unwrap();

    for error in task.refused().await {
        let says = format!(" of a submodule has the commit {commit}, ");
        assert!(error.contains(&says), "{error}");
    }

    let place = ["--git-dir", git_dir.to_str().unwrap(), "--work-tree", "."];
    let delete = ["update-ref", "-d", "refs/heads/mine"];
    git(&git_dir, &[&place[..], &delete].concat());
    let scheduler = &task.fixture.scheduler;
    scheduler.clean(project(), id(1)).await.unwrap();
    assert!(!git_dir.exists());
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

    // This leaves the index as it is, so the filter is still needed.
    git(&worktree, &["--no-optional-locks", "status"]);
    assert!(ran.exists(), "git alone runs it");
    fs::remove_file(&ran).unwrap();

    let dropped = scheduler.drop_task(project(), id(2), None).await;
    dropped.unwrap();
    assert!(!worktree.exists());
    silent("a drop");
}
