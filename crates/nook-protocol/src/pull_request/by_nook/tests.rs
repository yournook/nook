use super::{ByNook, Held, Never, Wait, is_about_ci, skips_ci};
use crate::config::event::samples::sample_config;
use crate::event::samples::{change, created, recorded};
use crate::event::{
    BuiltOn, CommitRecorded, ConfigRecorded, Decider, Decision, DiffSummary, Event, FileChange,
    HoldBy, MergeFailed, MergeHeld, MergeStarted, PullRequest, StateChanged, Taken, TaskCreated,
    Verdict,
};
use crate::protocol::samples::issue::sample_issue;
use crate::pull_request::event::samples::{sample_pull_request, sample_unreachable};
use crate::pull_request::{
    BaseNow, Comment, MergeQueue, Mergeability, PullRequestCheck, PullRequestCheckOutcome,
    PullRequestState, PullRequestStatus, Review, ReviewVerdict, Rules,
};
use crate::task::{Task, TaskId, TaskState};

const COMMIT: &str = "c0ffee";

fn after(events: impl IntoIterator<Item = Event>) -> Task {
    let events = recorded(events);
    { events.iter() }.fold(None, Task::after).unwrap()
}

fn with(task: &Task, events: impl IntoIterator<Item = Event>) -> Task {
    let events = recorded(events);
    { events.iter() }
        .fold(Some(task.clone()), Task::after)
        .unwrap()
}

fn config(auto_merge: bool) -> ConfigRecorded {
    ConfigRecorded {
        auto_merge,
        ..sample_config()
    }
}

fn committed(skips_ci: bool) -> Event {
    Event::CommitRecorded(CommitRecorded {
        commit: COMMIT.to_owned(),
        created: true,
        skips_ci,
    })
}

fn changed(path: &str) -> Event {
    Event::DiffSummaryRecorded(DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: vec![FileChange {
            path: path.to_owned(),
            is_new: false,
            added: Some(1),
            deleted: Some(0),
        }],
    })
}

fn moved(from: TaskState, to: TaskState) -> Event {
    Event::StateChanged(change(from, to, "why"))
}

fn decided(from: TaskState, verdict: Verdict) -> Event {
    let to = match verdict {
        Verdict::Approved { .. } => TaskState::Passed,
        Verdict::Rejected { .. } => TaskState::Failed,
    };
    Event::StateChanged(StateChanged {
        decision: Some(Decision {
            by: Decider::User,
            commit: COMMIT.to_owned(),
            verdict,
        }),
        ..change(from, to, "why")
    })
}

fn check() -> PullRequestCheck {
    PullRequestCheck {
        name: "test".to_owned(),
        outcome: PullRequestCheckOutcome::Passed,
        url: None,
        job: None,
        proves_nothing: false,
        log: None,
    }
}

fn status() -> PullRequestStatus {
    PullRequestStatus {
        state: PullRequestState::Open,
        commit: COMMIT.to_owned(),
        base: "main".into(),
        base_commit: Some("ba5e2".to_owned()),
        mergeability: Mergeability::Clean,
        checks: vec![check()],
        reviews: Vec::new(),
        comments: Vec::new(),
        has_more: false,
        is_draft: false,
        rules: Rules::Met,
        checks_registered: true,
        had_time_for_checks: true,
        has_checks_to_come: false,
        is_before_base_moved: false,
        base_now: Some(BaseNow {
            has_checks: true,
            has_start: true,
        }),
        merge_queue: MergeQueue::NoQueue,
    }
}

fn observed(status: PullRequestStatus) -> Event {
    Event::PullRequestObserved(Box::new(status))
}

/// What happens to a task until Nook merges it.
fn run(task: TaskCreated, auto_merge: bool) -> Vec<Event> {
    vec![
        Event::TaskCreated(task),
        Event::ConfigRecorded(config(auto_merge)),
        moved(TaskState::Preparing, TaskState::Running),
        moved(TaskState::Running, TaskState::Verifying),
        committed(false),
        changed("src/lib.rs"),
        moved(TaskState::Verifying, TaskState::Passed),
        Event::PullRequestRecorded(sample_pull_request()),
        observed(status()),
    ]
}

