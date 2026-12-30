use std::time::Duration;

use nook_protocol::cause::{Cause, CauseKind, NeedsYou};
use nook_protocol::event::Verdict;
use nook_protocol::event::{IssueOpened, NoteIssue};
use nook_protocol::fix::FixPlan;
use nook_protocol::note_issue::IssueDraft;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::pull_request::{
    MergeMethod, MergePlan, MergeQueue, Plan, PullRequestCheckOutcome, PullRequestState,
    PullRequestStatus,
};
use nook_protocol::queue::Priority;
use nook_protocol::scheduler::{NewTask, Work};
use nook_protocol::status::TaskReport;
use nook_protocol::task::{Task, TaskState};
use nook_protocol::usage::LimitKind;
use nook_protocol::worktree::{DropOutcome, Ended};

use crate::action::Action;
use crate::app::Link;
use crate::app::{App, Bottom};
use crate::asker::{Answer, Ask};
use crate::asker::{Got, Then};
use crate::fixtures::answers::{self, Asked};
use crate::fixtures::*;
use crate::keys::action_with;
use crate::parts::control;
use crate::reader::{Read, Results};
use crate::theme::Scheme;
use crate::ui::Does;
use crate::ui_settings::Keys;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;

/// What is said with the default keys.
fn said_of(purpose: super::Purpose, response: &Response, goes_on: bool) -> Bottom {
    super::said::said(purpose, response, goes_on, &Keys::default())
}

const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

fn click_on(app: &mut App, area: Rect) {
    click(app, (area.x, area.y));
}

/// A task in each state that allows something, with task 1 in `state` chosen. Its
/// agent left a note.
fn board(state: TaskState, size: (u16, u16)) -> App {
    let mut app = app(
        Scheme::Plain,
        vec![
            Task {
                note: Some("The mailer can hang".to_owned()),
                ..task(1, state, "why", 1)
            },
            task(2, TaskState::NeedsReview, "why", 1),
            task(3, TaskState::NeedsReview, "why", 1),
        ],
    );
    render(&mut app, size.0, size.1);
    app.spaces.shown_mut().select(id(1));
    app.settle_details();
    app
}

/// What the daemon was asked to do, without reading the agents.
fn requests(app: &mut App) -> Vec<(u64, super::Purpose, Request)> {
    let asks = app.asks.drain(..).map(answers::asked);
    asks.filter_map(|asked| match asked {
        (form, Asked::Do(_, purpose, request)) => Some((form, purpose, *request)),
        _ => None,
    })
    .collect()
}

#[track_caller]
fn nothing_sent(app: &mut App) {
    assert_eq!(requests(app), Vec::new());
}

#[track_caller]
fn only_request(app: &mut App) -> (u64, super::Purpose, Request) {
    let mut all = requests(app);
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

fn give_agents(app: &mut App, names: &[&str]) {
    let Some((form, Asked::Agents)) = app.asks.pop().map(answers::asked) else {
        panic!("the agents were not asked for");
    };
    let agents = names.iter().map(|&name| name.to_owned()).collect();
    app.answered(answers::agents(form, Ok(agents)));
}

/// The daemon did what was asked, and the task is like `task` now. Nook pushes nothing.
fn done(app: &mut App, (form, purpose, request): (u64, super::Purpose, Request), task: TaskReport) {
    let response = match request {
        Request::DecideTask { .. } => Response::TaskDecided {
            task: Box::new(task),
            is_pushed: false,
        },
        _ => Response::Task(task),
    };
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Ok(Box::new(response)),
    ));
}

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

fn closed() -> PullRequestStatus {
    in_state(github(), PullRequestState::Closed)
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
    let (form, purpose, _) = only_request(&mut app);
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("something else is wrong".to_owned()),
    ));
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
        form.is_some_and(|form| matches!(form.purpose, super::Purpose::Act(Action::Fix, _)))
    };
    assert!(is_fix(&app));
    type_keys(&mut app, "i");
    assert!(app.form.is_none());
    assert!(
        matches!(app.asks.last(), Some(Ask { then: Then::Started { task, .. }, .. }) if *task == id(1))
    );
}

#[test]
fn a_task_that_never_ran_is_said_to_be_cancelled_and_not_dropped() {
    for (outcome, expected) in [
        (DropOutcome::Cancelled, "Cancelled task 1."),
        (
            DropOutcome::WorktreeRemoved { saved: None },
            "Dropped task 1.",
        ),
    ] {
        let ended = Ended {
            task: Box::new(task(1, TaskState::Dropped, "why", 1).into()),
            worktree: "/w".into(),
            outcome,
            teardown_failure: None,
            left: None,
        };
        let expected = format!("{expected} v shows the closed tasks.");
        assert_eq!(super::said::said_of_drop(&ended, &Keys::default()), expected);
    }
}

/// Answers what would be merged, and draws it.
#[track_caller]
fn give_merge_plan(app: &mut App, plan: Result<Box<MergePlan>, &str>) -> String {
    let Some((form, Asked::Merge(_, task))) = app.asks.pop().map(answers::asked) else {
        panic!("the daemon was not asked");
    };
    assert_eq!(task, id(1));
    let plan = plan.map_err(str::to_owned);
    app.answered(answers::merge_plan(form, plan));
    screen(app, (120, 34))
}

/// Task 1, whose pull request can be merged, after `keys`.
fn ready_to_merge(keys: &str) -> App {
    let mut app = app(Scheme::Plain, vec![with_status(1, github(), 60)]);
    render(&mut app, 120, 34);
    type_keys(&mut app, keys);
    app
}

/// The method that the dialog asks for.
#[track_caller]
fn method_sent(app: &mut App) -> Option<MergeMethod> {
    let Request::MergePullRequest { method, .. } = only_request(app).2 else {
        panic!("another request");
    };
    method
}

#[test]
fn a_merge_is_sent_as_it_was_shown_and_closes_the_details() {
    for (state, said) in [
        (
            TaskState::Merged,
            "Merged and closed task 1. v shows the closed tasks.",
        ),
        (
            TaskState::Passed,
            "Merged the pull request of task 1. The task is still open.",
        ),
    ] {
        let mut app = ready_to_merge("");
        let overview = with_status(1, github(), 60);
        open(&mut app, results(&overview), &named);
        type_keys(&mut app, "m");
        assert!(screen(&mut app, (120, 34)).contains("Asking GitHub…"));
        press(&mut app, KeyCode::Enter);
        let [(form, Asked::Merge(..))] = answers::all(&app.asks)[..] else {
            panic!("{:?}", app.asks);
        };
        app.asks.clear();
        let plan = Ok(merge_plan());
        app.answered(answers::merge_plan(form, plan));
        press(&mut app, KeyCode::Enter);
        nothing_sent_yet(&mut app, "GitHub has just answered. Look at it first.");

        let shown = screen(&mut app, (120, 34));
        for part in [
            "Merge pull request #40?",
            "Use the new logger in the mailer",
            "into    main of yournook/app",
            "commit  c0de",
            "checks  ✓ 3 checks passed",
            "review  approved by mika",
            "how      squash ",
            "A merge cannot be undone.",
            "Nook then closes task 1.",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        let sent = only_request(&mut app);
        let expected = Request::MergePullRequest {
            project: app.spaces.shown().project.clone(),
            task: id(1),
            target: merge_plan().target,
            method: Some(MergeMethod::Squash),
        };
        assert_eq!(sent.2, expected);
        assert!(screen(&mut app, (120, 34)).contains("Merging…"));

        done(&mut app, sent, task(1, state, "PR #40", 1).into());
        assert!(app.form.is_none());
        assert_eq!(app.details.is_none(), state == TaskState::Merged);
        assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
    }
}

#[test]
fn a_merge_cannot_be_confirmed_before_it_was_shown() {
    let mut app = ready_to_merge("m");
    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("Merge the pull request of task 1?"),
        "{shown}"
    );
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.form.as_ref().unwrap().error, None);

    let Some((form, Asked::Merge(..))) = app.asks.pop().map(answers::asked) else {
        panic!("the daemon was not asked");
    };
    let plan = Ok(merge_plan());
    app.answered(answers::merge_plan(form, plan));
    // There is no room for the dialog.
    render(&mut app, 10, 4);
    press(&mut app, KeyCode::Enter);
    nothing_sent_yet(&mut app, "GitHub has just answered. Look at it first.");
}

#[test]
fn the_list_of_keys_names_the_pull_request_that_is_merged_or_closed() {
    let shown = screen(&mut ready_to_merge(" "), (120, 34));
    assert!(shown.contains("merge PR #40"), "{shown}");
    assert!(shown.contains("close PR #40"), "{shown}");
}

#[test]
fn the_arrows_and_a_click_choose_how_it_is_merged() {
    use MergeMethod::{Merge, Rebase, Squash};
    for (keys, method) in [
        (&[KeyCode::Right][..], Merge),
        (&[KeyCode::Right, KeyCode::Right], Rebase),
        (&[KeyCode::Right, KeyCode::Right, KeyCode::Right], Squash),
        (&[KeyCode::Left], Rebase),
    ] {
        let mut app = ready_to_merge("m");
        let shown = give_merge_plan(&mut app, Ok(merge_plan()));
        assert!(shown.contains("how     "), "{shown}");
        assert!(shown.contains("← → another way"), "{shown}");
        for &key in keys {
            press(&mut app, key);
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(method_sent(&mut app), Some(method), "{keys:?}");
    }

    let mut app = ready_to_merge("m");
    give_merge_plan(&mut app, Ok(merge_plan()));
    let area = app.hits.place(&Does::Method(Rebase)).unwrap();
    let (x, y) = (area.x + 1, area.y);
    click(&mut app, (x, y));
    press(&mut app, KeyCode::Enter);
    assert_eq!(method_sent(&mut app), Some(Rebase));
}

#[test]
fn the_only_way_to_merge_is_named_and_there_is_nothing_to_choose() {
    let mut app = ready_to_merge("m");
    let only = MergePlan {
        methods: vec![MergeMethod::Rebase],
        ..*merge_plan()
    };
    let shown = give_merge_plan(&mut app, Ok(Box::new(only)));
    assert!(shown.contains("how     rebase"), "{shown}");
    assert!(!shown.contains("squash"), "{shown}");
    assert!(!shown.contains("another way"), "{shown}");
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Enter);
    assert_eq!(method_sent(&mut app), Some(MergeMethod::Rebase));
}

