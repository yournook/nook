//! Tests of a task that keeps in step with the earlier one whose changes it started from.

use super::start::{EVERY_WAY, changed, start};
use super::*;
use crate::fix::Fault;

const MORE: &str = "echo more > added";

impl Fixture {
    /// Gives task 1 another commit, with `line`. Returns its commits before and after.
    async fn change_the_first(&self, line: &str) -> (String, String) {
        let before = self.task().commit.unwrap();
        self.talk().await;
        let task = self.say(line).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let after = task.commit.unwrap();
        assert_ne!(before, after);
        (before, after)
    }

    /// Task 2, which has the changes of task 1 and runs `script`. Task 1 gets another commit
    /// with `line` while the agent of task 2 runs. Returns what `change_the_first` does.
    async fn change_while_the_second_runs(&self, script: &str, line: &str) -> (String, String) {
        let go = self.home.path().join("go");
        let started = self.home.path().join("started");
        let wait = wait_until_exists(&format!("'{}'", go.display()));
        let script = format!("touch '{}'; {wait}; {script}", started.display());
        self.request_after(&[1], &script).await;
        self.until(move |_| started.exists()).await;
        let commits = self.change_the_first(line).await;
        fs::write(go, "").unwrap();
        self.scheduler.wait(&project(), id(2)).await.unwrap();
        commits
    }

    /// Waits until `is_so` for task 2.
    async fn until(&self, is_so: impl Fn(&Task) -> bool + Send + 'static) -> Task {
        let store = self.store();
        let found = spawn_blocking(move || {
            wait_until(LONG, || {
                let task = store.task(id(2)).unwrap();
                if is_so(&task) {
                    Ok(task)
                } else {
                    Err(Box::new(task))
                }
            })
        });
        found.await.unwrap()
    }

    fn second(&self) -> Task {
        self.store().task(id(2)).unwrap()
    }

    /// Updates task 2, and returns it once its checks have ended.
    async fn update(&self) -> Task {
        let updated = self.scheduler.update(project(), id(2)).await.unwrap();
        assert_eq!(updated.state, TaskState::Verifying);
        let task = self.scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        task
    }

    async fn update_error(&self, number: u64) -> String {
        let refused = self.scheduler.update(project(), id(number)).await;
        refused.unwrap_err().to_string()
    }

    /// Why it is too early for a pull request of task 2, as the user is told before one is
    /// opened.
    async fn early(&self) -> Option<String> {
        let plan = self.scheduler.plan_pull_request(project(), id(2));
        plan.await.unwrap().target.early
    }

    fn is_pushed_next(&self) -> bool {
        let next = self.scheduler.tasks_to_push_of(&project()).unwrap();
        next.contains(&id(2))
    }

    /// The files in the diff of the pull request of task 2 on GitHub.
    fn shown_on_github(&self) -> String {
        let diff = ["diff", "--name-only", "main...nook/2"];
        nook_test_support::git(&self.github.repository(), &diff)
    }
}

/// How a card names the change of task 1.
fn change((before, after): &(String, String)) -> String {
    format!(
        "task 1 has commit {} now, and this one has its commit {}",
        &after[..8],
        &before[..8]
    )
}

#[tokio::test]
async fn a_change_before_the_start_is_in_the_start() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    let go = fixture.home.path().join("go");
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    let two = format!("{wait}; echo two > two");
    fixture.request_after(&[], &two).await;
    let third = fixture.request_after(&[1, 2], MORE).await;

    let (_, now) = fixture.change_the_first("echo better > code").await;
    fs::write(go, "").unwrap();
    let task = fixture.scheduler.wait(&project(), third).await.unwrap();

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let third = fixture.details_of(3).await;
    assert_eq!(fixture.file_at(start(&third).0, "code"), "better");
    assert!(fixture.parents(start(&third).0).starts_with(&now));
    assert_eq!(changed(&third), ["added"]);
}

