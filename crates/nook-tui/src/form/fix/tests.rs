use nook_protocol::fix::FixPlan;
use nook_protocol::protocol::Request;
use nook_protocol::pull_request::{PullRequestCheckOutcome, PullRequestStatus};

use crate::action::Action;
use crate::app::App;
use crate::asker::{Ask, Then};
use crate::fixtures::answers::{self, Asked};
use crate::fixtures::*;
use crate::form::tests::{closed, give_agents, nothing_sent, only_request, refuse};
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;

/// Answers what would be fixed, and draws it.
#[track_caller]
fn give_fix_plan(app: &mut App, plan: Result<FixPlan, &str>) -> String {
    let Some((form, Asked::Fix(_, task))) = app.asks.pop().map(answers::asked) else {
        panic!("the daemon was not asked");
    };
    assert_eq!(task, id(1));
    let plan = plan.map(Box::new).map_err(str::to_owned);
    app.answered(answers::fix_plan(form, plan));
    screen(app, (120, 34))
}

/// A task whose pull request is as GitHub says in `status`, with the dialog for a
/// fix open, and what would be fixed.
fn fixing(status: PullRequestStatus) -> (App, FixPlan) {
    let mut app = app(Scheme::Plain, vec![with_status(1, status, 60)]);
    render(&mut app, 120, 34);
    let plan = fix_plan(&app);
    type_keys(&mut app, "f");
    (app, plan)
}

fn failed_and_in_conflict() -> PullRequestStatus {
    conflicting(
        with_check(github(), "test", PullRequestCheckOutcome::Failed),
        Some(&["src/mailer.rs"]),
    )
}

#[test]
fn the_text_for_a_fix_cannot_be_changed_before_it_is_known() {
    let (mut app, _) = fixing(failed_and_in_conflict());
    type_keys(&mut app, "e");
    assert!(!app.form.as_ref().unwrap().fix.edits);

    give_fix_plan(&mut app, Err("no answer"));
    type_keys(&mut app, "e");
    assert!(!app.form.as_ref().unwrap().fix.edits);
}

#[test]
fn enter_alone_accepts_a_fix_once_the_user_saw_what_is_wrong() {
    let (mut app, plan) = fixing(failed_and_in_conflict());
    assert!(screen(&mut app, (120, 34)).contains("Looking at what is wrong…"));
    press(&mut app, KeyCode::Enter);
    assert!(matches!(answers::all(&app.asks)[..], [(_, Asked::Fix(..))]));

    let Some((form, Asked::Fix(..))) = app.asks.pop().map(answers::asked) else {
        panic!("the daemon was not asked");
    };
    app.answered(answers::fix_plan(form, Ok(Box::new(plan.clone()))));
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);

    let shown = screen(&mut app, (120, 34));
    for part in [
        "Fix PR #40?",
        "Conflict with main",
        "src/mailer.rs",
        "CI failed: test",
        "test login_locks_after_5_attempts ... FAILED",
        "Then all gates run.",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut app, KeyCode::Enter);
    let Request::FixTask {
        task,
        faults,
        prompt,
        agent,
        ..
    } = only_request(&mut app).2
    else {
        panic!("another request");
    };
    assert_eq!((task, agent), (id(1), None));
    assert_eq!(faults, plan.faults());
    assert_eq!(prompt, plan.prompt);
}

#[test]
fn the_prompt_of_a_fix_can_be_changed_before_it_is_sent() {
    let (mut app, plan) = fixing(failed_and_in_conflict());
    give_fix_plan(&mut app, Ok(plan.clone()));
    type_keys(&mut app, "e");
    give_agents(&mut app, &["claude", "codex"]);
    type_keys(&mut app, "Keep it short, i.e. tiny.");
    screen(&mut app, (120, 34));
    press(&mut app, KeyCode::Enter);

    let Request::FixTask { prompt, .. } = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!(prompt, format!("{}Keep it short, i.e. tiny.", plan.prompt));
}