#[test]
fn a_merge_queue_is_named_and_leaves_no_way_to_choose() {
    // It was thrown out once, and `m` puts it there again.
    let mut app = app(Scheme::Plain, vec![with_status(1, taken_out(), 60)]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "m");
    let mut plan = merge_plan();
    plan.target.into_queue = true;
    plan.methods.clear();
    let shown = give_merge_plan(&mut app, Ok(plan));
    for part in [
        "Put pull request #40 into the merge queue?",
        "into    the merge queue of main of yournook/app",
        "GitHub merges it once it has passed there",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert!(!shown.contains("another way"), "{shown}");
    press(&mut app, KeyCode::Enter);
    let sent = only_request(&mut app);
    let Request::MergePullRequest { method, target, .. } = &sent.2 else {
        panic!("another request");
    };
    assert_eq!((*method, target.into_queue), (None, true));

    let queued = MergeQueue::Queued {
        id: "2".to_owned(),
        commit: "c0de".to_owned(),
    };
    let status = PullRequestStatus {
        merge_queue: queued,
        ..taken_out()
    };
    done(&mut app, sent, with_status(1, status, 1).into());
    let said = "Put the pull request of task 1 into the merge queue. \
                Nook closes the task once GitHub has merged it.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
}

#[test]
fn a_merge_that_is_refused_says_why_and_asks_github_again() {
    let mut app = ready_to_merge("m");
    give_merge_plan(&mut app, Ok(merge_plan()));
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("pull request #40 was not merged: a review is missing".to_owned()),
    ));

    // The way that the user chose stays.
    let shown = give_merge_plan(&mut app, Ok(merge_plan()));
    assert!(shown.contains("a review is missing"), "{shown}");
    press(&mut app, KeyCode::Enter);
    let (form, purpose, request) = only_request(&mut app);
    assert!(
        matches!(
            request,
            Request::MergePullRequest {
                method: Some(MergeMethod::Merge),
                ..
            }
        ),
        "{request:?}"
    );

    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("it was not merged".to_owned()),
    ));
    let why = "pull request #40 cannot be merged now: its checks still run";
    let shown = give_merge_plan(&mut app, Err(why));
    for part in ["its checks still run", "Nothing was merged.", "try again"] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(matches!(
        answers::all(&app.asks)[..],
        [(_, Asked::Merge(..))]
    ));
    nothing_sent(&mut app);
}

/// The request to close the pull request of task 1.
fn close_with(app: &App, reason: Option<&str>) -> Request {
    Request::ClosePullRequest {
        project: app.spaces.shown().project.clone(),
        task: id(1),
        number: 40,
        reason: reason.map(str::to_owned),
    }
}

#[test]
fn a_cancelled_merge_or_close_sends_nothing() {
    for keys in ["m", "XToo big"] {
        let mut app = ready_to_merge(keys);
        if keys == "m" {
            let shown = give_merge_plan(&mut app, Ok(merge_plan()));
            assert!(shown.contains("esc cancel"), "{shown}");
        }
        press(&mut app, KeyCode::Esc);
        assert!(app.form.is_none(), "{keys}");
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
    }
}

#[test]
fn the_reason_of_a_close_is_optional_and_a_command_can_bring_it() {
    for (typed, reason) in [("X", None), ("X  ", None), ("X Too big ", Some("Too big"))] {
        let mut app = ready_to_merge(typed);
        press(&mut app, KeyCode::Enter);
        assert_eq!(only_request(&mut app).2, close_with(&app, reason));
    }

    let mut app = ready_to_merge(":close-pr Too big");
    press(&mut app, KeyCode::Enter);
    assert_eq!(only_request(&mut app).2, close_with(&app, Some("Too big")));

    let mut app = ready_to_merge(":close-pr");
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    assert!(screen(&mut app, (120, 34)).contains("Close pull request #40"));

    // Closing alone could mean the details.
    let mut app = ready_to_merge(":close");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.bottom, Bottom::Wrong("Not a command: close".to_owned()));
}

/// The button of the details whose key is `m`, if there is one.
fn merge_button(app: &App) -> Option<Rect> {
    app.hits.button(KeyCode::Char('m'))
}

#[test]
fn a_click_on_the_button_asks_before_it_merges() {
    for size in [(120, 34), (80, 24)] {
        let mut app = ready_to_merge("");
        open(&mut app, results(&with_status(1, github(), 60)), &named);
        screen(&mut app, size);
        let area = merge_button(&app).unwrap();
        click_on(&mut app, area);
        let shown = give_merge_plan(&mut app, Ok(merge_plan()));
        assert!(shown.contains("Merge pull request #40?"), "{shown}");
        nothing_sent(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(method_sent(&mut app), Some(MergeMethod::Squash));
    }
}

#[test]
fn the_details_say_whether_the_pull_request_can_be_merged_and_the_button_why_not() {
    use PullRequestCheckOutcome::{Failed, Running};
    let running = with_check(github(), "lint", Running);
    // On a small screen, what helps comes before it, and leaves no room for it.
    let fix = &["then  f fix", "i talk", "X close PR"][..];
    let small = &["i talk", "m no merge   X close PR", "D drop"][..];
    for (status, state, why, small) in [
        (
            running,
            "PR #40 ▸ checks run",
            "its checks still run",
            small,
        ),
        (
            with_check(github(), "test", Failed),
            "PR #40 CI failed: test",
            "CI failed: test",
            fix,
        ),
        (
            conflicting(github(), None),
            "PR #40 conflicts with main",
            "conflicts with main",
            fix,
        ),
    ] {
        for size in [(120, 34), (80, 24)] {
            for clicks in [true, false] {
                let overview = with_status(1, status.clone(), 60);
                let mut app = app(Scheme::Plain, vec![overview.clone()]);
                render(&mut app, 120, 34);
                open(&mut app, results(&overview), &named);
                let shown = screen(&mut app, size);
                assert!(shown.contains(state), "{shown}");
                let names = if size.0 == 120 {
                    &["m Merge, not yet", "i Talk to the agent", "D drop"]
                } else {
                    small
                };
                for name in names {
                    assert!(shown.contains(name), "{name}: {shown}");
                }

                match merge_button(&app) {
                    Some(area) if clicks => click_on(&mut app, area),
                    button => {
                        assert_eq!(button.is_some(), size.0 == 120 || small != fix);
                        press(&mut app, KeyCode::Char('m'));
                    }
                }
                assert!(app.form.is_none());
                assert!(app.asks.is_empty(), "{:?}", app.asks);
                let said = format!("Pull request #40 cannot be merged now: {why}");
                assert_eq!(app.bottom, Bottom::Wrong(said));
            }
        }
    }

    let mut ready = ready_to_merge("");
    open(&mut ready, results(&with_status(1, github(), 60)), &named);
    let shown = screen(&mut ready, (120, 34));
    assert!(shown.contains("PR #40 ✓ ready to merge"), "{shown}");
    assert!(shown.contains("m Merge "), "{shown}");
    assert!(!shown.contains("not yet"), "{shown}");

    // Without an open one, there is nothing to say about a merge.
    for overview in [
        task(1, TaskState::Passed, "why", 1),
        with_status(1, closed(), 1),
    ] {
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        open(&mut app, results(&overview), &named);
        screen(&mut app, (120, 34));
        assert_eq!(merge_button(&app), None);
    }
}

#[test]
fn a_pull_request_with_other_commits_is_not_merged_and_the_key_and_the_button_say_where() {
    let said = "Pull request #40 has commits that no gate checked, \
                so merge it at https://github.com/yournook/app/pull/40";
    for (size, name) in [((120, 34), "m Merge, not here"), ((80, 24), "m no merge")] {
        for clicks in [true, false] {
            let overview = with_status(1, other_commits(), 60);
            let mut app = app(Scheme::Plain, vec![overview.clone()]);
            render(&mut app, 120, 34);
            open(&mut app, results(&overview), &named);
            let shown = screen(&mut app, size);
            assert!(shown.contains(name), "{shown}");

            if clicks {
                let area = merge_button(&app).unwrap();
                click_on(&mut app, area);
            } else {
                press(&mut app, KeyCode::Char('m'));
            }

            assert!(app.form.is_none());
            assert!(app.asks.is_empty(), "{:?}", app.asks);
            nothing_sent(&mut app);
            assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
            // The reason has room in every size, and the whole page in a wide one.
            let shown = screen(&mut app, size);
            let seen = if size.0 == 120 { said } else { &said[..65] };
            assert!(shown.contains(seen), "{shown}");
        }
    }
}

#[test]
fn a_pull_request_is_closed_without_a_question_and_the_task_stays() {
    let mut app = ready_to_merge("");
    open(&mut app, results(&with_status(1, github(), 60)), &named);
    type_keys(&mut app, "X");
    let shown = screen(&mut app, (120, 34));
    for part in [
        "Close pull request #40 ",
        "It is closed on GitHub and not merged.",
        "Why, if you want a comment there that says so",
        "enter close it",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    nothing_sent(&mut app);
    press(&mut app, KeyCode::Enter);
    let sent = only_request(&mut app);
    assert_eq!(sent.2, close_with(&app, None));
    assert!(screen(&mut app, (120, 34)).contains("Closing…"));

    done(&mut app, sent, task(1, TaskState::Passed, "why", 1).into());
    assert!(app.details.is_some());
    let said = "Closed the pull request of task 1. f does it again, D drops it.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));

    // One that failed goes on with its own problem.
    type_keys(&mut app, "X");
    press(&mut app, KeyCode::Enter);
    let sent = only_request(&mut app);
    done(&mut app, sent, task(1, TaskState::Failed, "why", 1).into());
    let said = "Closed the pull request of task 1.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
}

#[test]
fn the_board_stays_at_the_task_whose_pull_request_was_ended() {
    for key in ["m", "X"] {
        let waits = task(2, TaskState::NeedsReview, "why", 1);
        let mut app = app(Scheme::Plain, vec![with_status(1, github(), 60), waits]);
        render(&mut app, 120, 34);
        app.spaces.shown_mut().select(id(1));
        app.settle_details();
        type_keys(&mut app, key);
        if key == "m" {
            give_merge_plan(&mut app, Ok(merge_plan()));
        }
        press(&mut app, KeyCode::Enter);
        let sent = only_request(&mut app);
        done(&mut app, sent, task(1, TaskState::Passed, "why", 1).into());
        assert_eq!(app.chosen(), Some(id(1)), "{key}");
    }
}

#[test]
fn the_keys_say_why_there_is_nothing_to_merge_or_to_close() {
    let running = with_check(github(), "lint", PullRequestCheckOutcome::Running);
    let none = task(1, TaskState::Passed, "why", 1);
    for (overview, key, said) in [
        (
            with_status(1, running, 1),
            "m",
            "Pull request #40 cannot be merged now: its checks still run",
        ),
        (none.clone(), "m", "Task 1 has no open pull request"),
        (none, "X", "Task 1 has no open pull request"),
        (
            with_status(1, closed(), 1),
            "X",
            "Task 1 has no open pull request",
        ),
    ] {
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        type_keys(&mut app, key);
        assert!(app.form.is_none());
        assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
    }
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
        project: app.spaces.shown().project.clone(),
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

#[track_caller]
fn nothing_sent_yet(app: &mut App, why: &str) {
    let error = app.form.as_ref().unwrap().error.as_deref();
    assert_eq!(error, Some(why));
    assert!(
        !app.asks
            .iter()
            .any(|ask| matches!(answers::of(ask), (_, Asked::Do(..))))
    );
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
    assert!(shown.contains("try again"), "{shown}");

    press(&mut app, KeyCode::Enter);
    let shown = give_plan(&mut app, Ok(plan(1, None)));
    assert!(shown.contains("push and open"), "{shown}");
    nothing_sent(&mut app);
}

#[test]
fn after_a_failure_the_text_of_the_user_stays_and_github_is_asked_again() {
    let mut app = board(TaskState::Passed, (120, 34));
    type_keys(&mut app, "p");
    give_plan(&mut app, Ok(plan(1, None)));
    type_keys(&mut app, "!");
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("nothing was forced".to_owned()),
    ));

    let shown = give_plan(&mut app, Ok(plan(1, None)));
    assert!(shown.contains("nothing was forced"), "{shown}");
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
        assert!(!screen(&mut app, (120, 34)).contains("p pull request"));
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

#[test]
fn after_the_approval_of_a_task_without_changes_the_board_goes_to_the_next_one() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    let without_changes = |state| Task {
        commit: None,
        ..task(1, state, "why", 1)
    };
    put(&mut app, without_changes(TaskState::NeedsReview));
    type_keys(&mut app, "a");
    screen(&mut app, (120, 34));
    let shown = results(&without_changes(TaskState::NeedsReview));
    give_results(&mut app, shown);
    screen(&mut app, (120, 34));
    press(&mut app, KeyCode::Enter);
    let sent = only_request(&mut app);
    done(&mut app, sent, without_changes(TaskState::Passed).into());

    assert_eq!(app.spaces.shown().selected, Some(id(2)));
}

#[test]
fn a_decision_names_the_run_that_was_shown() {
    let decided_run = |app: &mut App| {
        press(app, KeyCode::Enter);
        let (form, purpose, request) = only_request(app);
        match request {
            Request::DecideTask { run, .. } => (form, purpose, run),
            other => panic!("{other:?}"),
        }
    };
    let after = |runs| Task {
        runs,
        ..task(1, TaskState::NeedsReview, "why", 1)
    };
    let results_of = |runs| {
        let mut results = results(&after(runs));
        results.details.runs = runs;
        results
    };

    let mut app = app(Scheme::Plain, vec![after(1)]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "a");
    give_results(&mut app, results_of(1));
    render(&mut app, 120, 34);
    assert_eq!(decided_run(&mut app).2, Some(1));
    press(&mut app, KeyCode::Esc);

    type_keys(&mut app, "rToo slow");
    // Another client had the gates run again.
    put(&mut app, after(2));
    let (form, purpose, run) = decided_run(&mut app);
    assert_eq!(run, Some(1));
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("task 1 ran again since you looked at it".to_owned()),
    ));
    // The user knows that now.
    assert_eq!(decided_run(&mut app).2, Some(2));
}

