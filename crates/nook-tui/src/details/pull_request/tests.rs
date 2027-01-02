use std::time::Duration;

use nook_protocol::pull_request::{
    BaseTurn, PullRequestCheckOutcome, PullRequestState, ReviewVerdict, UpToDate,
};
use nook_protocol::task::{Task, TaskId, TaskState};

use crate::app::App;
use crate::details::tests::{header, of_pull_request, screen};
use crate::fixtures::*;
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;

#[test]
fn the_state_line_says_that_a_task_is_stuck_and_that_new_commits_are_pushed() {
    let behind = stuck(3, (1, TaskState::Dropped));
    let [_, state] = header(&mut of_pull_request(behind));
    assert!(state.contains(" Stuck  "), "{state}");

    let ahead = Task {
        commit: Some("1a7e".to_owned()),
        ..with_status(1, github(), 60)
    };
    let [steps, _] = header(&mut of_pull_request(ahead));
    assert!(
        steps.ends_with("Next: a push to the pull request"),
        "{steps}"
    );
}

#[test]
fn no_pull_request_is_announced_for_a_task_that_changed_nothing() {
    let changed = task(1, TaskState::Passed, "All checks passed", 60);
    assert!(changed.commit.is_some());
    assert_eq!(
        crate::details::status::next_of_ready(&changed),
        "Next: a pull request"
    );

    let nothing = Task {
        commit: None,
        ..changed
    };
    assert_eq!(crate::details::status::next_of_ready(&nothing), "");
}

#[test]
fn the_state_line_of_a_pull_request_that_needs_the_user_says_what_comes_next() {
    use PullRequestCheckOutcome::{Failed, Running};
    use ReviewVerdict::ChangesRequested;
    let waits = "✓ Agent ─ ✓ Gates ─ - You ─ ? PR";
    let fix = "f gives the agent what is wrong, with the end of the logs";
    let merged_but_open = in_state(github(), PullRequestState::Merged);
    let ahead = |status| Task {
        commit: Some("1a7e".to_owned()),
        ..with_status(1, status, 60)
    };
    let cases = [
        (
            with_status(
                1,
                with_review(github(), "mika", ChangesRequested, false),
                60,
            ),
            "? Undecided  PR #40 changes requested",
            "f gives the review to the agent",
        ),
        (
            with_status(1, with_check(github(), "test", Failed), 60),
            "? Undecided  PR #40 CI failed: test",
            fix,
        ),
        (
            with_status(1, conflicting(github(), None), 60),
            "? Undecided  PR #40 conflicts with main",
            "f lets the agent merge the base branch",
        ),
        (
            with_status(1, in_state(github(), PullRequestState::Closed), 60),
            "? Undecided  PR #40 was closed without a merge",
            "f lets the agent do it another way",
        ),
        (
            with_status(1, merged_but_open.clone(), 60),
            "? Undecided  PR #40 was merged, but the task is open",
            "`nook task clean 1` closes the task and removes its worktree",
        ),
        (
            ahead(merged_but_open),
            "? Undecided  PR #40 was merged, but the task is open",
            "p opens a new pull request",
        ),
    ];
    for (overview, state, next) in cases {
        let mut app = of_pull_request(overview);

        let [steps, status] = header(&mut app);

        assert!(status.starts_with(state), "{status:?} is not {state:?}");
        assert!(
            steps.ends_with(next),
            "{steps:?} does not end with {next:?}"
        );
        let steps = steps.split("  ").next().unwrap();
        if state.starts_with('?') {
            assert_eq!(steps, waits);
        }
    }
    let mut app = of_pull_request(with_status(1, with_check(github(), "lint", Running), 60));
    let [steps, status] = header(&mut app);
    assert!(
        status.starts_with("✓ Ready  PR #40 ▸ checks run"),
        "{status}"
    );
    assert!(
        steps.starts_with("✓ Agent ─ ✓ Gates ─ - You ─ ▸ PR "),
        "{steps}"
    );
    assert!(steps.ends_with("  It cannot be merged yet"), "{steps}");

    let mut app = of_pull_request(with_status(1, github(), 60));
    let [steps, status] = header(&mut app);
    assert!(
        status.starts_with("✓ Ready  PR #40 ✓ ready to merge"),
        "{status}"
    );
    assert!(steps.ends_with("  m merges it"), "{steps}");

    let mut app = of_pull_request(with_status(1, other_commits(), 60));
    let [steps, status] = header(&mut app);
    let state = "✓ Ready  PR #40 has other commits, ✓ checks passed";
    assert!(status.starts_with(state), "{status}");
    let next = "  O opens GitHub, to merge it there";
    assert!(steps.ends_with(next), "{steps}");
}

