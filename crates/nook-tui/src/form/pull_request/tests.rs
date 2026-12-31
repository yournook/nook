use nook_protocol::protocol::{Request, Response};
use nook_protocol::pull_request::Plan;
use nook_protocol::task::{Task, TaskState};

use crate::app::{App, Bottom};
use crate::fixtures::answers::{self, Asked};
use crate::fixtures::*;
use crate::form::tests::{
    board, done, nothing_sent, nothing_sent_yet, only_request, ready_to_merge, refuse,
};
use crate::theme::Scheme;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

/// Answers what a pull request would be, and draws it.
#[track_caller]
fn give_plan(app: &mut App, plan: Result<Box<Plan>, &str>) -> String {
    let Some((form, Asked::PullRequest(_, task))) = app.asks.pop().map(answers::asked) else {
        panic!("the daemon was not asked");
    };
    assert_eq!(task, id(1));
    let plan = plan.map_err(str::to_owned);
    app.answered(answers::plan(form, plan));
    screen(app, (120, 34))
}

#[test]
fn a_refusal_after_the_dialog_was_closed_is_about_the_pull_request() {
    let mut app = ready_to_merge("X");
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    press(&mut app, KeyCode::Esc);
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("no answer".to_owned()),
    ));
    let said = "The pull request of task 1 was not closed: no answer";
    assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
}

#[test]
fn a_pull_request_is_sent_as_it_was_shown_with_the_title_and_draft_of_the_user() {
    let mut app = board(TaskState::Passed, (120, 34));
    type_keys(&mut app, "p");
    assert!(screen(&mut app, (120, 34)).contains("Asking GitHub…"));
    press(&mut app, KeyCode::Enter);
    assert!(matches!(
        answers::all(&app.asks)[..],
        [(_, Asked::PullRequest(..))]
    ));

    let Some((form, Asked::PullRequest(..))) = app.asks.pop().map(answers::asked) else {
        panic!("the daemon was not asked");
    };
    app.answered(answers::plan(form, Ok(plan(1, None))));
    press(&mut app, KeyCode::Enter);
    nothing_sent_yet(&mut app, "GitHub has just answered. Look at it first.");
    screen(&mut app, (120, 34));

    type_keys(&mut app, " 2");
    press(&mut app, KeyCode::Tab);
    type_keys(&mut app, " ");
    assert!(screen(&mut app, (120, 34)).contains("[x] Open it as a draft"));
    press(&mut app, KeyCode::Enter);

    let expected = Request::OpenPullRequest {
        project: app.spaces.shown().project.name.clone(),
        task: id(1),
        target: plan(1, None).target,
        title: "Use the new logger in the mailer 2".to_owned(),
        draft: true,
    };
    let sent = only_request(&mut app);
    assert_eq!(sent.2, expected);
    assert!(screen(&mut app, (120, 34)).contains("Pushing…"));

    let (form, purpose, _) = sent;
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Ok(Box::new(Response::PullRequest {
            task: Box::new(task(1, TaskState::Passed, "why", 1).into()),
            pull_request: Box::new(pull_request(1)),
        })),
    ));
    assert!(app.form.is_none());
    let said = "Task 1 is in pull request #40. m merges it once GitHub allows it.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
}

#[test]
fn the_keys_stay_in_their_row_when_a_refused_pull_request_is_planned_again() {
    let mut app = board(TaskState::Passed, (120, 34));
    type_keys(&mut app, "p");
    give_plan(&mut app, Ok(plan(1, None)));
    press(&mut app, KeyCode::Tab);
    type_keys(&mut app, " ");
    press(&mut app, KeyCode::Enter);
    answers::refuse_last(&mut app, "no answer");

    let shown = give_plan(&mut app, Ok(plan(1, None)));
    assert!(shown.contains("[x] Open it as a draft"), "{shown}");
    type_keys(&mut app, " ");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("[ ] Open it as a draft"), "{shown}");
}

