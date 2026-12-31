//! Tests of what GitHub is asked by a command and by a round at once. The fake GitHub holds
//! its answers back, so each test decides which one arrives first.

use tokio::task::JoinHandle;

use super::*;
use crate::Error;
use crate::records::pull_request::MergeMethod;

const PASSED: &[(&str, Option<&str>)] = &[("test", Some("SUCCESS"))];
const FAILED: &[(&str, Option<&str>)] = &[("test", Some("FAILURE"))];
const CI_FAILED: &str = "CI failed: test";
const NONE: [&str; 0] = [];

impl Fixture {
    /// Starts `asking`, and returns once GitHub has its answer, which waits as `name`.
    async fn hold<T: Send + 'static>(
        &self,
        name: &str,
        asking: impl Future<Output = T> + Send + 'static,
    ) -> JoinHandle<T> {
        self.github.hold_next_answer(name);
        let asking = tokio::spawn(asking);
        let held = self.github.held(name);
        self.wait_for(move || held.exists()).await;
        asking
    }

    /// Hands the answer `name` out, and returns what came of `asking` for it.
    async fn hand_out<T>(&self, name: &str, asking: JoinHandle<T>) -> T {
        self.github.hand_out(name);
        asking.await.unwrap()
    }

    /// A round beside whatever else the test does. Only one goes on at a time, so what is
    /// asked beside it has to be a command.
    fn another_round(&self) -> impl Future<Output = ()> + Send + 'static {
        let scheduler = self.scheduler.clone();
        async move {
            let round = move || scheduler.ask_about_project(&project(), &mut Memory::default());
            spawn_blocking(round).await.unwrap();
        }
    }

    async fn wait_for(&self, is_there: impl Fn() -> bool + Send + 'static) {
        let wait = move || wait_until(LONG, || is_there().then_some(()).ok_or(()));
        spawn_blocking(wait).await.unwrap();
    }

    fn comment(&self) {
        self.github.set_comments(1, &[("mika", "MEMBER", "Nice.")]);
    }
}

#[tokio::test]
async fn a_fix_goes_by_its_own_answer_if_an_older_one_arrives_while_it_waits() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, FAILED);
    let plan = fixture
        .scheduler
        .plan_fix(project(), id(1), 0)
        .await
        .unwrap();
    fixture.github.set_checks(1, PASSED);
    let round = fixture.hold("older", fixture.another_round()).await;
    fixture.github.set_checks(1, FAILED);
    let scheduler = fixture.scheduler.clone();
    let script = "echo fixed > code".to_owned();
    let fix = async move {
        let fix = scheduler.fix(project(), id(1), plan.faults(), script, plan.as_of, None);
        fix.await
    };
    let fix = fixture.hold("newer", fix).await;

    fixture.hand_out("older", round).await;
    assert_eq!(fixture.problems(), NONE);
    fixture.hand_out("newer", fix).await.unwrap();

    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(fixture.details().await.runs, 2);
}

#[tokio::test]
async fn a_merge_goes_by_its_own_answer_if_an_older_one_arrives_while_it_waits() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, PASSED);
    let plan = fixture.scheduler.plan_merge(project(), id(1));
    let target = plan.await.unwrap().target;
    fixture.comment();
    let round = fixture.hold("older", fixture.another_round()).await;
    fixture.github.set_checks(1, FAILED);
    let scheduler = fixture.scheduler.clone();
    let merge = async move {
        let merge =
            scheduler.merge_pull_request(project(), id(1), target, Some(MergeMethod::Merge));
        merge.await
    };
    let merge = fixture.hold("newer", merge).await;

    fixture.hand_out("older", round).await;
    assert_eq!(fixture.status().comments.len(), 1);
    assert_eq!(fixture.problems(), NONE);
    let refused: Result<Task, Error> = fixture.hand_out("newer", merge).await;

    let expected = "pull request #1 cannot be merged now: CI failed: test";
    assert_eq!(refused.unwrap_err().to_string(), expected);
    assert_eq!(fixture.github.merges(), Vec::<serde_json::Value>::new());
    assert_eq!(fixture.problems(), [CI_FAILED]);
}

