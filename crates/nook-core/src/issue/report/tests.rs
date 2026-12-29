use std::time::{Duration, UNIX_EPOCH};

use nook_agent::{Kind, LimitKind, ReachedLimit};

use super::{Change, Label, id_in, repository_of_issue};
use crate::activity::Activity;
use crate::dependency::{Blocker, BlockerStatus, Holder};
use crate::earlier::Earlier;
use crate::earlier::event::samples::{sample_base_conflict, sample_conflict};
use crate::event::{PullRequest, PushFailed, SignalKind, StartConflict};
use crate::issue::Issue;
use crate::issue::known::IssueRef;
use crate::limit_wait::samples::waits_for_limit;
use crate::pull_request::closing::samples::{queued_and_closed, sample_label, sample_retry};
use crate::pull_request::event::samples::{sample_pull_request, sample_push_failed, sample_status};
use crate::pull_request::{
    AppliedRule, CloseRule, Mergeability, PullRequestCheckOutcome, PullRequestState,
    PullRequestStatus,
};
use crate::queue::Turn;
use crate::retry::auto::samples::will_be_retried;
use crate::task::BeforeResume;
use crate::task::samples::task;
use crate::task::{LimitStop, NotClosed, Task, TaskId, TaskState};

/// What the issue says of `task`, without its first words, and the label.
fn said(task: &Task, signals: &[SignalKind]) -> (String, Option<Label>) {
    let change = Change::of(task, signals);
    let text = change.text.strip_prefix("**Nook, task 1:** ").unwrap();
    (text.to_owned(), change.label)
}

fn waits(state: &str, needs: &str) -> (String, Option<Label>) {
    let text = format!("{state}\n\nIt waits for a person:\n- {needs}");
    (text, Some(Label::NeedsReview))
}

#[test]
fn only_a_task_that_runs_or_needs_a_person_has_a_label() {
    use TaskState::{Cleaned, Dropped, Merged, Passed, Preparing, Queued, Running, Verifying};

    let running = Some(Label::Running);
    for (state, text, label) in [
        (
            TaskState::Waiting,
            "waits for something else to be done first",
            None,
        ),
        (Queued, "waits for its turn", None),
        (Preparing, "an agent works on it", running),
        (Running, "an agent works on it", running),
        (Verifying, "the changes are being checked", running),
        (Passed, "passed", None),
        (Cleaned, "closed", None),
        (Dropped, "given up", None),
        (Merged, "merged", None),
    ] {
        // Signals of an earlier run say nothing about these.
        let signals = [SignalKind::NoteLeft];
        assert_eq!(said(&task(state), &signals), (text.to_owned(), label));
    }
}

#[test]
fn a_task_that_a_rule_dropped_names_the_rule_but_nobody() {
    let label = sample_label();
    let issue = AppliedRule {
        rule: CloseRule::IssueNotPlanned { issue: 52 },
        ..label.clone()
    };
    for (rule, why) in [
        (
            label,
            "the pull request was closed and has the label `nook: wontfix`",
        ),
        (
            issue,
            "the pull request and this issue were closed, the issue as not planned",
        ),
    ] {
        let dropped = Task {
            dropped_by: Some(Box::new(rule)),
            ..task(TaskState::Dropped)
        };
        let expected = format!("given up, because {why}");
        assert_eq!(said(&dropped, &[]), (expected, None));
    }
    // A comment that has the task done again is no reason to give it up.
    let again = Task {
        dropped_by: Some(Box::new(sample_retry(None))),
        ..task(TaskState::Dropped)
    };
    assert_eq!(said(&again, &[]), ("given up".to_owned(), None));
}

#[test]
fn a_queued_task_whose_drop_was_refused_waits_for_a_person_and_not_for_its_turn() {
    let [held, refused] = queued_and_closed();
    let turn = "waits for its turn";
    assert!(said(&held, &[]).0.starts_with(turn));
    assert_eq!(said(&held, &[]).1, None);
    let (text, label) = said(&refused, &[]);
    let expected = "does not go on by itself\n\nIt waits for a person:\n- the pull request was \
                    closed without a merge";
    assert!(text.starts_with(expected), "{text}");
    assert_eq!(label, Some(Label::NeedsReview));
}

#[test]
fn a_task_that_nook_retries_waits_for_nobody() {
    let goes_on = |state| format!("{state}, and Nook starts it again by itself");
    let retried = goes_on("failed") + " unless the automatic retries of the project are stopped";
    assert_eq!(said(&will_be_retried(), &[]), (retried, None));
    // The stop holds back no resume.
    let resumed = said(&waits_for_limit(UNIX_EPOCH), &[]);
    assert_eq!(resumed, (goes_on("stopped before its end"), None));
}