#[test]
fn after_an_approval_the_message_asks_for_no_key_if_nook_pushes_the_task() {
    let task = task(1, TaskState::Passed, "approved by the user", 1);
    let approve = super::Purpose::Act(Action::Approve, id(1));
    for (is_pushed, says) in [
        (true, "Nook pushes it to a pull request."),
        (false, "p opens a pull request."),
    ] {
        let task = task.clone();
        let decided = Response::TaskDecided {
            task: Box::new(task.into()),
            is_pushed,
        };
        let said = format!("Approved task 1. {says} Nothing is merged.");
        let expected = Bottom::Message(said);
        assert_eq!(said_of(approve, &decided, true), expected);
    }
}

/// The task with a note, with its details open at `size`.
fn noting(size: (u16, u16)) -> (App, Results) {
    let (overview, results) = with_a_note();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, size.0, size.1);
    open(&mut app, results.clone(), &named);
    (app, results)
}

fn issue_61() -> NoteIssue {
    NoteIssue {
        number: 61,
        url: "https://github.com/yournook/app/issues/61".to_owned(),
    }
}

/// What the user wrote into the dialog for an issue: more in the title and the text.
fn write_more(app: &mut App) {
    type_keys(app, " now");
    press(app, KeyCode::Tab);
    type_keys(app, "Mine.");
}

#[test]
fn an_issue_goes_out_as_the_dialog_shows_it_with_the_title_of_the_user() {
    for size in SIZES {
        let (mut app, results) = noting(size);
        type_keys(&mut app, "I");
        assert!(screen(&mut app, size).contains("Drafting the issue from the note…"));
        let asked = answers::all(&app.asks)
            .into_iter()
            .find_map(|ask| match ask {
                (_, Asked::Issue(_, task, run)) => Some((task, run)),
                _ => None,
            });
        assert_eq!(asked, Some((id(11), Some(1))));
        let draft = note_draft(&results);
        give_draft(&mut app, Ok(draft.clone()));
        press(&mut app, KeyCode::Enter);
        let why = "The issue has just been drafted. Look at it first.";
        nothing_sent_yet(&mut app, why);

        let shown = screen(&mut app, size);
        for part in [
            "Open an issue from the note of task 11?",
            "in        yournook/app",
            "Anyone who can read yournook/app can read it.",
            "If the server closes the connection",
            "From a note that the agent of Nook task 11",
            "enter open issue",
        ] {
            assert!(shown.contains(part), "{size:?} {part}: {shown}");
        }
        let mut lines = shown.lines();
        let title = lines.find(|line| line.contains("title "));
        assert!(
            title.is_some_and(|line| line.contains("A retry can hang in the mailer")),
            "{shown}"
        );

        // The title is the first field, and the user writes another one.
        app.event(Event::Key(KeyEvent::new(
            KeyCode::Char('u'),
            KeyModifiers::CONTROL,
        )));
        type_keys(&mut app, "  Mailer retry hangs ");
        press(&mut app, KeyCode::Tab);
        type_keys(&mut app, "Also in 2.1.");
        let shown = screen(&mut app, size);
        assert!(shown.contains("Mailer retry hangs"), "{shown}");
        press(&mut app, KeyCode::Enter);

        let sent = only_request(&mut app);
        let expected = Request::OpenIssue {
            project: app.spaces.shown().project.clone(),
            task: id(11),
            confirmed: IssueDraft {
                title: "Mailer retry hangs".to_owned(),
                body: format!("{}Also in 2.1.", draft.body),
                ..draft.clone()
            },
        };
        assert_eq!(sent.2, expected);
        assert!(screen(&mut app, size).contains("Opening the issue…"));

        let (form, purpose, _) = sent;
        let opened = IssueOpened {
            run: 1,
            issue: issue_61(),
        };
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Ok(Box::new(Response::IssueOpened(opened))),
        ));
        assert!(app.form.is_none());
        let said = "Opened issue #61 from the note of task 11.";
        assert_eq!(app.bottom, Bottom::done(said));

        // Once the details know of it, it is beside the note, and not opened twice.
        let mut results = results.clone();
        results.details.agent_runs[0].issue = Some(issue_61());
        give_results(&mut app, results);
        let shown = screen(&mut app, size);
        assert!(shown.contains("issue #61"), "{shown}");
        type_keys(&mut app, "I");
        assert!(app.form.is_none());
        let twice = "Issue #61 was opened from this note already.";
        assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));
    }
}

#[test]
fn what_stops_github_is_shown_in_the_dialog_and_what_the_user_wrote_stays() {
    let not_opened = "no issue was opened in yournook/app: ";
    for why in [
        "the GitHub CLI `gh` was not found; install it from https://cli.github.com and run \
         `gh auth login`",
        "you are not logged in to GitHub; run `gh auth login`",
        "GitHub did not answer as expected: Issues are disabled for this repo (HTTP 410)",
    ] {
        let (mut app, results) = noting((120, 34));
        type_keys(&mut app, "I");
        let draft = note_draft(&results);
        give_draft(&mut app, Ok(draft.clone()));
        screen(&mut app, (120, 34));
        write_more(&mut app);
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        let error = format!("{not_opened}{why}");
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err(error.clone()),
        ));

        // Nook drafts again, because the note may have an issue by now.
        give_draft(&mut app, Ok(draft.clone()));
        let shown = screen(&mut app, (120, 34));
        assert_eq!(app.form.as_ref().unwrap().error, Some(error), "{shown}");
        for part in [not_opened, "A retry can hang in the mailer now", "Mine."] {
            assert!(shown.contains(part), "{why}, {part}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        let Request::OpenIssue { confirmed, .. } = only_request(&mut app).2 else {
            panic!("another request");
        };
        assert_eq!(confirmed.title, "A retry can hang in the mailer now");
        assert_eq!(confirmed.body, format!("{}Mine.", draft.body));
    }
}

#[test]
fn a_note_that_cannot_be_drafted_says_why_and_enter_drafts_again() {
    let (mut app, results) = noting((80, 24));
    type_keys(&mut app, "I");
    give_draft(&mut app, Err("the repository has no remote on GitHub"));
    let shown = screen(&mut app, (80, 24));
    for part in [
        "The repository has no remote on GitHub",
        "Nothing was sent to GitHub.",
        "enter try again",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(
        matches!(answers::all(&app.asks)[..], [(_, Asked::Issue(..))]),
        "{:?}",
        app.asks
    );
    give_draft(&mut app, Ok(note_draft(&results)));
    assert!(screen(&mut app, (80, 24)).contains("enter open issue"));
}

#[test]
fn a_path_in_the_home_folder_is_pointed_out_and_can_still_be_sent() {
    let (mut app, results) = noting((80, 24));
    app.home = Some("/Users/mika".into());
    type_keys(&mut app, "I");
    give_draft(&mut app, Ok(note_draft(&results)));
    let warning = "! It names a path in your home folder: /Users/mika/app/log.txt.";
    assert!(!screen(&mut app, (80, 24)).contains("! It names a path"));

    press(&mut app, KeyCode::Tab);
    type_keys(&mut app, "See /Users/mika/app/log.txt");
    let shown = screen(&mut app, (80, 24));
    assert!(shown.contains(warning), "{shown}");
    press(&mut app, KeyCode::Enter);
    let request = only_request(&mut app).2;
    assert!(matches!(request, Request::OpenIssue { .. }), "{request:?}");
}

#[test]
fn the_key_for_an_issue_says_why_a_task_has_no_note_to_open_one_from() {
    let overview = task(1, TaskState::NeedsReview, "why", 1);
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    give_results(&mut app, results(&overview));
    type_keys(&mut app, "I");
    assert!(app.form.is_none());
    let why = "The agent of task 1 left no note.";
    assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
    nothing_sent(&mut app);
}

/// The task with a note, whose agent ran twice. Issue #61 was opened from the note
/// of the first run, and the note of the second one has none. Its details are open.
fn noting_twice() -> App {
    let (overview, mut results) = with_a_note();
    let mut first = results.details.agent_runs[0].clone();
    first.note = Some(crate::fixtures::note("The old note"));
    first.issue = Some(issue_61());
    results.details.agent_runs[0].run = 2;
    results.details.signals[0].subject = Some(nook_protocol::event::Subject::Note { run: 2 });
    results.details.agent_runs.insert(0, first);
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    open(&mut app, results, &named);
    app
}

#[test]
fn the_key_for_an_issue_is_about_the_note_that_is_chosen_or_else_any_without_one() {
    // The note of the first run is below the one of the second.
    let mut app = noting_twice();
    type_keys(&mut app, "j");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("note of the agent  run 1"), "{shown}");
    type_keys(&mut app, "I");
    assert!(app.form.is_none(), "{shown}");
    let twice = "Issue #61 was opened from this note already.";
    assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));

    // Below the notes is the gate, which is no note, so the one without an issue is.
    let mut app = noting_twice();
    type_keys(&mut app, "jj");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("log of test"), "{shown}");
    type_keys(&mut app, "I");
    let any_note = |ask: &Ask| matches!(answers::of(ask), (_, Asked::Issue(_, _, None)));
    assert!(app.asks.iter().any(any_note), "{:?}", app.asks);
    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("Drafting the issue from the note…"),
        "{shown}"
    );
}