#[tokio::test]
async fn a_change_while_the_later_one_runs_is_a_signal_until_it_is_brought_in() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;

    let commits = fixture
        .change_while_the_second_runs(MORE, "echo better > code")
        .await;

    let second = fixture.details_of(2).await;
    assert_eq!(second.task.state, TaskState::NeedsReview);
    let signals = |details: &TaskDetails| -> Vec<_> {
        let signals = details.signals.iter();
        signals
            .map(|signal| (signal.kind, signal.detail.clone()))
            .collect()
    };
    let expected = [(SignalKind::EarlierTaskChanged, change(&commits))];
    assert_eq!(signals(&second), expected);
    // The reason has it already.
    assert_eq!(second.task.about_earlier, None);
    let old = second.commit.unwrap();

    let task = fixture.update().await;

    let second = fixture.details_of(2).await;
    assert_eq!(signals(&second), []);
    assert_eq!(start(&second).0, commits.1);
    assert_eq!(changed(&second), ["added"]);
    let patch = fixture.diff();
    assert!(!patch.contains("better"), "{patch}");
    let commit = second.commit.unwrap();
    assert_eq!(
        fixture.parents(&commit),
        format!("{old} {}", commits.1),
        "nothing is rewritten"
    );
    assert_eq!(fixture.file_at(&commit, "code"), "better");
    assert_eq!(fixture.file_at("nook/2", "added"), "more");
    assert_eq!(
        fs::read_to_string(task.worktree.join("code")).unwrap(),
        "better\n"
    );
    assert!(!fixture.second().is_behind());
}

#[tokio::test]
async fn a_change_after_the_later_one_passed_keeps_it_from_a_pull_request() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;

    let commits = fixture.change_the_first("echo better > code").await;

    let says = Some(change(&commits));
    let task = fixture.second();
    assert_eq!(task.state, TaskState::Passed);
    assert_eq!(fixture.details_of(2).await.task.about_earlier, says);
    assert_eq!(fixture.early().await, says);
    // Also once the change is merged.
    fixture.push(id(1)).await;
    fixture.merge_and_ask(1, Merge::Commit).await;
    assert_eq!(fixture.second().about_earlier(), says);
    assert!(!fixture.is_pushed_next());

    fixture.update().await;

    assert_eq!(fixture.second().about_earlier(), None);
    assert!(fixture.is_pushed_next());
    fixture.push(id(2)).await;
    assert_eq!(fixture.shown_on_github(), "added");
}

/// What a person approved is right for them with the changes that the earlier task had then.
#[tokio::test]
async fn an_approval_settles_a_change_until_the_next_one() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    fixture
        .change_while_the_second_runs(MORE, "echo better > code")
        .await;

    fixture.approve(2).await;

    let waits = Some("it waits for the merge of task 1".to_owned());
    assert_eq!(fixture.second().about_earlier(), waits);
    let commits = fixture.change_the_first("echo best > code").await;
    assert_eq!(fixture.second().about_earlier(), Some(change(&commits)));
}

#[tokio::test]
async fn the_pull_request_opens_after_the_merge_with_only_its_own_changes() {
    for how in EVERY_WAY {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.pass_after(&[1], MORE).await;
        let waits = Some("it waits for the merge of task 1".to_owned());
        assert_eq!(fixture.second().about_earlier(), waits, "{how:?}");
        assert_eq!(fixture.early().await, waits, "{how:?}");
        assert!(!fixture.is_pushed_next(), "{how:?}");
        let mut pushes = JoinSet::new();
        pushes.spawn(fixture.scheduler.clone().push_passed_tasks());

        fixture.merge_and_ask(1, how).await;

        let task = fixture.until(|task| task.pull_request.is_some()).await;
        assert_eq!(task.state, TaskState::Passed, "{how:?}");
        assert_eq!(fixture.shown_on_github(), "added", "{how:?}");
        let second = fixture.details_of(2).await;
        assert_eq!(changed(&second), ["added"], "{how:?}");
        assert_eq!(second.push_failed, None, "{how:?}");
        // Only a branch that would show the changes of the first task is updated.
        let runs = if how == Merge::Commit { 1 } else { 2 };
        assert_eq!(second.runs, runs, "{how:?}");
        fixture.round().await;
        let problems = fixture.second().pull_request_problems().len();
        assert_eq!(problems, 0, "{how:?}");
    }
}

#[tokio::test]
async fn a_user_who_opens_it_after_a_squash_is_told_to_update_first() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    fixture.merge_and_ask(1, Merge::Squash).await;

    let early = fixture.early().await.unwrap();
    assert!(early.contains("`nook task update 2`"), "{early}");
    fixture.update().await;

    assert_eq!(fixture.early().await, None);
    let nothing = "task 2 already has the last changes of the tasks that it needs";
    assert_eq!(fixture.update_error(2).await, nothing);
}