fn ready() -> Task {
    after(run(created("nook/1"), true))
}

fn told(change: impl FnOnce(&mut PullRequestStatus)) -> Task {
    let mut status = status();
    change(&mut status);
    with(&ready(), [observed(status)])
}

/// It is never looser than what a person may do.
fn answer(task: &Task) -> ByNook<'_> {
    let answer = task.merge_by_nook(false);
    if answer == ByNook::Now {
        assert!(task.pull_request_to_merge().is_ok());
        assert_eq!(task.state, TaskState::Passed);
        assert!(!task.needs_person());
    }
    answer
}

#[test]
fn nook_merges_what_passed_if_the_settings_of_the_run_ask_for_it() {
    assert_eq!(answer(&ready()), ByNook::Now);
    assert_eq!(
        answer(&after(run(created("nook/1"), false))),
        ByNook::Off,
        "off at first"
    );

    let without_push = ConfigRecorded {
        auto_pull_request: false,
        ..config(true)
    };
    let task = with(&ready(), [Event::ConfigRecorded(without_push)]);
    assert_eq!(answer(&task), ByNook::Off);
    for state in [TaskState::Dropped, TaskState::Cleaned, TaskState::Merged] {
        let task = Task { state, ..ready() };
        assert_eq!(answer(&task), ByNook::Off, "{state}");
    }
}

#[test]
fn what_a_person_had_to_decide_is_theirs_to_merge_for_good() {
    let approved = || Verdict::Approved { reason: None };
    let rejected = || Verdict::Rejected {
        reason: "no".to_owned(),
    };
    let waits = [moved(TaskState::Passed, TaskState::NeedsReview)];
    let waits = with(&ready(), waits);

    let task = with(&waits, [decided(TaskState::NeedsReview, approved())]);
    assert_eq!(answer(&task), ByNook::Never(Never::Decided));

    // The gates pass afterwards, and nothing speaks against the result anymore.
    for verdict in [approved(), rejected()] {
        let task = with(
            &waits,
            [
                decided(TaskState::NeedsReview, verdict),
                moved(TaskState::Failed, TaskState::Preparing),
                Event::ConfigRecorded(config(true)),
                moved(TaskState::Verifying, TaskState::Passed),
            ],
        );
        assert_eq!(answer(&task), ByNook::Never(Never::Decided));
    }
}

#[test]
fn a_change_of_what_github_checks_is_merged_by_a_person() {
    let task = with(&ready(), [changed(".github/workflows/ci.yml")]);
    let file = ".github/workflows/ci.yml";
    assert_eq!(answer(&task), ByNook::Never(Never::ChangesCi(file)));
    // The next commit takes it back.
    let task = with(&task, [changed("src/lib.rs")]);
    assert_eq!(answer(&task), ByNook::Now);

    for path in [
        ".github/CODEOWNERS",
        ".GitHub/workflows/ci.yml",
        ".gitlab-ci.yml",
        ".circleci/config.yml",
        "Jenkinsfile",
        "azure-pipelines.yml",
    ] {
        assert!(is_about_ci(path), "{path}");
    }
    for path in [
        "src/.github/x",
        "docs/github.md",
        "ci.yml",
        "Jenkinsfile.md",
    ] {
        assert!(!is_about_ci(path), "{path}");
    }
}

#[test]
fn a_commit_that_keeps_the_checks_from_running_is_merged_by_a_person() {
    let task = with(&ready(), [committed(true)]);
    assert_eq!(answer(&task), ByNook::Never(Never::SkipsCi));
    assert_eq!(answer(&with(&task, [committed(false)])), ByNook::Now);

    for message in [
        "Fix it [skip ci]",
        "[CI skip] Fix it",
        "Fix it\n\n[no ci]",
        "[skip actions]",
        "[actions skip]",
        "[skip netlify]",
        "***NO_CI***",
        "Fix it\n\n\nskip-checks: true",
        "Fix it\n\n\nSkip-Checks:true\n",
    ] {
        assert!(skips_ci(message), "{message}");
    }
    for message in [
        "Skip ci in the docs",
        "Fix [a] and [b]",
        "Say when to use skip-checks: true in a commit",
        "[skip",
        "",
    ] {
        assert!(!skips_ci(message), "{message}");
    }
}

