//! Tests of what happens to a submodule in each way in which a task can end.

use std::path::PathBuf;

use nook_test_support::git;

use super::teardown::merged_while_another_runs;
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
        Self::with("").await
    }

    /// One whose teardown also does `more`, in which `HOME` is the directory of the test.
    async fn with(more: &str) -> Self {
        let fixture = Fixture::new();
        let library = TestRepo::init(fixture.home.path().join("library"));
        library.write("file", "x\n").commit("a library");
        let library = library.path().to_str().unwrap();
        let add = ["submodule", "--quiet", "add", library, "sub"];
        fixture.repo.git(&[&ALLOW_FILES[..], &add].concat());
        fixture.repo.commit("add a submodule");
        fixture.set_teardown(&format!("cp sub/file HOME/seen{more}"));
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

#[tokio::test]
async fn a_task_goes_with_a_submodule_in_which_nothing_would_be_lost() {
    for is_dropped in [true, false] {
        let task = WithSubmodule::new().await;
        let git_dir = task.git_dir();
        // Git needs the filter to see that it is the same.
        fs::write(task.sub.join("file"), "x\n").unwrap();
        task.has_run();

        let scheduler = &task.fixture.scheduler;
        if is_dropped {
            let dropped = scheduler.drop_task(project(), id(1), None);
            dropped.await.unwrap();
        } else {
            scheduler.clean(project(), id(1)).await.unwrap();
        }

        assert!(!task.has_run());
        assert!(task.was_torn_down());
        assert!(!task.worktree.exists() && !git_dir.exists());
        let list = task.fixture.repo.git(&["worktree", "list", "--porcelain"]);
        assert_eq!(list.matches("worktree ").count(), 1, "{list}");
    }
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
    let fill_in = "git -c protocol.file.allow=always submodule --quiet update --init";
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

/// Writes a file, deletes one, and makes the commit in the submodule that the file `late` names.
const WORKS_LATE: &str = "; echo ran >> HOME/runs; echo left > left; rm code; \
                          git -C sub update-ref refs/heads/late $(cat HOME/late)";

impl WithSubmodule {
    /// One whose teardown [works late](WORKS_LATE), with the commit that it makes.
    async fn works_late() -> (Self, String) {
        Self::works_late_and("").await
    }

    /// One whose teardown also does `more` then.
    async fn works_late_and(more: &str) -> (Self, String) {
        let task = Self::with(&format!("{WORKS_LATE}{more}")).await;
        let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "late"];
        let commit = git(&task.sub, &commit);
        fs::write(task.fixture.home.path().join("late"), &commit).unwrap();
        task.has_run();
        (task, commit)
    }

    /// Where everything of the worktree is kept.
    fn kept(&self) -> PathBuf {
        self.worktree.with_file_name(".nook-kept/nook-1/1")
    }
}

/// Somebody makes a commit in the submodule while the teardown runs.
#[tokio::test]
async fn a_task_is_closed_after_its_teardown_and_a_late_commit_is_kept() {
    for end in [TaskState::Cleaned, TaskState::Dropped, TaskState::Merged] {
        let (mut task, commit) = WithSubmodule::works_late().await;
        let head = task.fixture.repo.git(&["rev-parse", "nook/1"]);
        let scheduler = &task.fixture.scheduler;

        let left = match end {
            TaskState::Cleaned => {
                let ended = scheduler.clean(project(), id(1)).await.unwrap();
                ended.left
            }
            TaskState::Dropped => {
                let ended = scheduler.drop_task(project(), id(1), None).await;
                ended.unwrap().left
            }
            _ => {
                let reason = merged_while_another_runs(&mut task.fixture).await;
                let left = reason.strip_prefix("PR #1 (").unwrap();
                Some(left.strip_suffix(')').unwrap().to_owned())
            }
        };

        assert!(!task.has_run());
        let (left, kept) = (left.unwrap(), task.kept());
        let says = format!(
            "Nook kept everything of the worktree in {}, because the submodule sub has the commit \
             {commit}, ",
            kept.display()
        );
        assert!(left.starts_with(&says), "{left}");
        let closed = task.fixture.task();
        assert_eq!(closed.state, end);
        assert!(closed.reason.contains(&left), "{}", closed.reason);
        assert!(!task.worktree.exists());
        let worktrees = task.fixture.repo.git(&["worktree", "list"]);
        assert!(!worktrees.contains("nook-1"), "{worktrees}");
        let runs = fs::read_to_string(task.fixture.home.path().join("runs"));
        assert_eq!(runs.unwrap(), "ran\n");
        if end != TaskState::Merged {
            // What the teardown did is no work of the task.
            assert_eq!(task.fixture.repo.git(&["rev-parse", "nook/1"]), head);
        }

        let look = |this: &Scheduler| this.remove_left_behind();
        task.fixture.scheduler.blocking(look).await;
        assert!(kept.join("left").exists() && !kept.join("code").exists());
        let repository = kept.join("nook-modules/sub/refs/heads/late");
        let late = fs::read_to_string(repository).unwrap();
        assert_eq!(late.trim_end(), commit);
    }
}

/// Nook is killed before Git has forgotten the worktree, or before the task is closed. Here files
/// are in the way of the repositories, so that it ends right after it has moved the directory.
#[tokio::test]
async fn closing_a_task_goes_on_after_nook_was_killed_while_it_kept_a_worktree() {
    for (is_dropped, is_forgotten) in [(false, false), (false, true), (true, false), (true, true)] {
        let (task, commit) = WithSubmodule::works_late_and("; echo x > nook-modules").await;
        let modules = task.git_dir();
        let modules = modules.parent().unwrap();
        let kept = task.kept();
        let scheduler = &task.fixture.scheduler;
        let close = async || {
            if is_dropped {
                let ended = scheduler.drop_task(project(), id(1), None).await;
                ended.map(|ended| ended.left)
            } else {
                let ended = scheduler.clean(project(), id(1)).await;
                ended.map(|ended| ended.left)
            }
        };
        let in_repository = task.fixture.repo.path().join(".git/nook-kept");
        fs::write(&in_repository, "").unwrap();
        let error = close().await.unwrap_err().to_string();
        assert!(error.contains("could not be moved after it"), "{error}");
        assert_eq!(task.fixture.task().state, TaskState::Passed);
        fs::remove_file(&in_repository).unwrap();
        fs::remove_file(kept.join("nook-modules")).unwrap();
        if is_forgotten {
            fs::rename(modules, kept.join("nook-modules")).unwrap();
            task.fixture.repo.git(&["worktree", "prune"]);
        }

        let left = close().await.unwrap();

        let left = left.unwrap();
        let says = format!(
            "Nook kept everything of the worktree in {}, because ",
            kept.display()
        );
        assert!(left.starts_with(&says), "{left}");
        assert_eq!(left.contains(&commit), !is_forgotten, "{left}");
        let closed = task.fixture.task();
        assert!(closed.state.is_closed(), "{}", closed.state);
        assert!(closed.reason.contains(&left), "{}", closed.reason);
        let runs = fs::read_to_string(task.fixture.home.path().join("runs"));
        assert_eq!(runs.unwrap(), "ran\n");
        let late = kept.join("nook-modules/sub/refs/heads/late");
        assert!(late.exists() && kept.join("left").exists());
        let worktrees = task.fixture.repo.git(&["worktree", "list"]);
        assert_eq!(worktrees.lines().count(), 1, "{worktrees}");
    }
}

/// Nook is killed while Git deletes the files of the worktree where they are, which it does if
/// they cannot be moved away first. The repositories have another name then.
#[tokio::test]
async fn a_task_can_be_closed_after_nook_was_killed_while_git_removed_its_worktree() {
    for is_dropped in [false, true] {
        let task = WithSubmodule::new().await;
        let modules = task.git_dir();
        let modules = modules.parent().unwrap();
        fs::rename(modules, modules.with_file_name("nook-modules")).unwrap();

        let scheduler = &task.fixture.scheduler;
        if is_dropped {
            let dropped = scheduler.drop_task(project(), id(1), None);
            dropped.await.unwrap();
        } else {
            scheduler.clean(project(), id(1)).await.unwrap();
        }

        assert!(task.was_torn_down() && !task.worktree.exists());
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
    task.fixture.round().await;
    assert!(!task.has_run());
    assert!(task.was_torn_down());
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
