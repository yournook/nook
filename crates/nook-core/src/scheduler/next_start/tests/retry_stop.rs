//! Tests of the stop of the automatic retries, see [`crate::retry_stop`].
//! They protect `docs/task-model.md#tasks-that-run-again` and
//! `docs/terminal-ui/stopped-retries.md#retrying-one-task`.

use super::*;
use crate::config::RetryRule;
use crate::event::{ConfigRecorded, NotDropped};
use crate::protocol::{Request, Response};
use crate::pull_request::closing::samples::sample_not_dropped;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::{PullRequestState, PullRequestStatus};
use crate::queue::Reschedule;
use crate::retry_stop::{FAILURES_IN_A_ROW, RetryStop};
use crate::scheduler::fixture::{asked, listed};
use crate::status::TaskReport;
use crate::store::fixture::change;
use crate::subscription::Subscription;
use crate::task::event::samples::sample_limit;

/// Why a task says that it waits.
const HELD: &str = "waiting because the automatic retries of the project are stopped";

/// An agent that does what is asked of it only if a person wrote "keep the name".
fn fails() -> App {
    let script = "case \"$0\" in *\"keep the name\"*) echo x > fixed;; *) exit 1;; esac";
    app(script, &format!("{RETRY}{NEEDS_FIXED}"))
}

impl App {
    /// The automatic retries of another task, which only the store has, fail until those of the
    /// project are stopped. It has none left then.
    pub(in crate::scheduler) fn stop_retries(&self) -> RetryStop {
        let id = self.fail_retries(FAILURES_IN_A_ROW);
        let stop = self.retry_stop().unwrap();
        assert_eq!(stop.task, id);
        stop
    }

    /// As many automatic retries of another task, which only the store has, fail. Returns it.
    pub(super) fn fail_retries(&self, times: u32) -> TaskId {
        let mut store = self.open_store();
        let task = store.create_task(|id| created(&format!("other/{id}")));
        let id = task.unwrap().id;
        let retry = RetryRule {
            max: FAILURES_IN_A_ROW,
            wait: Duration::ZERO,
            on: vec![Failure::Agent],
        };
        let config = ConfigRecorded {
            retry,
            ..sample_config()
        };
        store.record(id, Event::ConfigRecorded(config)).unwrap();
        let mut fire = |trigger| {
            let state = store.task(id).unwrap().state;
            let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
            store.change_state(id, change).unwrap();
        };
        fire(Trigger::PreparationFailed);
        for _ in 0..times {
            fire(Trigger::AutoRetry);
            fire(Trigger::PreparationFailed);
        }
        id
    }

    fn retry_stop(&self) -> Option<RetryStop> {
        self.open_store().retry_stop().unwrap()
    }

    async fn allow_retries(&self) {
        let project = self.project.clone();
        let answer = asked(&self.scheduler, Request::AllowRetries { project }).await;
        assert_eq!(answer, Response::RetryStop { stop: None });
    }

    /// A task that failed and waits in the queue for its automatic retry, because the task that is
    /// returned too has the only slot until [`Self::let_go`].
    async fn queued_retry() -> (Self, Task, Task) {
        let (app, failed, slow) = Self::failed_without_a_slot().await;
        let queued = app.start_as(failed.id, failed.next_start().unwrap()).await;
        assert_eq!(queued.state, TaskState::Queued);
        (app, queued, slow)
    }

    /// The same before its retry is due. Its agent is `first`, and `fake` does the same.
    async fn failed_without_a_slot() -> (Self, Task, Task) {
        // A copy, so another daemon ran the task that failed.
        let app = Self::copied(&["failed_without_a_slot"], async || {
            let script = format!(
                "case \"$0\" in *slow*) touch started; {HOLD};; \
                 *\"keep the name\"*) echo x > fixed;; *) exit 1;; esac"
            );
            let first = format!(
                "[[agent]]\nname = \"first\"\ncommand = \"/bin/sh\"\n\
                 args = [\"-c\", '''{script}''', \"{{prompt}}\"]\n"
            );
            let app = app(&script, &format!("{RETRY}{NEEDS_FIXED}{first}"));
            app.run_to_a_retry().await;
            app
        });
        let app = app.await;
        app.write_hold();
        let failed = app.task(TaskId::new(1).unwrap());
        let slow = NewTask::new(app.project.clone(), Work::Prompt("slow".to_owned()));
        let slow = app.scheduler.request(slow).await.unwrap();
        until_there(slow.worktree.join("started")).await;
        (app, failed, slow)
    }

