//! Tests of tasks in a sparse checkout that get the changes of others.

use nook_test_support::git;

use super::start::{changed, start};
use super::*;
use crate::earlier::event::{BuiltOn, Taken, Update};
use crate::event::Event;
use crate::recovery::kept::StopOf;
use crate::recovery::recover;
use crate::start::{commit_tree, merge};
use crate::task_git::TaskGit;

/// What leaves out `other`, with cone mode and without it.
const MODES: [&[&str]; 2] = [
    &["sparse-checkout", "set", "--cone", "src"],
    &["sparse-checkout", "set", "--no-cone", "/*", "!/other/"],
];

const MORE: &str = "echo more > added";

impl Fixture {
    /// With the files `other/changed`, `other/gone`, and `other/same`, which a new worktree does
    /// not get.
    fn sparse(mode: &[&str]) -> Self {
        let fixture = Self::new();
        for path in ["other/changed", "other/gone", "other/same"] {
            fixture.repo.write(path, "base\n");
        }
        fixture.repo.commit("more files");
        let remote = fixture.github.repository();
        let push = ["push", "-q", remote.to_str().unwrap(), "HEAD:main"];
        fixture.repo.git(&push);
        fixture.repo.git(mode);
        fixture
    }

    /// Task 1 of such a project, which ran `script` and is in pull request 1. Others have changed
    /// the same file since, and files outside the patterns. Returns their commit too.
    async fn sparse_with_conflict(mode: &[&str], script: &str) -> (Self, String) {
        let mut fixture = Self::sparse(mode);
        let task = fixture.run(script).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert!(!task.worktree.join("other").exists());
        fixture.push(task.id).await;
        let others = fixture.commit_on_github(|main| {
            main.write("code", "theirs\n");
            main.write("other/changed", "theirs\n");
            main.write("other/new", "theirs\n");
            main.delete("other/gone");
        });
        fixture.round().await;
        assert_eq!(fixture.problems(), ["conflicts with main"]);
        (fixture, others)
    }

    /// Fails unless `commit` has the files outside the patterns as `others` does, and nothing is
    /// left to commit in the worktree of `task`.
    fn has_others(&self, commit: &str, others: &str, task: &Task) {
        let differs = ["diff-tree", "-r", "--name-only", commit, others];
        let differs = self.repo.git(&[&differs[..], &["--", "other"]].concat());
        assert_eq!(differs, "");
        assert_eq!(git(&task.worktree, &["status", "--porcelain"]), "");
        assert!(!task.worktree.join("other").exists());
    }
}

/// A script that commits `content` for a file outside the patterns.
fn outside(content: &str) -> String {
    format!(
        "mkdir -p other; echo {content} > other/changed; git add --sparse other/changed; \
         git commit -qm outside; rm -rf other"
    )
}

/// Also if the files in the worktree are as before then, because the agent chose its own side.
#[tokio::test]
async fn a_conflict_is_solved_by_a_merge_also_in_a_sparse_checkout() {
    for mode in MODES {
        for solved in ["both", "mine"] {
            let script = "echo mine > code; echo x > added";
            let (mut fixture, others) = Fixture::sparse_with_conflict(mode, script).await;
            let first = fixture.github.branch("nook/1").unwrap();
            let told = fixture.talk().await;
            assert!(told.contains(&format!("git merge {others}")), "{told}");

            let merge = format!("git merge -q {others} || true; echo {solved} > code");
            let task = fixture.say(&merge).await;

            assert_eq!(task.state, TaskState::Passed, "{solved}: {}", task.reason);
            let commit = task.commit.clone().unwrap();
            assert_eq!(fixture.parents(&commit), format!("{first} {others}"));
            fixture.has_others(&commit, &others, &task);
            assert_eq!(fixture.file_at(&commit, "code"), solved);
            let details = fixture.details().await;
            assert_eq!(details.signals, []);
            assert_eq!(changed(&details), ["added", "code"]);
            let patch = fixture.diff();
            assert!(!patch.contains("other/"), "{patch}");

            fixture.push(id(1)).await;
            assert_eq!(fixture.github.branch("nook/1"), Some(commit));
            fixture.round().await;
            assert_eq!(fixture.status().mergeability, Mergeability::Clean);
            fixture.scheduler.clean(project(), id(1)).await.unwrap();
            assert!(!task.worktree.exists());
        }
    }
}

