use PullRequestCheckOutcome::{AskedAgain, CutOff, Failed, Passed, Running, RunningAgain};

use super::samples::{sample_asked, sample_rerun};
use super::*;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::{JobEnd, JobEnded, Mergeability};
use crate::store::fixture::{Fixture, created};
use crate::task::TaskState;
use crate::task::samples::task;

/// The check `name` of the job `job` in the run 1, which was cut off `before` this time.
fn check(
    name: &str,
    job: u64,
    outcome: PullRequestCheckOutcome,
    before: usize,
) -> PullRequestCheck {
    let how = if outcome == Failed {
        JobEnded::Failed
    } else {
        JobEnded::CutOff
    };
    PullRequestCheck {
        name: name.to_owned(),
        alike: None,
        source: None,
        outcome,
        kept: false,
        url: None,
        job: Some(job),
        log: None,
        job_end: Some(JobEnd {
            run: 1,
            how,
            step: None,
            seconds: None,
            cut_off_before: vec![None; before],
        }),
    }
}

/// One of another app.
fn elsewhere(name: &str, outcome: PullRequestCheckOutcome) -> PullRequestCheck {
    PullRequestCheck {
        job: None,
        job_end: None,
        ..check(name, 0, outcome, 0)
    }
}

fn status(checks: Vec<PullRequestCheck>) -> PullRequestStatus {
    PullRequestStatus {
        mergeability: Mergeability::Clean,
        reviews: Vec::new(),
        checks,
        ..sample_status()
    }
}

fn with(checks: Vec<PullRequestCheck>) -> Task {
    Task {
        commit: Some("c0ffee".to_owned()),
        pull_request: Some(sample_pull_request()),
        pull_request_status: Some(status(checks)),
        ..task(TaskState::Passed)
    }
}

fn outcomes(status: &PullRequestStatus) -> Vec<(&str, PullRequestCheckOutcome)> {
    let checks = status.checks.iter();
    checks.map(|it| (it.name.as_str(), it.outcome)).collect()
}

fn refusal(task: &Task) -> String {
    assert!(!task.runs_ci_again_first());
    task.checks_to_run_again().unwrap_err().to_string()
}

#[test]
fn only_checks_of_github_actions_that_did_not_succeed_run_again() {
    let task = with(vec![
        check("cut", 1, CutOff, 0),
        check("broken", 2, Failed, 0),
        check("fine", 3, Passed, 0),
        check("busy", 4, Running, 0),
        elsewhere("app", Failed),
        elsewhere("fine app", Passed),
    ]);
    let again = task.checks_to_run_again().unwrap();
    let jobs: Vec<_> = again.iter().map(|check| check.job).collect();
    assert_eq!(jobs, [Some(1), Some(2)]);
    assert_eq!(task.checks_elsewhere(), ["app"]);
}

#[test]
fn it_is_refused_with_the_reason() {
    let broken = || with(vec![check("test", 1, Failed, 0)]);
    assert!(broken().checks_to_run_again().is_ok());
    for state in [TaskState::Running, TaskState::Merged] {
        let task = Task { state, ..broken() };
        let expected = format!("task 1 is {state}, so its checks on GitHub cannot run again now");
        assert_eq!(refusal(&task), expected);
    }

    let other = "pull request #40 has another commit than task 1, so its checks do not run again";
    let moved = Task {
        commit: Some("c2".to_owned()),
        ..broken()
    };
    assert_eq!(refusal(&moved), other);
    let mut pushed_elsewhere = broken();
    let named = pushed_elsewhere.pull_request_status.as_mut().unwrap();
    named.commit = "c2".to_owned();
    assert_eq!(refusal(&pushed_elsewhere), other);

    let none = no_open_pull_request(TaskId::new(1).unwrap()).to_string();
    assert_eq!(refusal(&task(TaskState::Passed)), none);
    let mut closed = broken();
    closed.pull_request_status.as_mut().unwrap().state = PullRequestState::Closed;
    assert_eq!(refusal(&closed), none);

    assert_eq!(
        refusal(&with(vec![elsewhere("a", CutOff), elsewhere("b", Failed)])),
        "Nook can only run checks of GitHub Actions again, and these are of another app: a, b"
    );
    assert_eq!(
        refusal(&with(vec![check("test", 1, Passed, 0)])),
        "no check of pull request #40 has failed or was cut off"
    );
    assert_eq!(
        refusal(&with(vec![check("test", 1, AskedAgain, 0)])),
        "the checks of pull request #40 were asked to run again already"
    );
}