#[test]
fn the_key_for_an_issue_on_the_board_does_not_count_a_run_without_a_note() {
    let (overview, mut results) = with_a_note();
    results.details.agent_runs[0].issue = Some(issue_61());
    let mut again = results.details.agent_runs[0].clone();
    (again.run, again.note, again.issue) = (2, None, None);
    results.details.agent_runs.push(again);
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    give_results(&mut app, results);
    type_keys(&mut app, "I");
    assert!(app.form.is_none());
    let twice = "Issue #61 was opened from this note already.";
    assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));
}

/// Where a line with `what` is on the screen.
fn row_of(shown: &str, what: &str) -> u16 {
    let at = shown.lines().position(|line| line.contains(what));
    let at = at.unwrap_or_else(|| panic!("no {what:?} on:\n{shown}"));
    u16::try_from(at).unwrap()
}

#[test]
fn the_dialog_for_an_issue_has_no_fields_until_the_draft_is_there() {
    for draft in [None, Some("the repository has no remote on GitHub")] {
        let (mut app, _) = noting((120, 34));
        type_keys(&mut app, "I");
        if let Some(why) = draft {
            give_draft(&mut app, Err(why));
        }
        let says = match draft {
            None => "Drafting the issue from the note…",
            Some(_) => "Nothing was sent to GitHub.",
        };
        let shown = screen(&mut app, (120, 34));
        assert!(
            !shown.lines().any(|line| line.contains("│ title ")),
            "{shown}"
        );
        // Below what it says are only the row for an error and the buttons.
        let buttons = row_of(&shown, "esc cancel");
        assert_eq!(buttons - row_of(&shown, says), 3, "{shown}");
    }
}

#[test]
fn enter_does_nothing_while_the_issue_is_drafted() {
    let (mut app, _) = noting((120, 34));
    type_keys(&mut app, "I");
    screen(&mut app, (120, 34));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.form.as_ref().unwrap().error, None);
    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("Drafting the issue from the note…"),
        "{shown}"
    );
    assert!(
        matches!(answers::all(&app.asks)[..], [(_, Asked::Issue(..))]),
        "{:?}",
        app.asks
    );
}

#[test]
fn a_draft_that_could_not_be_drawn_is_not_sent() {
    let (mut app, results) = noting((120, 34));
    type_keys(&mut app, "I");
    give_draft(&mut app, Ok(note_draft(&results)));
    render(&mut app, 12, 5);
    press(&mut app, KeyCode::Enter);
    nothing_sent_yet(
        &mut app,
        "The issue has just been drafted. Look at it first.",
    );
}

#[test]
fn the_cursor_is_in_the_field_of_an_issue_that_has_the_keys() {
    let (mut app, results) = noting((120, 34));
    type_keys(&mut app, "I");
    give_draft(&mut app, Ok(note_draft(&results)));
    let cursor = |app: &mut App| {
        let mut terminal = crate::fixtures::render_at(app, crate::fixtures::now(), (120, 34));
        let at = terminal.get_cursor_position().unwrap();
        (at, text(terminal.backend().buffer()))
    };
    let (at, shown) = cursor(&mut app);
    assert_eq!(at.y, row_of(&shown, "│ title "), "{shown}");

    press(&mut app, KeyCode::Tab);
    let (at, shown) = cursor(&mut app);
    let text = app.hits.place(&Does::Row(super::Row::Text)).unwrap();
    assert!(text.contains(at), "{at:?} {text:?} {shown}");
}

#[test]
fn a_draft_that_comes_again_leaves_the_keys_in_the_text() {
    let (mut app, results) = noting((120, 34));
    type_keys(&mut app, "I");
    let draft = note_draft(&results);
    give_draft(&mut app, Ok(draft.clone()));
    screen(&mut app, (120, 34));
    write_more(&mut app);
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("GitHub did not answer".to_owned()),
    ));
    give_draft(&mut app, Ok(draft.clone()));
    screen(&mut app, (120, 34));
    type_keys(&mut app, " More.");
    press(&mut app, KeyCode::Enter);
    let Request::OpenIssue { confirmed, .. } = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!(confirmed.title, "A retry can hang in the mailer now");
    assert_eq!(confirmed.body, format!("{}Mine. More.", draft.body));
}

#[test]
fn the_text_of_an_issue_has_as_many_rows_as_it_needs() {
    // After 69 columns, the cursor is in a row of its own.
    let (x68, x69) = ("x".repeat(68), "x".repeat(69));
    let words = format!("{} yy zz", "x".repeat(67));
    let wide = [
        ("a\nb", 2),
        ("a\nb\n", 3),
        (&x68, 1),
        (&x69, 2),
        (&words, 2),
    ];
    let wide = wide.map(|(body, rows)| (body, rows, SIZES));
    // A dialog on a narrow screen has fewer columns: 49 of 60.
    let (x48, x49) = ("x".repeat(48), "x".repeat(49));
    let narrow = [(&x48, 1), (&x49, 2)];
    let narrow = narrow.map(|(body, rows)| (body.as_str(), rows, [(60, 24); 2]));
    for (body, rows, sizes) in wide.into_iter().chain(narrow) {
        for size in sizes {
            let (mut app, results) = noting(size);
            type_keys(&mut app, "I");
            let draft = IssueDraft {
                body: body.to_owned(),
                ..note_draft(&results)
            };
            give_draft(&mut app, Ok(draft));
            let shown = screen(&mut app, size);
            let text = app.hits.place(&Does::Row(super::Row::Text)).unwrap();
            assert_eq!(text.height, rows, "{body:?} {size:?}: {shown}");
            assert!(shown.contains(&body[body.len() - 1..]), "{shown}");
        }
    }
}

#[test]
fn the_dialog_for_an_issue_keeps_its_frame_in_every_language() {
    for (language, line) in LANGUAGES {
        for size in SIZES {
            let (mut app, results) = noting(size);
            type_keys(&mut app, "I");
            let draft = IssueDraft {
                title: line.repeat(4),
                body: format!("{}\n\n{line}\n", line.repeat(9)),
                ..note_draft(&results)
            };
            give_draft(&mut app, Ok(draft));
            let buffer = render(&mut app, size.0, size.1);
            let (frame, _) = app.hits.window();
            let right = frame.right() - 1;
            let edge = buffer[(right, frame.y + 1)].symbol().to_owned();
            assert_ne!(edge, " ");
            for y in frame.y + 1..frame.bottom() - 1 {
                let symbol = buffer[(right, y)].symbol();
                assert_eq!(
                    symbol,
                    edge,
                    "{language} {size:?} row {y}: {}",
                    text(&buffer)
                );
            }
        }
    }
}

/// The key of each dialog, with a state that allows it.
const DIALOGS: [(char, TaskState); 11] = [
    ('n', TaskState::Passed),
    ('a', TaskState::NeedsReview),
    ('r', TaskState::NeedsReview),
    ('s', TaskState::Running),
    ('f', TaskState::Failed),
    ('t', TaskState::Failed),
    ('T', TaskState::Failed),
    ('c', TaskState::Failed),
    ('p', TaskState::Passed),
    ('D', TaskState::Passed),
    ('I', TaskState::NeedsReview),
];

#[test]
fn a_cancelled_dialog_sends_nothing() {
    for size in SIZES {
        for (key, state) in DIALOGS {
            for way_out in ["esc", "the button", "the cross", "outside"] {
                let mut app = board(state, size);
                let before = screen(&mut app, size);
                type_keys(&mut app, &key.to_string());
                let shown = screen(&mut app, size);
                assert!(shown.contains("esc cancel"), "{key}: {shown}");

                let (frame, cross) = app.hits.window();
                match way_out {
                    "esc" => press(&mut app, KeyCode::Esc),
                    "the button" => {
                        let button = app.hits.button(KeyCode::Esc);
                        click_on(&mut app, button.unwrap());
                    }
                    "the cross" => click_on(&mut app, cross),
                    _ => click(&mut app, (frame.x - 1, frame.y)),
                }

                assert!(app.form.is_none(), "{key} {way_out}");
                nothing_sent(&mut app);
                app.pointer = None;
                assert_eq!(screen(&mut app, size), before, "{key} {way_out}");
            }
        }
    }
}

#[test]
fn a_click_outside_does_not_close_a_dialog_with_text_and_escape_does() {
    for (keys, row) in [
        ("r", 0),
        ("n", 0),
        ("n\t\t\t", 3),
        ("n\t\t\t\t", 4),
        ("a", 0),
    ] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        for key in keys.chars() {
            let code = if key == '\t' {
                KeyCode::Tab
            } else {
                KeyCode::Char(key)
            };
            press(&mut app, code);
        }
        type_keys(&mut app, "keep me");
        render(&mut app, 120, 34);

        click(&mut app, (0, 0));

        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("keep me"), "{keys:?} {row}: {shown}");
        assert!(
            shown.contains("Still open, to keep what you wrote."),
            "{shown}"
        );
        press(&mut app, KeyCode::Esc);
        assert!(app.form.is_none());
        nothing_sent(&mut app);
    }
}

#[test]
fn the_key_for_the_other_tab_does_nothing_in_a_dialog_without_tabs() {
    for key in ["r", "a", "D"] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, key);
        type_keys(&mut app, "keep me");
        let before = screen(&mut app, (120, 34));
        assert!(before.contains("keep me"), "{key}: {before}");

        app.event(Event::Key(control('t')));

        assert_eq!(screen(&mut app, (120, 34)), before, "{key}");
        assert!(
            !app.asks
                .iter()
                .any(|ask| matches!(answers::of(ask), (_, Asked::Issues)))
        );
    }
}