#[test]
fn each_kind_of_signal_is_named_once() {
    use SignalKind::{BaseConflict, NoteLeft, ProtectedFileChanged};

    let task = task(TaskState::NeedsReview);
    let signals = [ProtectedFileChanged, ProtectedFileChanged, NoteLeft];
    let both = "a protected file changed\n- the agent left a note";
    assert_eq!(said(&task, &signals), waits("needs review", both));
    let none = "somebody has to look at the changes";
    assert_eq!(said(&task, &[]), waits("needs review", none));

    let conflicts = Task {
        update_conflict: Some(Box::new(sample_base_conflict())),
        ..task
    };
    let says = "it conflicts with the base branch or with a task that comes before it";
    let once = waits("needs review", says);
    assert_eq!(said(&conflicts, &[BaseConflict]), once);
}

#[test]
fn why_a_task_ended_without_passing_is_told_apart() {
    let failed = task(TaskState::Failed);
    let rejected = Task {
        previous_state: Some(TaskState::NeedsReview),
        ..failed.clone()
    };
    let error = task(TaskState::Error);
    let stopped = |is_last_end| Task {
        stopped_at_limit: Some(LimitStop {
            limit: ReachedLimit {
                agent: Kind::of_template(),
                kind: LimitKind::FiveHours,
                ends_at: None,
            },
            account: None,
            at: UNIX_EPOCH,
            is_last_end,
        }),
        // Also after a conversation in which nothing happened.
        state_since: UNIX_EPOCH + Duration::from_secs(1),
        ..error.clone()
    };
    // Its next run ended before the agent started, such as in the setup.
    let [at_limit, after_limit] = [true, false].map(stopped);
    for (task, state, need) in [
        (
            after_limit,
            "stopped before its end",
            "something went wrong while it ran",
        ),
        (failed, "failed", "a check did not pass"),
        (rejected, "failed", "a person rejected the changes"),
        (
            error,
            "stopped before its end",
            "something went wrong while it ran",
        ),
        (
            at_limit,
            "stopped before its end",
            "the agent reached a limit of its plan",
        ),
    ] {
        assert_eq!(said(&task, &[]), waits(state, need));
    }
}

#[test]
fn a_waiting_task_says_what_only_a_person_can_solve() {
    let with = |change: &dyn Fn(&mut Task, &mut Turn)| {
        let mut waiting = task(TaskState::Waiting);
        let mut turn = Turn::new(UNIX_EPOCH);
        change(&mut waiting, &mut turn);
        waiting.turn = Some(Box::new(turn));
        said(&waiting, &[])
    };
    let state = "waits for something else to be done first";
    let blocked = |status: BlockerStatus| Blocker {
        issue: IssueRef {
            repository: None,
            number: 3,
        },
        status,
    };
    let open = with(&|task, _| task.blocked_by = vec![blocked(BlockerStatus::Open)]);
    assert_eq!(open, (state.to_owned(), None));
    let not_planned = with(&|task, _| task.blocked_by = vec![blocked(BlockerStatus::NotPlanned)]);
    let need = "an issue that blocks it was closed as not planned";
    assert_eq!(not_planned, waits(state, need));
    let stuck = with(&|_, turn| {
        turn.stuck_behind = vec![Holder {
            task: TaskId::new(2).unwrap(),
            state: TaskState::Dropped,
        }];
    });
    assert_eq!(stuck, waits(state, "a task that it needs was given up"));
    let conflict = with(&|_, turn| {
        turn.conflict = Some(Box::new(StartConflict {
            tasks: Vec::new(),
            files: Vec::new(),
        }));
    });
    assert_eq!(conflict, waits(state, "the changes that it needs conflict"));
}

#[test]
fn a_conversation_that_was_gone_is_no_check_that_failed() {
    let lost = |state| Task {
        before_resume: Some(Box::new(BeforeResume {
            state,
            reason: "secret".to_owned(),
            previous_state: None,
        })),
        ..task(TaskState::Failed)
    };
    let need = "the conversation with the agent could not go on";
    assert_eq!(said(&lost(TaskState::Passed), &[]), waits("failed", need));
    let need = "a check did not pass";
    assert_eq!(said(&lost(TaskState::Failed), &[]), waits("failed", need));
}

#[test]
fn a_conversation_waits_for_a_person_while_its_agent_does() {
    let talk = |waits_for_user| Task {
        activity: Some(Activity {
            last_output: None,
            last_operation: None,
            waits_for_user,
        }),
        ..task(TaskState::Running)
    };
    let state = "an agent works on it";
    let running = Some(Label::Running);
    assert_eq!(said(&talk(false), &[]), (state.to_owned(), running));
    let (text, _) = waits(state, "the agent waits for an answer");
    // It still runs, and there is nothing to review.
    assert_eq!(said(&talk(true), &[]), (text, running));
}

