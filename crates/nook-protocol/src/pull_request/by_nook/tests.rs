use std::slice;

use super::{ByNook, Held, Never, Wait, is_about_ci, skips_ci};
use crate::by_hand::samples::sample_by_hand;
use crate::by_hand::{ByHand, CommitBy};
use crate::config::event::samples::sample_config;
use crate::event::samples::{change, created, recorded};
use crate::event::{
    BuiltOn, CommitRecorded, CommitsFound, ConfigRecorded, Decider, Decision, DiffSummary, Event,
    FileChange, HoldBy, MergeFailed, MergeHeld, MergeStarted, Origin, PullRequest, StartedBy,
    StateChanged, Taken, TaskCreated, Verdict,
};
use crate::protocol::Request;
use crate::protocol::samples::issue::sample_issue;
use crate::pull_request::event::samples::{sample_pull_request, sample_unreachable};
use crate::pull_request::merger::samples::{sample_run_to_merge, sample_status_to_merge};
use crate::pull_request::{
    BaseChecks, BaseNow, Comment, Conflict, FromOthers, IfNookMerges, MergeQueue, Mergeability,
    NotPassed, PullRequestCheck, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
    Review, ReviewVerdict, Rules, SettingsThere, numbers_of,
};
use crate::task::{Seen, Task, TaskId, TaskState};

const COMMIT: &str = "c0ffee";

/// With an event of an older Nook, which did not say what it was.
const UNKNOWN: Held<'_> = Held::By(&Origin::Unknown);

fn after(events: impl IntoIterator<Item = Event>) -> Task {
    let events = recorded(events);
    { events.iter() }.fold(None, Task::after).unwrap()
}

/// No event has the number of an earlier one that holds the task.
fn with(task: &Task, events: impl IntoIterator<Item = Event>) -> Task {
    let mut events = recorded(events);
    let last = { numbers_of(&task.merge_holds()).into_iter() }.max();
    { events.iter_mut() }.for_each(|event| event.seq += last.unwrap_or_default());
    { events.iter() }
        .fold(Some(task.clone()), Task::after)
        .unwrap()
}

fn numbers(task: &Task) -> Vec<u64> {
    task.others_in_it().iter().map(|it| it.number).collect()
}

fn config(auto_merge: bool) -> ConfigRecorded {
    ConfigRecorded {
        auto_merge,
        ..sample_config()
    }
}

fn committed() -> Event {
    Event::CommitRecorded(CommitRecorded {
        commit: COMMIT.to_owned(),
        created: true,
    })
}

fn changed(path: &str) -> Event {
    compared("ba5e", path, Some(false))
}