#[test]
fn an_approval_from_the_list_waits_until_the_reasons_were_shown() {
    let size = (80, 24);
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, size.0, size.1);
    assert_eq!(app.wanted(), None, "the choice was just made");

    press(&mut app, KeyCode::Char('a'));
    assert_eq!(app.wanted().unwrap().task, overview.id);
    press(&mut app, KeyCode::Enter);
    let shown = screen(&mut app, size);
    assert!(
        shown.contains("The reasons are still being read."),
        "{shown}"
    );
    nothing_sent(&mut app);

    give_results(&mut app, results);
    let shown = screen(&mut app, size);
    for line in [
        "Approve task 18 with all 4 reasons?",
        "● protected file changed  tests/login.rs",
        "● high risk",
        "● gate not passed         lint",
        "● no gate                 The task has no gate",
        "You have not looked at 4 of 4 (●).",
        "Nothing is merged.",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }

    type_keys(&mut app, " The tests were wrong ");
    press(&mut app, KeyCode::Enter);
    let (_, _, request) = only_request(&mut app);
    let expected = Request::DecideTask {
        project: "app".parse().unwrap(),
        task: overview.id,
        run: Some(1),
        verdict: Verdict::Approved {
            reason: Some("The tests were wrong".to_owned()),
        },
    };
    assert_eq!(request, expected);
}

/// Whoever is faster than the screen has not seen them, although they were read.
#[test]
fn an_approval_from_the_board_waits_until_its_dialog_has_shown_the_reasons() {
    let size = (120, 34);
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, size.0, size.1);
    give_results(&mut app, results);
    render(&mut app, size.0, size.1);

    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    let shown = screen(&mut app, size);
    for line in [
        "The reasons have just been read. Look at them first.",
        "● protected file changed  tests/login.rs",
        "● no gate                 The task has no gate",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }

    press(&mut app, KeyCode::Enter);
    let (_, _, request) = only_request(&mut app);
    assert!(matches!(request, Request::DecideTask { .. }), "{request:?}");
}

#[test]
fn reasons_that_are_out_of_date_or_could_not_be_read_are_not_approved() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    give_results(&mut app, results);
    press(&mut app, KeyCode::Char('a'));

    // Something happened to the task, and its results were not read again.
    put(&mut app, overview.clone());
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    assert!(screen(&mut app, (120, 34)).contains("still being read"));

    let revision = app.wanted().unwrap().revision;
    app.read(crate::reader::Read::Results {
        project: app.spaces.shown().project.clone(),
        task: overview.id,
        revision,
        results: Err("the daemon does not run".to_owned()),
    });
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("could not be read: the daemon does not run"),
        "{shown}"
    );
}

#[test]
fn the_signals_that_were_looked_at_are_marked_in_the_approval() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    open(&mut app, results, &named);

    press(&mut app, KeyCode::Char('a'));

    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("○ protected file changed  tests/login.rs"),
        "{shown}"
    );
    assert!(
        shown.contains("You have not looked at 3 of 4 (●)."),
        "{shown}"
    );
}

#[test]
fn every_reason_can_be_reached_when_there_are_more_than_rows() {
    let (overview, mut results) = several_signals();
    let one = results.details.signals[3].clone();
    results.details.signals = (0..30)
        .map(|number| nook_protocol::event::Signal {
            detail: format!("reason {number}."),
            ..one.clone()
        })
        .collect();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('a'));
    give_results(&mut app, results);

    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..30 {
        let shown = screen(&mut app, (80, 24));
        assert!(shown.contains("enter approve"), "{shown}");
        assert!(shown.contains("You have not looked at 30 of 30"), "{shown}");
        seen.extend((0..30).filter(|number| shown.contains(&format!("reason {number}."))));
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(seen.len(), 30);
    // It stops at the end, so one step back shows another first one.
    let last = screen(&mut app, (80, 24));
    press(&mut app, KeyCode::Up);
    assert_ne!(screen(&mut app, (80, 24)), last);
}

#[test]
fn a_new_task_gets_the_pasted_prompt_unchanged_and_the_other_rows() {
    let mut app = board(TaskState::Passed, (120, 34));
    let prompt = "  Fix the login\n\n- keep the limit\n\tand the test\n";

    press(&mut app, KeyCode::Char('n'));
    give_agents(&mut app, &["claude", "codex"]);
    app.event(Event::Paste(prompt.to_owned()));
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Tab);
    type_keys(&mut app, "fix/login");
    press(&mut app, KeyCode::Tab);
    type_keys(&mut app, "src/** docs/*.md");
    press(&mut app, KeyCode::Enter);

    let asked = only_request(&mut app);
    let expected = Request::Run(NewTask {
        project: "app".parse().unwrap(),
        branch: Some("fix/login".to_owned()),
        agent: Some("codex".to_owned()),
        scope: vec!["src/**".parse().unwrap(), "docs/*.md".parse().unwrap()],
        work: Work::Prompt(prompt.to_owned()),
        issue: None,
        title: None,
        after: Vec::new(),
        priority: Priority::Normal,
    });
    assert_eq!(asked.2, expected);

    // It is chosen on the board as soon as it is known.
    let created = task(4, TaskState::Queued, "waits for a slot", 0);
    done(&mut app, asked, created.clone().into());
    assert!(app.form.is_none());
    put(&mut app, created);
    assert_eq!(app.spaces.shown().selected, Some(id(4)));
    assert_eq!(
        app.bottom,
        Bottom::done("Created task 4 on nook/4. It waits for a slot.")
    );
}

#[test]
fn a_new_task_says_which_task_with_the_same_files_it_waits_for() {
    let mut app = board(TaskState::Passed, SIZES[0]);
    press(&mut app, KeyCode::Char('n'));
    type_keys(&mut app, "do it");
    press(&mut app, KeyCode::Enter);
    let asked = only_request(&mut app);
    done(&mut app, asked, crate::fixtures::same_files(4, 2).into());
    let says = "Created task 4 on nook/4. It waits because task 2 runs and may change the \
                same files.";
    assert_eq!(app.bottom, Bottom::done(says));
}

#[test]
fn a_changed_task_says_what_holds_it_back_now() {
    let said = |task: Task| {
        let purpose = super::Purpose::Act(Action::Change, id(4));
        let is_left = task.is_left_in_the_queue();
        let mut report = TaskReport::from(task);
        // As the daemon fills it in.
        report.needs_you = is_left.then(|| {
            let closed = Cause {
                kind: CauseKind::PullRequestClosed,
                text: "the pull request was closed without a merge".to_owned(),
                detail: None,
                over_at: None,
                look_at: Vec::new(),
            };
            Box::new(NeedsYou {
                causes: vec![closed],
                actions: Vec::new(),
            })
        });
        said_of(purpose, &Response::Task(report), false)
    };
    let lacked = |state, reason: &str| task(4, state, reason, 0);
    let with_id = |task: Task| Task { id: id(4), ..task };
    let you_decide = "because its pull request was closed, so you decide";
    for (task, waits) in [
        (
            crate::fixtures::same_files(4, 2),
            "because task 2 runs and may change the same files",
        ),
        (
            lacked(TaskState::Queued, "waiting for memory"),
            "for memory",
        ),
        // The daemon says so when there is enough memory again.
        (
            lacked(TaskState::Queued, "waiting for its turn"),
            "for a slot",
        ),
        (lacked(TaskState::Waiting, "not done"), "for other tasks"),
        (with_id(crate::fixtures::queued_and_closed()), you_decide),
        (with_id(crate::fixtures::waiting_and_closed()), you_decide),
    ] {
        let says = format!("Changed task 4. It waits {waits}.");
        assert_eq!(said(task), Bottom::done(says));
    }
}

#[test]
fn a_new_conversation_on_a_full_disk_says_so() {
    let reason = "a conversation needs no slot, although the disk of / has 1 GB free";
    let created = task(4, TaskState::Preparing, reason, 0);
    let said = said_of(super::Purpose::New, &Response::Task(created.into()), false);
    let says = "Created task 4 on nook/4. But the disk of / has 1 GB free.";
    assert_eq!(said, Bottom::done(says));
}

#[test]
fn a_long_prompt_is_shown_between_words_and_sent_without_the_breaks() {
    for size in SIZES {
        let mut app = board(TaskState::Passed, size);
        press(&mut app, KeyCode::Char('n'));
        give_agents(&mut app, &["claude"]);
        type_keys(&mut app, LONG_PROMPT);
        let shown = screen(&mut app, size);
        for row in [
            "│  Show a warning on the billing page when the trial of a customer ends  ",
            "│  in 3 days. Link to docs/billing.md from it.  ",
        ] {
            assert!(shown.contains(row), "{row}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        let Request::Run(NewTask {
            work: Work::Prompt(prompt),
            ..
        }) = only_request(&mut app).2
        else {
            panic!("no task was started");
        };
        assert_eq!(prompt, LONG_PROMPT);
    }
}

#[test]
fn a_new_task_can_begin_a_conversation_and_then_needs_no_prompt() {
    for by_mouse in [false, true] {
        let mut app = board(TaskState::Passed, (120, 34));
        press(&mut app, KeyCode::Char('n'));
        give_agents(&mut app, &["claude"]);
        if by_mouse {
            render(&mut app, 120, 34);
            let row = app.hits.place(&Does::Row(super::Row::Talk)).unwrap();
            click_on(&mut app, row);
        } else {
            for _ in 0..2 {
                press(&mut app, KeyCode::Tab);
            }
            press(&mut app, KeyCode::Char(' '));
        }
        assert!(screen(&mut app, (120, 34)).contains("[x] Talk with the agent"));
        press(&mut app, KeyCode::Enter);

        let asked = only_request(&mut app);
        let expected = Request::Run(NewTask {
            project: "app".parse().unwrap(),
            branch: None,
            agent: Some("claude".to_owned()),
            scope: Vec::new(),
            work: Work::Conversation(None),
            issue: None,
            title: None,
            after: Vec::new(),
            priority: Priority::Normal,
        });
        assert_eq!(asked.2, expected);

        // The conversation opens as soon as the task is known.
        let mut created = task(4, TaskState::Queued, "waits for a slot", 0);
        created.interactive = true;
        done(&mut app, asked, created.clone().into());
        assert!(app.talk.is_none());
        put(&mut app, created);
        assert_eq!(app.talk.as_ref().map(|talk| talk.task), Some(id(4)));
    }
}

#[test]
fn a_click_chooses_an_agent_and_a_row() {
    let mut app = board(TaskState::Passed, (120, 34));
    press(&mut app, KeyCode::Char('n'));
    give_agents(&mut app, &["claude", "codex"]);
    type_keys(&mut app, "Fix it");
    render(&mut app, 120, 34);
    let agent = app.hits.place(&Does::Agent("codex".to_owned())).unwrap();
    let branch = app.hits.place(&Does::Row(super::Row::Branch)).unwrap();

    click_on(&mut app, agent);
    click(&mut app, (branch.x + 10, branch.y));
    type_keys(&mut app, "b");
    press(&mut app, KeyCode::Enter);

    let Request::Run(NewTask { agent, branch, .. }) = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!(
        (agent.as_deref(), branch.as_deref()),
        (Some("codex"), Some("b"))
    );
}

