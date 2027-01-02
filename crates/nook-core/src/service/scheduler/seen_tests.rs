//! What a person decides about a run is not done to another one. These tests protect
//! `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.

use nook_protocol::protocol::samples::seen;

use super::fixture::{App, asked};
use crate::records::task::{Task, TaskId, TaskState};
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{ErrorCode, Reply, Request, Response};

const FAILS: &str = "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
                     [[gate]]\nname = \"test\"\ncommand = \"false\"\n";

/// Each request that acts on a task, decided about its run `run`.
fn each(app: &App, task: TaskId, run: Option<u32>) -> Vec<Request> {
    let all = seen::all().requests.into_iter().map(|request| {
        let mut json = serde_json::to_value(request).unwrap();
        json["project"] = app.project.to_string().into();
        json["task"] = task.get().into();
        json["run"] = run.into();
        serde_json::from_value(json).unwrap()
    });
    all.collect()
}

/// What the daemon refused, or `None` if it did it.
async fn refusal(app: &App, request: Request) -> Option<(ErrorCode, String)> {
    let engine = Engine::new(app.scheduler.clone());
    match engine.handle(request, Peer::own()).await {
        Reply::One(Response::Error { code, message }) => Some((code, message)),
        Reply::One(_) => None,
        other => panic!("expected one answer, got {other:?}"),
    }
}

fn recorded(app: &App, id: TaskId) -> (Task, usize) {
    let store = app.open_store();
    let events = store.events(id).unwrap();
    (store.task(id).unwrap(), events.len())
}

async fn assert_all_refused(app: &App, id: TaskId, shown: u32) {
    let before = recorded(app, id);
    let (last, state) = (before.0.runs, before.0.state);
    for request in each(app, id, Some(shown)) {
        let asked = format!("{request:?}");
        let says = format!(
            "task {id} ran again since you looked at it, so nothing was done now; run \
             {last} is {state} now; look at it and decide again"
        );
        let refused = refusal(app, request).await;
        assert_eq!(
            refused,
            Some((ErrorCode::TaskRanAgain { last }, says)),
            "{asked}"
        );
        assert!(recorded(app, id) == before, "{asked}");
        assert!(before.0.worktree.exists(), "{asked}");
    }
}

#[tokio::test]
async fn nothing_is_done_to_a_later_run_than_the_one_that_was_seen() {
    let app = App::new(FAILS);
    let id = app.run("a prompt").await.id;
    app.scheduler
        .retry(app.project.clone(), id, None, None)
        .await
        .unwrap();
    let again = app.end(id).await;
    assert_eq!((again.runs, again.state), (2, TaskState::Failed));

    assert_all_refused(&app, id, 1).await;
}

#[tokio::test]
async fn a_queued_run_is_another_one_already() {
    let app = App::new(FAILS);
    let id = app.run("a prompt").await.id;
    let stop = app.scheduler.stop_project(app.project.clone(), None, false);
    stop.await.unwrap();
    let retry = app.scheduler.retry(app.project.clone(), id, None, None);
    assert_eq!(retry.await.unwrap().state, TaskState::Queued);

    assert_all_refused(&app, id, 1).await;
}

/// The connection was lost before the answer came, so the client sends it again.
#[tokio::test]
async fn what_is_sent_again_starts_no_second_run() {
    let app = App::new(FAILS);
    let id = app.run("a prompt").await.id;
    let retry = || Request::RetryTask {
        project: app.project.clone(),
        task: id,
        run: Some(1),
        prompt: None,
        agent: None,
    };
    asked(&app.scheduler, retry()).await;
    app.end(id).await;

    let (code, _) = refusal(&app, retry()).await.unwrap();
    assert_eq!(code, ErrorCode::TaskRanAgain { last: 2 });
    assert_eq!(app.open_store().task(id).unwrap().runs, 2);
}

/// As on the command line, and from a client that does not know of it.
#[tokio::test]
async fn without_a_run_or_with_the_last_one_it_is_about_the_task_as_it_is_now() {
    for names_it in [false, true] {
        let app = App::new(FAILS);
        let id = app.run("a prompt").await.id;
        for nth in 0..seen::all().requests.len() {
            let now = app.open_store().task(id).unwrap().runs;
            let request = each(&app, id, names_it.then_some(now)).remove(nth);
            let asked = format!("{request:?}");
            if let Some((code, message)) = refusal(&app, request).await {
                assert_eq!(code, ErrorCode::RequestFailed, "{asked}: {message}");
            }
            app.end(id).await;
        }
    }
}

/// A hold is safe whatever the task does now. To let go of it is not.
#[tokio::test]
async fn only_a_hold_is_about_every_run() {
    let app = App::new(FAILS);
    let id = app.run("a prompt").await.id;
    for (held, expected) in [
        (true, None),
        (false, Some(ErrorCode::TaskRanAgain { last: 1 })),
    ] {
        let request = Request::HoldMerge {
            project: app.project.clone(),
            task: id,
            run: Some(7),
            held,
            shown: Vec::new(),
        };
        let code = refusal(&app, request).await.map(|(code, _)| code);
        assert_eq!(code, expected, "{held}");
    }
}
