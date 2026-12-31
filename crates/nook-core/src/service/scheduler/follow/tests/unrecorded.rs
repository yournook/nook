//! Tests of a daemon that is killed between something that it does in Git and the record of that,
//! for a task that is built on others.

use nook_protocol::dependency::{Blocker, BlockerStatus};
use nook_protocol::event::Event;

use super::start::{changed, start};
use super::*;
use crate::records::issue::event::BlockersChanged;
use crate::records::issue::known::IssueRef;
use crate::run::worktree::{KeptBecause, Outcome};

const MORE: &str = "echo more > added";

impl Fixture {
    /// Keeps the next event of `kind` of task `number` from being recorded, so that its run stops
    /// there and leaves what a daemon leaves that is killed right before it.
    pub(super) fn cut_off(&self, number: u64, kind: &str) {
        let trigger = format!(
            "CREATE TRIGGER cut_off BEFORE INSERT ON events
             WHEN NEW.task_id = {number} AND NEW.kind = '{kind}'
             BEGIN
                 SELECT RAISE(ABORT, 'cut off');
             END;"
        );
        self.store().conn().execute_batch(&trigger).unwrap();
    }

    /// Waits until the run of task `number` has stopped there. From then on, everything is
    /// recorded again.
    pub(super) async fn is_cut_off(&self, number: u64) {
        let task = self.scheduler.wait(&project(), id(number)).await.unwrap();
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert!(task.reason.contains("cut off"), "{}", task.reason);
        self.record_everything_again();
    }

    pub(super) fn record_everything_again(&self) {
        let trigger = "DROP TRIGGER cut_off";
        self.store().conn().execute_batch(trigger).unwrap();
    }

    /// Lets a person make a worktree at the place of that of task 2, which needs task 1 and waits
    /// for it. Then task 2 starts. Returns it once it has ended.
    async fn start_where_somebody_else_works(&self) -> Task {
        // Git can fail if it makes two worktrees at once, and a branch that appears while an agent
        // works fails its task. So no task runs meanwhile.
        let stop = self.scheduler.stop_project(project(), None, false);
        stop.await.unwrap();
        self.request_after(&[], "echo mine > code").await;
        self.request_after(&[1], MORE).await;
        let worktree = self.store().task(id(2)).unwrap().worktree;
        let path = worktree.to_str().unwrap();
        let add = ["worktree", "add", "-q", "-b", "nook/2", path];
        self.repo.git(&add);
        self.scheduler.start_project(project()).await.unwrap();
        self.scheduler.wait(&project(), id(2)).await.unwrap()
    }

    async fn drop_it(&self, number: u64) -> Task {
        let dropped = self.scheduler.drop_task(project(), id(number), None).await;
        dropped.unwrap();
        self.store().task(id(number)).unwrap()
    }

    pub(super) fn head_of(&self, number: u64) -> String {
        self.repo.git(&["rev-parse", &format!("nook/{number}")])
    }

    /// Records that these issues block that of task `number`: one that was closed without a task
    /// for each of `closed`, commits of the base branch that have its changes.
    fn record_closed_blockers(&self, number: u64, closed: &[&str]) {
        let blocked_by = closed.iter().map(|commit| Blocker {
            issue: IssueRef {
                repository: None,
                number: 5,
            },
            status: BlockerStatus::Completed {
                base_commit: Some((*commit).to_owned()),
            },
        });
        let changed = Event::BlockersChanged(BlockersChanged {
            blocked_by: blocked_by.collect(),
        });
        self.store().record(id(number), changed).unwrap();
    }
}