    /// What a client hears of the task `id`.
    async fn report(&self, id: TaskId) -> TaskReport {
        let (tasks, _) = listed(&self.scheduler, &self.project).await;
        tasks.into_iter().find(|task| task.id == id).unwrap()
    }
}

#[tokio::test]
async fn no_automatic_retry_starts_until_a_person_allows_it_also_after_a_restart() {
    let mut app = fails();
    let failed = app.run_one().await;
    let (id, planned) = (failed.id, failed.next_start().unwrap());
    let plan = [(app.project.clone(), id, planned)];
    assert_eq!(app.planned().await, plan);

    let stop = app.stop_retries();

    for _ in 0..2 {
        assert_eq!(app.planned().await, []);
        // One that was found just before the stop.
        let task = app.start_as(id, planned).await;
        assert_eq!((task.state, task.runs), (TaskState::Error, 1));
        assert_eq!(app.failed_starts(id), 0, "nothing is wrong with the task");
        assert_eq!(app.retry_stop(), Some(stop));
        let environment = [("PATH", system_path())].into_iter().collect();
        app.scheduler.close().shutdown().await;
        recover(&app.nook).await.unwrap();
        app.scheduler = Scheduler::new(app.nook.clone(), Arc::new(Supervisor::new()), environment);
    }
    // Another task runs, and it can fail too.
    let other = app.run_one().await;
    assert_eq!((other.state, other.runs), (TaskState::Error, 1));

    app.allow_retries().await;

    assert_eq!(app.retry_stop(), None);
    let other = (app.project.clone(), other.id, other.next_start().unwrap());
    let [plan] = plan;
    let mut planned_now = app.planned().await;
    planned_now.sort_by_key(|(_, id, _)| *id);
    assert_eq!(planned_now, [plan, other]);
    until_retry_fails(&app.scheduler, app.start_as(id, planned)).await;
    let retried = app.ended(id).await;
    assert_eq!((retried.state, retried.runs), (TaskState::Error, 2));
}

/// What `follows` hears next about the stop, in all messages up to that.
async fn hears_of_stop(follows: &mut Subscription) -> Option<RetryStop> {
    loop {
        let next = timeout(DEADLINE, follows.next()).await;
        let mut told = Vec::new();
        for message in next.expect("it is told").unwrap() {
            if let Response::RetryStop { stop } = message {
                told.push(stop);
            }
        }
        assert!(told.len() < 2, "{told:?}");
        if let Some(stop) = told.pop() {
            return stop;
        }
    }
}

#[tokio::test]
async fn who_follows_the_project_hears_of_the_stop_once_and_when_it_ends() {
    let app = fails();
    let follow = || app.scheduler.subscribe(app.project.clone(), None);
    let mut follows = follow().await.unwrap();
    assert_eq!(hears_of_stop(&mut follows).await, None);

    let stop = app.stop_retries();
    // It is told with the next event, and not again with those after it.
    app.run_one().await;
    assert_eq!(hears_of_stop(&mut follows).await, Some(stop));
    let mut later = follow().await.unwrap();
    assert_eq!(hears_of_stop(&mut later).await, Some(stop));
    app.run_one().await;
    app.allow_retries().await;

    assert_eq!(hears_of_stop(&mut follows).await, None);
    assert_eq!(hears_of_stop(&mut later).await, None);
}

#[tokio::test]
async fn the_daemon_looks_again_at_once_when_a_person_allows_the_retries() {
    let app = fails();
    app.stop_retries();
    let was_woken = async || {
        tokio::select! {
            biased;
            () = app.scheduler.0.to_start.notified() => true,
            () = std::future::ready(()) => false,
        }
    };
    was_woken().await;
    assert!(!was_woken().await);
    app.allow_retries().await;
    assert!(was_woken().await);

    let project = "nowhere".parse().unwrap();
    let error = app.scheduler.allow_retries(project).await.unwrap_err();
    assert!(error.to_string().contains("nowhere"), "{error}");
}

#[tokio::test]
async fn a_resume_after_a_limit_comes_also_while_the_retries_are_stopped() {
    let app = fails();
    app.stop_retries();
    let mut store = app.open_store();
    let id = store.create_task(|_| created("nook/limit")).unwrap().id;
    let runs = change(TaskState::Preparing, TaskState::Running, "it runs");
    store.change_state(id, runs).unwrap();
    let end = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "limit".to_owned());
    let end = end.unwrap().with_usage_limit(Some(sample_limit()));
    let stopped = store.change_state(id, end.waiting_for_limit(true)).unwrap();

    let planned = stopped.next_start().unwrap();
    assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);
    assert_eq!(app.report(id).await.starts.retry_stop, None);
}