/// The agent was told of the conflict when it started, so it can solve that before the user types
/// anything. The task would otherwise be as before, and nobody would hear of the merge.
#[tokio::test]
async fn a_conversation_that_is_stopped_after_such_a_merge_has_changed_something() {
    for mode in MODES {
        let (fixture, others) = Fixture::sparse_with_conflict(mode, "echo mine > code").await;
        fixture.talk().await;
        let worktree = fixture.task().worktree;
        let merge = crate::git::git(&worktree, ["merge", "--quiet", &others]);
        assert!(!merge.succeeds().unwrap(), "there is a conflict");
        fs::write(worktree.join("code"), "mine\n").unwrap();

        fixture.scheduler.stop(&project(), id(1)).await.unwrap();

        let task = fixture.task();
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert_eq!(git(&worktree, &["rev-parse", "MERGE_HEAD"]), others);
    }
}

#[tokio::test]
async fn something_else_that_is_staged_in_the_merge_needs_a_person_in_a_sparse_checkout() {
    for mode in MODES {
        let (fixture, others) = Fixture::sparse_with_conflict(mode, "echo mine > code").await;
        fixture.talk().await;
        let merge = format!(
            "git merge -q {others} || true; echo both > code; git add code; mkdir -p other; \
             echo mine > other/same; git add --sparse other/same; rm -rf other"
        );

        let task = fixture.say(&merge).await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = "a change of other/same is staged but not committed";
        assert!(task.reason.contains(says), "{}", task.reason);
        let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
        let error = dropped.unwrap_err().to_string();
        assert!(error.contains(says), "{error}");

        // As the error says.
        git(&task.worktree, &["commit", "-qm", "all of it"]);
        fixture
            .scheduler
            .drop_task(project(), id(1), None)
            .await
            .unwrap();
        assert_eq!(fixture.file_at("nook/1", "other/same"), "mine");
        assert_eq!(fixture.file_at("nook/1", "other/changed"), "theirs");
        assert_eq!(fixture.file_at("nook/1", "code"), "both");
    }
}

#[tokio::test]
async fn a_conflict_outside_the_patterns_is_an_error_that_says_so() {
    for mode in MODES {
        let script = format!("echo mine > code; {}", outside("mine"));
        let (fixture, others) = Fixture::sparse_with_conflict(mode, &script).await;
        fixture.talk().await;
        let merge = format!("git merge -q {others} || true; echo both > code; git add code");

        let task = fixture.say(&merge).await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = "other/changed is in conflict and outside the patterns of the sparse checkout";
        assert!(task.reason.contains(says), "{}", task.reason);
        assert!(task.worktree.exists());

        // As the error says.
        let file = task.worktree.join("other/changed");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "both\n").unwrap();
        git(&task.worktree, &["add", "--sparse", "other/changed"]);
        git(&task.worktree, &["commit", "-qm", "solved"]);
        let retry = fixture
            .scheduler
            .retry(project(), id(1), Some("true".to_owned()), None);
        retry.await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let commit = task.commit.unwrap();
        for path in ["code", "other/changed"] {
            assert_eq!(fixture.file_at(&commit, path), "both", "{path}");
        }
        assert_eq!(fixture.file_at(&commit, "other/new"), "theirs");
    }
}