/// Either record alone would be wrong about what the task is built on.
#[tokio::test]
async fn a_task_knows_what_it_is_built_on_wherever_its_start_was_cut_off() {
    for kind in ["worktree_created", "changes_taken"] {
        for is_dropped in [false, true] {
            let case = format!("{kind}, dropped: {is_dropped}");
            let fixture = Fixture::with_two().await;
            fixture.cut_off(3, kind);
            fixture.request_after(&[1, 2], MORE).await;
            fixture.is_cut_off(3).await;
            assert!(fixture.details_of(3).await.start.is_none(), "{case}");
            let started = fixture.head_of(3);
            fixture.go_on_here();
            if is_dropped {
                let dropped = fixture.drop_it(3).await;
                assert!(!dropped.worktree.exists(), "{case}");
                assert_eq!(fixture.head_of(3), started, "{case}");
            }

            let task = fixture.retried(3).await;

            assert_eq!(task.state, TaskState::Passed, "{case}: {}", task.reason);
            let third = fixture.details_of(3).await;
            assert_eq!(start(&third), (&*started, vec![1, 2]), "{case}");
            assert_eq!(changed(&third), ["added"], "{case}");
            let waits = "it waits for the merge of task 1 and task 2";
            assert_eq!(task.too_early().as_deref(), Some(waits), "{case}");
        }
    }
}

/// What the agent of a dropped task did is on its branch, and is its own.
#[tokio::test]
async fn a_drop_keeps_what_somebody_wrote_in_a_worktree_that_was_not_recorded() {
    let fixture = Fixture::with_first().await;
    let started = fixture.cut_short_after(&[1]).await;
    let worktree = fixture.store().task(id(2)).unwrap().worktree;
    fs::write(worktree.join("written"), "x\n").unwrap();

    fixture.drop_it(2).await;

    assert_eq!(fixture.parents("nook/2"), started);
    let task = fixture.retried(2).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    assert_eq!(start(&second), (&*started, vec![1]));
    assert_eq!(changed(&second), ["added", "written"]);
}

/// Neither of the two commits has the other one, such as after a force push of `main`.
#[tokio::test]
async fn a_retry_goes_on_although_two_closed_issues_have_no_commit_in_common() {
    let fixture = Fixture::new();
    let go = fixture.home.path().join("go");
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    let first = format!("{wait}; echo mine > code");
    fixture.request_after(&[], &first).await;
    fixture.cut_off(2, "worktree_created");
    fixture.request_after(&[1], MORE).await;
    let one = fixture.commit_on_github(|clone| {
        clone.write("one", "x\n");
    });
    let remote = fixture.github.repository();
    let remote = remote.to_str().unwrap();
    fixture.repo.git(&["fetch", "-q", remote, "main"]);
    let clone = fixture.home.path().join("clone");
    let git = |args: &[&str]| nook_test_support::git(&clone, args);
    git(&["reset", "-q", "--hard", "HEAD~1"]);
    git(&["commit", "-q", "--allow-empty", "-m", "another"]);
    git(&["push", "-q", "--force", remote, "HEAD:main"]);
    let other = git(&["rev-parse", "HEAD"]);
    fixture.record_closed_blockers(2, &[&one, &other]);
    fs::write(go, "").unwrap();
    fixture.is_cut_off(2).await;
    let started = fixture.head_of(2);

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    assert_eq!(start(&second), (&*started, vec![1]));
    assert_eq!(changed(&second), ["added"]);
}

#[tokio::test]
async fn a_task_that_was_cut_off_before_it_had_a_branch_starts_again() {
    let fixture = Fixture::with_first().await;
    let first = fixture.task();
    fixture.cut_off(2, "start_found");
    fixture.request_after(&[1], MORE).await;
    fixture.is_cut_off(2).await;
    let branch = ["for-each-ref", "refs/heads/nook/2"];
    assert_eq!(fixture.repo.git(&branch), "");

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    assert_eq!(start(&second), (&*first.commit.unwrap(), vec![1]));
}