#[test]
fn the_text_of_a_pull_request_is_shown_to_its_end_also_if_it_is_one_long_line() {
    let mut app = board(TaskState::Passed, (120, 34));
    type_keys(&mut app, "p");
    let mut long = plan(1, None);
    long.body = format!("The start{}the end\n", " and more".repeat(7000));
    let shown = give_plan(&mut app, Ok(long));
    assert!(shown.contains("The start"), "{shown}");

    app.form.as_mut().unwrap().scroll = usize::MAX;
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("the end"), "{shown}");
}

#[test]
fn a_pull_request_needs_a_title() {
    let mut app = board(TaskState::Passed, (120, 34));
    type_keys(&mut app, "p");
    give_plan(&mut app, Ok(plan(1, None)));
    app.event(Event::Key(KeyEvent::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    )));
    press(&mut app, KeyCode::Enter);
    nothing_sent_yet(&mut app, "The title is empty.");
}

#[test]
fn what_a_pull_request_lacks_is_shown_and_enter_asks_again() {
    let mut app = board(TaskState::Passed, (120, 34));
    type_keys(&mut app, "p");
    let shown = give_plan(&mut app, Err("the repository has no remote"));
    assert!(shown.contains("The repository has no remote"), "{shown}");
    assert!(shown.contains("Try again"), "{shown}");

    press(&mut app, KeyCode::Enter);
    let shown = give_plan(&mut app, Ok(plan(1, None)));
    assert!(shown.contains("Push and open"), "{shown}");
    nothing_sent(&mut app);
}

#[test]
fn after_a_failure_the_text_of_the_user_stays_and_github_is_asked_again() {
    let mut app = board(TaskState::Passed, (120, 34));
    type_keys(&mut app, "p");
    give_plan(&mut app, Ok(plan(1, None)));
    type_keys(&mut app, "!");
    press(&mut app, KeyCode::Enter);
    refuse(&mut app, "Nothing was forced");

    let shown = give_plan(&mut app, Ok(plan(1, None)));
    assert!(shown.contains("Nothing was forced"), "{shown}");
    assert!(shown.contains("in the mailer!"), "{shown}");
}

#[test]
fn a_push_to_an_open_pull_request_has_no_field() {
    let mut behind = plan(1, Some(40));
    behind.from_base = 1;
    let mut app = board(TaskState::Passed, (120, 34));
    type_keys(&mut app, "p");
    let shown = give_plan(&mut app, Ok(behind));

    assert!(shown.contains("Push task 1 to pull request #40?"));
    assert!(shown.contains("1 of them are not from the task"), "{shown}");
    assert!(!shown.contains("draft"), "{shown}");
    press(&mut app, KeyCode::Enter);
    let Request::OpenPullRequest { target, .. } = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!(target.pull_request, Some(40));
}

#[test]
fn without_anything_to_push_the_key_says_why() {
    let passed = || task(1, TaskState::Passed, "why", 1);
    let unchanged = Task {
        commit: None,
        ..passed()
    };
    let pushed = Task {
        pull_request: Some(pull_request(1)),
        ..passed()
    };
    for (overview, says) in [
        (unchanged, "Task 1 changed nothing"),
        (
            pushed,
            "Pull request #40 already has every commit of task 1",
        ),
    ] {
        let mut app = app(Scheme::Plain, vec![overview]);
        assert!(!screen(&mut app, (120, 34)).contains("p Pull request"));
        type_keys(&mut app, "p");
        assert!(app.form.is_none());
        let Bottom::Wrong(said) = &app.bottom else {
            panic!("nothing is said");
        };
        assert!(said.starts_with(says), "{said}");
    }
}

#[test]
fn an_approved_task_with_changes_stays_chosen_for_its_pull_request() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, "a");
    screen(&mut app, (120, 34));
    give_results(
        &mut app,
        results(&task(1, TaskState::NeedsReview, "why", 1)),
    );
    screen(&mut app, (120, 34));
    press(&mut app, KeyCode::Enter);
    let sent = only_request(&mut app);
    let passed = task(1, TaskState::Passed, "approved by the user", 1);
    done(&mut app, sent, passed.clone().into());

    let said = "Approved task 1. p opens a pull request. Nothing is merged.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
    put(&mut app, passed);
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
    type_keys(&mut app, "p");
    give_plan(&mut app, Ok(plan(1, None)));
}