#[tokio::test]
async fn each_task_that_would_be_retried_says_that_the_retries_are_stopped() {
    let (app, queued, slow) = App::queued_retry().await;
    assert_eq!(app.report(queued.id).await.starts.retry_stop, None);
    let (_, next) = listed(&app.scheduler, &app.project).await;
    assert_eq!(next.unwrap().reason, "the only slot is in use");

    let stop = app.stop_retries();

    let held = app.report(queued.id).await;
    assert_eq!(held.starts.retry_stop, Some(stop));
    assert_eq!(held.reason, HELD);
    let (_, next) = listed(&app.scheduler, &app.project).await;
    let says = "the automatic retries of the project are stopped";
    let next = next.unwrap();
    assert_eq!((next.task, &*next.reason), (queued.id, says));
    // Neither the one that caused it, which has none left, nor a task that runs is held.
    for id in [stop.task, slow.id] {
        assert_eq!(app.report(id).await.starts.retry_stop, None, "{id}");
    }
    // A task that waits behind it in the queue comes before it.
    let after = app.request().await;
    let (_, next) = listed(&app.scheduler, &app.project).await;
    assert_eq!(next.unwrap().task, after);
    // Only while they are stopped.
    app.allow_retries().await;
    let (_, next) = listed(&app.scheduler, &app.project).await;
    assert_eq!(next.unwrap().task, queued.id);
    let stop = app.stop_retries();

    app.let_go();
    let after = app.ended(after).await;
    let planned = after.next_start().unwrap();
    let report = app.report(after.id).await;
    // The plan stays, and so does what went wrong.
    assert_eq!(report.starts.next_start, Some(planned));
    assert_eq!(report.starts.retry_stop, Some(stop));
    assert_eq!(report.reason, after.reason);
    assert_eq!(app.task(queued.id).state, TaskState::Queued);

    let project = app.project.clone();
    let answer = asked(&app.scheduler, Request::ListTasks { project }).await;
    let Response::Tasks { retry_stop, .. } = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(retry_stop, Some(stop));
}

#[tokio::test]
async fn a_retry_that_waits_in_the_queue_starts_once_the_retries_are_allowed() {
    let (app, queued, slow) = App::queued_retry().await;
    app.stop_retries();
    app.let_go();
    app.ended(slow.id).await;
    app.until_over(slow.id).await;
    assert_eq!(app.task(queued.id).state, TaskState::Queued);

    until_retry_fails(&app.scheduler, app.allow_retries()).await;

    let retried = app.ended(queued.id).await;
    assert_eq!((retried.state, retried.runs), (TaskState::Error, 2));
    assert_eq!(retried.retries.report().unwrap().had, 1);
}

#[tokio::test]
async fn a_person_retries_one_task_and_the_others_stay_held() {
    let app = fails();
    let failed = app.run_one().await;
    let stop = app.stop_retries();
    let prompt = Some("keep the name".to_owned());
    let retry = app
        .scheduler
        .retry(app.project.clone(), failed.id, prompt, None);
    retry.await.unwrap();
    let retried = app.ended(failed.id).await;
    assert_eq!((retried.state, retried.runs), (TaskState::Passed, 2));
    assert_eq!(app.retry_stop(), Some(stop), "a pass does not allow them");
}

#[tokio::test]
async fn a_person_takes_the_retry_that_is_held_in_the_queue() {
    for resumes in [false, true] {
        let (app, queued, _) = App::queued_retry().await;
        let stop = app.stop_retries();
        let (scheduler, project) = (&app.scheduler, || app.project.clone());
        let last = app.open_store().last_seq().unwrap();
        let agent = Some("nobody".to_owned());
        let refused = scheduler.retry(project(), queued.id, None, agent).await;
        assert!(refused.unwrap_err().to_string().contains("nobody"));
        assert_eq!(app.open_store().last_seq().unwrap(), last);

        let prompt = Some("keep the name".to_owned());
        let taken = if resumes {
            scheduler.resume(project(), queued.id, prompt, true).await
        } else {
            scheduler.retry(project(), queued.id, prompt, None).await
        };

        assert_eq!(taken.unwrap().state, TaskState::Queued);
        let report = app.report(queued.id).await;
        assert_eq!(report.starts.retry_stop, None);
        assert_ne!(report.reason, HELD);
        app.let_go();
        let ended = app.ended(queued.id).await;
        assert_eq!((ended.state, ended.runs), (TaskState::Passed, 2));
        assert_eq!(ended.retries.report().unwrap().had, 0);
        assert!(app.last_prompt(queued.id).contains("keep the name"));
        assert_eq!(app.retry_stop(), Some(stop));
    }
}