/// A person can have made it while the task waited, so a retry does not work in it, and a drop
/// does not remove it.
#[tokio::test]
async fn a_worktree_that_was_there_before_the_task_started_is_not_taken_for_its_own() {
    let fixture = Fixture::new();
    let task = fixture.start_where_somebody_else_works().await;
    let worktree = task.worktree.clone();
    fs::write(worktree.join("mine"), "x\n").unwrap();
    let head = fixture.head_of(2);

    // So that the branch has every start that Nook could find.
    let first = fixture.task().commit.unwrap();
    nook_test_support::git(&worktree, &["merge", "-q", "--ff-only", &first]);
    let again = fixture.retried(2).await;
    let dropped = fixture.drop_it(2).await;

    for ended in [task, again] {
        assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
        let says = "already exists, so the task was not started";
        assert!(ended.reason.contains(says), "{}", ended.reason);
    }
    assert_eq!(dropped.state, TaskState::Dropped);
    assert_eq!(fs::read_to_string(worktree.join("mine")).unwrap(), "x\n");
    assert_ne!(head, first);
    assert_eq!(fixture.head_of(2), first);
}

/// Its branch is merged and nothing in it is uncommitted, so it would go if it were the task's.
#[tokio::test]
async fn a_clean_removes_only_a_worktree_that_nook_made() {
    let fixture = Fixture::new();
    let task = fixture.start_where_somebody_else_works().await;
    let cleaned = fixture.scheduler.clean(project(), id(2)).await.unwrap();
    let kept = Outcome::BranchKept(KeptBecause::WorktreeNotFound);
    assert_eq!(cleaned.outcome, kept);
    assert!(task.worktree.join("code").exists());
    fixture.head_of(2);

    let fixture = Fixture::new();
    fixture.cut_short_after(&[]).await;
    let worktree = fixture.task().worktree;
    assert!(worktree.exists());
    let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert!(!worktree.exists());
}

/// Git locks a worktree while it makes it, and the files that are not there yet would count as
/// deleted by the agent.
#[tokio::test]
async fn a_worktree_that_git_has_not_finished_is_not_used() {
    for is_made_again in [false, true] {
        let fixture = Fixture::with_first().await;
        if is_made_again {
            fixture.pass_after(&[1], MORE).await;
            fixture.drop_it(2).await;
            fixture.cut_off(2, "worktree_created");
            let retried = fixture.scheduler.retry(project(), id(2), None, None);
            retried.await.unwrap();
            fixture.is_cut_off(2).await;
        } else {
            fixture.cut_short_after(&[1]).await;
        }
        let worktree = fixture.store().task(id(2)).unwrap().worktree;
        let path = worktree.to_str().unwrap();
        fixture.repo.git(&["worktree", "lock", path]);
        fs::remove_file(worktree.join("code")).unwrap();
        let head = fixture.head_of(2);

        let task = fixture.retried(2).await;
        let dropped = fixture.scheduler.drop_task(project(), id(2), None).await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        for said in [task.reason, dropped.unwrap_err().to_string()] {
            let says = "Git has not finished making the worktree";
            assert!(said.contains(says), "{said}");
        }
        assert_eq!(fixture.head_of(2), head);
        // What it tells the user to do.
        let remove = ["worktree", "remove", "--force", "--force", path];
        fixture.repo.git(&remove);
        let task = fixture.retried(2).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert_eq!(changed(&fixture.details_of(2).await), ["added"]);
    }
}

/// The next daemon stops the Git of one that was killed.
#[tokio::test]
async fn a_worktree_whose_git_was_cut_off_is_made_again_or_dropped() {
    for is_dropped in [false, true] {
        let fixture = Fixture::with_first().await;
        fixture.cut_short_after(&[1]).await;
        let worktree = fixture.store().task(id(2)).unwrap().worktree;
        let path = worktree.to_str().unwrap();
        fixture.repo.git(&["worktree", "remove", path]);
        let half = ["worktree", "add", "-q", "--lock", "--no-checkout"];
        fixture.repo.git(&[&half[..], &[path, "nook/2"]].concat());
        fs::write(worktree.join("code"), "ha").unwrap();

        if is_dropped {
            assert_eq!(fixture.drop_it(2).await.state, TaskState::Dropped);
            assert!(!worktree.exists());
        }
        let task = fixture.retried(2).await;

        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert_eq!(changed(&fixture.details_of(2).await), ["added"]);
    }
}

