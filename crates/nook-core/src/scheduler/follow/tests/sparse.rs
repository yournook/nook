//! Tests of tasks in a sparse checkout that get the changes of others.

use nook_test_support::git;

use super::start::{changed, start};
use super::*;
use crate::Error;
use crate::earlier::event::{BuiltOn, Taken, Update};
use crate::event::Event;
use crate::recovery::kept::StopOf;
use crate::recovery::recover;
use crate::start::{commit_tree, merge};
use crate::task_git::TaskGit;

/// The arguments of Git that decide which files a checkout has.
type Mode = &'static [&'static str];

/// What leaves out `other`, with cone mode and without it.
const MODES: [Mode; 2] = [
    &["sparse-checkout", "set", "--cone", "src"],
    &["sparse-checkout", "set", "--no-cone", "/*", "!/other/"],
];

const MORE: &str = "echo more > added";

impl Fixture {
    /// With the files `other/changed`, `other/gone`, and `other/same`, which a new worktree does
    /// not get.
    fn sparse(mode: Mode) -> Self {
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

    /// Task 1 of such a project, which ran `script` and is in pull request 1.
    async fn sparse_with_pull_request(mode: Mode, script: &str) -> Self {
        let runs = script.to_owned();
        let begin = async move || {
            let fixture = Self::sparse(mode);
            let task = fixture.run(&runs).await;
            assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
            assert!(!task.worktree.join("other").exists());
            fixture.push(task.id).await;
            fixture
        };
        let begins = ["sparse_with_pull_request", &mode.join(" "), script];
        Self::copied(&begins, begin).await
    }

    /// The same, and others have changed the same file since, and files outside the patterns.
    /// Returns their commit too.
    async fn sparse_with_conflict(mode: Mode, script: &str) -> (Self, String) {
        let runs = script.to_owned();
        let begin = async move || {
            let fixture = Self::sparse_with_pull_request(mode, &runs).await;
            fixture.commit_on_github(|main| {
                main.write("code", "theirs\n");
                main.write("other/changed", "theirs\n");
                main.write("other/new", "theirs\n");
                main.delete("other/gone");
            });
            fixture
        };
        let begins = ["sparse_with_conflict", &mode.join(" "), script];
        let mut fixture = Self::copied(&begins, begin).await;
        fixture.round().await;
        assert_eq!(fixture.problems(), ["conflicts with main"]);
        let others = fixture.github.branch("main").unwrap();
        (fixture, others)
    }

    /// Tasks 1 and 2 of such a project. The second one ran `second` with the changes of the first
    /// one, which has done `again` since.
    async fn sparse_and_behind(mode: Mode, second: &'static str, again: &str) -> Self {
        let line = again.to_owned();
        let begin = async move || {
            let fixture = Self::sparse(mode);
            fixture.pass_after(&[], "echo mine > code").await;
            fixture.pass_after(&[1], second).await;
            fixture.change_the_first(&line).await;
            fixture
        };
        let begins = ["sparse_and_behind", &mode.join(" "), second, again];
        Self::copied(&begins, begin).await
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

/// An earlier run left the merge. The user ends the agent without a word, or it goes on by itself.
#[tokio::test]
async fn a_merge_that_an_earlier_run_left_is_not_committed_until_an_agent_goes_on_with_it() {
    for mode in MODES {
        for (does, state) in [
            ("true", TaskState::Error),
            ("git add code", TaskState::Passed),
        ] {
            let (fixture, others) = Fixture::sparse_with_conflict(mode, "echo mine > code").await;
            fixture.talk().await;
            let worktree = fixture.task().worktree;
            let merge = crate::git::git(&worktree, ["merge", "--quiet", &others]);
            assert!(!merge.succeeds().unwrap(), "there is a conflict");
            if state == TaskState::Passed {
                fs::write(worktree.join("code"), "mine\n").unwrap();
            }
            fixture.scheduler.stop(&project(), id(1)).await.unwrap();
            let left = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
            assert_eq!(left.state, TaskState::Error);
            let head = fixture.head_of(1);
            let files = fs::read_to_string(worktree.join("code")).unwrap();
            assert_eq!(files.contains("<<<<<<<"), state == TaskState::Error);

            write_executable(&agent(&fixture.home), &format!("#!/bin/sh\n{does}\n"));
            let started = fixture.scheduler.start_conversation(project(), id(1));
            started.await.unwrap();
            let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();

            assert_eq!(task.state, state, "{}", task.reason);
            if state == TaskState::Passed {
                assert_eq!(fixture.parents("nook/1"), format!("{head} {others}"));
                fixture.has_others("nook/1", &others, &task);
            } else {
                assert_eq!(task.reason, left.reason);
                assert_eq!(fixture.head_of(1), head);
                assert_eq!(git(&worktree, &["rev-parse", "MERGE_HEAD"]), others);
            }
        }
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
        let error = dropped.unwrap_err();
        assert!(matches!(error, Error::Refused { .. }), "{error:?}");
        assert!(error.to_string().contains(says), "{error}");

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
async fn a_change_outside_the_patterns_keeps_a_task_from_being_dropped() {
    for mode in MODES {
        for (is_staged, why) in [
            (true, "a change of other/same is staged but not committed"),
            (false, "other/same is outside the patterns"),
        ] {
            let script = "echo mine > code";
            let fixture = Fixture::sparse_with_pull_request(mode, script).await;
            let task = fixture.task();
            fixture.leave_something();
            let other = task.worktree.join("other");
            fs::create_dir(&other).unwrap();
            fs::write(other.join("same"), "mine\n").unwrap();
            if is_staged {
                git(&task.worktree, &["add", "--sparse", "other/same"]);
                fs::remove_dir_all(&other).unwrap();
            }
            let error = fixture.drop_refused().await;
            assert!(error.contains(why), "{error}");
            let kept = if is_staged {
                git(&task.worktree, &["show", ":other/same"])
            } else {
                fs::read_to_string(other.join("same")).unwrap()
            };
            assert_eq!(kept.trim(), "mine");
        }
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

/// Git puts both sides into the file then, and stages that. Nobody would hear of the conflict.
#[tokio::test]
async fn an_agent_cannot_hide_a_conflict_outside_the_patterns_with_attributes() {
    for mode in MODES {
        let script = format!("echo mine > code; {}", outside("mine"));
        let (fixture, others) = Fixture::sparse_with_conflict(mode, &script).await;
        // So that it is no change of the task.
        fixture.repo.write(".git/info/exclude", ".gitattributes\n");
        fixture.talk().await;
        let merge = format!(
            "echo 'other/changed merge=union' > .gitattributes; git merge -q {others} || true; \
             echo both > code; git add code"
        );

        let task = fixture.say(&merge).await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = "a change of other/changed is staged but not committed";
        assert!(task.reason.contains(says), "{}", task.reason);
    }
}

/// The agent of a fix solves it, or leaves the merge to a drop or to the next agent.
#[tokio::test]
async fn a_conflict_with_an_earlier_task_is_solved_in_a_sparse_checkout() {
    for mode in MODES {
        for then in ["", "drop", "retry"] {
            let ours = "echo ours > code";
            let fixture = Fixture::sparse_and_behind(mode, ours, &better(mode)).await;
            let refused = fixture.scheduler.update(project(), id(2)).await;
            refused.unwrap_err();
            let before = fixture.store().task(id(2)).unwrap();
            let theirs = before.update_conflict.clone().unwrap().built_on.start;
            let plan = fixture
                .scheduler
                .plan_fix(project(), id(2), 0)
                .await
                .unwrap();
            // The files in the worktree are as before then.
            let merge = format!("git merge -q {theirs} || true; echo ours > code; git add code");
            let script = if then.is_empty() {
                merge
            } else {
                format!("{merge}; exit 3")
            };

            let fix = fixture
                .scheduler
                .fix(project(), id(2), plan.faults(), script, 0, None);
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

/// No sparse checkout.
const ORDINARY: Mode = &["config", "core.sparseCheckout", "false"];

/// A line that changes `code` and `other/changed` of a task in the checkout that `mode` makes.
fn better(mode: Mode) -> String {
    if mode == ORDINARY {
        "echo better > code; echo better > other/changed".to_owned()
    } else {
        format!("echo better > code; {}", outside("better"))
    }
}

/// Task 2 of a project, whose daemon was killed in an update: the branch and the files have it, and
/// the index of the worktree is from before.
async fn killed_in_an_update(mode: Mode) -> (Fixture, Task) {
    let fixture = Fixture::sparse_and_behind(mode, MORE, &better(mode)).await;
    let first = fixture.task().commit.unwrap();

    let mut store = fixture.store();
    let task = store.task(id(2)).unwrap();
    let commit = task.commit.clone().unwrap();
    let merged = merge(fixture.repo.path(), &first, &commit, &first).unwrap();
    let parents = [commit.as_str(), first.as_str()];
    let message = "Merge what task 2 needs";
    let merged = commit_tree(fixture.repo.path(), message, &merged.tree, parents).unwrap();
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
        base: None,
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
    let staged = git(&task.worktree, &["diff", "--cached", "--name-only"]);
    assert_eq!(staged, "code\nother/changed");
    (fixture, store.task(id(2)).unwrap())
}

#[tokio::test]
async fn a_daemon_that_was_killed_in_an_update_leaves_no_changes_of_others_to_a_person() {
    for mode in [ORDINARY, MODES[0], MODES[1]] {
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
    let says = "the task was interrupted by the user; a commit in the worktree would take back \
                what Nook has merged into its branch, ";
    assert!(left.reason.starts_with(says), "{}", left.reason);
    assert!(left.reason.contains("nook-index"), "{}", left.reason);
}

/// As with a full disk. No agent starts while the index is from before the update, and nothing else
/// begins that would read it.
#[tokio::test]
async fn an_update_that_could_not_replace_the_index_loses_nothing() {
    for mode in [ORDINARY, MODES[0], MODES[1]] {
        for then in ["retry", "drop", "clean"] {
            let fixture = Fixture::sparse_and_behind(mode, MORE, &better(mode)).await;
            let worktree = fixture.store().task(id(2)).unwrap().worktree;
            let git_dir = git(&worktree, &["rev-parse", "--absolute-git-dir"]);
            let in_the_way = Path::new(&git_dir).join("nook-index");
            fs::create_dir(&in_the_way).unwrap();
            fixture.scheduler.update(project(), id(2)).await.unwrap();
            let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
            assert_eq!(task.state, TaskState::Error);
            assert!(task.reason.contains("nook-index"), "{}", task.reason);

            // The agent commits as anybody would.
            let ran = fixture.home.path().join("ran");
            let script = format!(
                "touch '{}'; echo again > again; git add again; git commit -qm again",
                ran.display()
            );
            for is_repaired in [false, true] {
                if is_repaired {
                    fs::remove_dir(&in_the_way).unwrap();
                }
                let done = match then {
                    "retry" => {
                        let script = Some(script.clone());
                        let retry = fixture.scheduler.retry(project(), id(2), script, None);
                        retry.await.map(drop)
                    }
                    "drop" => {
                        let dropped = fixture.scheduler.drop_task(project(), id(2), None);
                        dropped.await.map(drop)
                    }
                    _ => {
                        let cleaned = fixture.scheduler.clean(project(), id(2));
                        cleaned.await.map(drop)
                    }
                };
                if is_repaired {
                    done.unwrap();
                } else {
                    let error = done.unwrap_err().to_string();
                    let says = "would take back what Nook has merged into its branch";
                    assert!(error.contains(says), "{then}: {error}");
                    assert!(worktree.exists() && !ran.exists());
                }
            }
            if then == "retry" {
                let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
                assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
                assert!(ran.exists());
                assert_eq!(git(&worktree, &["status", "--porcelain"]), "");
                assert_eq!(fixture.file_at("nook/2", "again"), "again");
                assert_eq!(changed(&fixture.details_of(2).await), ["added", "again"]);
            }
            assert_eq!(worktree.exists(), then == "retry");
            for path in ["code", "other/changed"] {
                assert_eq!(fixture.file_at("nook/2", path), "better", "{path}");
            }
        }
    }
}

/// The index is up to date after the update, so this is a change of the agent.
#[tokio::test]
async fn what_an_agent_stages_after_an_update_as_it_was_before_is_not_lost() {
    for mode in MODES {
        let line = "mkdir -p other; echo new > other/new; git add --sparse other/new; \
                    git commit -qm outside; rm -rf other";
        let fixture = Fixture::sparse_and_behind(mode, MORE, line).await;
        fixture.scheduler.update(project(), id(2)).await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert_eq!(fixture.file_at("nook/2", "other/new"), "new");

        let script = "#!/bin/sh\necho again > again\ngit rm -q --cached --sparse other/new\n";
        write_executable(&agent(&fixture.home), script);
        let started = fixture.scheduler.start_conversation(project(), id(2));
        started.await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = "a change of other/new is staged but not committed";
        assert!(task.reason.contains(says), "{}", task.reason);
        let status = git(&task.worktree, &["status", "--porcelain"]);
        assert_eq!(status, "D  other/new\n?? again");
    }
}