#[tokio::test]
async fn an_update_that_conflicts_is_solved_by_the_agent() {
    for is_over in [true, false] {
        let fixture = Fixture::new();
        fixture.pass_after(&[], "echo mine > code").await;
        let ours = "echo ours > code";
        if is_over {
            fixture.pass_after(&[1], ours).await;
            fixture.change_the_first("echo better > code").await;
        } else {
            let better = "echo better > code";
            fixture.change_while_the_second_runs(ours, better).await;
        }
        let before = fixture.second();

        let refused = fixture.update_error(2).await;

        let says = "the changes of task 1 conflict with those of task 2 in code; \
                    a fix, `t` in the terminal UI, lets its agent solve that";
        assert_eq!(refused, says);
        let task = fixture.second();
        assert_eq!((task.state, &task.commit), (before.state, &before.commit));
        assert!(task.can_be_fixed());
        let plan = fixture.scheduler.plan_fix(project(), id(2)).await.unwrap();
        let faults = plan.faults();
        let tasks = "task 1".to_owned();
        assert_eq!(faults, [Fault::EarlierConflict { tasks }]);
        let start = task.update.unwrap().built_on.start;
        let evidence = format!("run `git merge {start}`");
        assert!(plan.prompt.contains(&evidence), "{}", plan.prompt);

        let merge = format!("git merge -q {start} || true; {ours}; git commit -qam Merge");
        let fix = fixture.scheduler.fix(project(), id(2), faults, merge, None);
        fix.await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();

        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let second = fixture.details_of(2).await;
        assert_eq!((second.signals.len(), second.update.as_ref()), (0, None));
        assert_eq!(changed(&second), ["code"]);
        assert!(!fixture.second().is_behind());
    }
}

#[tokio::test]
async fn an_update_after_the_merge_that_conflicts_is_left_to_the_user() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], "echo ours > code").await;
    fixture.github.merge(1, Merge::Squash);
    fixture.commit_on_github(|clone| {
        clone.write("code", "theirs\n");
    });
    let mut pushes = JoinSet::new();
    pushes.spawn(fixture.scheduler.clone().push_passed_tasks());
    fixture.round().await;

    let task = fixture.until(|task| task.push_failed.is_some()).await;

    assert_eq!(
        (task.state, task.pull_request.as_ref()),
        (TaskState::Passed, None)
    );
    let detail = task.push_failed.as_ref().unwrap().detail.clone();
    assert!(detail.contains("`t` in the terminal UI"), "{detail}");
    assert!(task.can_be_fixed());
}

#[tokio::test]
async fn an_update_waits_for_a_slot_only_if_nook_wants_it() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    let go = fixture.home.path().join("go");
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    for _ in 0..10 {
        fixture.request_after(&[], &wait).await;
    }
    let mut pushes = JoinSet::new();
    pushes.spawn(fixture.scheduler.clone().push_passed_tasks());
    fixture.merge_and_ask(1, Merge::Squash).await;

    let refused = fixture.update_error(2).await;
    assert!(refused.starts_with("all 10 slots"), "{refused}");
    fs::write(go, "").unwrap();

    let task = fixture.until(|task| task.pull_request.is_some()).await;
    assert_eq!(task.push_failed, None);
    assert_eq!(fixture.shown_on_github(), "added");
}

#[tokio::test]
async fn an_update_is_refused_if_there_is_nothing_to_bring_in_or_the_user_rejected_it() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    let alone = "task 1 did not start from the changes of another task";
    assert_eq!(fixture.update_error(1).await, alone);
    fixture
        .change_while_the_second_runs(MORE, "echo better > code")
        .await;
    let reason = "wrong".to_owned();
    let rejected = Verdict::Rejected { reason };
    let scheduler = &fixture.scheduler;
    let decided = scheduler.decide(project(), id(2), None, rejected);
    decided.await.unwrap();

    let refused = fixture.update_error(2).await;

    assert_eq!(
        refused,
        "task 2 was rejected by the user, so it is not updated"
    );
    fixture
        .scheduler
        .drop_task(project(), id(2), None)
        .await
        .unwrap();
    let refused = fixture.update_error(2).await;
    assert!(refused.starts_with("task 2 is dropped"), "{refused}");
}