#[test]
fn the_state_line_offers_no_other_pull_request_while_a_merged_task_cannot_be_closed() {
    let merged_but_open = Task {
        commit: Some("1a7e".to_owned()),
        ..with_status(1, in_state(github(), PullRequestState::Merged), 60)
    };
    let clean = "`nook task clean 1` tries at once to close the task";
    for (not_closed, next) in [
        (&[][..], "p opens a new pull request"),
        (&[(1, None)], "Next: nook tries again to close it"),
        (&[(1, Some("a lock"))], clean),
    ] {
        let mut app = of_pull_request(merged_but_open.clone());
        tell_not_closed(&mut app, merged_but_open.state_event, not_closed);
        let live = &app.spaces.shown().live;
        let fresh = results(live.task(merged_but_open.id).unwrap());
        give_results(&mut app, fresh);
        let [steps, _] = header(&mut app);
        assert!(steps.ends_with(next), "{steps}");
    }
}

#[test]
fn the_text_of_a_pull_request_with_other_commits_says_what_to_do_and_what_github_says() {
    let mut app = of_pull_request(with_status(1, other_commits(), 60));
    let shown = screen(&mut app);
    for text in [
        "Other commits     No gate checked them, so merge it on GitHub",
        "Checks on GitHub  ✓ test",
        "Review            Approved by mika",
    ] {
        assert!(shown.contains(text), "{text:?} is not on\n{shown}");
    }

    let failed = with_check(other_commits(), "lint", PullRequestCheckOutcome::Failed);
    let mut app = of_pull_request(with_status(1, failed, 60));
    let shown = screen(&mut app);
    let row = |line: &&str| line.contains("Other commits     No gate checked them");
    let row = shown.lines().find(row).expect(&shown);
    assert!(!row.contains("merge it"), "{row}");
}

#[test]
fn the_state_line_of_a_merged_task_says_merged() {
    let overview = Task {
        previous_state: Some(TaskState::Passed),
        pull_request: Some(crate::fixtures::pull_request(9)),
        ..task(9, TaskState::Merged, "PR #38", 2 * 86400)
    };
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    screen(&mut app);
    press(&mut app, KeyCode::Char('v'));
    press(&mut app, KeyCode::Enter);
    give_results(&mut app, results(&overview));

    let [steps, status] = header(&mut app);

    assert!(
        steps.starts_with("✓ Agent ─ ✓ Gates ─ - You ─ ✓ PR"),
        "{steps}"
    );
    assert!(status.starts_with("✓ Merged  PR #38"), "{status}");
}

#[test]
fn the_pull_request_is_the_first_choice_and_says_its_problem_in_the_heading() {
    let look_at = "Look at  ━━  1 of 1";
    for (status, heading, says) in [
        (mika_asks_for_changes(), look_at, "The review on PR #40"),
        (test_fails_on_github(), look_at, "CI failed"),
        (
            conflicting(github(), None),
            look_at,
            "The pull request conflicts",
        ),
        (
            in_state(github(), PullRequestState::Closed),
            look_at,
            "The pull request was closed",
        ),
        (
            in_state(github(), PullRequestState::Merged),
            look_at,
            "The pull request was merged",
        ),
        (github(), "Pull request", "#40 Task number 1"),
    ] {
        let mut app = of_pull_request(with_status(1, status, 60));

        let screen = screen(&mut app);

        let rows: Vec<&str> = screen.lines().collect();
        let is_chosen = |row: &&str| row.contains(&format!("▸ {says}"));
        let chosen = rows.iter().position(is_chosen).expect(&screen);
        let in_the_window = rows[chosen - 1].split('┃').nth(1).expect(&screen);
        let above = in_the_window.split('│').nth(1).expect(&screen);
        assert_eq!(above.trim(), heading, "{screen}");
        assert!(screen.contains("╭─ Pull request #40 ─"), "{screen}");
    }
}