#[tokio::test]
async fn another_agent_that_a_person_gives_a_held_retry_is_told_everything() {
    let (app, failed, _) = App::failed_without_a_slot().await;
    // Nook wants to go on in the conversation that the first agent had.
    let mut store = app.open_store();
    let session = SessionReported {
        session: "a".to_owned(),
        transcript: None,
    };
    store
        .record(failed.id, Event::SessionReported(session))
        .unwrap();
    let why = "test".to_owned();
    let retry = StateChanged::new(failed.state, Trigger::AutoRetryAtLimit, why).unwrap();
    let retry = retry.resuming(true, false).with_retry(Retry {
        prompt: None,
        agent: "first".to_owned(),
        interactive: false,
        fix: Vec::new(),
    });
    store.change_state(failed.id, retry).unwrap();
    let history = store.history(failed.id).unwrap();
    assert_eq!(history.goes_on_in().unwrap().agent, "first");
    let changed = async || {
        let change = Reschedule {
            agent: Some("fake".to_owned()),
            ..Reschedule::default()
        };
        let project = app.project.clone();
        let changed = app.scheduler.change_task(project, failed.id, change);
        changed.await.unwrap_err().to_string()
    };
    let refused = "task 1 was resumed in a conversation of the agent first, which no other agent \
                   knows; ";
    let instead = "drop it, and then retry it with another agent";
    assert_eq!(changed().await, format!("{refused}{instead}"));
    app.stop_retries();
    // The person can have that at once then, which is what follows.
    let instead = "`nook task retry 1 --agent fake` begins a new one";
    assert_eq!(changed().await, format!("{refused}{instead}"));

    let (prompt, agent) = ("keep the name".to_owned(), "fake".to_owned());
    let (project, scheduler) = (app.project.clone(), &app.scheduler);
    let taken = scheduler.retry(project, failed.id, Some(prompt), Some(agent));
    assert_eq!(taken.await.unwrap().state, TaskState::Queued);
    app.let_go();

    let ended = app.ended(failed.id).await;
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    let told = app.last_prompt(failed.id);
    for text in ["a prompt", "keep the name"] {
        assert!(told.contains(text), "{text}: {told}");
    }
    let history = app.open_store().history(failed.id).unwrap();
    let last = history.agent_runs.last().unwrap();
    assert_eq!((&*last.agent, last.resumed), ("fake", false));
}

/// To allow the retries would not start it, so it does not say that this is why it waits.
#[tokio::test]
async fn a_retry_that_waits_after_a_refused_drop_is_not_held_by_the_stop() {
    let (app, queued, _slow) = App::queued_retry().await;
    let stop = app.stop_retries();
    let mut store = app.open_store();
    let closed = PullRequestStatus {
        state: PullRequestState::Closed,
        ..sample_status()
    };
    for event in [
        Event::PullRequestRecorded(sample_pull_request()),
        Event::PullRequestObserved(Box::new(closed)),
    ] {
        store.record(queued.id, event).unwrap();
    }
    let held = app.report(queued.id).await;
    assert_eq!(held.starts.retry_stop, Some(stop));
    let says = "the automatic retries of the project are stopped";
    assert!(held.reason.contains(says), "{}", held.reason);

    let refused = NotDropped {
        refused: true,
        ..sample_not_dropped()
    };
    store.record(queued.id, Event::NotDropped(refused)).unwrap();

    let left = app.report(queued.id).await;
    assert_eq!(left.starts.retry_stop, None);
    assert!(!left.reason.contains(says), "{}", left.reason);
}

#[tokio::test]
async fn a_held_retry_starts_at_once_for_a_person_if_a_slot_is_free() {
    let (app, queued, slow) = App::queued_retry().await;
    app.stop_retries();
    app.let_go();
    app.ended(slow.id).await;
    app.until_over(slow.id).await;
    assert_eq!(app.task(queued.id).state, TaskState::Queued);

    let retry = app
        .scheduler
        .retry(app.project.clone(), queued.id, None, None);
    let taken = retry.await.unwrap();

    assert_ne!(taken.state, TaskState::Queued, "{}", taken.reason);
    assert_eq!(app.ended(queued.id).await.runs, 2);
}
