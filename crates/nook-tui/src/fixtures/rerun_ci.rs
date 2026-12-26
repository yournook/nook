//! Checks on GitHub that were cut off, and the dialog that runs them again.

use std::time::UNIX_EPOCH;

use nook_core::event::{AskedBy, CheckAgain, ChecksNotRunAgain, ChecksRunAgain};
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::{
    CiRerun, JobEnd, JobEnded, PullRequestCheckOutcome, PullRequestStatus, RerunAnswer,
};
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{Event, KeyCode};

use super::*;
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::fixtures::answers::Asked;
use crate::fixtures::prompt::{waits_for_retry, with_text};
use crate::form::Purpose;
use crate::theme::Scheme;

/// The check that was cut off.
const MUTANTS: &str = "Try mutants (9)";

/// `status` with the check `name` of the job `job` on GitHub Actions, which ended as `how`.
fn with_job(
    status: PullRequestStatus,
    name: &str,
    job: u64,
    how: JobEnded,
    cut_off_before: &[Option<u64>],
) -> PullRequestStatus {
    let outcome = match how {
        JobEnded::CutOff => PullRequestCheckOutcome::CutOff,
        JobEnded::Cancelled | JobEnded::Failed => PullRequestCheckOutcome::Failed,
    };
    let mut status = with_check(status, name, outcome);
    let check = status.checks.last_mut().unwrap();
    check.job = Some(job);
    check.job_end = Some(JobEnd {
        run: 1,
        how,
        step: Some("Try the mutants".to_owned()),
        seconds: Some(754),
        cut_off_before: cut_off_before.to_vec(),
    });
    status
}

/// What GitHub says when a check was cut off for the `times`th time on this commit, and the
/// one that judges it failed.
pub(crate) fn cut_off_on_github(times: usize) -> PullRequestStatus {
    let before = vec![Some(731); times - 1];
    let status = with_check(github(), "build", PullRequestCheckOutcome::Passed);
    let status = with_job(status, MUTANTS, 9, JobEnded::CutOff, &before);
    let status = with_job(status, "Mutants", 10, JobEnded::Failed, &[]);
    with_log(with_log(status, MUTANTS), "Mutants")
}

/// `status` right after the user asked to run its checks again.
fn asked_again(mut status: PullRequestStatus) -> PullRequestStatus {
    for check in status.checks.iter_mut().filter(|check| check.job.is_some()) {
        check.outcome = PullRequestCheckOutcome::AskedAgain;
    }
    status
}

/// That the user had the checks of [`cut_off_on_github`] run again, which had other jobs then.
fn rerun(first_job: u64) -> CiRerun {
    let again = |name: &str, job, was_cut_off| CheckAgain {
        name: name.to_owned(),
        job,
        run: 1,
        was_cut_off,
    };
    CiRerun {
        asked: ChecksRunAgain {
            commit: "c0de".to_owned(),
            by: AskedBy::User,
            checks: vec![
                again(MUTANTS, first_job, true),
                again("Mutants", first_job + 1, false),
            ],
        },
        asked_at: UNIX_EPOCH,
        refused: None,
    }
}

/// The details of task 12, whose pull request has this `status`, after `reruns`.
fn details(scheme: Scheme, size: (u16, u16), status: PullRequestStatus, reruns: &[CiRerun]) -> App {
    let mut app = review_details(scheme, size, status);
    let live = &app.spaces.shown().live;
    let overview = live.task(TaskId::new(12).unwrap()).unwrap().clone();
    let mut known = results(&overview);
    known.details.ci_reruns = reruns.to_vec();
    give_results(&mut app, known);
    app
}

/// Task `id` with a check that was cut off for the `times`th time, in this `state`.
fn cut_off_task(id: u64, state: TaskState, times: usize) -> Task {
    Task {
        state,
        ..with_status(id, cut_off_on_github(times), 60)
    }
}