#[test]
fn a_fix_that_is_not_needed_any_more_says_why_and_starts_nothing() {
    let (mut app, plan) = fixing(failed_and_in_conflict());
    give_fix_plan(&mut app, Ok(plan));
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    let why = "there is nothing left to fix about task 1, so no agent was started";
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err(why.to_owned()),
    ));

    let shown = give_fix_plan(&mut app, Err(why));

    assert!(shown.contains("There is nothing left to fix"), "{shown}");
    // Another enter only looks again.
    press(&mut app, KeyCode::Enter);
    assert!(matches!(answers::all(&app.asks)[..], [(_, Asked::Fix(..))]));
}

#[test]
fn something_else_that_went_wrong_meanwhile_keeps_the_text_of_the_user() {
    let (mut app, mut plan) = fixing(failed_and_in_conflict());
    give_fix_plan(&mut app, Ok(plan.clone()));
    type_keys(&mut app, "eMine");
    app.asks.clear();
    screen(&mut app, (120, 34));
    press(&mut app, KeyCode::Enter);
    refuse(&mut app, "something else is wrong");
    plan.faults.remove(0);
    let knew = plan.as_of;
    plan.prompt = "Another prompt".to_owned();
    plan.as_of += 1;

    let shown = give_fix_plan(&mut app, Ok(plan.clone()));

    assert!(shown.contains("Mine"), "{shown}");
    assert!(
        shown.contains("You wrote this before something else went wrong."),
        "{shown}"
    );
    // What came between the two plans is not in the text.
    press(&mut app, KeyCode::Enter);
    let Request::FixTask { as_of, faults, .. } = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!((as_of, faults), (knew, plan.faults()));
}

#[test]
fn a_fix_that_the_user_leaves_as_it_is_goes_with_what_its_last_plan_knew() {
    let (mut app, mut plan) = fixing(failed_and_in_conflict());
    give_fix_plan(&mut app, Ok(plan.clone()));
    for reverts in [false, true] {
        if reverts {
            type_keys(&mut app, "ex");
        }
        screen(&mut app, (120, 34));
        press(&mut app, KeyCode::Enter);
        let (form, purpose, request) = only_request(&mut app);
        if !reverts {
            let sent = matches!(request, Request::FixTask { as_of, .. } if as_of == plan.as_of);
            assert!(sent, "{request:?}");
        }
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("something else is wrong".to_owned()),
        ));
        plan.as_of += 1;
        plan.prompt += "More.\n";
        give_fix_plan(&mut app, Ok(plan.clone()));
    }

    // The text is again the one of the plan before.
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Enter);
    let Request::FixTask { as_of, prompt, .. } = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!((as_of, prompt), (plan.as_of, plan.prompt));
}

#[test]
fn the_dialog_for_a_fix_leads_to_a_conversation_and_to_dropping_a_closed_one() {
    let (mut app, mut plan) = fixing(closed());
    plan.ignored_comments = 2;
    let shown = give_fix_plan(&mut app, Ok(plan));
    assert!(shown.contains("2 comments are left out"), "{shown}");
    assert!(
        shown.contains("PR #40 was closed. Do task 1 again?"),
        "{shown}"
    );
    assert!(shown.contains("needs a new pull request"), "{shown}");
    type_keys(&mut app, "D");
    press(&mut app, KeyCode::Enter);
    let request = only_request(&mut app).2;
    assert!(matches!(request, Request::DropTask { .. }), "{request:?}");

    // Only a closed pull request can be dropped from here.
    let (mut app, plan) = fixing(failed_and_in_conflict());
    give_fix_plan(&mut app, Ok(plan));
    type_keys(&mut app, "D");
    let is_fix = |app: &App| {
        let form = app.form.as_ref();
        form.is_some_and(|form| matches!(form.purpose, crate::form::Purpose::Act(Action::Fix, _)))
    };
    assert!(is_fix(&app));
    type_keys(&mut app, "i");
    assert!(app.form.is_none());
    assert!(
        matches!(app.asks.last(), Some(Ask { then: Then::Started { task, .. }, .. }) if *task == id(1))
    );
}
