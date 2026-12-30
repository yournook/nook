//! Tests of a pull request whose base branch has the merge queue of GitHub.

use super::*;
use crate::Error;
use crate::records::pull_request::MergePlan;

impl Fixture {
    /// Task 1, whose pull request 1 can go into the merge queue of `main`.
    async fn with_queue() -> Self {
        let mut fixture = Self::pushed_here("echo mine > code").await;
        fixture.github.have_merge_queue();
        fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
        fixture.round().await;
        assert_eq!(fixture.readiness(), "✓ ready to merge");
        fixture
    }

    async fn plan_queue(&self) -> Result<MergePlan, Error> {
        self.scheduler.plan_merge(project(), id(1)).await
    }

    async fn confirm_queue(&self, plan: MergePlan) -> Result<Task, Error> {
        let scheduler = &self.scheduler;
        let confirmed = scheduler.merge_pull_request(project(), id(1), plan.target, None);
        confirmed.await
    }

    /// Lets Nook push task 1 without being asked, as it does when a run has ended.
    async fn push_alone(&self) {
        let scheduler = self.scheduler.clone();
        let pushed = spawn_blocking(move || scheduler.push_unasked(&project(), id(1)));
        pushed.await.unwrap();
    }
}

#[tokio::test]
async fn a_confirmed_merge_goes_into_the_queue_and_github_merges_it_later() {
    let mut fixture = Fixture::with_queue().await;
    let plan = fixture.plan_queue().await.unwrap();
    assert!(plan.target.into_queue);
    assert_eq!(plan.methods, []);
    assert_eq!(fixture.github.queued(1), None);

    // Somebody who saw a merge past the queue has not confirmed this one.
    let mut other = plan.clone();
    other.target.into_queue = false;
    let refused = fixture.confirm_queue(other).await.unwrap_err();
    assert!(refused.to_string().contains("not as you confirmed it"));
    assert_eq!(fixture.github.queued(1), None);

    let commit = plan.target.commit.clone();
    let task = fixture.confirm_queue(plan).await.unwrap();
    assert_eq!(task.state, TaskState::Passed);
    assert_eq!(fixture.github.queued(1), Some(commit));
    assert_eq!(fixture.readiness(), "▸ in the merge queue");
    let again = fixture.plan_queue().await.unwrap_err();
    let expected = "pull request #1 cannot be merged now: it is in the merge queue already";
    assert_eq!(again.to_string(), expected);

    // The commit on `main` is another one than that of the task.
    fixture.github.merge_queued(1);
    fixture.round().await;
    let task = fixture.task();
    assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #1"));
}

#[tokio::test]
async fn one_that_github_took_out_needs_the_user_until_it_is_queued_again() {
    let mut fixture = Fixture::with_queue().await;
    // The person who took it out knows it.
    fixture.github.enqueue(1);
    fixture.round().await;
    fixture.github.take_out(1, "manual");
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");

    fixture.github.enqueue(1);
    fixture.round().await;
    fixture.github.take_out(1, "failed_checks");
    fixture.round().await;
    let expected = "was taken out of the merge queue: failed checks";
    assert_eq!(fixture.problems(), [expected]);
    let needs = fixture.details().await;
    assert!(!needs.task.state.is_closed());

    // The user can try the same commit again.
    let plan = fixture.plan_queue().await.unwrap();
    fixture.confirm_queue(plan).await.unwrap();
    assert_eq!(fixture.problems(), Vec::<String>::new());
    assert_eq!(fixture.readiness(), "▸ in the merge queue");
}

/// GitHub merges the commit that was queued, and not one that is pushed later.
#[tokio::test]
async fn nook_pushes_nothing_to_a_pull_request_in_the_queue() {
    let mut fixture = Fixture::with_queue().await;
    // Nook has not heard of it.
    fixture.github.enqueue(1);
    let queued = fixture.github.branch("nook/1");
    fixture.talk().await;
    let task = fixture.say("echo ours > code").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);

    fixture.push_alone().await;
    fixture.round().await;
    fixture.push_alone().await;
    let asked = fixture.scheduler.plan_pull_request(project(), id(1));
    let refused = asked.await.unwrap_err();
    assert!(matches!(refused, Error::InMergeQueue { number: 1 }));
    assert_eq!(fixture.github.branch("nook/1"), queued);
    assert_eq!(fixture.task().push_failed, None);

    // It goes on by itself once the pull request has left the queue.
    fixture.github.take_out(1, "failed_checks");
    fixture.round().await;
    fixture.push_alone().await;
    assert_eq!(fixture.github.branch("nook/1"), fixture.task().commit);
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());
}

/// Otherwise the worktree would be removed, although `main` lacks the change.
#[tokio::test]
async fn a_commit_that_a_person_pushed_after_the_queue_took_another_does_not_count_as_merged() {
    let mut fixture = Fixture::with_queue().await;
    fixture.github.enqueue(1);
    fixture.round().await;
    fixture.talk().await;
    fixture.say("echo ours > code").await;
    let remote = fixture.github.repository();
    let remote = remote.to_str().unwrap();
    fixture.repo.git(&["push", "-q", remote, "nook/1"]);
    fixture.round().await;

    fixture.github.merge_queued(1);
    fixture.round().await;

    assert_eq!(fixture.problems(), ["was merged, but the task is open"]);
    assert!(fixture.details().await.worktree.exists());
}