pub(crate) fn rerun_ci_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |mut app: App, keys| {
        press_keys(&mut app, keys);
        app
    };
    let board = || {
        let mut twice = cut_off_task(13, TaskState::Passed, 2);
        twice.pull_request.as_mut().unwrap().number = 41;
        let mut asked = with_status(14, asked_again(cut_off_on_github(1)), 5);
        asked.pull_request.as_mut().unwrap().number = 42;
        app(
            scheme,
            vec![cut_off_task(12, TaskState::Passed, 1), twice, asked],
        )
    };
    let cancelled = with_job(github(), "Slow test", 9, JobEnded::Cancelled, &[]);
    let mut unknown = with_check(github(), "test", PullRequestCheckOutcome::Failed);
    unknown.checks[0].job = Some(9);
    let of = |status, reruns: &[CiRerun]| details(scheme, size, status, reruns);
    let failed = Task {
        reason: "test: exit code 101".to_owned(),
        ..cut_off_task(12, TaskState::Failed, 1)
    };
    vec![
        ("cut-off-board", board()),
        ("cut-off-details", of(cut_off_on_github(1), &[])),
        (
            "cut-off-twice-details",
            of(cut_off_on_github(2), &[rerun(5)]),
        ),
        (
            "cut-off-asked-again",
            of(asked_again(cut_off_on_github(1)), &[rerun(9)]),
        ),
        (
            "cut-off-then-passed",
            of(
                with_check(github(), MUTANTS, PullRequestCheckOutcome::Passed),
                &[rerun(5)],
            ),
        ),
        ("cut-off-cancelled", of(cancelled, &[])),
        ("cut-off-unknown", of(unknown, &[])),
        ("rerun-ci", after(board(), "c")),
        ("rerun-ci-or-gates", after(app(scheme, vec![failed]), "c")),
        ("rerun-ci-keys", after(board(), " ")),
    ]
}

#[test]
fn a_check_that_was_cut_off_is_told_from_one_that_failed_and_can_run_again() {
    crate::golden::golden_screens(&crate::golden::TWO, rerun_ci_screens);
}

/// The screen of `app` in 120 columns.
fn screen(app: &mut App) -> String {
    text(&render(app, 120, 34))
}

/// The dialog of `app`, if it is about `action`.
fn asks_about(app: &App, action: Action) -> bool {
    let purpose = app.form.as_ref().map(|form| form.purpose);
    purpose == Some(Purpose::Act(action, TaskId::new(12).unwrap()))
}

#[test]
fn running_again_is_offered_before_a_fix_only_the_first_time_that_a_check_was_cut_off() {
    let offered = |overview: &Task| Action::offered(overview);
    let place = |all: &[Action], of| all.iter().position(|action| *action == of).unwrap();
    let once = offered(&cut_off_task(12, TaskState::Passed, 1));
    assert_eq!(place(&once, Action::RerunCi) + 1, place(&once, Action::Fix));
    let twice = offered(&cut_off_task(12, TaskState::Passed, 2));
    assert_eq!(
        place(&twice, Action::Fix) + 1,
        place(&twice, Action::RerunCi)
    );
    let failed = with_job(github(), "test", 9, JobEnded::Failed, &[]);
    let failed = offered(&with_status(12, failed, 60));
    assert_eq!(
        place(&failed, Action::Fix) + 1,
        place(&failed, Action::RerunCi)
    );
    let asked = asked_again(cut_off_on_github(1));
    assert!(!offered(&with_status(12, asked, 60)).contains(&Action::RerunCi));
}

#[test]
fn enter_in_the_dialog_asks_the_daemon_and_the_answer_names_the_checks() {
    let mut app = app(Scheme::Plain, vec![cut_off_task(12, TaskState::Passed, 1)]);
    press_keys(&mut app, "c");
    assert!(asks_about(&app, Action::RerunCi));
    app.asks.clear();
    app.event(Event::Key(KeyCode::Enter.into()));
    let (form, asked) = answers::asked(app.asks.pop().expect("nothing was asked"));
    let Asked::Do(project, purpose, request) = asked else {
        panic!("something else was asked");
    };
    let task = TaskId::new(12).unwrap();
    let expected = Request::RerunCi {
        project: project.clone(),
        task,
    };
    assert_eq!(*request, expected);
    assert!(screen(&mut app).contains("Asking GitHub…"));
    let answer = Response::ChecksRunAgain(RerunAnswer {
        checks: vec![MUTANTS.to_owned(), "Mutants".to_owned()],
        elsewhere: Vec::new(),
        unknown: Vec::new(),
        refused: None,
    });
    app.answered(answers::done(form, project, purpose, Ok(Box::new(answer))));
    assert!(app.form.is_none());
    let said = "GitHub runs again for task 12: Try mutants (9), Mutants.";
    assert_eq!(app.bottom, Bottom::done(said));
}