#[test]
fn without_a_check_that_ran_nook_merges_only_if_the_base_branch_has_none() {
    let has_checks = |has_checks| {
        Some(BaseNow {
            has_checks,
            has_start: true,
        })
    };
    let skipped = PullRequestCheck {
        proves_nothing: true,
        ..check()
    };
    for checks in [Vec::new(), vec![skipped.clone(), skipped.clone()]] {
        let missed = told(|status| status.checks.clone_from(&checks));
        assert_eq!(answer(&missed), ByNook::Never(Never::NothingRan));
        let none = told(|status| {
            status.checks.clone_from(&checks);
            status.base_now = has_checks(false);
        });
        assert_eq!(answer(&none), ByNook::Now);
        // One can still appear.
        let soon = told(|status| {
            status.checks.clone_from(&checks);
            status.had_time_for_checks = false;
        });
        assert_eq!(answer(&soon), ByNook::NotYet(Wait::Checks));
    }
    let runs = PullRequestCheck {
        outcome: PullRequestCheckOutcome::Running,
        ..skipped.clone()
    };
    let one_runs = told(|status| status.checks = vec![skipped.clone(), runs]);
    assert_eq!(answer(&one_runs), ByNook::NotYet(Wait::Readiness));
    let one_ran = told(|status| status.checks = vec![skipped, check()]);
    assert_eq!(answer(&one_ran), ByNook::Now);
}

#[test]
fn a_hold_ends_only_by_the_one_who_may_end_it() {
    let hold = |held, by| Event::MergeHeld(MergeHeld { held, by });
    let why_held = |task: &Task| match answer(task) {
        ByNook::Held(why) => Some(why),
        ByNook::Now => None,
        other => panic!("{other:?}"),
    };
    let by_person = with(&ready(), [hold(true, HoldBy::Person)]);
    assert_eq!(why_held(&by_person), Some(Held::ByPerson));
    for other in [HoldBy::Settings, HoldBy::Nobody] {
        for is_held in [true, false] {
            let task = with(&by_person, [hold(is_held, other)]);
            assert_eq!(why_held(&task), Some(Held::ByPerson), "{other:?}");
        }
    }
    let task = with(&by_person, [hold(false, HoldBy::Person)]);
    assert_eq!(why_held(&task), None);

    let turned_off = with(&ready(), [hold(true, HoldBy::Settings)]);
    assert_eq!(why_held(&turned_off), Some(Held::TurnedOff));
    let task = with(&turned_off, [hold(false, HoldBy::Person)]);
    assert_eq!(why_held(&task), Some(Held::TurnedOff));
    let task = with(&turned_off, [hold(false, HoldBy::Settings)]);
    assert_eq!(why_held(&task), None);

    let task = ready();
    assert_eq!(task.merge_by_nook(true), ByNook::Held(Held::ProjectStopped));
}

#[test]
fn a_task_that_no_person_started_waits_for_one() {
    let nobody = ByNook::Held(Held::NobodyStarted);
    let by_label = || TaskCreated {
        by_label: true,
        ..created("nook/1")
    };
    let by_lead = TaskCreated {
        merge_hold: Some(HoldBy::Nobody),
        ..created("nook/1")
    };
    let left_out = TaskCreated {
        merge_hold: Some(HoldBy::Person),
        ..by_label()
    };
    assert_eq!(answer(&after(run(by_label(), true))), nobody);
    assert_eq!(answer(&after(run(by_lead, true))), nobody);
    assert_eq!(
        answer(&after(run(left_out, true))),
        ByNook::Held(Held::ByPerson)
    );

    let hold = |held, by| Event::MergeHeld(MergeHeld { held, by });
    let task = after(run(by_label(), true));
    for by in [HoldBy::Nobody, HoldBy::Settings] {
        assert_eq!(answer(&with(&task, [hold(false, by)])), nobody);
    }
    let allowed = with(&task, [hold(false, HoldBy::Person)]);
    assert_eq!(answer(&allowed), ByNook::Now);

    // Somebody changes the text of the issue after the person has allowed it.
    let issue = sample_issue();
    let changed = with(&allowed, [Event::IssueUpdated(issue)]);
    assert_eq!(answer(&changed), nobody);
}