/// Getting the log of a job takes a while too, after the answer about the pull request is
/// recorded.
#[tokio::test]
async fn an_older_answer_that_arrives_while_the_log_is_read_changes_nothing() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, PASSED);
    fixture.comment();
    let round = fixture.hold("older", fixture.another_round()).await;
    fixture.github.set_checks(1, FAILED);
    fixture.github.set_job_log(100, "it broke\n");
    let scheduler = fixture.scheduler.clone();
    let plan = async move { scheduler.plan_fix(project(), id(1), 0).await };
    let plan = fixture.hold("newer", plan).await;
    fixture.github.hold_next_answer("log");
    fixture.github.hand_out("newer");
    let held = fixture.github.held("log");
    fixture.wait_for(move || held.exists()).await;

    fixture.hand_out("older", round).await;
    assert_eq!(fixture.problems(), [CI_FAILED]);
    let plan = fixture.hand_out("log", plan).await.unwrap();

    assert_eq!(plan.faults[0].details, ["it broke"]);
    assert_eq!(fixture.problems(), [CI_FAILED]);
}

/// The log of the first task is on its way then, and that of the second one would be next.
#[tokio::test]
async fn tasks_that_are_dropped_while_a_log_is_read_stay_as_they_are_and_need_no_other_log() {
    let fixture = Fixture::with_two().await;
    for number in [1, 2] {
        fixture.push(id(number)).await;
        fixture.github.set_checks(number, FAILED);
        fixture.github.set_job_log(100 * number, "it broke\n");
    }
    let round = fixture.hold("statuses", fixture.another_round()).await;
    fixture.github.hold_next_answer("log");
    fixture.github.hand_out("statuses");
    let held = fixture.github.held("log");
    fixture.wait_for(move || held.exists()).await;
    assert_eq!(fixture.problems(), [CI_FAILED]);
    for number in [1, 2] {
        let dropped = fixture.scheduler.drop_task(project(), id(number), None);
        assert_eq!(dropped.await.unwrap().task.state, TaskState::Dropped);
    }
    let dropped = fixture.store().tasks().unwrap();

    fixture.hand_out("log", round).await;

    assert_eq!(fixture.store().tasks().unwrap(), dropped);
    let requests = fixture.github.requests();
    let is_for_second = |request: &String| request.contains("/actions/jobs/200/logs");
    assert!(!requests.iter().any(is_for_second), "{requests:?}");
}

#[tokio::test]
async fn an_older_answer_that_arrives_last_does_not_replace_the_newer_one() {
    // The newer answer says what was known before, or something else.
    for has_news in [false, true] {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.github.set_checks(1, PASSED);
        fixture.round().await;
        fixture.github.set_checks(1, FAILED);
        let round = fixture.hold("older", fixture.another_round()).await;
        fixture.github.set_checks(1, PASSED);
        if has_news {
            fixture.comment();
        }
        let plan = fixture.scheduler.plan_merge(project(), id(1)).await;
        plan.unwrap();
        let events = fixture.events();

        fixture.hand_out("older", round).await;

        assert_eq!(fixture.problems(), NONE, "{has_news}");
        assert_eq!(fixture.events(), events, "{has_news}");
        // The next question is newer again.
        fixture.github.set_checks(1, FAILED);
        fixture.round().await;
        assert_eq!(fixture.problems(), [CI_FAILED], "{has_news}");
    }
}

#[tokio::test]
async fn a_command_goes_by_the_answer_to_a_later_round_if_that_arrives_first() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, PASSED);
    let scheduler = fixture.scheduler.clone();
    let plan = async move { scheduler.plan_merge(project(), id(1)).await };
    let plan = fixture.hold("older", plan).await;
    fixture.github.set_checks(1, FAILED);
    fixture.round().await;

    let refused = fixture.hand_out("older", plan).await;

    let expected = "pull request #1 cannot be merged now: CI failed: test";
    assert_eq!(refused.unwrap_err().to_string(), expected);
    assert_eq!(fixture.problems(), [CI_FAILED]);
}

#[tokio::test]
async fn an_answer_from_before_a_push_says_nothing_about_the_new_commit() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, FAILED);
    let round = fixture.hold("older", fixture.another_round()).await;
    fixture.talk().await;
    fixture.say("echo more > code").await;
    fixture.push(id(1)).await;
    let pushed = fixture.task();

    fixture.hand_out("older", round).await;

    assert_eq!(fixture.task(), pushed);
}

#[tokio::test]
async fn an_answer_from_before_a_merge_does_not_open_the_pull_request_again() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, PASSED);
    let round = fixture.hold("older", fixture.another_round()).await;
    fixture.github.merge(1, Merge::Commit);
    // It finds that there is nothing left to merge.
    let plan = fixture.scheduler.plan_merge(project(), id(1)).await;
    plan.unwrap_err();
    let merged = fixture.task();
    assert_eq!(merged.state, TaskState::Merged);

    fixture.hand_out("older", round).await;

    assert_eq!(fixture.task(), merged);
    assert_eq!(fixture.status().state, PullRequestState::Merged);
}