#[test]
fn what_the_user_has_to_fill_in_is_asked_for_before_anything_is_sent() {
    for (keys, says) in [
        ("n", "The prompt is empty."),
        ("r", "Say why, so that the next attempt can do better."),
    ] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, keys);
        type_keys(&mut app, " ");
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        assert!(screen(&mut app, (120, 34)).contains(says), "{keys}");
    }
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, "nFix it");
    for _ in 0..4 {
        press(&mut app, KeyCode::Tab);
    }
    type_keys(&mut app, "/src");
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("must be relative to the root"), "{shown}");
}

#[test]
fn a_retry_sends_only_what_the_user_adds_and_keeps_the_agent() {
    let overview = task(1, TaskState::Failed, "test: exit code 1", 1);
    let retry = |keys: &str| {
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        let mut results = results(&overview);
        results.details.agent = Some("codex".to_owned());
        give_results(&mut app, results);
        type_keys(&mut app, "T");
        give_agents(&mut app, &["claude", "codex"]);
        app.asks.clear();
        type_keys(&mut app, keys);
        press(&mut app, KeyCode::Enter);
        match only_request(&mut app).2 {
            Request::RetryTask { prompt, agent, .. } => (prompt, agent),
            other => panic!("{other:?}"),
        }
    };

    let codex = Some("codex".to_owned());
    for nothing in ["", " "] {
        assert_eq!(retry(nothing), (None, codex.clone()));
    }
    assert_eq!(retry("Go on"), (Some("Go on".to_owned()), codex));
}

/// The details of [`did_not_finish`] after `keys`.
fn more_time_after(keys: &str) -> App {
    let (overview, results) = did_not_finish();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    open(&mut app, results, &named);
    type_keys(&mut app, keys);
    render(&mut app, 120, 34);
    app
}

fn more_time_of(app: &mut App) -> Vec<(String, u64)> {
    match only_request(app).2 {
        Request::RecheckTask { more_time, .. } => more_time
            .into_iter()
            .map(|gate| (gate.name, gate.timeout.as_secs()))
            .collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_gate_that_did_not_finish_gets_twice_its_limit_or_the_one_that_the_user_writes() {
    let mut app = more_time_after("c");
    let form = app.form.as_ref().unwrap();
    assert!(form.more_time);
    assert_eq!(form.text.text(), "mutants 90m");
    let shown = screen(&mut app, (120, 34));
    for line in [
        "Give task 21 more time?",
        "mutants did not finish in 45m.",
        "An empty field runs every gate again instead.",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 90 * 60)]);

    let mut app = more_time_after("c");
    for _ in 0.."90m".len() {
        press(&mut app, KeyCode::Backspace);
    }
    type_keys(&mut app, "2h");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 2 * 3600)]);
}

#[test]
fn a_recheck_waits_until_it_is_known_which_gates_did_not_finish() {
    for size in SIZES {
        let (overview, results) = did_not_finish();
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, size.0, size.1);
        type_keys(&mut app, "c");
        let shown = screen(&mut app, size);
        assert!(shown.contains("Reading which gates"), "{shown}");
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);

        give_results(&mut app, results);
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        let shown = screen(&mut app, size);
        assert!(shown.contains("mutants 90m"), "{shown}");

        press(&mut app, KeyCode::Enter);
        assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 90 * 60)]);
    }
}

#[test]
fn a_recheck_says_if_it_cannot_be_known_which_gates_did_not_finish() {
    let mut app = app(Scheme::Plain, vec![did_not_finish().0]);
    render(&mut app, 80, 24);
    type_keys(&mut app, "c");
    let wanted = app.wanted().unwrap();
    app.read(Read::Results {
        project: wanted.project,
        task: wanted.task,
        revision: wanted.revision,
        results: Err("no space left".to_owned()),
    });
    let shown = screen(&mut app, (80, 24));
    assert!(shown.contains("no space left"), "{shown}");
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), []);
}

#[test]
fn an_empty_field_rechecks_every_gate_and_a_wrong_limit_is_refused() {
    let mut app = more_time_after("c");
    for _ in 0.."mutants 90m".len() {
        press(&mut app, KeyCode::Backspace);
    }
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), []);

    for (typed, error) in [
        ("soon", "Invalid duration \"soon\""),
        ("90m more", "Write a gate and its limit in each line"),
    ] {
        let mut app = more_time_after("c");
        for _ in 0.."90m".len() {
            press(&mut app, KeyCode::Backspace);
        }
        type_keys(&mut app, typed);
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        let form = app.form.as_ref().unwrap();
        let shown = form.error.as_deref().unwrap_or_default();
        assert!(shown.starts_with(error), "{shown}");
        nothing_sent(&mut app);
    }
}

#[test]
fn the_question_of_an_approval_says_which_gate_did_not_finish() {
    let (overview, mut results) = did_not_finish();
    let overview = Task {
        state: TaskState::NeedsReview,
        reason: "why".to_owned(),
        ..overview
    };
    for check in &mut results.details.checks {
        check.result.on_fail = nook_protocol::config::OnFail::Review;
    }
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    open(&mut app, results, &named);

    type_keys(&mut app, "a");

    let shown = screen(&mut app, (120, 34));
    for line in [
        "mutants did not finish in 45m.",
        "It was not checked to its end. c gives it more time.",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
}

#[test]
fn a_task_whose_gates_finished_is_checked_again_without_a_question_about_time() {
    let mut app = board(TaskState::Failed, (120, 34));
    give_results(&mut app, results(&task(1, TaskState::Failed, "why", 1)));
    type_keys(&mut app, "c");
    render(&mut app, 120, 34);
    let form = app.form.as_ref().unwrap();
    assert!(!form.more_time);
    assert_eq!(form.rows(), []);
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), []);
}

#[test]
fn only_the_question_of_a_recheck_offers_the_gates_that_did_not_finish() {
    let mut app = more_time_after("D");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("Drop task 21?"), "{shown}");
    assert!(!shown.contains("mutants 90m"), "{shown}");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    match only_request(&mut app).2 {
        Request::DropTask { note, .. } => assert_eq!(note, None),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_refusal_is_shown_in_the_dialog_and_nothing_else_happens() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, "rToo slow");
    press(&mut app, KeyCode::Enter);
    // A second enter and more text do not count while the daemon is asked.
    press(&mut app, KeyCode::Enter);
    type_keys(&mut app, "x");
    let (form, purpose, _) = only_request(&mut app);

    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("task 1 is passed".to_owned()),
    ));

    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("task 1 is passed"), "{shown}");
    assert!(shown.contains(" Too slow "), "{shown}");
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
    nothing_sent(&mut app);
}

#[test]
fn what_the_user_can_do_next_stays_and_what_is_only_confirmed_goes_away() {
    let answer = |purpose, state| {
        let response = Response::Task(task(1, state, "why", 1).into());
        said_of(purpose, &response, false)
    };
    let act = |action| super::Purpose::Act(action, id(1));
    let ended = TaskState::Error;
    for (purpose, state, said) in [
        (super::Purpose::New, ended, "Created task 1 on nook/1."),
        (act(Action::Stop), ended, "Stopped task 1."),
        (act(Action::Fix), ended, "The agent fixes task 1."),
        (act(Action::Resume), ended, "The agent of task 1 goes on."),
        (act(Action::Retry), ended, "Task 1 runs again."),
        (act(Action::PullRequest), ended, "Pushed task 1."),
        (
            act(Action::Recheck),
            ended,
            "The gates of task 1 run again.",
        ),
    ] {
        assert_eq!(answer(purpose, state), Bottom::done(said));
    }
    for (action, said) in [
        (
            Action::Approve,
            "Approved task 1. Nothing is merged. Merging stays with you.",
        ),
        (
            Action::Reject,
            "Rejected task 1. t resumes it, T retries it.",
        ),
        (Action::Drop, "Dropped task 1. v shows the closed tasks."),
    ] {
        let stays = Bottom::Message(said.to_owned());
        assert_eq!(answer(act(action), ended), stays);
    }
    // Such as after a conversation in which nothing happened.
    let as_before = Bottom::Message("Task 1 has ended, and is failed.".to_owned());
    assert_eq!(answer(act(Action::Stop), TaskState::Failed), as_before);
    let says = "Stopped the conversation about task 1. Its gates come next.";
    let checked = Bottom::Message(says.to_owned());
    assert_eq!(answer(act(Action::Stop), TaskState::Verifying), checked);
}

#[test]
fn a_run_that_does_not_start_yet_says_what_it_waits_for() {
    let (disk, memory) = ("waiting for space on the disk", "waiting for memory");
    for (state, reason, what) in [
        (TaskState::Queued, "why", "a slot"),
        (TaskState::Queued, disk, "space on the disk"),
        (TaskState::Queued, memory, "memory"),
        (TaskState::Waiting, memory, "other tasks"),
    ] {
        let response = Response::Task(task(1, state, reason, 1).into());
        for (action, then) in [
            (Action::Fix, "is then fixed"),
            (Action::Resume, "then goes on"),
            (Action::Retry, "then runs again"),
        ] {
            let purpose = super::Purpose::Act(action, id(1));
            assert_eq!(
                said_of(purpose, &response, false),
                Bottom::done(format!("Task 1 waits for {what} and {then}."))
            );
        }
    }

    // Nothing starts it but the user.
    let conflicted = crate::fixtures::conflicted(1).into();
    assert_eq!(
        crate::prompt_form::said(&conflicted),
        "Changed what task 1 is asked. It still waits for you to solve a conflict."
    );
}

#[test]
fn an_answer_after_the_dialog_was_closed_is_still_said() {
    for result in [Ok(()), Err("it has ended".to_owned())] {
        let mut app = board(TaskState::Running, (120, 34));
        press(&mut app, KeyCode::Char('s'));
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        press(&mut app, KeyCode::Esc);
        type_keys(&mut app, "/abc");

        let stopped = task(1, TaskState::Error, "stopped", 0);
        let result = result.map(|()| Box::new(Response::Task(stopped.into())));
        let expected = match &result {
            Ok(_) => Bottom::done("Stopped task 1."),
            Err(_) => Bottom::Wrong("Task 1 was not stopped: it has ended".to_owned()),
        };
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            result,
        ));

        assert!(matches!(app.bottom, Bottom::Find(_)), "the field stays");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.bottom, expected);
    }
}

/// Decides about the chosen task and gives the answer before or after the event.
fn decide(app: &mut App, keys: &str, now: &Task, event_first: bool) {
    type_keys(app, keys);
    press(app, KeyCode::Enter);
    let asked = only_request(app);
    if event_first {
        put(app, now.clone());
    }
    done(app, asked, now.clone().into());
    if !event_first {
        put(app, now.clone());
    }
}