#[test]
fn the_text_of_a_pull_request_has_the_state_the_checks_the_review_and_every_comment() {
    use PullRequestCheckOutcome::{Failed, Passed, Running};
    use ReviewVerdict::{Approved, ChangesRequested};
    let status = with_check(github(), "build", Passed);
    let status = with_check(with_check(status, "test", Failed), "lint", Running);
    let mut overview = with_status(1, with_log(status, "test"), 60);
    overview.issue = Some(crate::fixtures::issue(47));
    let mut app = of_pull_request(overview);
    let shown = screen(&mut app);

    for text in [
        "Task number 1",
        "Check failed, nook/1 into main, 1 commit",
        "Closes issue #47",
        "Checks on GitHub  ✓ build  ✗ test  ▸ lint",
        "Log of test  /logs/pull-request/test.log",
        "Review            None yet",
    ] {
        assert!(shown.contains(text), "{text:?} is not on\n{shown}");
    }

    let status = with_review(github(), "mika", ChangesRequested, true);
    let status = with_review(status, "lee", Approved, false);
    let status = with_comment(status, "lee", None, "Looks right.\n\nShip it.");
    let status = with_comment(status, "mika", Some(("src/a.rs", 3)), "A line.");
    let status = with_comment(status, "mika", Some(("src/b.rs", 4)), "Another.");
    let mut status = conflicting(status, Some(&["src/a.rs"]));
    status.has_more = true;
    let mut app = of_pull_request(with_status(1, status, 60));
    let shown = text(&render(&mut app, 200, 40));

    for text in [
        "Conflict, nook/1 into main",
        "Checks on GitHub  None",
        "Review            Changes requested by mika, before the last push; approved by lee",
        "Conflicts with main in",
        "  src/a.rs",
        "lee\n",
        "  Looks right.",
        "  Ship it.",
        "mika  src/a.rs:3",
        "  A line.",
        "mika  src/b.rs:4",
        "GitHub has more checks, reviews, or comments than are shown here.",
    ] {
        assert!(
            shown
                .lines()
                .any(|line| line.contains(text.trim_end_matches('\n'))),
            "{text:?} is not on\n{shown}"
        );
    }
    let unknown = conflicting(github(), None);
    let mut app = of_pull_request(with_status(1, unknown, 60));
    let shown = screen(&mut app);
    assert!(
        shown.contains("Conflicts with main, but nook could not find the files"),
        "{shown}"
    );
}

#[test]
fn a_pull_request_that_github_was_not_asked_about_says_so() {
    let overview = Task {
        pull_request: Some(crate::fixtures::pull_request(1)),
        ..task(1, TaskState::Passed, "every check passed", 60)
    };
    let mut app = of_pull_request(overview);

    let shown = screen(&mut app);

    assert!(shown.contains("GitHub was not asked yet"), "{shown}");
    assert!(shown.contains("✓ Ready  PR #40"), "{shown}");
}

#[test]
fn when_github_does_not_answer_the_details_say_since_when() {
    let overview = with_status(1, mika_asks_for_changes(), 60);
    let mut app = of_pull_request(overview);
    lose_github(&mut app, 1, 12 * 60 + 5);
    let fresh = results(
        app.spaces
            .shown()
            .live
            .task(TaskId::new(1).unwrap())
            .unwrap(),
    );
    give_results(&mut app, fresh);

    let shown = screen(&mut app);

    let lines = shown.lines().filter_map(|line| line.split('│').nth(3));
    let said = lines.map(str::trim).collect::<Vec<_>>().join(" ");
    assert!(
        said.contains("GitHub does not answer since 12m: gh: could not resolve host"),
        "{said}\n{shown}"
    );
    assert!(
        shown.contains("PR #40 changes requested, as of 12m ago"),
        "{shown}"
    );
}

#[test]
fn text_from_github_cannot_change_the_screen() {
    let evil = "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{7f}\u{9b}31m";
    let status = with_check(github(), evil, PullRequestCheckOutcome::Failed);
    let status = with_log(status, evil);
    let status = with_review(status, evil, ReviewVerdict::ChangesRequested, false);
    let status = with_comment(status, evil, Some((evil, 1)), evil);
    let mut status = conflicting(status, Some(&[evil]));
    status.base = evil.into();
    let mut overview = with_status(1, status, 60);
    overview.pull_request.as_mut().unwrap().title = evil.to_owned();
    overview.issue = Some(crate::fixtures::issue(47));
    for size in [(132, 40), (80, 24), (60, 20)] {
        let mut app = of_pull_request(overview.clone());
        lose_github(&mut app, 1, 90);
        let results = results(
            app.spaces
                .shown()
                .live
                .task(TaskId::new(1).unwrap())
                .unwrap(),
        );
        give_results(&mut app, results);
        for key in [None, Some('l'), Some('o')] {
            if let Some(key) = key {
                press(&mut app, KeyCode::Char(key));
            }
            let buffer = render(&mut app, size.0, size.1);
            for cell in &buffer.content {
                let symbol = cell.symbol();
                assert!(!symbol.chars().any(controls), "{symbol:?}");
            }
        }
    }
    let shown = {
        let mut app = of_pull_request(overview);
        screen(&mut app)
    };
    assert!(shown.contains("evil\\u{1b}[2J"), "{shown}");
    assert!(shown.contains("\\u{202e}reversed"), "{shown}");
}