#[test]
fn a_task_whose_pull_request_was_merged_while_it_stays_open_says_so() {
    let merged = PullRequestStatus {
        state: PullRequestState::Merged,
        ..sample_status()
    };
    let link = "\n\nPull request: https://github.com/yournook/app/pull/40";
    let need = "the pull request was merged, but the task is still open";
    let in_error = format!("something went wrong while it ran\n- {need}");
    for (state, says, needs) in [
        (TaskState::Passed, "passed", need),
        (TaskState::Error, "stopped before its end", &in_error),
    ] {
        let open = Task {
            state,
            // Not that of the pull request.
            commit: Some("0ther".to_owned()),
            ..in_pull_request(merged.clone())
        };
        let (text, label) = waits(says, needs);
        assert_eq!(said(&open, &[]), (text + link, label));
    }
    // An issue can be read by anybody, and the reason can have a path.
    let fails = Task {
        commit: Some("0ther".to_owned()),
        not_closed: Some(NotClosed::Fails("/home/me/app is busy".to_owned())),
        ..in_pull_request(merged.clone())
    };
    let (text, label) = waits("passed", need);
    assert_eq!(said(&fails, &[]), (text + link, label));
    let closed = Task {
        state: TaskState::Merged,
        ..in_pull_request(merged)
    };
    assert_eq!(said(&closed, &[]), (format!("merged{link}"), None));
}

#[test]
fn a_passed_task_that_cannot_go_on_waits_for_a_person() {
    // The board leaves such a task in Ready.
    let not_pushed = Task {
        push_failed: Some(sample_push_failed()),
        ..task(TaskState::Passed)
    };
    assert_eq!(said(&not_pushed, &[]), ("passed".to_owned(), None));
    let not_updated = Task {
        push_failed: Some(PushFailed {
            in_update: true,
            ..sample_push_failed()
        }),
        ..task(TaskState::Passed)
    };
    let need = "the changes of an earlier task could not be brought in";
    assert_eq!(said(&not_updated, &[]), waits("passed", need));
    let earlier = |now: &str| Earlier {
        task: TaskId::new(2).unwrap(),
        had: Some("c1".to_owned()),
        now: Some(now.to_owned()),
        closed: None,
    };
    let built_on = |now| Task {
        earlier: vec![earlier(now)],
        ..task(TaskState::Passed)
    };
    assert_eq!(said(&built_on("c1"), &[]), ("passed".to_owned(), None));
    let need = "an earlier task that it is built on changed";
    assert_eq!(said(&built_on("c2"), &[]), waits("passed", need));
    let conflicts = Task {
        update_conflict: Some(Box::new(sample_conflict())),
        ..task(TaskState::Passed)
    };
    let need = "it conflicts with an earlier task";
    assert_eq!(said(&conflicts, &[]), waits("passed", need));

    let open = sample_status();
    let of_state = |state| PullRequestStatus {
        state,
        ..open.clone()
    };
    let mut cut_off = open.clone();
    cut_off.mergeability = Mergeability::Clean;
    cut_off.reviews.clear();
    cut_off.checks.truncate(1);
    cut_off.checks[0].outcome = PullRequestCheckOutcome::CutOff;
    let link = "\n\nPull request: https://github.com/yournook/app/pull/40";
    for (status, needs) in [
        (
            open.clone(),
            "the pull request has a conflict\n\
             - a review of the pull request asks for changes\n\
             - a check of the pull request failed",
        ),
        (
            cut_off,
            "a check of the pull request was cut off, without a result",
        ),
        (
            of_state(PullRequestState::Closed),
            "the pull request was closed without a merge",
        ),
    ] {
        let (text, label) = said(&in_pull_request(status), &[]);
        let expected = waits("passed", needs);
        assert_eq!((text, label), (expected.0 + link, expected.1));
    }
}

fn in_pull_request(status: PullRequestStatus) -> Task {
    Task {
        commit: None,
        pull_request: Some(sample_pull_request()),
        pull_request_status: Some(status),
        ..task(TaskState::Passed)
    }
}

#[test]
fn a_pull_request_is_linked_only_by_its_repository_and_its_number() {
    let with = |url: &str| {
        let open = PullRequest {
            url: url.to_owned(),
            number: 3,
            ..sample_pull_request()
        };
        let passed = Task {
            pull_request: Some(open),
            ..task(TaskState::Passed)
        };
        said(&passed, &[]).0
    };
    let link = "passed\n\nPull request: https://github.com/yournook/app/pull/3";
    assert_eq!(with("https://github.com/yournook/app/pull/3"), link);
    assert_eq!(with("https://github.com/yournook/app/pull/3#secret"), link);
    assert_eq!(with("https://example.com/yournook/app/pull/3"), "passed");
}

#[test]
fn the_repository_and_the_comment_are_read_from_their_addresses() {
    let repository = |url: &str| {
        repository_of_issue(&Issue {
            number: 7,
            url: url.to_owned(),
            title: String::new(),
            body: String::new(),
        })
    };
    let page = "https://github.com/yournook/app/issues/7";
    assert_eq!(repository(page).as_deref(), Some("yournook/app"));
    assert_eq!(
        repository("https://example.com/yournook/app/issues/7"),
        None
    );
    assert_eq!(repository("https://github.com/yournook/app"), None);

    let id = id_in(&format!("{page}#issuecomment-5000000001"));
    assert_eq!(id.unwrap(), 5_000_000_001);
    for url in [page.to_owned(), format!("{page}#issuecomment-x")] {
        let error = id_in(&url).unwrap_err().to_string();
        assert!(
            error.ends_with("is not the address of a comment"),
            "{error}"
        );
    }
}