#[test]
fn running_again_comes_first_only_after_the_first_time_that_a_check_was_cut_off() {
    let first = |checks| with(checks).runs_ci_again_first();
    let failed = || check("b", 2, Failed, 0);
    assert!(first(vec![check("a", 1, CutOff, 0)]));
    assert!(first(vec![check("a", 1, CutOff, 0), failed()]));
    assert!(!first(vec![failed()]));
    assert!(!first(vec![check("a", 1, CutOff, 1)]));
    assert!(!first(vec![
        check("a", 1, CutOff, 1),
        check("b", 2, CutOff, 0)
    ]));
    // Running that one again is for its own app.
    assert!(!first(vec![elsewhere("a", CutOff), failed()]));
}

#[test]
fn what_was_asked_for_counts_for_its_jobs_on_its_commit_only() {
    let asked = sample_asked();
    let checks = || vec![check("other", 1, Failed, 0), check("test", 2, CutOff, 0)];
    let mut now = status(checks());
    now.ask_again(&asked);
    assert_eq!(outcomes(&now), [("other", Failed), ("test", AskedAgain)]);
    assert!(now.waits_for_a_rerun());

    let mut newer = PullRequestStatus {
        commit: "c2".to_owned(),
        ..status(checks())
    };
    newer.ask_again(&asked);
    assert_eq!(outcomes(&newer), [("other", Failed), ("test", CutOff)]);
    assert!(!newer.waits_for_a_rerun());
}

#[test]
fn only_the_refused_run_gets_its_results_back() {
    let mut second = check("lint", 3, Failed, 0);
    second.job_end.as_mut().unwrap().run = 2;
    second.outcome = AskedAgain;
    let mut asked = status(vec![check("test", 2, AskedAgain, 0), second]);
    asked.not_again(&[2]);
    assert_eq!(outcomes(&asked), [("test", AskedAgain), ("lint", Failed)]);
    asked.not_again(&[1]);
    assert_eq!(outcomes(&asked), [("test", CutOff), ("lint", Failed)]);
}

/// One of several checks that GitHub calls `test`.
fn twin(job: u64, outcome: PullRequestCheckOutcome) -> PullRequestCheck {
    PullRequestCheck {
        alike: Some("test".to_owned()),
        ..check(&format!("test (job {job})"), job, outcome, 0)
    }
}

#[test]
fn a_check_runs_again_only_if_the_one_that_it_takes_the_place_of_failed() {
    let before = status(vec![twin(2, Failed), twin(3, Running)]);
    let now = |checks| {
        let now = status(checks).after(&before);
        let found = now.checks.iter().map(|check| check.outcome);
        found.collect::<Vec<_>>()
    };
    let still = vec![twin(2, Failed), twin(3, Running)];
    assert_eq!(now(still), [Failed, Running]);
    // Which job runs for the failed one is not known, so it stays.
    let again = vec![twin(7, Running), twin(3, Running)];
    assert_eq!(now(again), [Running, Running, RunningAgain]);
    let alone = vec![check("test", 7, Running, 0)];
    assert_eq!(now(alone), [Running, RunningAgain]);
}

#[test]
fn an_end_that_is_known_does_not_make_a_check_that_runs_again_cut_off() {
    let before = status(vec![check("test", 2, RunningAgain, 0)]);
    let listed = PullRequestCheck {
        job_end: None,
        ..check("test", 2, Running, 0)
    };
    let now = status(vec![listed]).after(&before);
    assert_eq!(outcomes(&now), [("test", RunningAgain)]);
    assert!(now.checks[0].job_end.is_some());
}