#[test]
fn a_new_status_reaches_the_open_details_and_the_choice_and_the_place_stay() {
    let comments = (1..=30).fold(
        with_check(github(), "test", PullRequestCheckOutcome::Passed),
        |status, line| with_comment(status, "mika", None, &format!("Remark {line:02}.")),
    );
    let asks = with_review(
        comments.clone(),
        "mika",
        ReviewVerdict::ChangesRequested,
        false,
    );
    let overview = with_status(1, asks, 60);
    let mut app = of_pull_request(overview);
    // Every key is drawn, as it is in the program.
    let press_drawn = |app: &mut App, key| {
        press(app, KeyCode::Char(key));
        render(app, 100, 30);
    };
    render(&mut app, 100, 30);
    press_drawn(&mut app, 'j');
    press_drawn(&mut app, 'k');
    press_drawn(&mut app, 'l');
    for _ in 0..40 {
        press_drawn(&mut app, 'j');
    }
    let before = text(&render(&mut app, 100, 30));
    assert!(before.contains("Remark 12."), "{before}");
    assert!(!before.contains("Remark 01."), "{before}");
    let revision = app.wanted().unwrap().revision;

    let approved = with_review(comments, "lee", ReviewVerdict::Approved, false);
    observe(&mut app, 1, approved);

    assert_ne!(app.wanted().unwrap().revision, revision, "it is read again");
    let overview = app
        .spaces
        .shown()
        .live
        .task(TaskId::new(1).unwrap())
        .unwrap();
    assert_eq!(overview.state, TaskState::Passed);
    let fresh = results(overview);
    give_results(&mut app, fresh);

    let after = text(&render(&mut app, 100, 30));
    assert!(
        after.contains("✓ Ready  PR #40 ✓ ready to merge"),
        "{after}"
    );
    assert!(after.contains("Remark 12."), "{after}");
    assert!(!after.contains("Remark 01."), "{after}");
    assert!(
        after.contains("▸ #40 Task number 1"),
        "the choice stays\n{after}"
    );
    let in_view = |screen: &str| {
        let remarks = screen.split("Remark ").skip(1);
        remarks.map(|it| it[..2].to_owned()).collect::<Vec<_>>()
    };
    // Nothing is said above the text anymore, so there is room for more of it.
    let (before, after) = (in_view(&before), in_view(&after));
    assert_eq!(before, after[..before.len()]);
    press_drawn(&mut app, 'g');
    let top = text(&render(&mut app, 100, 30));
    assert!(top.contains("Approved by lee"), "{top}");
}

#[test]
fn a_closed_pull_request_offers_another_one_and_an_open_one_a_push() {
    let ahead = |status| Task {
        commit: Some("1a7e".to_owned()),
        ..with_status(1, status, 60)
    };
    let closed = in_state(github(), PullRequestState::Closed);
    for (overview, button) in [
        (with_status(1, closed, 60), "p Open a pull request"),
        (ahead(github()), "p Push to the pull request"),
    ] {
        let mut app = of_pull_request(overview);

        let shown = screen(&mut app);

        assert!(shown.contains(button), "{button:?} is not on\n{shown}");
    }
}

#[test]
fn the_buttons_for_a_pull_request_that_needs_the_user_are_large() {
    let waits = with_status(1, mika_asks_for_changes(), 60);
    let fine = with_status(1, github(), 60);
    for (overview, large) in [(waits, true), (fine, false)] {
        let mut tall = of_pull_request(overview.clone());
        let shown = screen(&mut tall);
        assert_eq!(shown.contains("O Open on GitHub"), large, "{shown}");
        assert!(shown.contains("i Talk to the agent"), "{shown}");
        assert!(shown.contains("O GitHub") != large, "{shown}");

        // With too few rows, they are small.
        let mut short = of_pull_request(overview);
        let shown = text(&render(&mut short, 132, 22));
        assert!(!shown.contains("O Open on GitHub"), "{shown}");
        assert!(shown.contains("O GitHub"), "{shown}");
    }
}

/// `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`
#[test]
fn the_text_of_a_pull_request_says_how_often_its_base_branch_was_brought_in() {
    let overview = with_status(1, github(), 60);
    let mut results = results(&overview);
    results.details.up_to_date = Some(UpToDate {
        base: "develop".into(),
        times: 2,
        turn: None,
    });
    let mut app = of_pull_request(overview);
    give_results(&mut app, results);
    let shown = screen(&mut app);
    let text = "Base branch       nook brought develop in 2 times";
    assert!(shown.contains(text), "{shown}");
}

/// `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`
#[test]
fn the_age_of_a_turn_grows_while_its_text_is_open() {
    let overview = with_status(1, github(), 60);
    let mut results = results(&overview);
    let mut app = of_pull_request(overview);
    let since = app.clock - Duration::from_mins(5);
    results.details.up_to_date = Some(UpToDate {
        base: "develop".into(),
        times: 0,
        turn: Some(BaseTurn::Now { since }),
    });
    give_results(&mut app, results);
    let says = |age: &str| format!("The turn of this task began {age} ago");
    let shown = screen(&mut app);
    assert!(shown.contains(&says("5m")), "{shown}");
    app.clock += Duration::from_mins(2);
    app.settle_details();
    let shown = screen(&mut app);
    assert!(shown.contains(&says("7m")), "{shown}");
}