#[test]
fn after_an_action_the_board_goes_to_the_next_task_and_the_details_stay() {
    for event_first in [true, false] {
        // Task 3 is the first and 1 the last of those that need the user.
        let mut app = board(TaskState::NeedsReview, (120, 34));
        let checking = task(3, TaskState::Verifying, "checks", 0);
        app.spaces.shown_mut().select(id(3));
        app.settle_details();
        type_keys(&mut app, "c");
        give_results(
            &mut app,
            results(&task(3, TaskState::NeedsReview, "why", 1)),
        );
        render(&mut app, 120, 34);
        decide(&mut app, "", &checking, event_first);
        assert_eq!(app.spaces.shown().selected, Some(id(2)), "{event_first}");
        assert_eq!(app.bottom, Bottom::done("The gates of task 3 run again."));

        // A rejected task still needs the user.
        let mut rejected = task(2, TaskState::Failed, "no", 0);
        rejected.previous_state = Some(TaskState::NeedsReview);
        decide(&mut app, "rno", &rejected, event_first);
        assert_eq!(app.spaces.shown().selected, Some(id(2)), "{event_first}");

        press(&mut app, KeyCode::Enter);
        let queued = Task {
            previous_state: Some(TaskState::Failed),
            ..task(2, TaskState::Queued, "waits", 0)
        };
        decide(&mut app, "T", &queued, event_first);
        assert_eq!(app.details.as_ref().unwrap().task, id(2));
        assert!(screen(&mut app, (120, 34)).contains("· queued"));
    }
}

#[test]
fn a_command_does_the_same_as_the_key() {
    for (key, state) in DIALOGS {
        let name = match key {
            'n' => "new",
            'I' => "issue",
            key => Action::of_key(action_with(key), None).unwrap().name(),
        };
        let mut by_key = board(state, (120, 34));
        press(&mut by_key, KeyCode::Char(key));
        let mut by_command = board(state, (120, 34));
        type_keys(&mut by_command, &format!(":{name}"));
        press(&mut by_command, KeyCode::Enter);

        let shown = screen(&mut by_command, (120, 34));
        assert_eq!(shown, screen(&mut by_key, (120, 34)), "{name}");
        assert!(by_command.form.is_some(), "{name}");
    }
}

#[test]
fn a_command_can_bring_its_text() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":reject　Too slow");
    press(&mut app, KeyCode::Enter);
    let Request::DecideTask { verdict, .. } = only_request(&mut app).2 else {
        panic!("another request");
    };
    let reason = "Too slow".to_owned();
    assert_eq!(verdict, Verdict::Rejected { reason });

    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":new Fix it");
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    assert!(screen(&mut app, (120, 34)).contains("Fix it"));

    // Not the number of another task.
    let mut app = board(TaskState::Running, (120, 34));
    type_keys(&mut app, ":stop 3");
    press(&mut app, KeyCode::Enter);
    assert!(app.form.is_none());
    assert!(matches!(app.bottom, Bottom::Wrong(_)));
}

#[test]
fn text_that_came_with_a_command_is_kept_after_a_click_outside() {
    for command in [":new", ":approve", ":resume", ":retry"] {
        let state = if command == ":retry" {
            TaskState::Failed
        } else {
            TaskState::NeedsReview
        };
        let mut app = board(state, (120, 34));
        type_keys(&mut app, &format!("{command} keep me"));
        press(&mut app, KeyCode::Enter);
        render(&mut app, 120, 34);
        click(&mut app, (0, 0));
        assert!(screen(&mut app, (120, 34)).contains("keep me"), "{command}");
    }
    // Also while the daemon is asked, because it can refuse.
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":reject keep me");
    press(&mut app, KeyCode::Enter);
    render(&mut app, 120, 34);
    click(&mut app, (0, 0));
    assert!(screen(&mut app, (120, 34)).contains("keep me"));
}

#[test]
fn a_command_is_not_about_a_task_that_was_chosen_while_it_was_typed() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":reject Too slow");
    put(&mut app, task(1, TaskState::Cleaned, "gone", 0));
    assert_ne!(app.spaces.shown().selected, Some(id(1)));
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    assert!(matches!(app.bottom, Bottom::Wrong(_)));

    for name in ["talk", "issue"] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, &format!(":{name}"));
        put(&mut app, task(1, TaskState::Cleaned, "gone", 0));
        press(&mut app, KeyCode::Enter);
        assert!(app.form.is_none() && app.talk.is_none(), "{name}");
        assert!(app.asks.is_empty(), "{name}: {:?}", app.asks);
        let why =
            format!("Another task was chosen meanwhile. Nothing happened. Type :{name} again.");
        assert_eq!(app.bottom, Bottom::Wrong(why));
    }
}

#[test]
fn the_command_for_an_issue_takes_no_text() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":issue now");
    press(&mut app, KeyCode::Enter);
    assert!(app.form.is_none());
    assert_eq!(
        app.bottom,
        Bottom::Wrong("Not a command: issue now".to_owned())
    );
}

#[test]
fn an_approval_is_not_confirmed_before_the_reasons_were_drawn() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    give_results(&mut app, results.clone());
    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);

    // The same after they were read again for another event.
    render(&mut app, 120, 34);
    put(&mut app, overview);
    app.settle_details();
    give_results(&mut app, results);
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    render(&mut app, 120, 34);
    press(&mut app, KeyCode::Enter);
    only_request(&mut app);
}

#[test]
fn details_do_not_take_over_reasons_that_could_not_be_read_again() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    give_results(&mut app, results);
    put(&mut app, overview.clone());
    app.settle_details();
    let revision = app.wanted().unwrap().revision;
    app.read(crate::reader::Read::Results {
        project: app.spaces.shown().project.clone(),
        task: overview.id,
        revision,
        results: Err("the daemon does not run".to_owned()),
    });

    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('a'));
    render(&mut app, 120, 34);
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
}

#[test]
fn a_retry_of_a_task_without_a_prompt_needs_none() {
    for previous_state in [None, Some(TaskState::NeedsReview)] {
        let mut overview = task(1, TaskState::Failed, "no", 1);
        overview.prompt = None;
        overview.previous_state = previous_state;
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        type_keys(&mut app, "T");
        press(&mut app, KeyCode::Enter);
        let request = only_request(&mut app).2;
        assert!(matches!(request, Request::RetryTask { prompt: None, .. }));
    }
}

#[test]
fn a_retry_after_a_rejection_adds_the_reason() {
    let mut overview = task(1, TaskState::Failed, "too slow", 1);
    overview.previous_state = Some(TaskState::NeedsReview);
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "T!");
    press(&mut app, KeyCode::Enter);
    match only_request(&mut app).2 {
        Request::RetryTask { prompt, .. } => {
            let added = "The last attempt was rejected: too slow!";
            assert_eq!(prompt.as_deref(), Some(added));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn dropping_a_rejected_task_does_not_repeat_the_rejection() {
    let mut overview = task(1, TaskState::Failed, "too slow", 1);
    overview.previous_state = Some(TaskState::NeedsReview);
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "D");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("Drop task 1?"), "{shown}");
    assert!(!shown.contains("The last attempt was rejected"), "{shown}");

    press(&mut app, KeyCode::Enter);
    match only_request(&mut app).2 {
        Request::DropTask { note, .. } => assert_eq!(note, None),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_retry_after_a_usage_limit_says_when_it_ends_and_that_the_changes_are_there() {
    let hours = Duration::from_hours;
    let warning = "The usage limit ends 11:00. A run before that stops again.";
    let over = "The usage limit is not reached anymore, so the agent can go on.";
    for (after, says, not) in [(hours(2), warning, over), (hours(3), over, warning)] {
        let stopped = at_limit(1, LimitKind::FiveHours, hours(3));
        let mut app = app(Scheme::Plain, vec![stopped]);
        render(&mut app, 80, 24);
        type_keys(&mut app, "T");
        let terminal = render_at(&mut app, now() + after, (80, 24));
        let shown = text(terminal.backend().buffer());
        assert!(shown.contains(says) && !shown.contains(not), "{shown}");

        press(&mut app, KeyCode::Enter);
        match only_request(&mut app).2 {
            Request::RetryTask { prompt, .. } => {
                assert_eq!(prompt.as_deref(), Some(nook_protocol::retry::AFTER_LIMIT));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn with_several_accounts_a_resume_and_a_retry_say_whose_limit_it_is() {
    let default = nook_protocol::config::Kind::of_template().into();
    let hours = Duration::from_hours;
    let other = "The usage limit of default ends 11:00, and a resume before that stops again. \
                 A new conversation uses work.";
    let same = "The usage limit of default ends 11:00. A run before that stops again, unless \
                it is a new conversation and you choose another account with u.";
    let one = "The usage limit ends 11:00. A run before that stops again.";
    let over = "The usage limit is not reached anymore, so the agent can go on.";
    let decided = "The usage limit ends 11:00. A run before that stops again, also in a new \
                   conversation, because A_KEY decides about the login.";
    let named = "The usage limit of work ends 11:00. A new conversation uses the login that \
                 A_KEY names.";
    let overridden = |mut accounts: nook_protocol::account::AccountList| {
        accounts.overrides.push(nook_protocol::account::Override {
            kind: nook_protocol::config::Kind::of_template(),
            variable: "A_KEY".to_owned(),
            projects: None,
            is_from_shell: true,
        });
        accounts
    };
    let none = None;
    for (accounts, own, after, says) in [
        (with_work(work()), none, hours(0), other),
        (with_work(default), none, hours(0), same),
        (no_added_account(), none, hours(0), one),
        (with_work(work()), none, hours(3), over),
        (overridden(with_work(work())), none, hours(0), decided),
        (overridden(with_work(work())), work().id, hours(0), named),
        // Without a choice, there is nothing to decide in place of.
        (overridden(no_added_account()), none, hours(0), one),
    ] {
        for key in ["t", "T"] {
            let mut stopped = at_limit(1, LimitKind::FiveHours, hours(3));
            stopped.stopped_at_limit.as_mut().unwrap().account = own;
            let mut app = app(Scheme::Plain, vec![stopped]);
            app.accounts = accounts.clone();
            render(&mut app, 80, 24);
            type_keys(&mut app, key);
            if key == "t" {
                give_resume(&mut app, None);
            }
            let terminal = render_at(&mut app, now() + after, (80, 24));
            let shown = text(terminal.backend().buffer());
            let inside = shown.lines().filter_map(|line| line.split('│').nth(1));
            let words: Vec<&str> = inside.flat_map(str::split_whitespace).collect();
            assert!(words.join(" ").contains(says), "{says}\n{shown}");
        }
    }
}

#[test]
fn only_a_retry_after_a_usage_limit_says_something_about_it() {
    let failed = task(1, TaskState::Error, "the agent exited with code 1", 1);
    let stopped = at_limit(1, LimitKind::FiveHours, Duration::from_hours(3));
    for (overview, key) in [(failed, "T"), (stopped, "D")] {
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        type_keys(&mut app, key);
        let form = app.form.take().unwrap();
        assert_eq!(form.first, "");
        app.form = Some(form);
        let shown = screen(&mut app, (120, 34));
        assert!(!shown.contains("The usage limit"), "{shown}");
    }
}

#[test]
fn the_dialog_for_a_retry_says_what_the_agent_gets_with_and_without_a_text() {
    for (prompt, without) in [
        (Some("Fix it"), "An empty field gives it the first prompt"),
        (None, "With an empty field, you talk on the terminal."),
    ] {
        let mut overview = task(1, TaskState::Failed, "no", 1);
        overview.prompt = prompt.map(str::to_owned);
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 80, 24);
        type_keys(&mut app, "T");
        let shown = screen(&mut app, (80, 24));
        for says in [
            "What the agent changed so far is kept.",
            "A new conversation starts, so it remembers nothing.",
            "It gets what you asked before, then what you write.",
            without,
        ] {
            assert!(shown.contains(says), "{says}\n{shown}");
        }
    }
}

#[test]
fn taking_back_the_question_about_leaving_keeps_the_dialog() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, "nkeep me");
    let leave = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    app.event(Event::Key(leave));
    press(&mut app, KeyCode::Esc);
    assert!(screen(&mut app, (120, 34)).contains("keep me"));
    press(&mut app, KeyCode::Esc);
    assert!(app.form.is_none());
}

#[test]
fn an_enter_that_is_held_does_not_confirm() {
    let mut app = board(TaskState::Running, (120, 34));
    type_keys(&mut app, ":stop");
    press(&mut app, KeyCode::Enter);
    let mut held = KeyEvent::from(KeyCode::Enter);
    held.kind = KeyEventKind::Repeat;
    app.event(Event::Key(held));
    nothing_sent(&mut app);
    assert!(app.form.is_some());
}

#[test]
fn an_answer_waits_until_another_dialog_is_closed() {
    let mut app = board(TaskState::Running, (120, 34));
    press(&mut app, KeyCode::Char('s'));
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    press(&mut app, KeyCode::Esc);
    type_keys(&mut app, "nabc");
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("it has ended".to_owned()),
    ));
    type_keys(&mut app, "def");
    press(&mut app, KeyCode::Esc);
    let expected = "Task 1 was not stopped: it has ended".to_owned();
    assert_eq!(app.bottom, Bottom::Wrong(expected));
}

#[test]
fn a_retry_that_waits_is_not_said_to_have_never_run() {
    let mut waiting = task(1, TaskState::Queued, "waits", 1);
    for (previous, title) in [
        (None, "Cancel task 1?"),
        (Some(TaskState::Failed), "Drop task 1?"),
    ] {
        waiting.previous_state = previous;
        waiting.runs = 1 + u32::from(previous.is_some());
        let mut app = app(Scheme::Plain, vec![waiting.clone()]);
        render(&mut app, 120, 34);
        press(&mut app, KeyCode::Char('D'));
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains(title), "{shown}");
        let removes = shown.contains("The worktree is removed.");
        assert_eq!(removes, previous.is_some(), "{shown}");
    }
}

