//! Tests of what becomes of the local branch when a merged task is closed, and of what
//! another task that runs meanwhile says about it.

use std::path::PathBuf;

use super::*;
use crate::event::Subject;

impl Fixture {
    /// The commit of the local branch of task 1, if there is one.
    fn local_branch(&self) -> Option<String> {
        let args = ["for-each-ref", "--format=%(objectname)", BRANCH];
        let found = self.repo.git(&args);
        (!found.is_empty()).then_some(found)
    }

    /// Merges pull request 1 and closes task 1. Returns the reason of the task.
    async fn merge(&mut self) -> String {
        self.github.merge(1, Merge::Squash);
        self.round().await;
        let task = self.task().task;
        assert_eq!(task.state, TaskState::Merged, "{}", task.reason);
        assert!(!self.worktree().exists());
        task.reason
    }

    /// The directory of the worktree of task 1.
    fn worktree(&self) -> PathBuf {
        self.store().task(id(1)).unwrap().worktree
    }

    /// Starts another task, which runs `script` after [`go_on`](Self::go_on). Returns once
    /// its agent runs.
    async fn start_another(&self, script: &str) -> TaskId {
        let started = self.home.path().join("started");
        let go = self.home.path().join("go");
        // It also ends if the test fails, because the directory is deleted then.
        let waits = format!(
            "[ -e '{}' ] && [ ! -e '{}' ]",
            started.display(),
            go.display()
        );
        let script = format!(
            "touch '{}'; {}; {script}",
            started.display(),
            wait_while(&waits)
        );
        let scheduler = &self.scheduler;
        let requested = scheduler.request(project(), None, None, Vec::new(), script);
        let id = requested.await.unwrap().id;
        spawn_blocking(move || wait_until(LONG, || started.exists().then_some(()).ok_or(())))
            .await
            .unwrap();
        id
    }

    /// Lets the task `id` from [`start_another`](Self::start_another) go on until it stops.
    /// Returns its state and the refs that its signals name, each with its old and new value.
    async fn go_on(&self, id: TaskId) -> (TaskState, Vec<ChangedRef>) {
        fs::write(self.home.path().join("go"), "").unwrap();
        let task = self.scheduler.wait(&project(), id).await.unwrap();
        let project = project();
        let details = self.scheduler.task_details(&project, id).await.unwrap();
        let signals = details.signals.into_iter();
        let refs = signals.map(|signal| match signal.subject {
            Some(Subject::Ref { name, old, new }) => (name, old, new),
            subject => panic!("expected a ref: {subject:?}"),
        });
        (task.state, refs.collect())
    }
}

type ChangedRef = (String, Option<String>, Option<String>);

const BRANCH: &str = "refs/heads/nook/1";

fn short(commit: &str) -> &str {
    &commit[..12]
}

#[tokio::test]
async fn a_branch_with_a_commit_that_the_pull_request_did_not_have_is_kept() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let merged = fixture.local_branch().unwrap();
    let worktree = fixture.worktree();
    let args = ["commit", "-q", "--allow-empty", "-m", "by a person"];
    nook_test_support::git(&worktree, &args);
    let kept = fixture.local_branch().unwrap();
    assert_ne!(kept, merged);

    let reason = fixture.merge().await;

    let expected = format!(
        "PR #1 (kept the branch because its last commit {} is not {}, with which the pull \
         request was merged)",
        short(&kept),
        short(&merged)
    );
    assert_eq!(reason, expected);
    assert_eq!(fixture.local_branch(), Some(kept));
}

#[tokio::test]
async fn changes_that_were_not_committed_are_kept_on_the_branch() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let merged = fixture.local_branch().unwrap();
    let worktree = fixture.worktree();
    fs::write(worktree.join("left"), "by a person\n").unwrap();

    let reason = fixture.merge().await;

    let kept = fixture.local_branch().unwrap();
    let expected = format!(
        "PR #1 (uncommitted changes are in commit {0}; kept the branch because its last commit \
         {0} is not {1}, with which the pull request was merged)",
        short(&kept),
        short(&merged)
    );
    assert_eq!(reason, expected);
    let left = fixture.repo.git(&["show", "nook/1:left"]);
    assert_eq!(left, "by a person");
}

/// GitHub merged something else than Nook pushed, so the branch may have what was lost.
#[tokio::test]
async fn the_branch_is_kept_if_the_pull_request_was_merged_with_another_commit() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let local = fixture.local_branch().unwrap();
    let remote = fixture.github.repository();
    let remote = remote.to_str().unwrap();
    let clone = TestRepo::init(fixture.home.path().join("clone"));
    clone.git(&["pull", "-q", remote, "nook/1"]);
    clone.write("more", "by a person\n");
    let merged = clone.commit("pushed to the pull request");
    clone.git(&["push", "-q", remote, "HEAD:nook/1"]);

    let reason = fixture.merge().await;

    let why = format!("commit {} is not {}", short(&local), short(&merged));
    assert!(reason.contains(&why), "{why}: {reason}");
    assert_eq!(fixture.local_branch(), Some(local));
}