#[test]
fn everything_else_that_is_not_as_it_should_be_lets_nook_wait() {
    let other_base = "release".into();
    let request = |is_answered| Review {
        id: "r".to_owned(),
        author: "mika".to_owned(),
        verdict: ReviewVerdict::ChangesRequested,
        is_answered,
    };
    let comment = |by_member, path: Option<&str>| Comment {
        author: "noor".to_owned(),
        path: path.map(str::to_owned),
        line: None,
        body: "Why?".to_owned(),
        by_member,
    };
    let cases = vec![
        (
            Task {
                state: TaskState::Running,
                ..ready()
            },
            Wait::Verdict,
        ),
        (
            told(|status| status.reviews = vec![request(false)]),
            Wait::Person,
        ),
        (
            told(|status| status.reviews = vec![request(true)]),
            Wait::ChangesRequested("mika"),
        ),
        (
            told(|status| status.comments = vec![comment(true, Some("src/lib.rs"))]),
            Wait::Comment("noor"),
        ),
        (told(|status| status.is_draft = true), Wait::Readiness),
        (
            told(|status| status.rules = Rules::NeedsApproval),
            Wait::Readiness,
        ),
        (
            told(|status| status.commit = "0123".to_owned()),
            Wait::Readiness,
        ),
        (
            told(|status| status.has_checks_to_come = true),
            Wait::Readiness,
        ),
        (
            told(|status| status.base = "release".into()),
            Wait::OtherBase(&other_base),
        ),
        (told(|status| status.has_more = true), Wait::Unread),
        (
            told(|status| status.had_time_for_checks = false),
            Wait::Checks,
        ),
        (
            told(|status| status.is_before_base_moved = true),
            Wait::BaseMoved,
        ),
        (told(|status| status.base_now = None), Wait::BaseUnknown),
        (
            told(|status| {
                status.base_now = Some(BaseNow {
                    has_checks: true,
                    has_start: false,
                });
            }),
            Wait::StartNotOnGitHub,
        ),
        (
            with(
                &ready(),
                [Event::PullRequestUnreachable(sample_unreachable())],
            ),
            Wait::NoAnswer,
        ),
    ];
    for (task, waits) in cases {
        assert_eq!(answer(&task), ByNook::NotYet(waits));
    }
    let others = vec![comment(false, Some("src/lib.rs")), comment(true, None)];
    assert_eq!(
        answer(&told(|status| status.comments = others)),
        ByNook::Now,
        "a comment of a stranger, and one on no line"
    );
    let approved = Review {
        verdict: ReviewVerdict::Approved,
        ..request(false)
    };
    assert_eq!(
        answer(&told(|status| status.reviews = vec![approved])),
        ByNook::Now
    );
}

#[test]
fn a_task_that_has_the_changes_of_another_one_waits_for_its_merge() {
    let other = TaskId::new(5).unwrap();
    let built_on = BuiltOn {
        start: "ba5e".to_owned(),
        of: vec![Taken {
            task: other,
            commit: Some("c5".to_owned()),
        }],
        from_github: None,
    };
    let task = with(&ready(), [Event::ChangesTaken(built_on)]);
    assert_eq!(answer(&task), ByNook::NotYet(Wait::EarlierTask(other)));
    let merged = |task: &mut Task| task.earlier[0].closed = Some(TaskState::Merged);
    let has_nothing = |task: &mut Task| {
        (task.earlier[0].had, task.earlier[0].now) = (None, None);
    };
    for end in [merged as fn(&mut Task), has_nothing] {
        let mut task = task.clone();
        end(&mut task);
        assert_eq!(answer(&task), ByNook::Now);
    }
}

