//! Tests of which of several recorded starts a task is built on, if it can be more than one.

use super::start::{changed, start};
use super::*;
use crate::event::{Event, Rescheduled};

const MORE: &str = "echo more > added";
const WAITS_FOR_BOTH: &str = "it waits for the merge of task 1 and task 2";

impl Fixture {
    /// Lets task `number` need those in `after` from now on, as `nook task change` does while a
    /// retry of it waits.
    fn change_needs(&self, number: u64, after: &[u64]) {
        let store = &mut self.store();
        let changed = Event::Rescheduled(Rescheduled {
            priority: store.task(id(number)).unwrap().priority,
            after: after.iter().copied().map(id).collect(),
            sets_priority: false,
            agent: None,
        });
        store.record(id(number), changed).unwrap();
    }

    /// Updates task `number`, and returns its details once its checks have ended.
    async fn updated(&self, number: u64) -> TaskDetails {
        let updated = self.scheduler.update(project(), id(number)).await;
        updated.unwrap();
        let task = self.scheduler.wait(&project(), id(number)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        self.details_of(number).await
    }

    /// Lets a git that outlived its daemon finish: the branch and the worktree of task 2 are
    /// at `commit`, whatever a later run has made.
    fn make_worktree_at(&self, commit: &str) {
        let worktree = self.store().task(id(2)).unwrap().worktree;
        let path = worktree.to_str().unwrap();
        self.repo.git(&["worktree", "remove", path]);
        self.repo.git(&["branch", "-q", "-D", "nook/2"]);
        let add = ["worktree", "add", "-q", "-b", "nook/2", path, commit];
        self.repo.git(&add);
    }

    /// Changes task 1 with `line`, once the agent of a task has made the file `started`. Then
    /// that agent goes on.
    async fn change_the_first_meanwhile(&self, line: &str) {
        let started = self.home.path().join("started");
        let is_there = move || started.exists().then_some(()).ok_or("not started");
        let waited = spawn_blocking(move || wait_until(LONG, is_there));
        waited.await.unwrap();
        self.talk().await;
        let task = self.say(line).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        fs::write(self.home.path().join("go"), "").unwrap();
    }

    /// A script that waits for `change_the_first_meanwhile` before it goes on.
    fn after_the_change(&self, script: &str) -> String {
        let [started, go] = ["started", "go"].map(|name| self.home.path().join(name));
        let wait = wait_until_exists(&format!("'{}'", go.display()));
        format!("touch '{}'; {wait}; {script}", started.display())
    }
}

/// The start of the update is in the history of the start of the conflict, so the branch has both.
#[tokio::test]
async fn an_update_that_never_reached_the_branch_does_not_hide_a_conflict_that_was_solved() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let before = fixture.pass_after(&[1], MORE).await;
    fixture.merge_and_ask(1, Merge::Commit).await;
    fixture.cut_off(2, "config_recorded");
    let updated = fixture.scheduler.update(project(), id(2)).await;
    updated.unwrap();
    fixture.is_cut_off(2).await;
    assert_eq!(Some(fixture.head_of(2)), before.commit);
    let rechecked = fixture.scheduler.recheck(project(), id(2), Vec::new());
    rechecked.await.unwrap();
    let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.go_on_here();
    fixture.repo.write("added", "theirs\n");
    let main = fixture.repo.commit("what others did");
    let refused = fixture.scheduler.update(project(), id(2)).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("conflict"), "{refused}");

    let faults = { fixture.scheduler.plan_fix(project(), id(2), 0).await }.unwrap();
    let faults = faults.faults();
    let merge = format!("git merge -q {main} || true; {MORE}; git commit -qam Merge");
    let fixed = fixture
        .scheduler
        .fix(project(), id(2), faults, merge, 0, None);
    fixed.await.unwrap();
    let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    assert_eq!(start(&second), (&*main, vec![1]));
    assert_eq!(changed(&second), ["added"]);
}

#[tokio::test]
async fn a_task_counts_as_started_from_the_newer_commit_that_its_agent_merged() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    let script = format!("git merge -q -m Merge nook/1; {MORE}");
    let script = fixture.after_the_change(&script);
    fixture.request_after(&[1], &script).await;
    fixture
        .change_the_first_meanwhile("echo better > code")
        .await;
    let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    let first = fixture.task().commit.unwrap();
    assert_eq!(start(&second), (&*first, vec![1]));
    assert_eq!(changed(&second), ["added"]);
    let waits = "it waits for the merge of task 1";
    assert_eq!(task.too_early().as_deref(), Some(waits));
}

/// The first task is still running when the second one ends, so its commit is not known yet.
#[tokio::test]
async fn an_update_corrects_the_start_if_the_agent_merged_a_commit_before_nook_knew_it() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    let script = format!("git merge -q -m Merge nook/1; {MORE}");
    let script = fixture.after_the_change(&script);
    fixture.request_after(&[1], &script).await;
    let started = fixture.home.path().join("started");
    let is_there = move || started.exists().then_some(()).ok_or("not started");
    let waited = spawn_blocking(move || wait_until(LONG, is_there));
    waited.await.unwrap();
    let [go, ended, line] = ["go", "ended", "line"].map(|name| fixture.home.path().join(name));
    let wait = wait_until_exists(&format!("'{}'", ended.display()));
    let commits = "echo better > code; git commit -qam Better";
    let text = format!("{commits}; touch '{}'; {wait}\n", go.display());
    fs::write(&line, text).unwrap();
    fixture.talk().await;

    let line = format!(". '{}'", line.display());
    let second = async {
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
        fs::write(&ended, "").unwrap();
        task
    };
    let (first, second) = tokio::join!(fixture.say(&line), second);

    assert_eq!(first.state, TaskState::Passed, "{}", first.reason);
    assert_eq!(second.state, TaskState::Passed, "{}", second.reason);
    assert!(fixture.store().task(id(2)).unwrap().is_behind());
    let updated = fixture.updated(2).await;
    let commit = first.commit.unwrap();
    assert_eq!(start(&updated), (&*commit, vec![1]));
    assert_eq!(changed(&updated), ["added"]);
    assert_eq!(updated.commit, second.commit);
    assert!(!fixture.store().task(id(2)).unwrap().is_behind());
}

