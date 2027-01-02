use nook_protocol::protocol::Request;
use nook_protocol::pull_request::{
    MergeMethod, MergePlan, MergeQueue, PullRequestCheckOutcome, PullRequestStatus,
};
use nook_protocol::task::TaskState;

use crate::app::{App, Bottom};
use crate::fixtures::answers::{self, Asked};
use crate::fixtures::*;
use crate::form::tests::{
    click_on, closed, done, nothing_sent, nothing_sent_yet, only_request, ready_to_merge, refuse,
};
use crate::theme::Scheme;
use crate::ui::Does;

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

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
            "Into    main of yournook/app",
            "Commit  c0de",
            "Checks  ✓ 3 checks passed",
            "Review  Approved by mika",
            "How     Squash",
            "A merge cannot be undone.",
            "nook then closes task 1.",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        let sent = only_request(&mut app);
        let expected = Request::MergePullRequest {
            project: app.spaces.shown().project.name.clone(),
            task: id(1),
            target: merge_plan().target,
            method: Some(MergeMethod::Squash),
        };
        assert_eq!(sent.2, expected);
        assert!(screen(&mut app, (120, 34)).contains("Merging…"));

        done(&mut app, sent, task(1, state, "PR #40", 1).into());
        assert!(app.form.is_none());
        assert!(app.details.is_none());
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
    render(&mut app, 10, 4);
    press(&mut app, KeyCode::Enter);
    nothing_sent_yet(&mut app, "GitHub has just answered. Look at it first.");
}

#[test]
fn the_list_of_keys_names_the_pull_request_that_is_merged_or_closed() {
    let shown = screen(&mut ready_to_merge(" "), (120, 34));
    assert!(shown.contains("Merge PR #40"), "{shown}");
    assert!(shown.contains("Close PR #40"), "{shown}");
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
        assert!(shown.contains("How     Squash"), "{shown}");
        assert!(!shown.contains("Merge commit"), "{shown}");
        assert!(!shown.contains("Rebase"), "{shown}");
        assert!(shown.contains("← → Another way"), "{shown}");
        for &key in keys {
            press(&mut app, key);
        }
        let shown = screen(&mut app, (120, 34));
        assert!(
            shown.contains(" Squash   Merge commit   Rebase "),
            "{shown}"
        );
        press(&mut app, KeyCode::Enter);
        assert_eq!(method_sent(&mut app), Some(method), "{keys:?}");
    }

    let mut app = ready_to_merge("m");
    give_merge_plan(&mut app, Ok(merge_plan()));
    for method in [Squash, Rebase] {
        // The first click only shows the others.
        let area = app.hits.place(&Does::Method(method)).unwrap();
        click(&mut app, (area.x + 1, area.y));
        render(&mut app, 120, 34);
    }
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
    assert!(shown.contains("How     Rebase"), "{shown}");
    assert!(!shown.contains("Squash"), "{shown}");
    assert!(!shown.contains("Another way"), "{shown}");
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
        "Into    the merge queue of main of yournook/app",
        "GitHub merges it once it has passed there",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert!(!shown.contains("Another way"), "{shown}");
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
                nook closes the task once GitHub has merged it.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
}

#[test]
fn a_merge_that_is_refused_says_why_and_asks_github_again() {
    let mut app = ready_to_merge("m");
    give_merge_plan(&mut app, Ok(merge_plan()));
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Enter);
    refuse(
        &mut app,
        "pull request #40 was not merged: a review is missing",
    );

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
    for part in [
        "Pull request #40 cannot be merged now: its checks still run",
        "Nothing was merged.",
        "Try again",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(matches!(
        answers::all(&app.asks)[..],
        [(_, Asked::Merge(..))]
    ));
    nothing_sent(&mut app);
}

fn close_with(app: &App, reason: Option<&str>) -> Request {
    Request::ClosePullRequest {
        project: app.spaces.shown().project.name.clone(),
        task: id(1),
        run: Some(1),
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
            assert!(shown.contains("esc Cancel"), "{shown}");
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
    let fix = &["Then  f Fix", "i Talk", "X Close PR"][..];
    let small = &["i Talk", "m No merge   X Close PR"][..];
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
                    &["m Merge, not yet", "i Talk to the agent", "D Drop"]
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
                assert!(answers::all(&app.asks).is_empty(), "{:?}", app.asks);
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
    assert!(!shown.contains("Not yet"), "{shown}");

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
    for (size, name) in [((120, 34), "m Merge, not here"), ((80, 24), "m No merge")] {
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
fn a_pull_request_is_closed_without_a_question() {
    let mut app = ready_to_merge("");
    open(&mut app, results(&with_status(1, github(), 60)), &named);
    type_keys(&mut app, "X");
    let shown = screen(&mut app, (120, 34));
    for part in [
        "Close pull request #40 ",
        "It is closed on GitHub and not merged.",
        "Why, if you want a comment there that says so",
        "enter Close it",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    nothing_sent(&mut app);
    press(&mut app, KeyCode::Enter);
    let sent = only_request(&mut app);
    assert_eq!(sent.2, close_with(&app, None));
    assert!(screen(&mut app, (120, 34)).contains("Closing…"));

    done(&mut app, sent, task(1, TaskState::Passed, "why", 1).into());
    assert!(app.details.is_none());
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