fn compared(with: &str, path: &str, skips_ci: Option<bool>) -> Event {
    Event::DiffSummaryRecorded(DiffSummary {
        base_commit: with.to_owned(),
        skips_ci,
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
    sample_status_to_merge().checks.remove(0)
}

fn status() -> PullRequestStatus {
    sample_status_to_merge()
}

fn settings(commit: &str, are_there: bool) -> IfNookMerges {
    IfNookMerges {
        settings: Some(SettingsThere {
            commit: commit.to_owned(),
            are_there,
        }),
        ..IfNookMerges::default()
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "it is used as it is in the status"
)]
fn base(checks: BaseChecks, merge_base: &str) -> Option<BaseNow> {
    Some(BaseNow {
        checks,
        merge_base: Some(merge_base.to_owned()),
    })
}

fn observed(status: PullRequestStatus) -> Event {
    Event::PullRequestObserved(Box::new(status))
}

fn run(task: TaskCreated, auto_merge: bool) -> Vec<Event> {
    sample_run_to_merge(task, auto_merge)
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
fn what_needed_a_person_once_is_theirs_to_merge_for_good() {
    let approved = || Verdict::Approved { reason: None };
    let rejected = || Verdict::Rejected {
        reason: "no".to_owned(),
    };
    let never = ByNook::Never(Never::NeededPerson);
    let waits = [moved(TaskState::Verifying, TaskState::NeedsReview)];
    let waits = with(&ready(), waits);
    assert_eq!(answer(&waits), never);

    let task = with(&waits, [decided(TaskState::NeedsReview, approved())]);
    assert_eq!(answer(&task), never);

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
        assert_eq!(answer(&task), never);
    }

    // They asked for a fix, or a new run of the gates, and decided nothing.
    for next in [
        TaskState::Preparing,
        TaskState::Running,
        TaskState::Verifying,
    ] {
        let task = with(
            &waits,
            [
                moved(TaskState::NeedsReview, next),
                Event::ConfigRecorded(config(true)),
                committed(),
                changed("src/lib.rs"),
                moved(TaskState::Verifying, TaskState::Passed),
            ],
        );
        assert_eq!(answer(&task), never, "{next}");
    }
}

/// It can have been that the task needs a person.
#[test]
fn a_change_of_the_state_that_cannot_be_read_leaves_the_merge_to_a_person() {
    let mut task = ready();
    task.miss("state_changed", "not readable".to_owned());
    let task = with(&task, [moved(TaskState::Error, TaskState::Passed)]);
    assert_eq!(answer(&task), ByNook::Never(Never::NeededPerson));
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
        ".azure-pipelines/test.yml",
        ".pre-commit-config.yaml",
        "codecov.yml",
        ".codecov.yml",
        ".mergify.yml",
        ".tekton/push.yaml",
        "cloudbuild.yaml",
        ".cirrus.star",
        "CODEOWNERS",
        "docs/CODEOWNERS",
        "action.yml",
        "tools/setup/action.yaml",
    ] {
        assert!(is_about_ci(path), "{path}");
    }
    for path in [
        "src/.github/x",
        "docs/github.md",
        "ci.yml",
        "Jenkinsfile.md",
        "src/CODEOWNERS",
        "src/action.rs",
        "transaction.yml",
    ] {
        assert!(!is_about_ci(path), "{path}");
    }
}

#[test]
fn a_commit_that_keeps_the_checks_from_running_is_merged_by_a_person() {
    let compared = |skips_ci| compared("ba5e", "src/lib.rs", skips_ci);
    let task = with(&ready(), [compared(Some(true))]);
    assert_eq!(answer(&task), ByNook::Never(Never::SkipsCi));
    assert_eq!(answer(&with(&task, [compared(Some(false))])), ByNook::Now);
    // An older Nook recorded it.
    let task = with(&task, [compared(None)]);
    assert_eq!(answer(&task), ByNook::Never(Never::MessagesUnread));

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
fn a_title_that_keeps_the_checks_from_running_is_merged_by_a_person() {
    let prompt = TaskCreated {
        prompt: Some("Fix it [skip ci]\n\nIt is broken.".to_owned()),
        ..created("nook/1")
    };
    let never = ByNook::Never(Never::SkipsCi);
    assert_eq!(answer(&after(run(prompt, true))), never);
    let text = TaskCreated {
        prompt: Some("Fix it\n\nDo not write [skip ci] there.".to_owned()),
        ..created("nook/1")
    };
    assert_eq!(answer(&after(run(text, true))), ByNook::Now);

    let given = PullRequest {
        title: "Fix it [no ci]".to_owned(),
        ..sample_pull_request()
    };
    let given = [Event::PullRequestRecorded(given), observed(status())];
    assert_eq!(answer(&with(&ready(), given)), never);
}

#[test]
fn without_a_check_that_ran_nook_merges_only_if_the_base_branch_has_none() {
    let skipped = PullRequestCheck {
        proves_nothing: true,
        ..check()
    };
    for checks in [Vec::new(), vec![skipped.clone(), skipped.clone()]] {
        let missed = told(|status| status.checks.clone_from(&checks));
        assert_eq!(answer(&missed), ByNook::Never(Never::NothingRan));
        let none = told(|status| {
            status.checks.clone_from(&checks);
            status.base_now = base(BaseChecks::None, "ba5e");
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

    let failed = PullRequestCheck {
        outcome: PullRequestCheckOutcome::Failed,
        proves_nothing: true,
        ..check()
    };
    let one_failed = told(|status| status.checks = vec![failed]);
    assert_eq!(answer(&one_failed), ByNook::NotYet(Wait::Person));

    // The app of another service has passed, and no workflow ran.
    let of_others = PullRequestCheck {
        job: None,
        ..check()
    };
    for (checks, expected) in [
        (BaseChecks::Workflows, ByNook::Never(Never::NothingRan)),
        (BaseChecks::Others, ByNook::Now),
        (BaseChecks::None, ByNook::Now),
    ] {
        let task = told(|status| {
            status.checks = vec![of_others.clone()];
            status.base_now = base(checks, "ba5e");
        });
        assert_eq!(answer(&task), expected, "{checks:?}");
    }
}

fn hold(held: bool, by: HoldBy) -> Event {
    Event::MergeHeld(MergeHeld {
        held,
        by,
        what: None,
        ends: None,
    })
}

fn because(origin: &Origin) -> Event {
    Event::MergeHeld(MergeHeld::because(origin.clone()))
}

fn files_by_hand(names: &[&str]) -> Origin {
    Origin::Files {
        names: names.iter().map(ToString::to_string).collect(),
        more: 0,
    }
}

#[track_caller]
fn why_held(task: &Task) -> Vec<Held<'_>> {
    match answer(task) {
        ByNook::Held { by, may_be_merged } => {
            assert!(!may_be_merged, "nothing was sent");
            by
        }
        ByNook::Now => Vec::new(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_hold_ends_alone() {
    let holds = [
        (HoldBy::Nobody, UNKNOWN),
        (HoldBy::Person, Held::ByPerson),
        (HoldBy::Settings, Held::TurnedOff),
    ];
    for (by, why) in holds {
        let task = with(&ready(), [hold(true, by)]);
        assert_eq!(why_held(&task), [why]);
        for (other, _) in holds {
            let task = with(&task, [hold(false, other)]);
            let left: &[Held] = if other == by { &[] } else { &[why] };
            assert_eq!(why_held(&task), left, "{by:?} {other:?}");
        }
    }
    let all = with(&ready(), holds.map(|(by, _)| hold(true, by)));
    assert_eq!(why_held(&all), holds.map(|(_, why)| why));
    let stopped = all.merge_by_nook(true);
    let ByNook::Held { by, .. } = stopped else {
        panic!("{stopped:?}");
    };
    assert_eq!(by.last(), Some(&Held::ProjectStopped));
    assert_eq!(by.len(), 4);
}

#[test]
fn a_task_that_no_person_started_waits_for_one() {
    let started_by = |started_by| TaskCreated {
        started_by,
        ..created("nook/1")
    };
    let by_label = || TaskCreated {
        by_label: true,
        ..started_by(None)
    };
    // An older Nook did not say who started it.
    for (from, origin) in [
        (by_label(), Origin::Issue),
        (started_by(Some(StartedBy::Lead)), Origin::Lead),
        (started_by(None), Origin::Unknown),
    ] {
        let task = after(run(from, true));
        assert_eq!(why_held(&task), [Held::By(&origin)]);

        // A person holds it, and takes that back.
        let task = with(&task, [hold(true, HoldBy::Person)]);
        assert_eq!(why_held(&task), [Held::By(&origin), Held::ByPerson]);
        let task = with(&task, [hold(false, HoldBy::Person)]);
        assert_eq!(why_held(&task), [Held::By(&origin)]);

        let allowed = with(&task, [hold(false, HoldBy::Nobody)]);
        assert_eq!(answer(&allowed), ByNook::Now);
    }

    // Somebody changes the text of the issue after the person has allowed it.
    let allowed = with(&after(run(by_label(), true)), [hold(false, HoldBy::Nobody)]);
    let changed = with(&allowed, [Event::IssueUpdated(sample_issue())]);
    assert_eq!(why_held(&changed), [Held::By(&Origin::Issue)]);
}

/// The hold stays if the branch is as it was again, because nobody knows then what an agent took
/// from it.
#[test]
fn what_no_run_left_is_held_until_a_person_releases_it() {
    let found = |by: CommitBy, is_from_run| {
        let mut by_hand = sample_by_hand();
        by_hand.is_from_run = is_from_run;
        by_hand.commits[0].by = by;
        Event::CommitsFound(CommitsFound {
            by_hand: Some(Box::new(by_hand)),
            kept: Vec::new(),
            without_base: false,
        })
    };
    let back = || {
        Event::CommitsFound(CommitsFound {
            by_hand: None,
            kept: Vec::new(),
            without_base: false,
        })
    };
    assert_eq!(why_held(&with(&ready(), [back()])), []);
    // The sample says that the branch was rewritten, which an agent can do with its own commit.
    for by in [CommitBy::Agent, CommitBy::Unknown] {
        assert_eq!(why_held(&with(&ready(), [found(by, true), back()])), []);
    }
    for (by, said) in [
        (CommitBy::Person, CommitBy::Person),
        (CommitBy::Unknown, CommitBy::Unknown),
        // Nobody knows who did the rest.
        (CommitBy::Agent, CommitBy::Unknown),
    ] {
        let task = with(&ready(), [found(by, false), back()]);
        let origin = Origin::Commit {
            hash: "ba5eba11".to_owned(),
            by: said,
        };
        assert_eq!(why_held(&task), [Held::By(&origin)], "{by:?}");
        assert_eq!(why_held(&with(&task, [hold(false, HoldBy::Nobody)])), []);
    }
}

/// A person who releases the task has to hear of each of them.
#[test]
fn each_reason_is_kept_once_as_new_as_the_last_time() {
    let [files, others] = [&["code"], &["other"]].map(|names| files_by_hand(names));
    let reasons = [&files, &Origin::Lead, &files, &others, &Origin::Lead];
    let task = with(&ready(), reasons.map(because));
    let expected = [(3, files), (4, others), (5, Origin::Lead)];
    let expected = expected.map(|(number, origin)| FromOthers { number, origin });
    assert_eq!(task.others_in_it(), expected);
    let origins = expected.iter().map(|it| Held::By(&it.origin));
    assert_eq!(why_held(&task), origins.collect::<Vec<_>>());
}

/// docs/task-model.md#what-nook-merges-by-itself
#[test]
fn every_event_that_holds_a_task_gives_the_reason_its_number() {
    let lead = TaskCreated {
        started_by: Some(StartedBy::Lead),
        ..created("nook/1")
    };
    let by_hand = CommitsFound {
        by_hand: Some(Box::new(ByHand {
            is_from_run: false,
            ..sample_by_hand()
        })),
        kept: Vec::new(),
        without_base: false,
    };
    let events = [
        Event::TaskCreated(lead),
        Event::IssueUpdated(sample_issue()),
        moved(TaskState::Preparing, TaskState::Running),
        Event::CommitsFound(by_hand),
        because(&files_by_hand(&["code"])),
    ];
    assert_eq!(numbers(&after(events)), [1, 2, 3, 4, 5]);
}

/// What came after they were shown holds the task again, also if it says the same.
#[test]
fn a_release_is_for_the_reasons_that_the_person_was_shown() {
    let files = files_by_hand(&["code"]);
    let task = with(&ready(), [&Origin::Lead, &files].map(because));
    let released = |task: &Task, shown: &[u64]| {
        let changes = task.change_merge_holds(false, shown);
        let after = with(task, changes.iter().cloned().map(Event::MergeHeld));
        (changes, numbers(&after))
    };
    let end = |number, origin: &Origin| MergeHeld {
        held: false,
        by: HoldBy::Nobody,
        what: Some(origin.clone()),
        ends: Some(number),
    };
    let (lead, last) = (end(1, &Origin::Lead), end(2, &files));
    assert_eq!(released(&task, &[1]), (vec![lead.clone()], vec![2]));
    assert_eq!(released(&task, &[1, 2]), (vec![lead, last], vec![]));
    assert_eq!(released(&task, &[]), (vec![], vec![1, 2]));
    assert_eq!(released(&task, &[7]), (vec![], vec![1, 2]));

    let changed_again = with(&task, [because(&files)]);
    let (_, left) = released(&changed_again, &numbers(&task));
    assert_eq!(left, [3], "the person has not seen that one");
}

#[test]
fn a_request_to_release_has_the_number_of_each_reason_of_the_task() {
    let task = with(
        &ready(),
        [Origin::Lead, Origin::Issue, Origin::Lead].map(|it| because(&it)),
    );
    let expected = Request::HoldMerge {
        project: "app".parse().unwrap(),
        task: task.id,
        run: Some(task.runs),
        held: false,
        shown: vec![2, 3],
    };
    let seen = Seen {
        task: task.id,
        run: Some(task.runs),
    };
    let request = Request::release_merge("app".parse().unwrap(), seen, &task.merge_holds());
    assert_eq!(request, expected);
}

/// docs/task-model.md#how-nook-notices-what-somebody-else-wrote
#[test]
fn only_a_person_who_saw_that_nobody_looked_takes_the_files_as_they_are() {
    let commit = Origin::Commit {
        hash: COMMIT.to_owned(),
        by: CommitBy::Unknown,
    };
    let unseen = Origin::Unseen {
        why: "no answer".to_owned(),
    };
    for (origin, expected) in [
        (Origin::Issue, false),
        (commit, false),
        (files_by_hand(&["code"]), false),
        (Origin::Unknown, true),
        (Origin::Unwatched, true),
        (unseen.clone(), true),
    ] {
        let task = with(&ready(), [&Origin::Lead, &origin].map(because));
        assert_eq!(task.has_unseen_files(), expected, "{origin:?}");
        assert_eq!(task.accepts_unseen_files(&[1, 2]), expected, "{origin:?}");
        assert!(!task.accepts_unseen_files(&[1]), "{origin:?}");
    }
    assert!(!ready().has_unseen_files());
    let both = with(&ready(), [&Origin::Unwatched, &unseen].map(because));
    assert!(!both.accepts_unseen_files(&[1]));
    assert!(both.accepts_unseen_files(&[2, 1]));
}

#[test]
fn an_agent_that_ran_while_the_setting_was_off_leaves_the_merge_to_a_person() {
    let mut events = run(created("nook/1"), false);
    events.push(Event::ConfigRecorded(config(true)));
    assert_eq!(why_held(&after(events)), [Held::By(&Origin::Unwatched)]);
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
        (told(|status| status.has_open_suite = true), Wait::Checks),
        (
            told(|status| status.is_before_base_moved = true),
            Wait::BaseMoved,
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

/// Such as gates that somebody wrote only into this clone.
#[test]
fn settings_that_github_does_not_have_leave_the_merge_to_a_person() {
    let used = sample_config().config_commit;
    let task = told(|status| status.if_nook_merges = Some(settings(&used, false).into()));
    assert_eq!(answer(&task), ByNook::Never(Never::SettingsNotThere));

    // Another run has others, and nobody has looked for those yet.
    let again = ConfigRecorded {
        config_commit: "another".to_owned(),
        ..config(true)
    };
    let task = with(&task, [Event::ConfigRecorded(again)]);
    assert_eq!(answer(&task), ByNook::NotYet(Wait::BaseUnknown));
}

#[test]
fn a_run_that_did_not_end_well_leaves_the_merge_to_a_person_once_all_have_ended() {
    let not_passed = NotPassed {
        workflow: Some("Tests".to_owned()),
        ended: Some("cancelled".to_owned()),
    };
    let told = |change: fn(&mut PullRequestStatus)| {
        told(|status| {
            let known = status.if_nook_merges.as_mut().unwrap();
            known.not_passed = Some(not_passed.clone());
            change(status);
        })
    };
    let never = ByNook::Never(Never::NotPassed(&not_passed));
    assert_eq!(answer(&told(|_| {})), never);
    // The list can have no check then.
    assert_eq!(answer(&told(|status| status.checks.clear())), never);

    // A later run can still pass.
    let waits = ByNook::NotYet(Wait::Checks);
    assert_eq!(answer(&told(|status| status.has_open_suite = true)), waits);
    // The list says it already, and the task needs a person for that.
    let task = told(|status| status.checks[0].outcome = PullRequestCheckOutcome::Failed);
    assert_eq!(answer(&task), ByNook::NotYet(Wait::Person));
}

/// GitHub starts no workflow for the pull request while there is one, and none afterwards.
#[test]
fn a_commit_that_had_a_conflict_is_merged_by_a_person_and_the_next_one_is_not() {
    let conflict = || {
        observed(PullRequestStatus {
            mergeability: Mergeability::Conflict(Conflict {
                base_commit: "ba5e3".to_owned(),
                files: None,
            }),
            ..status()
        })
    };
    let never = ByNook::Never(Never::HadConflict);
    let task = with(&ready(), [conflict()]);
    assert_eq!(answer(&task), never);
    let task = with(&task, [observed(status())]);
    assert_eq!(answer(&task), never);
    assert!(task.pull_request_to_merge().is_ok());

    let pushed = PullRequest {
        commit: "c2".to_owned(),
        ..sample_pull_request()
    };
    let mut task = with(&task, [Event::PullRequestRecorded(pushed)]);
    task.commit = Some("c2".to_owned());
    let of_new = PullRequestStatus {
        commit: "c2".to_owned(),
        ..status()
    };
    assert_eq!(answer(&with(&task, [observed(of_new)])), ByNook::Now);
}

#[test]
fn nook_waits_until_it_has_looked_and_says_why_a_try_was_in_vain() {
    let cases = [
        (told(|status| status.base_now = None), Wait::BaseUnknown),
        (
            told(|status| status.if_nook_merges = None),
            Wait::BaseUnknown,
        ),
        (
            told(|status| status.if_nook_merges = Some(settings("another", true).into())),
            Wait::BaseUnknown,
        ),
        (
            Task {
                not_merged: Some("no answer".into()),
                ..ready()
            },
            Wait::NotDone("no answer"),
        ),
        (
            Task {
                not_merged: Some("no login".into()),
                ..told(|status| status.base_now = None)
            },
            Wait::NotDone("no login"),
        ),
    ];
    for (task, waits) in cases {
        assert_eq!(answer(&task), ByNook::NotYet(waits));
    }
}

/// Otherwise GitHub merges changes that no gate and no signal was about.
#[test]
fn the_changes_have_to_be_compared_with_the_commit_that_github_compares_with() {
    let on_base = |base_now| told(|status| status.base_now = base_now);
    let none_in_common = BaseNow {
        checks: BaseChecks::Workflows,
        merge_base: None,
    };
    for task in [
        on_base(base(BaseChecks::Workflows, "ba5e0")),
        on_base(Some(none_in_common)),
        with(&ready(), [compared("ba5e0", "src/lib.rs", Some(false))]),
    ] {
        assert_eq!(answer(&task), ByNook::NotYet(Wait::OtherChanges));
    }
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
        was_held: false,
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
    let queued = |commit: &str| MergeQueue::Queued {
        id: "1".to_owned(),
        commit: commit.to_owned(),
    };
    let taken_out = |commit: &str| MergeQueue::TakenOutByPerson {
        id: "1".to_owned(),
        commit: commit.to_owned(),
    };
    let never = ByNook::Never(Never::TakenOutOfQueue);
    // Nook has not seen it in the queue.
    let task = with(&ready(), [with_queue(taken_out(COMMIT))]);
    assert_eq!(answer(&task), never);
    let task = with(&ready(), [with_queue(taken_out("01d"))]);
    assert_eq!(answer(&task), ByNook::Now, "an older commit");

    // It was there, and GitHub does not say why it is not anymore.
    let task = with(&ready(), [with_queue(MergeQueue::NotQueued)]);
    assert_eq!(answer(&task), ByNook::Now);
    let is_queued = with(&task, [with_queue(queued(COMMIT))]);
    assert_eq!(answer(&is_queued), ByNook::NotYet(Wait::Readiness));
    let gone = || with_queue(MergeQueue::NotQueued);
    assert_eq!(answer(&with(&is_queued, [gone()])), never);
    let older = with(&task, [with_queue(queued("01d")), gone()]);
    assert_eq!(answer(&older), ByNook::Now, "an older commit");
}

#[test]
fn another_pull_request_begins_anew() {
    let queued = PullRequestStatus {
        merge_queue: MergeQueue::Queued {
            id: "1".to_owned(),
            commit: COMMIT.to_owned(),
        },
        ..status()
    };
    let not_queued = || {
        observed(PullRequestStatus {
            merge_queue: MergeQueue::NotQueued,
            ..status()
        })
    };
    let started = MergeStarted {
        number: 40,
        commit: COMMIT.to_owned(),
        base: "main".into(),
        method: None,
    };
    let task = with(
        &ready(),
        [Event::MergeStarted(started), observed(queued), not_queued()],
    );
    for (number, is_same) in [(40, true), (41, false)] {
        let pushed = PullRequest {
            number,
            ..sample_pull_request()
        };
        let task = with(&task, [Event::PullRequestRecorded(pushed), not_queued()]);
        let expected = if is_same {
            ByNook::Never(Never::TakenOutOfQueue)
        } else {
            ByNook::Now
        };
        assert_eq!(answer(&task), expected);
        let merged = PullRequestStatus {
            state: PullRequestState::Merged,
            ..status()
        };
        let task = with(&task, [observed(merged)]);
        assert_eq!(task.was_merged_by_nook(), is_same);
    }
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
            was_held: false,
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
    let held = || [started(), hold(true, HoldBy::Person)];
    assert!(is_by_nook(
        held().into_iter().chain([merged(COMMIT)]).collect()
    ));
    let given_up = held().into_iter().chain([refused(), merged(COMMIT)]);
    assert!(!is_by_nook(given_up.collect()), "GitHub had it open");

    let with_queue = |merge_queue| {
        observed(PullRequestStatus {
            merge_queue,
            ..status()
        })
    };
    let id = || "1".to_owned();
    let queued = || {
        with_queue(MergeQueue::Queued {
            id: id(),
            commit: COMMIT.to_owned(),
        })
    };
    let by_person = |commit: &str| MergeQueue::TakenOutByPerson {
        id: id(),
        commit: commit.to_owned(),
    };
    let by_github = |commit: &str| MergeQueue::TakenOut {
        id: id(),
        commit: commit.to_owned(),
        reason: None,
    };
    for out in [by_person(COMMIT), by_github(COMMIT)] {
        let out = with_queue(out);
        // It was taken out before Nook queued it again.
        assert!(is_by_nook(vec![out.clone(), started(), merged(COMMIT)]));
        let taken_out = vec![started(), queued(), out, merged(COMMIT)];
        assert!(!is_by_nook(taken_out), "whoever merged it");
    }
    for out in [by_person("01d"), by_github("01d")] {
        let older = vec![started(), with_queue(out), merged(COMMIT)];
        assert!(is_by_nook(older), "an older commit was in the queue");
    }
    // That is what GitHub says of one that the queue has merged.
    let gone = with_queue(MergeQueue::NotQueued);
    assert!(is_by_nook(vec![started(), queued(), gone, merged(COMMIT)]));
}

/// Nobody here can keep GitHub from it.
#[test]
fn every_hold_after_nook_had_asked_for_the_merge_says_that_it_can_still_come() {
    let started = || {
        Event::MergeStarted(MergeStarted {
            number: 40,
            commit: COMMIT.to_owned(),
            base: "main".into(),
            method: None,
        })
    };
    let merged = || {
        observed(PullRequestStatus {
            state: PullRequestState::Merged,
            ..status()
        })
    };
    let asked = with(&ready(), [started()]);
    assert!(!asked.is_held_too_late(false), "nothing holds it");
    let holds = [
        (Some(hold(true, HoldBy::Person)), false, Held::ByPerson),
        (Some(hold(true, HoldBy::Settings)), false, Held::TurnedOff),
        (Some(because(&Origin::Lead)), false, Held::By(&Origin::Lead)),
        (None, true, Held::ProjectStopped),
    ];
    for (event, is_stopped, why) in holds {
        let held = |may_be_merged| ByNook::Held {
            by: vec![why],
            may_be_merged,
        };
        let early = with(&ready(), event.clone());
        assert_eq!(early.merge_by_nook(is_stopped), held(false));
        let late = with(&asked, event);
        assert_eq!(late.merge_by_nook(is_stopped), held(true));
        // The merge can leave the task open.
        for (over, what) in [
            (merged(), "merged"),
            (moved(TaskState::Passed, TaskState::Dropped), "dropped"),
        ] {
            assert!(late.is_held_too_late(is_stopped));
            let over = with(&late, [over]);
            assert!(!over.is_held_too_late(is_stopped), "{what}");
        }

        // GitHub has it open, and refused nothing.
        let ended = Event::MergeFailed(MergeFailed {
            commit: COMMIT.to_owned(),
            detail: "held back".to_owned(),
            was_held: true,
        });
        let ended = with(&late, [ended]);
        assert_eq!(ended.merge_by_nook(is_stopped), held(false));
        let back = [HoldBy::Person, HoldBy::Settings, HoldBy::Nobody];
        let back = with(&ended, back.map(|by| hold(false, by)));
        assert_eq!(answer(&back), ByNook::Now);
    }
}

#[test]
fn a_setting_that_was_turned_off_counts_until_the_next_run_starts_with_it_on() {
    let off = MergeHeld {
        held: true,
        by: HoldBy::Settings,
        what: None,
        ends: None,
    };
    let task = with(&ready(), [Event::MergeHeld(off)]);
    assert_eq!(
        answer(&task),
        ByNook::Held {
            by: vec![Held::TurnedOff],
            may_be_merged: false,
        }
    );
    let on = with(&task, [Event::ConfigRecorded(config(true))]);
    assert_eq!(answer(&on), ByNook::Now);
    let off = with(&task, [Event::ConfigRecorded(config(false))]);
    assert_eq!(answer(&off), ByNook::Off);
}

/// So that each event says what a person decided about, and ends nothing that they were not shown.
#[test]
fn a_release_ends_exactly_what_has_the_numbers() {
    let change = |held, by, what, ends| MergeHeld {
        held,
        by,
        what,
        ends,
    };
    let (person, nobody) = (HoldBy::Person, HoldBy::Nobody);
    let held = change(true, person, None, None);
    assert_eq!(ready().change_merge_holds(false, &[]), []);
    assert_eq!(ready().change_merge_holds(true, &[]), [held]);

    let refused = Event::MergeFailed(MergeFailed {
        commit: ready().commit.unwrap(),
        detail: "Not allowed".to_owned(),
        was_held: false,
    });
    let holds = [hold(true, person), hold(true, nobody), refused];
    let task = with(
        &ready(),
        holds.into_iter().chain([hold(true, HoldBy::Settings)]),
    );
    let left = |task: &Task| numbers_of(&task.merge_holds());
    assert_eq!(left(&task), [1, 2, 3]);
    assert_eq!(task.change_merge_holds(true, &[]), [], "it is held already");

    let ends = [
        change(false, person, None, Some(1)),
        change(false, nobody, Some(Origin::Unknown), Some(2)),
        change(false, person, None, Some(3)),
    ];
    for (end, others) in ends.iter().zip([[2, 3], [1, 3], [1, 2]]) {
        let number = end.ends.unwrap();
        assert_eq!(
            task.change_merge_holds(false, &[number]),
            slice::from_ref(end)
        );
        let after = with(&task, [Event::MergeHeld(end.clone())]);
        assert_eq!(left(&after), others, "{number}");
    }
    assert_eq!(task.change_merge_holds(false, &[1, 2, 3]), ends);
    // The settings are not theirs to release.
    let released = with(&task, ends.map(Event::MergeHeld));
    assert_eq!(why_held(&released), [Held::TurnedOff]);

    // An older Nook did not say which one.
    for (by, others) in [(person, [2]), (nobody, [1])] {
        let after = with(&task, [hold(false, by)]);
        assert_eq!(left(&after), others, "{by:?}");
    }
}

/// The task is from a lead that has asked for it to be held back.
#[test]
fn one_event_that_gives_two_reasons_is_ended_with_one_number() {
    let task = after(run(
        TaskCreated {
            started_by: Some(StartedBy::Lead),
            holds_merge: true,
            ..created("nook/1")
        },
        true,
    ));
    let holds = task.merge_holds();
    assert_eq!(holds.len(), 2);
    assert_eq!(numbers_of(&holds), [1]);
    let ends = task.change_merge_holds(false, &[1]);
    let released = with(&task, ends.into_iter().map(Event::MergeHeld));
    assert_eq!(answer(&released), ByNook::Now);
}

/// A person who has read a reason hears of it again only if something came in since.
#[test]
fn a_run_in_which_nothing_happened_gives_no_reason_a_new_number() {
    use TaskState::{Passed, Running};
    let moved = |from, to| Event::StateChanged(change(from, to, "why"));
    let starts = || moved(Passed, Running);
    let back = || {
        Event::StateChanged(StateChanged {
            back_from: Some(TaskState::Verifying),
            ..change(Running, Passed, "why")
        })
    };
    let gone = || {
        Event::StateChanged(StateChanged {
            conversation_gone: true,
            ..change(Running, TaskState::Failed, "why")
        })
    };
    let off = Event::ConfigRecorded(config(false));
    let lead = || Event::MergeHeld(MergeHeld::because(Origin::Lead));
    let before = with(&ready(), [off, starts(), moved(Running, Passed)]);
    let numbers = |events: Vec<Event>| numbers_of(&with(&before, events).merge_holds());
    assert_eq!(numbers(vec![]), [2]);
    // It starts at the event after the last number.
    assert_eq!(numbers(vec![starts()]), [3], "an agent runs");
    assert_eq!(numbers(vec![starts(), back()]), [2]);
    assert_eq!(numbers(vec![starts(), gone()]), [2]);
    assert_eq!(numbers(vec![starts(), back(), starts(), back()]), [2]);
    assert_eq!(numbers(vec![starts(), moved(Running, Passed)]), [3]);

    // Another reason that came meanwhile stays new, and the older one is still the first.
    let with_lead = with(&before, [lead(), starts(), lead(), back()]);
    assert_eq!(
        with_lead.others_in_it(),
        [(2, Origin::Unwatched), (5, Origin::Lead)]
            .map(|(number, origin)| FromOthers { number, origin })
    );
    // What ends before an agent starts says nothing about the run before it.
    let not_started = Event::StateChanged(StateChanged {
        back_from: Some(TaskState::Verifying),
        ..change(TaskState::Preparing, Passed, "why")
    });
    let after = vec![starts(), moved(Running, Passed), not_started];
    assert_eq!(numbers(after), [3]);
}

/// Each change of the state makes Nook look again for commits that no run made.
#[test]
fn the_same_commits_that_are_found_again_keep_their_number() {
    let found = |by_hand: &ByHand| {
        Event::CommitsFound(CommitsFound {
            by_hand: Some(Box::new(by_hand.clone())),
            kept: Vec::new(),
            without_base: false,
        })
    };
    let first = sample_by_hand();
    let numbers = |events: Vec<Event>| numbers_of(&with(&ready(), events).merge_holds());
    assert_eq!(numbers(vec![found(&first), found(&first)]), [1]);

    // The last one that a person made is the same, and somebody made another one after it.
    let mut more = first.clone();
    more.commit = "0123".to_owned();
    more.commits.insert(0, more.commits[0].clone());
    more.commits[0].by = CommitBy::Unknown;
    assert_eq!(more.origin_of_others(), first.origin_of_others());
    assert_eq!(numbers(vec![found(&first), found(&more)]), [2]);
    assert_eq!(
        numbers(vec![found(&first), found(&more), found(&first)]),
        [3]
    );

    let ended = hold(false, HoldBy::Nobody);
    assert_eq!(numbers(vec![found(&first), ended, found(&first)]), [3]);
}

/// Both are shown then, and the person decides about each.
#[test]
fn a_refusal_counts_also_while_a_person_holds_the_task() {
    let refused = |commit: &str| {
        Event::MergeFailed(MergeFailed {
            commit: commit.to_owned(),
            detail: "Not allowed".to_owned(),
            was_held: false,
        })
    };
    let numbers = |commit| {
        let task = with(&ready(), [hold(true, HoldBy::Person), refused(commit)]);
        numbers_of(&task.merge_holds())
    };
    assert_eq!(numbers(COMMIT), [1, 2]);
    assert_eq!(numbers("01d"), [1], "it was about another commit");
}

#[test]
fn the_files_of_the_base_branch_say_whether_github_checks_anything() {
    let of = |root: &[&str], workflows: &[&str]| {
        let [root, workflows] = [root, workflows].map(|it| it.iter().map(ToString::to_string));
        BaseChecks::of(&root.collect::<Vec<_>>(), &workflows.collect::<Vec<_>>())
    };
    let services = [
        ".circleci",
        "azure-pipelines.yaml",
        "Jenkinsfile",
        ".travis.yml",
    ];
    for service in services {
        assert_eq!(of(&["src", service], &[]), BaseChecks::Others, "{service}");
    }
    for name in ["test.yml", "test.yaml"] {
        let workflow = [".github/workflows/README.md", name];
        let checks = of(&[".github", ".travis.yml"], &workflow);
        assert_eq!(checks, BaseChecks::Workflows, "{name}");
    }
    // None of these checks anything by itself.
    let others = [
        ".github",
        ".mergify.yml",
        ".pre-commit-config.yaml",
        "CODEOWNERS",
        "codecov.yml",
        "src",
    ];
    assert_eq!(
        of(&others, &[".github/workflows/README.md"]),
        BaseChecks::None
    );
}