#[test]
fn a_kept_check_goes_only_if_its_own_job_was_asked_for() {
    let asked = recorded(vec![Event::ChecksRunAgain(sample_asked())]);
    let followed = |before: &PullRequestStatus, checks| {
        let mut now = status(checks).after(before);
        now.follow_reruns(before, &Reruns::on("c0ffee", &asked), at(9999));
        let outcomes = now.checks.iter().map(|check| check.outcome);
        outcomes.collect::<Vec<_>>()
    };
    // The job 2 was asked for, the job 5 of another workflow was not.
    let before = status(vec![twin(2, Failed), twin(5, Failed)]);
    let listed = vec![twin(7, Running), twin(5, Failed)];
    assert_eq!(followed(&before, listed), [Running, Failed]);
    // Its twin is not listed either, and stays as one that runs again.
    let gone = vec![check("test", 7, Running, 0)];
    assert_eq!(followed(&before, gone), [Running, RunningAgain]);

    // Alone then, the other one does not say in its name which one it is, also when no job
    // runs, so that nothing is waited for anymore.
    let other = PullRequestCheck {
        job: None,
        ..check("test", 7, Running, 0)
    };
    let before = status(vec![check("test", 2, Failed, 0)]);
    let mut now = status(vec![other.clone()]).after(&before);
    now.follow_reruns(&before, &Reruns::on("c0ffee", &asked), at(9999));
    assert_eq!(now.checks, [other]);
}

#[test]
fn a_twin_that_was_asked_for_is_kept_until_github_shows_another_in_its_place() {
    let before = status(vec![twin(2, AskedAgain), twin(3, Passed)]);
    let kept = |checks| {
        let mut now = status(checks);
        now.keep_asked(&before);
        let checks = now.checks.iter();
        let mut found: Vec<_> = checks.filter_map(|check| check.job).collect();
        found.sort_unstable();
        found
    };
    assert_eq!(kept(vec![check("test", 3, Passed, 0)]), [2, 3]);
    assert_eq!(kept(vec![twin(7, Running), twin(3, Passed)]), [3, 7]);
    // Both are told apart again, also the one that was alone in the answer.
    let mut now = status(vec![check("test", 3, Passed, 0)]);
    now.keep_asked(&before);
    assert_eq!(now.checks, [twin(3, Passed), twin(2, AskedAgain)],);
}

#[test]
fn a_check_waits_until_github_shows_another_job_in_its_place() {
    let ok = || check("ok", 1, Passed, 0);
    let before = status(vec![check("test", 2, AskedAgain, 0), ok()]);
    let kept = |checks| {
        let mut now = status(checks);
        now.keep_asked(&before);
        let checks = now.checks.iter();
        let mut found: Vec<_> = checks.map(|check| (check.job, check.outcome)).collect();
        found.sort_by_key(|(job, _)| *job);
        found
    };
    let waits = [(Some(1), Passed), (Some(2), AskedAgain)];
    assert_eq!(kept(vec![ok(), check("test", 2, Failed, 0)]), waits);
    // It is not in the list for a moment.
    assert_eq!(kept(vec![ok()]), waits);
    let runs = [(Some(1), Passed), (Some(7), Running)];
    assert_eq!(kept(vec![ok(), check("test", 7, Running, 0)]), runs);

    let mut newer = PullRequestStatus {
        commit: "c2".to_owned(),
        ..status(Vec::new())
    };
    newer.keep_asked(&before);
    assert_eq!(newer.checks, []);
}

#[test]
fn the_details_say_who_asked_and_what_became_of_it() {
    let mut rerun = sample_rerun();
    let still = status(vec![check("test", 2, CutOff, 0)]);
    let waits = status(vec![check("test", 2, AskedAgain, 0)]);
    let passed = status(vec![check("test", 7, Passed, 0)]);
    let asked = "by you on c0ffee: test was cut off";
    for status in [None, Some(&waits), Some(&passed)] {
        assert_eq!(rerun.describe(status), asked);
    }
    let did_not_start = format!("{asked}; GitHub did not start them");
    assert_eq!(rerun.describe(Some(&still)), did_not_start);
    let newer = PullRequestStatus {
        commit: "c2".to_owned(),
        ..still.clone()
    };
    assert_eq!(rerun.describe(Some(&newer)), asked);

    rerun.refused = Some(ChecksNotRunAgain {
        runs: vec![1],
        why: "too old".to_owned(),
    });
    rerun.asked.checks[0].was_cut_off = false;
    rerun.asked.commit = "c0ffee1234".to_owned();
    assert_eq!(
        rerun.describe(Some(&still)),
        "by you on c0ffee1: test failed; GitHub refused: too old"
    );
}