#[test]
fn a_refusal_says_why_and_never_that_nothing_runs_which_may_be_wrong() {
    let why = "GitHub did not say whether it runs the checks again";
    for closed in [false, true] {
        let mut app = app(Scheme::Plain, vec![cut_off_task(12, TaskState::Passed, 1)]);
        press_keys(&mut app, "c");
        app.event(Event::Key(KeyCode::Enter.into()));
        if closed {
            app.event(Event::Key(KeyCode::Esc.into()));
        }
        answers::refuse_last(&mut app, why);
        assert_eq!(app.form.is_none(), closed);
        let screen = screen(&mut app);
        assert!(screen.contains("not say whether it runs"), "{screen}");
        let said = format!("The checks of task 12 on GitHub: {why}");
        assert_eq!(screen.contains(&said), closed, "{screen}");
    }
}

#[test]
fn what_only_another_app_can_run_and_what_github_refused_is_said_with_the_rest() {
    let task = Purpose::Act(Action::RerunCi, TaskId::new(12).unwrap());
    let mut answer = RerunAnswer {
        checks: vec!["test".to_owned()],
        elsewhere: vec!["license/cla".to_owned()],
        unknown: vec!["Test Results".to_owned()],
        refused: None,
    };
    let text = "GitHub runs again for task 12: test. Only their own app can run these again: \
                license/cla. Nook does not know whether these run again: Test Results.";
    assert_eq!(crate::rerun_ci::said(task, &answer), Bottom::done(text));
    answer.refused = Some("too old".to_owned());
    let text = format!("{text} It refused the others: too old");
    assert_eq!(crate::rerun_ci::said(task, &answer), Bottom::Wrong(text));
}

#[test]
fn one_key_runs_the_checks_or_the_gates_and_the_dialog_leads_from_one_to_the_other() {
    let both = cut_off_task(12, TaskState::Failed, 1);
    let offered = Action::offered(&both);
    assert!(offered.contains(&Action::RerunCi) && !offered.contains(&Action::Recheck));
    let mut app = app(Scheme::Plain, vec![both]);
    press_keys(&mut app, " ");
    assert!(screen(&mut app).contains("run CI or gates again"));
    press_keys(&mut app, "c");
    assert!(asks_about(&app, Action::RerunCi));
    assert!(screen(&mut app).contains("the gates instead"));
    press_keys(&mut app, "g");
    assert!(asks_about(&app, Action::Recheck));
    // There is no way back with the same key, which would go in circles.
    press_keys(&mut app, "g");
    assert!(asks_about(&app, Action::Recheck));
}

#[test]
fn a_task_that_nook_retries_soon_takes_a_text_and_can_run_its_checks_again() {
    let on_github = cut_off_task(1, TaskState::Failed, 1);
    let both = Task {
        commit: on_github.commit,
        pull_request: on_github.pull_request,
        pull_request_status: on_github.pull_request_status,
        ..waits_for_retry()
    };
    let mut app = with_text(Scheme::Plain, (120, 34), both, " ");
    let keys = screen(&mut app);
    for offer in ["run CI or gates again", "tell the next retry more"] {
        assert!(keys.contains(offer), "{offer}: {keys}");
    }
    press_keys(&mut app, "c");
    let purpose = app.form.as_ref().map(|form| form.purpose);
    let rerun = Purpose::Act(Action::RerunCi, TaskId::new(1).unwrap());
    assert_eq!(purpose, Some(rerun));
    app.event(Event::Key(KeyCode::Esc.into()));
    press_keys(&mut app, "E");
    let dialog = screen(&mut app);
    assert!(
        dialog.contains("Add to the next retry of task 1"),
        "{dialog}"
    );
}