/// The start is a merge that Nook made, and no commit has that and the newer changes too.
#[tokio::test]
async fn a_task_is_behind_until_its_start_has_the_newer_commit_that_its_agent_merged() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    fixture.pass_after(&[], "echo two > two").await;
    let script = format!("git merge -q -m Merge nook/1; {MORE}");
    let script = fixture.after_the_change(&script);
    fixture.request_after(&[1, 2], &script).await;
    fixture
        .change_the_first_meanwhile("echo better > code")
        .await;
    let task = fixture.scheduler.wait(&project(), id(3)).await.unwrap();

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert!(task.is_behind());
    let third = fixture.updated(3).await;

    let (commit, of) = start(&third);
    assert_eq!(of, [1, 2]);
    assert_eq!(fixture.file_at(commit, "code"), "better");
    assert_eq!(changed(&third), ["added"]);
    let task = fixture.store().task(id(3)).unwrap();
    assert_eq!(task.too_early().as_deref(), Some(WAITS_FOR_BOTH));
}

/// Task 3 needs task 2 too since it started, and only the update brings that in.
#[tokio::test]
async fn a_task_that_an_update_brought_in_stays_if_the_agent_merges_more_of_another_one() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    fixture.pass_after(&[], "echo two > two").await;
    fixture.pass_after(&[1], "echo ours > two").await;
    fixture.change_needs(3, &[1, 2]);
    let refused = fixture.scheduler.update(project(), id(3)).await;
    refused.unwrap_err();
    let conflict = fixture.store().task(id(3)).unwrap().update_conflict;
    let theirs = conflict.unwrap().built_on.start;
    let faults = { fixture.scheduler.plan_fix(project(), id(3), 0).await }.unwrap();
    let faults = faults.faults();
    let script = format!(
        "git merge -q {theirs} || true; echo ours > two; git commit -qam Merge; \
         git merge -q -m Merge nook/1"
    );
    let script = fixture.after_the_change(&script);
    let fixed = fixture
        .scheduler
        .fix(project(), id(3), faults, script, 0, None);
    fixed.await.unwrap();
    fixture
        .change_the_first_meanwhile("echo better > code")
        .await;
    fixture.scheduler.wait(&project(), id(3)).await.unwrap();

    let third = fixture.details_of(3).await;
    assert_eq!(start(&third), (&*theirs, vec![1, 2]));
    assert!(fixture.store().task(id(3)).unwrap().is_behind());
    let third = fixture.updated(3).await;

    assert_eq!(start(&third).1, [1, 2]);
    assert_eq!(changed(&third), ["two"]);
    let task = fixture.store().task(id(3)).unwrap();
    assert_eq!(task.too_early().as_deref(), Some(WAITS_FOR_BOTH));
}

/// Task 1 has the changes of task 2, so its commit is the start of both, and so is the next one.
#[tokio::test]
async fn a_newer_commit_of_a_task_that_only_the_update_brought_in_counts() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    fixture.pass_after(&[], "echo two > two").await;
    fixture.pass_after(&[2], "echo ours > code").await;
    fixture.talk().await;
    let first = fixture.say("git merge -q -m Merge nook/2").await;
    assert_eq!(first.state, TaskState::Passed, "{}", first.reason);
    fixture.change_needs(3, &[1, 2]);
    let refused = fixture.scheduler.update(project(), id(3)).await;
    refused.unwrap_err();
    let theirs = first.commit.unwrap();
    let faults = { fixture.scheduler.plan_fix(project(), id(3), 0).await }.unwrap();
    let faults = faults.faults();
    let script = format!(
        "git merge -q {theirs} || true; echo ours > code; git commit -qam Merge; \
         git merge -q -m Merge nook/1"
    );
    let script = fixture.after_the_change(&script);
    let fixed = fixture
        .scheduler
        .fix(project(), id(3), faults, script, 0, None);
    fixed.await.unwrap();
    fixture.change_the_first_meanwhile("echo one > one").await;
    let task = fixture.scheduler.wait(&project(), id(3)).await.unwrap();

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let third = fixture.details_of(3).await;
    let first = fixture.task().commit.unwrap();
    assert_eq!(start(&third), (&*first, vec![1, 2]));
    assert_eq!(changed(&third), ["code"]);
}

/// The git of the first run went on after its daemon was killed, and made the branch when the
/// second run had found another start.
#[tokio::test]
async fn a_task_is_built_on_the_start_that_its_branch_was_made_at_and_not_on_a_later_one() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    let first = fixture.cut_short_after(&[1]).await;
    let worktree = fixture.store().task(id(2)).unwrap().worktree;
    let path = worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "remove", path]);
    fixture.change_needs(2, &[]);
    fixture.cut_off(2, "worktree_created");
    let retried = fixture.scheduler.retry(project(), id(2), None, None);
    retried.await.unwrap();
    fixture.is_cut_off(2).await;
    assert_eq!(fixture.head_of(2), fixture.repo.head());
    fixture.make_worktree_at(&first);

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    assert_eq!(start(&second), (&*first, vec![1]));
    assert_eq!(changed(&second), ["added"]);
    let waits = "it waits for the merge of task 1";
    assert_eq!(task.too_early().as_deref(), Some(waits));
}
