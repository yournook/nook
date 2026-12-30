//! The commits that a person added to the branch of a task, on the card, in the details, and in the
//! dialog that takes them over.

use nook_core::by_hand::{ByHand, CommitBy, CommitLine, NewCommit, WorktreeNow};
use nook_core::config::OnFail;
use nook_core::protocol::Request;
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{Event, KeyCode};

use super::*;
use crate::action::Action;
use crate::app::App;
use crate::fixtures::answers::Asked;
use crate::fixtures::limit_wait::resumes_after;
use crate::form::Purpose;
use crate::reader::Results;
use crate::theme::Scheme;

use CommitBy::{Agent, Person, Unknown};

const SUBJECTS: [&str; 6] = [
    "Keep the limit of the user",
    "Correct the name of the setting",
    "Say what is wrong in one line",
    "Take the test back in",
    "Name the file in the error",
    "Remove what nobody calls",
];

fn line(number: usize) -> CommitLine {
    CommitLine {
        hash: format!("{number}f3c5a7").repeat(5),
        author: "Ada".to_owned(),
        subject: SUBJECTS[number % SUBJECTS.len()].to_owned(),
    }
}

/// New commits by these, on a branch that does not have `lost` others anymore.
fn found(by: &[CommitBy], lost: usize) -> ByHand {
    let commits = by.iter().enumerate();
    ByHand {
        commit: line(by.len()).hash,
        commits: commits
            .map(|(number, &by)| NewCommit {
                line: line(number),
                by,
            })
            .collect(),
        count: by.len(),
        from_base: false,
        lost: (6..6 + lost).map(line).collect(),
        after_run: true,
    }
}

/// `overview` with that on its branch.
fn with(overview: Task, found: ByHand) -> Task {
    Task {
        by_hand: Some(Box::new(found)),
        ..overview
    }
}

pub(crate) fn with_new_commits(overview: Task) -> Task {
    with(overview, found(&[Person], 0))
}

/// A task that was stopped while a gate ran, as in the report.
fn stopped() -> Task {
    Task {
        previous_state: Some(TaskState::Verifying),
        ..task(
            12,
            TaskState::Error,
            "the check \"test\" was interrupted by the user",
            180,
        )
    }
}

/// What is known about `overview`, whose run took over a commit before, with a file that is not
/// committed if `is_dirty`.
fn known(overview: &Task, is_dirty: bool) -> Results {
    let files = [("src/limit.rs", Some((12, 5)))];
    let messages = ["Add the limit", "Correct the limit"];
    let mut results = changed(results(overview), &messages, &files);
    results = checked(results, "test", 0, OnFail::Fail);
    let mut taken = line(0);
    let commits = results.commits.as_ref().unwrap();
    taken.hash.clone_from(&commits[1].hash);
    results.details.commits_by_hand = vec![NewCommit {
        line: taken,
        by: Person,
    }];
    results.details.worktree_now = is_dirty.then(|| WorktreeNow {
        uncommitted: vec!["src/limit.rs".to_owned(), "notes.txt".to_owned()],
        ..WorktreeNow::default()
    });
    results
}

/// The dialog of `c` about `overview`.
fn dialog(scheme: Scheme, size: (u16, u16), overview: Task, is_dirty: bool) -> App {
    let results = known(&overview, is_dirty);
    let mut app = app(scheme, vec![overview]);
    render(&mut app, size.0, size.1);
    press_keys(&mut app, "c");
    give_results(&mut app, results);
    render(&mut app, size.0, size.1);
    app
}

fn enter(app: &mut App) {
    app.event(Event::Key(KeyCode::Enter.into()));
}

pub(crate) fn by_hand_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let two = || with(stopped(), found(&[Person, Person], 0));
    let mut passed = with_status(13, github(), 60);
    passed.pull_request.as_mut().unwrap().number = 41;
    let review = task(14, TaskState::NeedsReview, "protected paths changed", 90);
    let failed = task(15, TaskState::Failed, "test: exit code 101", 300);
    let board = app(
        scheme,
        vec![
            two(),
            with(passed, found(&[Person], 0)),
            with(review, found(&[Person], 1)),
            with(failed, found(&[Agent, Unknown], 0)),
        ],
    );
    let details = |overview: Task, is_dirty| {
        let results = known(&overview, is_dirty);
        let mut app = app(scheme, vec![overview]);
        render(&mut app, size.0, size.1);
        open(&mut app, results, &text_like_the_design);
        app
    };
    let rewritten = || with(stopped(), found(&[Person], 1));
    let many = found(&[Agent, Agent, Person, Person, Unknown, Unknown], 5);
    let mut once_more = dialog(scheme, size, rewritten(), false);
    enter(&mut once_more);
    vec![
        ("by-hand-board", board),
        ("by-hand-details", details(two(), true)),
        ("by-hand-details-rewritten", details(rewritten(), false)),
        ("by-hand-dialog", dialog(scheme, size, two(), false)),
        ("by-hand-dialog-dirty", dialog(scheme, size, two(), true)),
        ("by-hand-dialog-once-more", once_more),
        (
            "by-hand-dialog-many",
            dialog(scheme, size, with(stopped(), many), true),
        ),
    ]
}