#[test]
fn the_dialog_leads_to_the_gates_only_if_they_can_run() {
    let mut app = app(Scheme::Plain, vec![cut_off_task(12, TaskState::Passed, 1)]);
    press_keys(&mut app, " ");
    let keys = screen(&mut app);
    assert!(
        keys.contains("run CI again") && !keys.contains("or gates"),
        "{keys}"
    );
    press_keys(&mut app, "c");
    let dialog = screen(&mut app);
    assert!(
        !dialog.contains("the gates"),
        "it offers the gates: {dialog}"
    );
    press_keys(&mut app, "g");
    assert!(asks_about(&app, Action::RerunCi));
}

#[test]
fn the_key_is_about_the_gates_unless_there_is_something_to_say_about_the_checks() {
    let of = |overview: &Task| Action::of_key('c', Some(overview));
    assert_eq!(Action::of_key('c', None), Some(Action::Recheck));
    assert_eq!(
        of(&task(12, TaskState::Failed, "test", 1)),
        Some(Action::Recheck)
    );
    assert_eq!(
        of(&task(12, TaskState::Passed, "ok", 1)),
        Some(Action::Recheck)
    );
    let fine = with_status(12, github(), 1);
    assert_eq!(of(&fine), Some(Action::RerunCi));
    let gates_failed = Task {
        state: TaskState::Failed,
        ..fine
    };
    assert_eq!(of(&gates_failed), Some(Action::Recheck));
    let both = cut_off_task(12, TaskState::Failed, 1);
    assert_eq!(of(&both), Some(Action::RerunCi));
    assert_eq!(Action::of_key('f', Some(&both)), Some(Action::Fix));
}

#[test]
fn the_key_says_why_the_checks_of_a_task_that_passed_cannot_run_again() {
    let mut app = app(Scheme::Plain, vec![with_status(12, github(), 1)]);
    press_keys(&mut app, "c");
    assert!(app.form.is_none());
    let screen = screen(&mut app);
    let why = "No check of pull request #40 has failed or was cut off";
    assert!(screen.contains(why), "{screen}");
}

#[test]
fn the_dialog_puts_checks_that_ended_in_the_same_way_together_the_most_cut_off_first() {
    let status = with_job(cut_off_on_github(1), "Again", 11, JobEnded::CutOff, &[None]);
    let status = with_job(status, "test", 12, JobEnded::Failed, &[]);
    let says = crate::rerun_ci::says(&with_status(12, status, 1));
    let expected = [
        "cut off 2 times, maybe by the code: Again",
        "cut off, no result: Try mutants (9)",
        "failed: Mutants, test",
        "",
        "GitHub runs them again on the same commit.",
        "The agent does not run, and nothing is pushed.",
    ];
    assert_eq!(says, expected);
}

#[test]
fn the_state_line_names_the_way_on_that_is_there() {
    let next = |overview: &Task| crate::rerun_ci::next(overview);
    let once = cut_off_task(12, TaskState::Passed, 1);
    assert_eq!(next(&once), "c runs the checks again");
    let twice = cut_off_task(12, TaskState::Passed, 2);
    assert_eq!(next(&twice), "fix gives the log to the agent");
    let elsewhere = with_check(github(), "cla", PullRequestCheckOutcome::CutOff);
    let elsewhere = with_status(12, elsewhere, 1);
    assert_eq!(next(&elsewhere), "O opens GitHub, to run it again");
}

#[test]
fn a_rerun_that_github_refused_stays_in_the_details_with_the_reason() {
    let refused = CiRerun {
        refused: Some(ChecksNotRunAgain {
            runs: vec![1],
            why: "too old".to_owned(),
        }),
        ..rerun(9)
    };
    let lines = crate::rerun_ci::about(&cut_off_on_github(1), &[refused]);
    let last = "run again         by you on c0de: Try mutants (9) was cut off, Mutants failed; GitHub \
                refused: too old";
    assert_eq!(lines.last().map(String::as_str), Some(last));
}