#[test]
fn the_details_name_the_checks_that_were_refused_and_those_that_did_not_start() {
    let mut rerun = sample_rerun();
    rerun.asked.checks.push(CheckAgain {
        name: "lint".to_owned(),
        job: 3,
        run: 2,
        was_cut_off: false,
    });
    let asked = "by you on c0ffee: test was cut off, lint failed";
    // The first one runs.
    let only_lint = status(vec![
        check("test", 7, Running, 0),
        check("lint", 3, Failed, 0),
    ]);
    assert_eq!(
        rerun.describe(Some(&only_lint)),
        format!("{asked}; GitHub did not start lint")
    );
    let none = status(vec![
        check("test", 2, CutOff, 0),
        check("lint", 3, Failed, 0),
    ]);
    assert_eq!(
        rerun.describe(Some(&none)),
        format!("{asked}; GitHub did not start them")
    );

    rerun.refused = Some(ChecksNotRunAgain {
        runs: vec![1],
        why: "too old".to_owned(),
    });
    let refused = format!("{asked}; GitHub refused test: too old");
    assert_eq!(rerun.describe(None), refused);
    assert_eq!(
        rerun.describe(Some(&none)),
        format!("{refused}; GitHub did not start lint")
    );
}

#[test]
fn only_a_job_of_github_actions_is_one_that_a_check_can_wait_for() {
    let runs = |checks| status(checks).has_a_job_running();
    assert!(runs(vec![check("test", 1, Running, 0)]));
    assert!(runs(vec![check("test", 1, RunningAgain, 0)]));
    assert!(!runs(vec![elsewhere("app", Running)]));
    assert!(!runs(vec![
        check("a", 1, AskedAgain, 0),
        check("b", 2, Passed, 0)
    ]));
}

/// The `events` of a task, one second after the other from the second 0 on.
fn recorded(events: Vec<Event>) -> Vec<RecordedEvent> {
    let events = events.into_iter().zip(0..);
    events
        .map(|(event, second)| RecordedEvent {
            seq: second + 1,
            task: TaskId::new(1).unwrap(),
            recorded_at: at(second),
            event,
        })
        .collect()
}

fn at(second: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(second)
}

fn observed(status: &PullRequestStatus) -> Event {
    Event::PullRequestObserved(Box::new(status.clone()))
}

#[test]
fn the_time_to_start_begins_with_the_request_and_anew_when_a_job_ends() {
    let old = || check("test", 2, CutOff, 0);
    let first = observed(&status(vec![old()]));
    let asked = || Event::ChecksRunAgain(sample_asked());
    let waits = |events: &[Event], now: &PullRequestStatus, second| {
        let events = recorded(events.to_vec());
        Reruns::on("c0ffee", &events).may_still_start(now, at(second))
    };
    let still = status(vec![old()]);
    let events = vec![first.clone(), asked()];
    assert!(waits(&events, &still, 120));
    assert!(!waits(&events, &still, 121));
    // The clock was set back.
    assert!(waits(&events, &still, 0));

    // It does not begin anew with other news, or with a job of another commit.
    let elsewhere = PullRequestStatus {
        commit: "c2".to_owned(),
        ..status(vec![check("lint", 8, Passed, 0)])
    };
    let mut more = events.clone();
    more.extend([first.clone(), observed(&elsewhere)]);
    assert!(!waits(&more, &still, 121));
    for outcome in [Passed, Failed, CutOff] {
        let ended = status(vec![old(), check("lint", 7, outcome, 0)]);
        // Nobody has recorded the end yet.
        assert!(waits(&more, &ended, 9999));
        let mut events = more.clone();
        events.push(observed(&ended));
        assert!(waits(&events, &ended, 123));
        assert!(!waits(&events, &ended, 124));
    }
    let runs = status(vec![old(), check("lint", 7, Running, 0)]);
    assert!(waits(&more, &runs, 9999));

    // Nothing was asked for on this commit.
    assert!(!waits(&[first], &runs, 0));
    let other = Event::ChecksRunAgain(ChecksRunAgain {
        commit: "c2".to_owned(),
        ..sample_asked()
    });
    assert!(!waits(&[other], &runs, 0));
}