#[test]
fn new_commits_are_on_the_card_in_the_details_and_in_the_dialog() {
    crate::golden::golden_screens(&crate::golden::TWO, by_hand_screens);
}

const SIZE: (u16, u16) = (120, 34);

fn screen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

/// The commit that the last request says that the user saw, if one was sent.
fn sent(app: &mut App) -> Option<String> {
    let (_, asked) = answers::asked(app.asks.pop()?);
    let Asked::Do(_, _, request) = asked else {
        panic!("something else was asked");
    };
    let Request::RecheckTask {
        more_time, seen, ..
    } = *request
    else {
        panic!("{request:?}");
    };
    assert_eq!(more_time, []);
    Some(seen.expect("the dialog named a commit"))
}

#[test]
fn enter_takes_over_the_commit_that_the_dialog_named() {
    let commits = found(&[Person, Person], 0);
    let mut app = dialog(Scheme::Plain, SIZE, with(stopped(), commits.clone()), false);
    app.asks.clear();
    // There is another one that is not on the screen yet, and its details cannot be read.
    put(&mut app, with(stopped(), found(&[Person; 3], 0)));
    app.read(Read::Results {
        project: app.spaces.shown().project.clone(),
        task: id(12),
        revision: app.wanted().unwrap().revision,
        results: Err("no daemon".to_owned()),
    });
    enter(&mut app);
    assert_eq!(sent(&mut app), Some(commits.commit));
}

#[test]
fn a_task_loses_commits_only_after_another_enter_about_the_same_ones() {
    let lost = |new| with(stopped(), found(new, 1));
    let mut app = dialog(Scheme::Plain, SIZE, lost(&[Person]), false);
    app.asks.clear();
    enter(&mut app);
    assert_eq!(sent(&mut app), None);
    assert!(screen(&mut app).contains("Press enter once more"));
    // Others now, so that yes was not about them.
    put(&mut app, lost(&[Person, Person]));
    let results = known(&lost(&[Person, Person]), false);
    give_results(&mut app, results);
    screen(&mut app);
    enter(&mut app);
    assert_eq!(sent(&mut app), None);
    screen(&mut app);
    enter(&mut app);
    let commit = found(&[Person, Person], 1).commit;
    assert_eq!(sent(&mut app), Some(commit));
}

#[test]
fn commits_of_which_nook_cannot_tell_who_made_them_are_named_so_and_need_one_enter() {
    let unknown = with(stopped(), found(&[Unknown], 0));
    let mut app = dialog(Scheme::Plain, SIZE, unknown, false);
    app.asks.clear();
    assert!(screen(&mut app).contains("Nook cannot tell by whom:"));
    enter(&mut app);
    assert!(sent(&mut app).is_some());
}

/// Whether `c` is offered for `overview`, and what it opens.
fn of_c(overview: &Task) -> (bool, Option<Action>) {
    let offered = Action::offered(overview).contains(&Action::Recheck);
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    screen(&mut app);
    press_keys(&mut app, "c");
    let action = app.form.map(|form| match form.purpose {
        Purpose::Act(action, _) => action,
        other => panic!("{other:?}"),
    });
    (offered, action)
}

#[test]
fn a_task_that_passed_or_was_rejected_is_checked_again_only_with_new_commits() {
    let passed = task(12, TaskState::Passed, "every check passed", 60);
    let with_checks = with_status(12, cut_off_on_github(1), 60);
    let mut rejected = task(12, TaskState::Failed, "wrong", 60);
    rejected.previous_state = Some(TaskState::NeedsReview);
    assert!(rejected.rejection().is_some());
    for (overview, before) in [
        (passed, None),
        (with_checks, Some(Action::RerunCi)),
        (rejected, None),
    ] {
        assert_eq!(of_c(&overview), (false, before));
        let new = with(overview, found(&[Person], 0));
        assert_eq!(of_c(&new), (true, Some(Action::Recheck)));
        assert!(!Action::offered(&new).contains(&Action::RerunCi));
    }
}

#[test]
fn no_gate_gets_more_time_if_there_are_new_commits() {
    let (overview, mut results) = did_not_finish();
    let commits = found(&[Person], 0);
    results.details.task.by_hand = Some(Box::new(commits.clone()));
    let mut app = app(Scheme::Plain, vec![with(overview, commits.clone())]);
    screen(&mut app);
    press_keys(&mut app, "c");
    give_results(&mut app, results);
    let dialog = screen(&mut app);
    assert!(dialog.contains("as its branch is now?"), "{dialog}");
    app.asks.clear();
    enter(&mut app);
    assert_eq!(sent(&mut app), Some(commits.commit));
}