/// The agent of a fix solves it, or leaves the merge to a drop or to the next agent.
#[tokio::test]
async fn a_conflict_with_an_earlier_task_is_solved_in_a_sparse_checkout() {
    for mode in MODES {
        for then in ["", "drop", "retry"] {
            let fixture = Fixture::sparse(mode);
            fixture.pass_after(&[], "echo mine > code").await;
            fixture.pass_after(&[1], "echo ours > code").await;
            let line = format!("echo better > code; {}", outside("better"));
            fixture.change_the_first(&line).await;
            let refused = fixture.scheduler.update(project(), id(2)).await;
            refused.unwrap_err();
            let before = fixture.store().task(id(2)).unwrap();
            let theirs = before.update_conflict.clone().unwrap().built_on.start;
            let plan = fixture.scheduler.plan_fix(project(), id(2)).await.unwrap();
            // The files in the worktree are as before then.
            let merge = format!("git merge -q {theirs} || true; echo ours > code; git add code");
            let script = if then.is_empty() {
                merge
            } else {
                format!("{merge}; exit 3")
            };

            let fix = fixture
                .scheduler
                .fix(project(), id(2), plan.faults(), script, None);
            fix.await.unwrap();
            let mut task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();

            if !then.is_empty() {
                assert_eq!(task.state, TaskState::Error, "{}", task.reason);
            }
            if then == "drop" {
                let dropped = fixture.scheduler.drop_task(project(), id(2), None);
                dropped.await.unwrap();
                assert!(!task.worktree.exists());
            } else {
                if then == "retry" {
                    let nothing = Some("true".to_owned());
                    let retried = fixture.scheduler.retry(project(), id(2), nothing, None);
                    retried.await.unwrap();
                    task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
                }
                assert_eq!(task.state, TaskState::Passed, "{then}: {}", task.reason);
                fixture.has_others("nook/2", &theirs, &task);
                assert_eq!(changed(&fixture.details_of(2).await), ["code"], "{then}");
            }
            let parents = format!("{} {theirs}", before.commit.unwrap());
            assert_eq!(fixture.parents("nook/2"), parents, "{then}");
            assert_eq!(fixture.file_at("nook/2", "other/changed"), "better");
            assert_eq!(fixture.file_at("nook/2", "code"), "ours");
        }
    }
}

