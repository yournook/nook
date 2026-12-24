//! Tests of a task that keeps in step with the earlier one whose changes it started from.

use super::start::{changed, start};
use super::*;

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
async fn a_change_after_the_later_one_passed_is_shown_until_it_is_brought_in() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    assert_eq!(fixture.second().about_earlier(), None);

    let commits = fixture.change_the_first("echo better > code").await;

    let task = fixture.second();
    assert_eq!(task.state, TaskState::Passed);
    assert!(task.is_behind());
    let says = Some(change(&commits));
    assert_eq!(fixture.details_of(2).await.task.about_earlier, says);

    fixture.update().await;

    let second = fixture.details_of(2).await;
    assert_eq!(second.task.about_earlier, None);
    assert_eq!(second.signals.len(), 0);
    assert_eq!(changed(&second), ["added"]);
    let nothing = "task 2 already has the last changes of the tasks that it needs";
    assert_eq!(fixture.update_error(2).await, nothing);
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

    assert_eq!(fixture.second().about_earlier(), None);
    assert!(!fixture.second().is_behind());
    let commits = fixture.change_the_first("echo best > code").await;
    assert_eq!(fixture.second().about_earlier(), Some(change(&commits)));
}

#[tokio::test]
async fn an_update_that_conflicts_changes_nothing() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    fixture
        .change_while_the_second_runs("echo ours > code", "echo better > code")
        .await;
    let before = fixture.second();

    let refused = fixture.update_error(2).await;

    let says = "the last changes of task 1 conflict with those of task 2 in code, so it was not \
                updated";
    assert_eq!(refused, says);
    let task = fixture.second();
    assert_eq!(
        (task.state, &task.commit, task.runs),
        (before.state, &before.commit, before.runs)
    );
    assert!(task.is_behind());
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