#[test]
fn what_github_refused_is_not_tried_again_with_the_same_commit() {
    let refused = Event::MergeFailed(MergeFailed {
        commit: COMMIT.to_owned(),
        detail: "a rule".to_owned(),
    });
    let task = with(&ready(), [refused]);
    assert_eq!(answer(&task), ByNook::Never(Never::Refused("a rule")));

    let pushed = |number, commit: &str| {
        Event::PullRequestRecorded(PullRequest {
            number,
            commit: commit.to_owned(),
            ..sample_pull_request()
        })
    };
    let again = with(&task, [pushed(40, COMMIT), observed(status())]);
    assert_eq!(answer(&again), ByNook::Never(Never::Refused("a rule")));
    // Another pull request is another question.
    let other = with(&task, [pushed(41, COMMIT), observed(status())]);
    assert_eq!(answer(&other), ByNook::Now);
    let mut new = with(&task, [pushed(40, "c2")]);
    new.commit = Some("c2".to_owned());
    let new_status = PullRequestStatus {
        commit: "c2".to_owned(),
        ..status()
    };
    assert_eq!(answer(&with(&new, [observed(new_status)])), ByNook::Now);
}

#[test]
fn what_a_person_took_out_of_the_merge_queue_stays_out() {
    let with_queue = |merge_queue| {
        observed(PullRequestStatus {
            merge_queue,
            ..status()
        })
    };
    let queued = || MergeQueue::Queued {
        id: "1".to_owned(),
        commit: COMMIT.to_owned(),
    };
    let task = with(&ready(), [with_queue(MergeQueue::NotQueued)]);
    assert_eq!(answer(&task), ByNook::Now);
    let task = with(&task, [with_queue(queued())]);
    assert_eq!(answer(&task), ByNook::NotYet(Wait::Readiness));
    let task = with(&task, [with_queue(MergeQueue::NotQueued)]);
    assert_eq!(answer(&task), ByNook::Never(Never::TakenOutOfQueue));
}

#[test]
fn a_merge_is_by_nook_if_it_had_begun_to_merge_that_commit() {
    let merged = |commit: &str| {
        observed(PullRequestStatus {
            state: PullRequestState::Merged,
            commit: commit.to_owned(),
            ..status()
        })
    };
    let started = || {
        Event::MergeStarted(MergeStarted {
            number: 40,
            commit: COMMIT.to_owned(),
            base: "main".into(),
            method: None,
        })
    };
    let refused = || {
        Event::MergeFailed(MergeFailed {
            commit: COMMIT.to_owned(),
            detail: "no".to_owned(),
        })
    };
    let is_by_nook = |events: Vec<Event>| with(&ready(), events).was_merged_by_nook();
    assert!(is_by_nook(vec![started(), merged(COMMIT)]));
    assert!(!is_by_nook(vec![started()]), "not merged yet");
    assert!(!is_by_nook(vec![merged(COMMIT)]), "by a person");
    assert!(!is_by_nook(vec![started(), merged("0123")]));
    assert!(!is_by_nook(vec![started(), refused(), merged(COMMIT)]));
    // The answer got lost, and GitHub still has it open.
    let task = with(&ready(), [started()]);
    assert_eq!(answer(&task), ByNook::Now);
}

#[test]
fn a_setting_that_was_turned_off_counts_until_the_next_run_starts_with_it_on() {
    let off = MergeHeld {
        held: true,
        by: HoldBy::Settings,
    };
    let task = with(&ready(), [Event::MergeHeld(off)]);
    assert_eq!(answer(&task), ByNook::Held(Held::TurnedOff));
    let on = with(&task, [Event::ConfigRecorded(config(true))]);
    assert_eq!(answer(&on), ByNook::Now);
    let off = with(&task, [Event::ConfigRecorded(config(false))]);
    assert_eq!(answer(&off), ByNook::Off);
}