/// Task 2 of a project with a sparse checkout, whose daemon was killed in an update: the branch and
/// the files have it, and the index of the worktree is from before.
async fn killed_in_an_update(mode: &[&str]) -> (Fixture, Task) {
    let fixture = Fixture::sparse(mode);
    fixture.pass_after(&[], "echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    let line = format!("echo better > code; {}", outside("better"));
    let (_, first) = fixture.change_the_first(&line).await;

    let mut store = fixture.store();
    let task = store.task(id(2)).unwrap();
    let commit = task.commit.clone().unwrap();
    let merged = merge(fixture.repo.path(), &commit, &first).unwrap();
    let parents = [commit.as_str(), first.as_str()];
    let merged = commit_tree(fixture.repo.path(), id(2), &merged.tree, parents).unwrap();
    let why = "an update".to_owned();
    let update = StateChanged::new(task.state, Trigger::Update, why).unwrap();
    store.change_state(id(2), update).unwrap();
    let taken = Taken {
        task: id(1),
        commit: Some(first.clone()),
    };
    let prepared = Update {
        commit,
        built_on: BuiltOn {
            start: first,
            of: vec![taken],
            from_github: None,
        },
        merged: merged.clone(),
    };
    let prepared = Event::UpdatePrepared(Box::new(prepared));
    store.record(id(2), prepared).unwrap();

    // Nook puts the new index here first, and ends there, because it cannot.
    let git_dir = git(&task.worktree, &["rev-parse", "--absolute-git-dir"]);
    let in_the_way = Path::new(&git_dir).join("nook-index");
    fs::create_dir(&in_the_way).unwrap();
    let nook_git = TaskGit::open(&task.worktree, fixture.home.path().join("an index"));
    nook_git.unwrap().move_to(&merged).unwrap_err();
    fs::remove_dir(&in_the_way).unwrap();
    assert_eq!(fixture.head_of(2), merged);
    let status = git(&task.worktree, &["status", "--porcelain"]);
    assert!(status.contains("M  other/changed"), "{status}");
    (fixture, store.task(id(2)).unwrap())
}

#[tokio::test]
async fn a_daemon_that_was_killed_in_an_update_leaves_no_changes_of_others_to_a_person() {
    for mode in MODES {
        for then in ["retry", "drop", "clean"] {
            let (fixture, task) = killed_in_an_update(mode).await;
            let nook = NookDir::new(fixture.home.nook_dir());

            recover(&nook).await.unwrap();

            let left = fixture.store().task(id(2)).unwrap();
            assert_eq!(left.state, TaskState::Error);
            let says = "the new changes of the earlier tasks were not brought in yet";
            assert!(left.reason.ends_with(says), "{}", left.reason);
            assert_eq!(git(&task.worktree, &["status", "--porcelain"]), "");
            match then {
                "retry" => {
                    let task = fixture.retried(2).await;
                    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
                    let second = fixture.details_of(2).await;
                    assert_eq!(changed(&second), ["added"]);
                    assert_eq!(start(&second).1, [1]);
                }
                "drop" => {
                    let dropped = fixture.scheduler.drop_task(project(), id(2), None);
                    dropped.await.unwrap();
                }
                _ => {
                    fixture.scheduler.clean(project(), id(2)).await.unwrap();
                }
            }
            assert_eq!(task.worktree.exists(), then == "retry");
            assert_eq!(fixture.file_at("nook/2", "other/changed"), "better");
            assert_eq!(fixture.file_at("nook/2", "code"), "better");
        }
    }
}

/// The checks were interrupted by the user, and that is said too.
#[tokio::test]
async fn an_index_that_the_next_daemon_cannot_repair_is_named_in_the_reason() {
    let (fixture, task) = killed_in_an_update(MODES[0]).await;
    let git_dir = git(&task.worktree, &["rev-parse", "--absolute-git-dir"]);
    let in_the_way = Path::new(&git_dir).join("nook-index");
    fs::create_dir(&in_the_way).unwrap();
    fixture.store().keep_stop(StopOf::User, |_| true);

    recover(&NookDir::new(fixture.home.nook_dir()))
        .await
        .unwrap();

    let left = fixture.store().task(id(2)).unwrap();
    assert_eq!(left.state, TaskState::Error);
    let says = "the task was interrupted by the user; Git shows the new changes of the earlier \
                tasks as staged ones in the worktree, because its index could not be brought up \
                to date: ";
    assert!(left.reason.starts_with(says), "{}", left.reason);
    assert!(left.reason.contains("nook-index"), "{}", left.reason);
}

/// As with a full disk. Nothing repairs the index then, and the next commit has to know it.
#[tokio::test]
async fn an_update_that_could_not_replace_the_index_loses_nothing() {
    for mode in MODES {
        for is_dropped in [false, true] {
            let fixture = Fixture::sparse(mode);
            fixture.pass_after(&[], "echo mine > code").await;
            fixture.pass_after(&[1], MORE).await;
            let worktree = fixture.store().task(id(2)).unwrap().worktree;
            let line = format!("echo better > code; {}", outside("better"));
            fixture.change_the_first(&line).await;
            let git_dir = git(&worktree, &["rev-parse", "--absolute-git-dir"]);
            let in_the_way = Path::new(&git_dir).join("nook-index");
            fs::create_dir(&in_the_way).unwrap();
            fixture.scheduler.update(project(), id(2)).await.unwrap();
            let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
            assert_eq!(task.state, TaskState::Error);
            assert!(task.reason.contains("nook-index"), "{}", task.reason);
            fs::remove_dir(&in_the_way).unwrap();

            if is_dropped {
                let dropped = fixture.scheduler.drop_task(project(), id(2), None);
                dropped.await.unwrap();
            } else {
                let task = fixture.retried(2).await;
                assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
                assert_eq!(git(&task.worktree, &["status", "--porcelain"]), "");
            }
            assert_eq!(fixture.file_at("nook/2", "other/changed"), "better");
        }
    }
}