#[tokio::test]
async fn a_branch_that_another_worktree_has_checked_out_is_kept() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let commit = fixture.local_branch();
    let other = fixture.home.path().join("other");
    let path = other.to_str().unwrap();
    let add = ["worktree", "add", "-q", "--force", path, "nook/1"];
    fixture.repo.git(&add);

    let reason = fixture.merge().await;

    let other = other.canonicalize().unwrap();
    let expected = format!(
        "PR #1 (kept the branch because it is checked out in {})",
        other.display()
    );
    assert_eq!(reason, expected);
    assert_eq!(fixture.local_branch(), commit);
    let head = nook_test_support::git(&other, &["rev-parse", "HEAD"]);
    assert_eq!(Some(head), commit);
}

#[tokio::test]
async fn a_branch_that_git_does_not_delete_is_kept_and_the_task_is_closed() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let commit = fixture.local_branch();
    let lock = fixture.repo.path().join(".git/refs/heads/nook/1.lock");
    fs::write(&lock, "").unwrap();

    let reason = fixture.merge().await;

    let why = "PR #1 (kept the branch because git update-ref";
    assert!(reason.starts_with(why), "{reason}");
    assert!(reason.contains("1.lock"), "{reason}");
    assert!(!reason.contains('\n'), "{reason}");
    assert_eq!(fixture.local_branch(), commit);
}

/// As after a crash between the two, or if the user removed the worktree.
#[tokio::test]
async fn the_branch_is_deleted_if_the_worktree_is_gone_already() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let worktree = fixture.worktree();
    let worktree = worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "remove", worktree]);

    assert_eq!(fixture.merge().await, "PR #1");

    assert_eq!(fixture.local_branch(), None);
}

#[tokio::test]
async fn a_task_that_runs_while_a_merged_one_is_closed_gets_no_signal() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let other = fixture.start_another("echo x > added").await;

    assert_eq!(fixture.merge().await, "PR #1");
    assert_eq!(fixture.local_branch(), None);

    assert_eq!(fixture.go_on(other).await, (TaskState::Passed, Vec::new()));
}

#[tokio::test]
async fn a_task_that_runs_while_a_branch_is_kept_gets_no_signal() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let other = fixture.start_another("echo x > added").await;
    let worktree = fixture.worktree();
    fs::write(worktree.join("left"), "by a person\n").unwrap();

    fixture.merge().await;
    assert!(fixture.local_branch().is_some());

    assert_eq!(fixture.go_on(other).await, (TaskState::Passed, Vec::new()));
}

#[tokio::test]
async fn an_agent_that_deletes_the_branch_that_nook_kept_gets_a_signal() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let old = fixture.local_branch();
    let script = "echo x > added; git branch -q -D nook/1";
    let other = fixture.start_another(script).await;
    let worktree = fixture.worktree();
    fs::write(worktree.join("left"), "by a person\n").unwrap();
    fixture.merge().await;
    assert!(fixture.local_branch().is_some());

    let ended = fixture.go_on(other).await;

    assert_eq!(fixture.local_branch(), None);
    let deleted = (BRANCH.to_owned(), old, None);
    assert_eq!(ended, (TaskState::NeedsReview, vec![deleted]));
}

#[tokio::test]
async fn an_agent_that_makes_the_deleted_branch_again_gets_a_signal() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let old = fixture.local_branch();
    let script = "echo x > added; git branch nook/1 main";
    let other = fixture.start_another(script).await;
    assert_eq!(fixture.merge().await, "PR #1");

    let ended = fixture.go_on(other).await;

    let made = (BRANCH.to_owned(), old, Some(fixture.repo.head()));
    assert_eq!(ended, (TaskState::NeedsReview, vec![made]));
}

/// It was not Nook that deleted it, so the task that runs says so.
#[tokio::test]
async fn a_branch_that_was_gone_before_the_merge_is_still_a_signal() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let old = fixture.local_branch();
    let other = fixture.start_another("echo x > added").await;
    let worktree = fixture.worktree();
    let worktree = worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "remove", worktree]);
    fixture.repo.git(&["branch", "-q", "-D", "nook/1"]);

    let reason = fixture.merge().await;
    assert_eq!(reason, "PR #1 (the branch was gone already)");

    let ended = fixture.go_on(other).await;
    let deleted = (BRANCH.to_owned(), old, None);
    assert_eq!(ended, (TaskState::NeedsReview, vec![deleted]));
}