#[test]
fn a_check_runs_as_asked_only_if_the_job_that_failed_was_to_run_again() {
    let asked = || Event::ChecksRunAgain(sample_asked());
    let refused = |run| {
        Event::ChecksNotRunAgain(ChecksNotRunAgain {
            runs: vec![run],
            why: "too old".to_owned(),
        })
    };
    let followed = |events: Vec<Event>, before: Vec<PullRequestCheck>, job| {
        let before = status(before);
        let now = status(vec![check("test", job, Running, 0)]);
        let mut now = now.after(&before);
        assert!(now.may_follow_reruns(&before));
        let reruns = Reruns::on("c0ffee", &recorded(events));
        now.follow_reruns(&before, &reruns, at(9999));
        let checks = now.checks.iter();
        let checks = checks.map(|check| (check.name.clone(), check.job, check.outcome));
        checks.collect::<Vec<_>>()
    };
    let alone = |job, outcome| ("test".to_owned(), Some(job), outcome);
    let twin = |job, outcome| (format!("test (job {job})"), Some(job), outcome);
    let old = || check("test", 2, Failed, 0);
    // GitHub lists the job that was asked for, which runs as asked.
    assert_eq!(followed(vec![asked()], vec![old()], 2), [alone(2, Running)]);
    assert_eq!(
        followed(Vec::new(), vec![old()], 2),
        [alone(2, RunningAgain)]
    );
    // It did not start within two minutes, so it had failed again. Then it starts as another
    // job, which stands for it.
    let others = [check("test", 3, Passed, 0), check("lint", 4, Failed, 0)];
    let mut before = vec![old()];
    before.extend(others);
    assert_eq!(followed(vec![asked()], before, 7), [alone(7, Running)]);
    let refused_another = vec![asked(), refused(9)];
    assert_eq!(
        followed(refused_another, vec![old()], 7),
        [alone(7, Running)]
    );
    let both = [twin(7, Running), twin(2, RunningAgain)];
    assert_eq!(followed(vec![asked(), refused(1)], vec![old()], 7), both);
    assert_eq!(followed(Vec::new(), vec![old()], 7), both);
    // Another workflow has a check with the same name, or it failed once more. The one that
    // nobody asked for still runs again.
    let two = vec![old(), check("test", 5, Failed, 0)];
    let other = [twin(7, Running), twin(5, RunningAgain)];
    assert_eq!(followed(vec![asked()], two, 7), other);
    let newer = vec![check("test", 5, Failed, 0)];
    assert_eq!(followed(vec![asked()], newer, 7), other);
}

#[test]
fn the_events_are_read_only_if_a_check_waits_or_runs_again() {
    let may = |now, before| status(vec![now]).may_follow_reruns(&status(vec![before]));
    let old = || check("test", 2, Failed, 0);
    assert!(may(old(), check("test", 2, AskedAgain, 0)));
    assert!(may(check("test", 7, RunningAgain, 0), old()));
    assert!(!may(old(), old()));
    assert!(!may(check("test", 7, Running, 0), old()));
}

#[test]
fn nothing_is_recorded_if_something_else_became_known() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    store
        .record_pull_request(id, sample_pull_request())
        .unwrap();
    let mut known = status(vec![
        check("test", 2, CutOff, 0),
        check("lint", 3, Running, 0),
    ]);
    store.record(id, observed(&known)).unwrap();
    let now = store.task(id).unwrap();
    for seen in [
        Task {
            state: TaskState::Failed,
            ..now.clone()
        },
        Task {
            commit: Some("c2".to_owned()),
            ..now.clone()
        },
        Task {
            pull_request: None,
            ..now.clone()
        },
        Task {
            pull_request_status: None,
            ..now.clone()
        },
    ] {
        assert!(
            !store
                .record_checks_run_again(&seen, sample_asked())
                .unwrap()
        );
    }
    assert_eq!(store.task(id).unwrap(), now);
    assert!(store.record_checks_run_again(&now, sample_asked()).unwrap());

    // Another check waits already. That is not an answer to this request.
    let seen = store.task(id).unwrap();
    known.checks[0].outcome = AskedAgain;
    known.checks[1].outcome = Failed;
    store.record(id, observed(&known)).unwrap();
    assert!(
        !store
            .record_checks_run_again(&seen, sample_asked())
            .unwrap()
    );
}

#[test]
fn only_an_answer_that_was_lost_or_a_fault_of_github_leaves_it_open() {
    let github = |detail: &str| Error::GitHub {
        detail: detail.to_owned(),
    };
    assert!(is_refusal(&github("Forbidden (HTTP 403)")));
    assert!(is_refusal(&Error::other("no login")));
    assert!(!is_refusal(&github("Bad Gateway (HTTP 502)")));
    assert!(!is_refusal(&github("no answer after 60 seconds")));
}