/// Git makes the branch first, and leaves it if there is no room for the worktree.
#[tokio::test]
async fn a_retry_goes_on_if_only_the_branch_was_made_and_nobody_uses_it() {
    let elsewhere = |fixture: &Fixture| fixture.home.path().join("elsewhere");
    for (case, is_used) in [("unused", false), ("moved", true), ("checked out", true)] {
        let fixture = Fixture::with_first().await;
        fixture.cut_short_after(&[1]).await;
        let worktree = fixture.store().task(id(2)).unwrap().worktree;
        let worktree = worktree.to_str().unwrap();
        fixture.repo.git(&["worktree", "remove", worktree]);
        if case == "moved" {
            fixture.repo.git(&["branch", "-f", "nook/2", "main"]);
        } else if case == "checked out" {
            let path = elsewhere(&fixture);
            let path = path.to_str().unwrap();
            fixture.repo.git(&["worktree", "add", "-q", path, "nook/2"]);
        }
        let head = fixture.head_of(2);

        let task = fixture.retried(2).await;

        if is_used {
            assert_eq!(task.state, TaskState::Error, "{case}: {}", task.reason);
            let says = "the branch \"nook/2\" already exists";
            assert!(task.reason.contains(says), "{case}: {}", task.reason);
            assert_eq!(fixture.head_of(2), head, "{case}");
        } else {
            assert_eq!(task.state, TaskState::Passed, "{case}: {}", task.reason);
            let second = fixture.details_of(2).await;
            assert_eq!(start(&second), (&*head, vec![1]), "{case}");
        }
    }
}

/// Nobody asks GitHub about a closed task again, so the later one would wait forever.
#[tokio::test]
async fn a_task_knows_that_an_earlier_one_is_merged_wherever_that_was_cut_off() {
    for kind in ["pull_request_observed", "state_changed"] {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.pass_after(&[1], MORE).await;
        fixture.github.merge(1, Merge::Squash);
        fixture.cut_off(1, kind);
        fixture.round().await;
        assert_eq!(fixture.task().state, TaskState::Passed, "{kind}");
        fixture.record_everything_again();

        fixture.next_try().await;

        assert_eq!(fixture.task().state, TaskState::Merged, "{kind}");
        assert_eq!(fixture.status().state, PullRequestState::Merged, "{kind}");
        let second = fixture.store().task(id(2)).unwrap();
        assert_eq!(second.too_early(), None, "{kind}");
    }
}

/// The branch has the squash of the first task already then. It would count as a change of the
/// second one.
#[tokio::test]
async fn a_task_knows_an_update_wherever_that_was_cut_off() {
    for kind in ["changes_taken", "commit_recorded", "diff_summary_recorded"] {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        let before = fixture.pass_after(&[1], MORE).await;
        let main = fixture.merge_and_ask(1, Merge::Squash).await;
        fixture.cut_off(2, kind);
        let updated = fixture.scheduler.update(project(), id(2)).await;
        updated.unwrap();
        fixture.is_cut_off(2).await;

        // Nothing of the update is recorded alone.
        let second = fixture.details_of(2).await;
        assert_eq!(start(&second), start(&before), "{kind}");
        assert_eq!(second.diff, before.diff, "{kind}");
        assert_ne!(Some(fixture.head_of(2)), before.commit, "{kind}");
        // Also if the next run ends before it commits anything.
        let fails = Some("exit 3".to_owned());
        let retried = fixture.scheduler.retry(project(), id(2), fails, None);
        retried.await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(task.state, TaskState::Error, "{kind}: {}", task.reason);
        let more = Some(MORE.to_owned());
        let retried = fixture.scheduler.retry(project(), id(2), more, None);
        retried.await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();

        assert_eq!(task.state, TaskState::Passed, "{kind}: {}", task.reason);
        let second = fixture.details_of(2).await;
        // A merge of the squash and of what the branch had of the first task.
        let first = fixture.task().commit.unwrap();
        let parents = fixture.parents(start(&second).0);
        assert_eq!(parents, format!("{main} {first}"), "{kind}");
        assert_eq!(changed(&second), ["added"], "{kind}");
        assert_eq!(task.too_early(), None, "{kind}");
    }
}
