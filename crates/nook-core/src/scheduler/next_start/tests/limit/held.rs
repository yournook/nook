//! Tests of a resume by a person of a task whose automatic retry the stop holds in the queue, see
//! [`crate::retry_stop::resume`]. They are here for the agent that has a conversation.

use super::*;
use crate::protocol::{Request, Response};
use crate::scheduler::fixture::asked;
use crate::status::TaskDetails;

/// The first text of each task.
const FIRST: &str = "a prompt";

/// In the arguments of an agent that goes on in its conversation.
const SESSION: &str = "0a218508";

const FIXES: &str = "echo x > fixed; exit 0";

/// The first task waits in the queue for its automatic retry, which the stop holds back, because
/// the second one has the only slot. The run 1 was of the first task, 2 is of the second, and 3
/// will be the retry. `before` happens before Nook plans the retry.
async fn held(before: impl FnOnce(&App)) -> (App, Task, TaskId) {
    let app = limited(&format!("{RETRY}{NEEDS_FIXED}"));
    let id = app.request().await;
    app.work(1, 1).await;
    let failed = app.ended(id).await;
    let slow = app.request().await;
    app.until_begun(2).await;
    before(&app);
    let queued = app.start_as(id, failed.next_start().unwrap()).await;
    assert_eq!(queued.state, TaskState::Queued, "{}", queued.reason);
    app.stop_retries();
    (app, queued, slow)
}

impl App {
    async fn resume(
        &self,
        id: TaskId,
        prompt: Option<&str>,
        or_retry: bool,
    ) -> Result<Task, crate::Error> {
        let prompt = prompt.map(str::to_owned);
        let resumed = self
            .scheduler
            .resume(self.project.clone(), id, prompt, or_retry);
        resumed.await
    }

    /// Checks that a resume of the held retry `id` is refused because of `why`, that it changes
    /// nothing, and that the task says so before.
    async fn assert_refused(&self, id: TaskId, or_retry: bool, why: &str) {
        let events = self.open_store().events(id).unwrap();
        let details = self.details(id).await;
        let refused = self.resume(id, Some("more"), or_retry).await.unwrap_err();
        let refused = refused.to_string();
        assert!(refused.contains(why), "{refused}");
        let instead = format!("; `nook task retry {id}` lets the retry that waits start, in a new");
        assert!(refused.contains(&instead), "{refused}");
        assert_eq!(details.refusal_to_resume().unwrap(), refused);
        assert!(details.about_resume().unwrap().starts_with("no, "));
        assert_eq!(details.if_resumed, None);
        assert_eq!(self.open_store().events(id).unwrap(), events);
    }

    /// Lets the second task end, so that the first one gets the slot.
    async fn free_slot(&self, slow: TaskId) {
        self.work(2, 2).await;
        self.ended(slow).await;
    }

    /// Lets the agent of the retry `id` do its work, and returns what it was told.
    async fn retry_passes(&self, id: TaskId) -> String {
        self.until_begun(3).await;
        self.talk_in(3, &self.record_of(3));
        self.go(3, FIXES);
        let ended = self.ended(id).await;
        assert_eq!((ended.state, ended.runs), (TaskState::Passed, 2));
        self.last_prompt(id)
    }

    /// What a client hears about the task `id`.
    async fn details(&self, id: TaskId) -> TaskDetails {
        let project = self.project.clone();
        let answer = asked(&self.scheduler, Request::ShowTask { project, task: id }).await;
        let Response::TaskDetails(details) = answer else {
            panic!("{answer:?}");
        };
        *details
    }

    /// Whether the last run of `id` goes on in a conversation, as `nook task resume` asks.
    async fn is_resumed(&self, id: TaskId) -> bool {
        let details = self.details(id).await;
        details.agent_runs.last().unwrap().resumed
    }
}

fn link_to_itself(path: &Path) {
    fs::remove_file(path).unwrap();
    symlink(path, path).unwrap();
}