#[test]
fn a_dialog_on_a_screen_of_any_size_does_not_panic() {
    let (overview, results) = several_signals();
    for (width, height) in [(1, 1), (10, 5), (30, 8), (80, 12), (300, 100)] {
        for key in ['n', 'a', 'r', 'c', 'D', ' '] {
            let mut app = app(Scheme::Dark, vec![overview.clone()]);
            render(&mut app, width, height);
            press(&mut app, KeyCode::Char(key));
            give_results(&mut app, results.clone());
            render(&mut app, width, height);
            press(&mut app, KeyCode::Enter);
            render(&mut app, width, height);
        }
    }
}

/// The dialog of [`dialogs`] that has this name, on a screen of `size`, drawn.
fn dialog(name: &str, size: (u16, u16)) -> App {
    let mut all = dialogs();
    let at = all.iter().position(|(it, _)| *it == name);
    let mut app = all.remove(at.expect("a dialog of that name")).1(size);
    render(&mut app, size.0, size.1);
    app
}

/// Where `text` is on the screen.
#[track_caller]
fn place_of(app: &mut App, size: (u16, u16), text: &str) -> (u16, u16) {
    let shown = screen(app, size);
    let rows = shown.lines().zip(0..);
    let mut found = rows.filter_map(|(row, y)| Some((row.find(text)?, y)));
    let (at, y) = found.next().unwrap_or_else(|| panic!("{text}: {shown}"));
    let x = crate::text::width(&shown.lines().nth(usize::from(y)).unwrap()[..at]);
    (u16::try_from(x).unwrap(), y)
}

/// What was asked, with the numbers of the dialogs that asked.
fn asked_all(app: &mut App) -> Vec<(u64, Asked)> {
    app.asks.drain(..).map(answers::asked).collect()
}

#[test]
fn what_came_again_from_github_or_the_daemon_is_not_sent_before_it_was_drawn() {
    let size = (120, 34);
    for name in ["pull-request", "merge", "fix", "issue", "resume"] {
        let mut app = dialog(name, size);
        press(&mut app, KeyCode::Enter);
        answers::refuse_last(&mut app, "it is not done");
        // It asks again, and the answer comes before the dialog was drawn.
        let (form, again) = asked_all(&mut app).pop().expect("it asks again");
        app.answered(answers::granted(&app, form, again));
        press(&mut app, KeyCode::Enter);
        assert_eq!(asked_all(&mut app), [], "{name}");
        assert!(
            app.form.as_ref().is_some_and(|form| !form.sending),
            "{name}"
        );

        render(&mut app, size.0, size.1);
        press(&mut app, KeyCode::Enter);
        let sent = asked_all(&mut app);
        assert!(matches!(sent[..], [(_, Asked::Do(..))]), "{name}: {sent:?}");
    }
}

#[test]
fn nothing_that_the_user_does_changes_a_dialog_while_the_daemon_has_not_answered() {
    let size = (120, 34);
    let rows = [
        ("new-task-text", "Talk with the agent"),
        ("pull-request", "Open it as a draft"),
        ("merge", "rebase"),
        ("add-project-path", "~/work/x"),
        ("add-project", "~/blog/api"),
    ];
    for (name, row) in rows {
        let mut app = dialog(name, size);
        let row = place_of(&mut app, size, row);
        press(&mut app, KeyCode::Enter);
        let sent = asked_all(&mut app);
        assert_eq!(sent.len(), 1, "{name}: {sent:?}");
        let before = screen(&mut app, size);

        app.event(Event::Paste("pasted".to_owned()));
        type_keys(&mut app, "typed");
        click(&mut app, row);
        if app.has_dialog_text() {
            // Beside it, which would close it without a text.
            click(&mut app, (0, size.1 - 1));
        }
        press(&mut app, KeyCode::Enter);

        assert_eq!(screen(&mut app, size), before, "{name}");
        assert_eq!(asked_all(&mut app), [], "{name}");
        if name.starts_with("add-project") {
            // What is sent once the daemon has refused is still what was chosen.
            let (form, asked) = sent.into_iter().next().unwrap();
            let chosen = format!("{asked:?}");
            app.answered(answers::refused(form, asked, "no"));
            press(&mut app, KeyCode::Enter);
            let again = asked_all(&mut app);
            assert!(
                matches!(&again[..], [(_, it)] if format!("{it:?}") == chosen),
                "{name}: {again:?}"
            );
        }
    }
}

#[test]
fn an_answer_for_a_dialog_that_was_closed_changes_nothing_in_the_one_that_is_open() {
    let size = (120, 34);
    for (name, key) in [
        ("new-task-asking", "n"),
        ("pull-request-asking", "p"),
        ("merge-asking", "m"),
        ("fix-asking", "f"),
        ("resume-asking", "t"),
        ("issue-asking", "I"),
        ("new-task-issues", "n\u{14}"),
        ("add-project-asking", "n"),
        ("stop", "s"),
        ("rename-project", "e"),
    ] {
        let mut app = dialog(name, size);
        if name == "new-task-issues" {
            // It asks for the issues again.
            app.form.as_mut().unwrap().picker.listing = None;
            app.event(Event::Key(control('t')));
            app.event(Event::Key(control('t')));
        }
        if matches!(name, "stop" | "rename-project") {
            type_keys(&mut app, " 2");
            press(&mut app, KeyCode::Enter);
        }
        let earlier = asked_all(&mut app);
        assert!(!earlier.is_empty(), "{name}");
        press(&mut app, KeyCode::Esc);
        for key in key.chars() {
            match key {
                '\u{14}' => app.event(Event::Key(control('t'))),
                key => press(&mut app, KeyCode::Char(key)),
            }
        }
        app.asks.clear();
        let before = screen(&mut app, size);
        assert!(app.has_dialog(), "{name}");

        for (form, asked) in earlier {
            app.answered(answers::granted(&app, form, asked));
        }
        assert_eq!(screen(&mut app, size), before, "{name}");
        assert!(app.has_dialog(), "{name}");
    }
}

#[test]
fn a_project_is_not_removed_while_the_daemon_runs_another_version() {
    let size = (120, 34);
    let mut app = dialog("remove-project", size);
    app.spaces.shown_mut().link = Link::OtherVersion;
    press(&mut app, KeyCode::Enter);
    assert_eq!(asked_all(&mut app), []);
    assert!(screen(&mut app, size).contains("The daemon runs another version"));
}

#[test]
fn an_answer_of_another_kind_than_was_asked_for_is_said_as_an_error() {
    let size = (120, 34);
    let mut app = dialog("pull-request-asking", size);
    let (form, _) = asked_all(&mut app).pop().expect("the plan is asked for");
    app.answered(answers::merge_plan(form, Ok(merge_plan())));
    let shown = screen(&mut app, size);
    assert!(
        shown.contains("The daemon gave an unexpected answer"),
        "{shown}"
    );
    press(&mut app, KeyCode::Enter);
    assert_eq!(requests(&mut app), []);

    let mut app = dialog("pull-request", size);
    press(&mut app, KeyCode::Esc);
    for got in [
        Got::Nothing,
        Got::Response(Response::RefreshRequested),
        Got::Response(Response::Accounts(no_added_account())),
    ] {
        app.answered(Answer {
            then: Then::Tried,
            got: Ok(got),
        });
        assert!(!matches!(app.bottom, Bottom::Wrong(_)), "{:?}", app.bottom);
    }
    app.answered(Answer {
        then: Then::Tried,
        got: Ok(Got::Repositories(Vec::new())),
    });
    let Bottom::Wrong(said) = &app.bottom else {
        panic!("{:?}", app.bottom);
    };
    assert!(
        said.starts_with("Nook got another answer than it asked for"),
        "{said}"
    );
}