#[test]
fn what_the_agent_committed_in_a_run_that_failed_is_not_on_the_card() {
    let mut own = found(&[Agent], 0);
    own.after_run = false;
    let mut app = app(Scheme::Plain, vec![with(stopped(), own)]);
    let board = screen(&mut app);
    assert!(!board.contains("1 commit by the agent"), "{board}");
    press_keys(&mut app, "\n");
    let results = known(app.spaces.shown().live.task(id(12)).unwrap(), false);
    give_results(&mut app, results);
    let details = screen(&mut app);
    assert!(details.contains("1 commit by the agent"), "{details}");
    assert!(
        !details.contains("runs the gates on the new commits"),
        "{details}"
    );
}

#[test]
fn a_commit_of_the_base_branch_is_not_said_to_be_by_the_agent() {
    let overview = stopped();
    let details = |has_base_commits: bool, by_hand: bool| {
        let mut results = known(&overview, false);
        results.details.has_base_commits = has_base_commits;
        if !by_hand {
            results.details.commits_by_hand.clear();
        }
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        press_keys(&mut app, "\n");
        give_results(&mut app, results);
        screen(&mut app)
    };
    let others = "not by hand";
    let [marked, of_all] = [details(true, true), details(true, false)];
    assert!(marked.contains(others) && marked.contains("by you"));
    assert_eq!(of_all.matches(others).count(), 2, "{of_all}");
    let [own, nothing] = [details(false, true), details(false, false)];
    assert!(own.contains("by the agent") && !own.contains(others));
    assert!(!nothing.contains("by the agent"), "{nothing}");
}

#[test]
fn a_task_that_starts_by_itself_all_the_same_says_that_and_that_there_are_commits() {
    let mut before = found(&[Unknown], 0);
    before.after_run = false;
    let overview = with(resumes_after(Duration::from_hours(3)), before);
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    screen(&mut app);
    press_keys(&mut app, "\n");
    give_results(&mut app, known(&overview, false));
    let details = screen(&mut app);
    assert!(details.contains("1 newer commit"), "{details}");
    assert!(details.contains("next: the agent, by itself"), "{details}");
    assert!(
        !details.contains("runs the gates on the new commits"),
        "{details}"
    );
}

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

/// Nothing tells it when somebody changes files.
#[test]
fn the_details_of_a_task_that_has_ended_are_read_again_when_they_are_opened() {
    let works = task(12, TaskState::Running, "the worktree is ready", 60);
    for (overview, is_read_again) in [(stopped(), true), (works, false)] {
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        screen(&mut app);
        give_results(&mut app, known(&overview, false));
        let before = app.wanted().unwrap().revision;
        press_keys(&mut app, "\n");
        assert_eq!(app.wanted().unwrap().revision != before, is_read_again);
        // What was read before is there meanwhile.
        assert!(app.reading_of(id(12)).unwrap().known().is_some());
    }
}

#[test]
fn the_dialog_says_what_was_changed_since_the_task_was_read() {
    let overview = with(stopped(), found(&[Person], 0));
    for in_details in [false, true] {
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        screen(&mut app);
        give_results(&mut app, known(&overview, false));
        if in_details {
            press_keys(&mut app, "\n");
            give_results(&mut app, known(&overview, false));
        }
        let before = app.wanted().unwrap().revision;
        // Another task is not this one.
        app.read_again(id(13));
        assert_eq!(app.wanted().unwrap().revision, before);
        press_keys(&mut app, "c");
        assert_ne!(app.wanted().unwrap().revision, before);
        assert!(!screen(&mut app).contains("notes.txt"));
        give_results(&mut app, known(&overview, true));
        let dialog = screen(&mut app);
        assert!(dialog.contains("notes.txt"), "{dialog}");
    }
}

#[test]
fn a_new_commit_and_the_worktree_have_a_heading_over_their_text() {
    let task = with(stopped(), found(&[Person, Person], 0));
    let mut app = app(Scheme::Plain, vec![task]);
    screen(&mut app);
    press_keys(&mut app, "\n");
    let results = known(app.spaces.shown().live.task(id(12)).unwrap(), true);
    give_results(&mut app, results);
    let mut shown = Vec::new();
    for _ in 0..4 {
        shown.push(screen(&mut app));
        press_keys(&mut app, "k");
    }
    for heading in [
        "the worktree when you opened this",
        "commit 1f3c5a7 ",
        "commit 0f3c5a7 ",
    ] {
        let is_there = shown.iter().any(|screen| screen.contains(heading));
        assert!(is_there, "{heading}: {}", shown.join("\n"));
    }
}