/// The agent knows the first text, and is asked for it again.
#[tokio::test]
async fn a_held_retry_that_a_person_resumes_goes_on_and_is_told_a_repeated_text() {
    for or_retry in [false, true] {
        let (app, queued, slow) = held(|_| {}).await;
        let id = queued.id;
        let details = app.details(id).await;
        assert_eq!(details.about_resume().as_deref(), Some("yes"));
        assert!(!details.if_resumed.unwrap().talks);

        let taken = app.resume(id, Some(FIRST), or_retry).await.unwrap();

        assert_eq!(taken.state, TaskState::Queued);
        assert!(app.is_resumed(id).await);
        app.free_slot(slow).await;
        let told = app.retry_passes(id).await;
        assert!(app.args(3).contains(SESSION), "{}", app.args(3));
        let asked = format!("## What the user asked for since you stopped\n\n{FIRST}\n");
        assert!(told.contains(&asked), "{told}");
        assert!(told.contains("The user wants you to go on now"), "{told}");
    }
}

#[tokio::test]
async fn a_held_retry_whose_conversation_is_gone_begins_a_new_one_only_if_the_person_wants_that() {
    let (app, queued, slow) = held(|_| {}).await;
    let id = queued.id;
    fs::remove_file(app.record_of(1)).unwrap();
    app.assert_refused(id, false, "the record of its last conversation is gone")
        .await;

    app.resume(id, Some("keep the name"), true).await.unwrap();

    assert!(!app.is_resumed(id).await, "the command says so");
    // Also if it is there again.
    fs::write(app.record_of(1), "{\"type\":\"user\"}\n").unwrap();
    app.free_slot(slow).await;
    let told = app.retry_passes(id).await;
    assert!(!app.args(3).contains(SESSION), "{}", app.args(3));
    for text in [FIRST, "keep the name"] {
        assert!(told.contains(text), "{told}");
    }
}

#[tokio::test]
async fn a_conversation_that_cannot_be_read_now_is_not_given_up_for_a_held_retry() {
    let (app, queued, _slow) = held(|_| {}).await;
    link_to_itself(&app.record_of(1));
    for or_retry in [false, true] {
        let why = "the record of its last conversation cannot be read";
        app.assert_refused(queued.id, or_retry, why).await;
    }
}

/// The conversation is lost only after the resume.
#[tokio::test]
async fn a_held_retry_that_a_person_resumed_asks_them_if_its_conversation_is_gone_by_then() {
    for or_retry in [false, true] {
        let (app, queued, slow) = held(|_| {}).await;
        let id = queued.id;
        app.resume(id, None, or_retry).await.unwrap();
        fs::remove_file(app.record_of(1)).unwrap();
        app.free_slot(slow).await;
        if or_retry {
            let told = app.retry_passes(id).await;
            assert!(!app.args(3).contains(SESSION), "{}", app.args(3));
            assert!(told.contains(FIRST), "{told}");
            continue;
        }
        let ended = app.ended(id).await;
        assert_eq!(ended.state, TaskState::Failed, "{}", ended.reason);
        let asks = "retry the task in a new conversation?";
        assert!(ended.reason.ends_with(asks), "{}", ended.reason);
        assert!(!app.run_dir(3).exists(), "no agent started");
    }
}

#[tokio::test]
async fn a_held_retry_for_which_nook_planned_a_new_conversation_cannot_be_resumed() {
    let (app, queued, slow) = held(|app| fs::remove_file(app.record_of(1)).unwrap()).await;
    let id = queued.id;
    // It could go on by now, and the run does not.
    fs::write(app.record_of(1), "{\"type\":\"user\"}\n").unwrap();
    let why = "the retry that waits begins a new conversation";
    app.assert_refused(id, false, why).await;

    app.resume(id, None, true).await.unwrap();

    assert!(!app.is_resumed(id).await);
    app.free_slot(slow).await;
    assert!(app.retry_passes(id).await.contains(FIRST));
    assert!(!app.args(3).contains(SESSION), "{}", app.args(3));
}
