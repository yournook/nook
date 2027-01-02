use strum::VariantArray as _;

use super::{
    HeldFor, HoldChange, MergeHold, MergedBy, Merger, WhyKind, all_of, command_to_release,
};
use crate::cause::{ActionKind, CauseKind};
use crate::check::event::samples::sample_result;
use crate::event::samples::{created, recorded};
use crate::event::{
    CheckStarted, Event, HoldBy, MergeFailed, MergeHeld, MergeStarted, Origin, TaskCreated,
};
use crate::protocol::{Allowed, Request};
use crate::pull_request::event::samples::{
    sample_merge_started, sample_pull_request, sample_unreachable,
};
use crate::pull_request::merger::samples::{sample_run_to_merge, sample_status_to_merge};
use crate::pull_request::{
    Comment, MergeQueue, NotPassed, PullRequestState, PullRequestStatus, Readiness, Review,
    ReviewVerdict,
};
use crate::task::{Need, Seen, Task, TaskState};

fn with(task: &Task, events: impl IntoIterator<Item = Event>) -> Task {
    let events = recorded(events);
    { events.iter() }
        .fold(Some(task.clone()), Task::after)
        .unwrap()
}

fn of(created: TaskCreated) -> Task {
    let events = recorded(sample_run_to_merge(created, true));
    { events.iter() }.fold(None, Task::after).unwrap()
}

fn ready() -> Task {
    of(created("nook/1"))
}

fn told(task: &Task, change: impl FnOnce(&mut PullRequestStatus)) -> Task {
    let mut status = sample_status_to_merge();
    change(&mut status);
    with(task, [Event::PullRequestObserved(Box::new(status))])
}

fn in_queue(task: &Task) -> Task {
    told(task, |status| {
        status.merge_queue = MergeQueue::Queued {
            id: "1".to_owned(),
            commit: status.commit.clone(),
        };
    })
}

fn held(by: HoldBy, what: Option<Origin>) -> Event {
    let held = true;
    Event::MergeHeld(MergeHeld {
        held,
        by,
        what,
        ends: None,
    })
}

fn because(origin: Origin) -> Task {
    with(&ready(), [held(HoldBy::Nobody, Some(origin))])
}

fn by_person() -> Event {
    held(HoldBy::Person, None)
}

fn merger(task: &Task) -> Merger {
    task.merger().unwrap()
}

fn readiness(task: &Task) -> String {
    match task.pull_request_readiness() {
        Readiness::Open(open) => open.to_string(),
        other => panic!("{other:?}"),
    }
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

#[test]
fn nothing_is_said_unless_both_files_ask_nook_to_merge() {
    let off = recorded(sample_run_to_merge(created("nook/1"), false));
    let off = { off.iter() }.fold(None, Task::after).unwrap();
    let turned_off = with(&ready(), [held(HoldBy::Settings, None), by_person()]);
    let dropped = Task {
        state: TaskState::Dropped,
        ..ready()
    };
    for task in [off, turned_off, dropped] {
        assert_eq!(task.merger(), None);
        assert!(!task.needs_person());
        assert!(!task.allows(ActionKind::LetNookMerge));
    }
    assert_eq!(
        readiness(&with(&ready(), [held(HoldBy::Settings, None)])),
        "✓ ready to merge"
    );
}

#[test]
fn a_task_that_nook_merges_needs_nobody_and_can_be_held_back() {
    let task = ready();
    let merger = merger(&task);
    assert_eq!(merger.to_string(), "nook merges it by itself");
    assert_eq!(merger.can, Some(HoldChange::Hold));
    assert_eq!(readiness(&task), "✓ ready, nook merges it");
    assert!(!task.needs_person());
    assert!(!task.allows(ActionKind::LetNookMerge));
}

/// What ends it is a release, or `None` if nothing does.
fn assert_waits_for_person(task: &Task, says: &str, can: Option<HoldChange>) {
    let merger = merger(task);
    assert_eq!(merger.to_string(), says);
    assert_eq!((merger.by, merger.can), (MergedBy::Person, can), "{says}");
    let [why] = &merger.why[..] else {
        panic!("{says}");
    };
    // The card has no room for the detail.
    let card = format!("✓ ready: {}, so you merge it", why.text);
    assert_eq!(readiness(task), card);
    assert_eq!(task.needs_from_person(), [Need::Merge(vec![why.clone()])]);
    assert!(task.needs_only_merge());
    let cause = &task.causes()[0];
    assert_eq!(cause.kind, CauseKind::YouMerge);
    assert_eq!(cause.detail, Some(why.to_string()));
    assert_eq!(
        task.allows(ActionKind::LetNookMerge),
        can == Some(HoldChange::Release)
    );
}

#[test]
fn what_holds_a_task_back_is_said_and_ends_with_a_release() {
    let refused = Event::MergeFailed(MergeFailed {
        commit: sample_pull_request().commit,
        detail: "not allowed".to_owned(),
        was_held: false,
    });
    let many = || names(&["a", "b"]);
    for (task, says) in vec![
        (
            with(&ready(), [by_person()]),
            "you merge it, because you hold it back",
        ),
        (
            of(TaskCreated {
                holds_merge: true,
                ..created("nook/1")
            }),
            "you merge it, because you hold it back",
        ),
        (
            because(Origin::Unknown),
            "you merge it, because an earlier nook did not record who started it",
        ),
        (
            because(Origin::Issue),
            "you merge it, because its text is from an issue",
        ),
        (
            because(Origin::Commit {
                hash: "ba5eba11ba5eba11".to_owned(),
                by: crate::by_hand::CommitBy::Person,
            }),
            "you merge it, because you made a commit (ba5eba11ba5e)",
        ),
        (
            because(Origin::Files {
                names: many(),
                more: 3,
            }),
            "you merge it, because nook cannot tell who changed its files (a, b and 3 more)",
        ),
        (
            because(Origin::InGates {
                names: many(),
                more: 0,
                is_interrupted: true,
            }),
            "you merge it, because files changed after a gate was interrupted (a, b)",
        ),
        (
            because(Origin::InGates {
                names: many(),
                more: 0,
                is_interrupted: false,
            }),
            "you merge it, because files changed while its gates ran (a, b)",
        ),
        (
            because(Origin::Unseen {
                why: "too large".to_owned(),
            }),
            "you merge it, because nook could not look whether somebody changed its files (too large)",
        ),
        (
            with(&ready(), [refused]),
            "you merge it, because nook could not merge it (not allowed)",
        ),
    ] {
        assert_waits_for_person(&task, says, Some(HoldChange::Release));
    }
}

#[test]
fn what_nobody_can_release_is_said() {
    let comment = Comment {
        author: "noor".to_owned(),
        path: Some("src/lib.rs".to_owned()),
        line: None,
        body: "Why?".to_owned(),
        by_member: true,
    };
    let not_passed = |workflow: Option<&str>, ended: Option<&str>| NotPassed {
        workflow: workflow.map(str::to_owned),
        ended: ended.map(str::to_owned),
    };
    let did_not_pass = |workflow, ended| {
        told(&ready(), |status| {
            let known = status.if_nook_merges.as_mut().unwrap();
            known.not_passed = Some(not_passed(workflow, ended));
        })
    };
    for (task, says, can) in [
        (
            did_not_pass(Some("Tests"), Some("cancelled")),
            "you merge it, because not all that GitHub ran ended well (Tests: cancelled)",
            None,
        ),
        (
            did_not_pass(None, None),
            "you merge it, because not all that GitHub ran ended well",
            None,
        ),
        (
            told(&ready(), |status| status.base = "release".into()),
            "you merge it, because it goes into another branch now (release)",
            Some(HoldChange::Hold),
        ),
        (
            told(&ready(), |status| status.comments = vec![comment]),
            "you merge it, because a comment on a line is not resolved (noor)",
            Some(HoldChange::Hold),
        ),
    ] {
        assert_waits_for_person(&task, says, can);
    }
}

#[test]
fn what_nook_waits_for_is_said_and_needs_nobody() {
    let review = Review {
        id: "r".to_owned(),
        author: "mika".to_owned(),
        verdict: ReviewVerdict::ChangesRequested,
        is_answered: true,
    };
    let waits = [
        (
            told(&ready(), |status| status.reviews = vec![review]),
            "nook merges it by itself, but nook waits until a reviewer agrees (mika)",
            "✓ ready, but nook waits until a reviewer agrees",
        ),
        (
            Task {
                project_is_stopped: true,
                ..ready()
            },
            "nook merges it by itself, but the project is stopped",
            "✓ ready, but the project is stopped",
        ),
        (
            Task {
                not_merged: Some("no answer".into()),
                ..ready()
            },
            "nook merges it by itself, but nook could not merge it yet and tries again (no answer)",
            "✓ ready, but nook could not merge it yet and tries again",
        ),
    ];
    for (task, says, card) in waits {
        assert_eq!(merger(&task).to_string(), says);
        assert_eq!(merger(&task).by, MergedBy::Nook);
        assert_eq!(readiness(&task), card);
        assert!(!task.needs_person(), "{says}");
    }
}

#[test]
fn every_reason_is_said_and_a_release_is_about_all_of_them() {
    let refused = Event::MergeFailed(MergeFailed {
        commit: sample_pull_request().commit,
        detail: "not allowed".to_owned(),
        was_held: false,
    });
    let by_issue = held(HoldBy::Nobody, Some(Origin::Issue));
    let task = with(&ready(), [by_issue, refused, by_person()]);
    let merger = merger(&task);
    assert_eq!(
        merger.to_string(),
        "you merge it, because you hold it back; its text is from an issue; \
         nook could not merge it (not allowed)"
    );
    assert_eq!(
        readiness(&task),
        "✓ ready: you hold it back +2, so you merge it"
    );
    assert_eq!(task.causes()[0].detail, Some(all_of(&merger.why)));
    let holds = task.merge_holds();
    let expected = [
        (3, HeldFor::ByPerson),
        (1, HeldFor::By(Origin::Issue)),
        (2, HeldFor::Refused("not allowed".to_owned())),
    ];
    assert_eq!(
        holds,
        expected.map(|(number, what)| MergeHold { number, what })
    );
    let said: Vec<_> = holds.iter().map(MergeHold::why).collect();
    assert_eq!(said, merger.why);

    let seen = Seen {
        task: task.id,
        run: Some(3),
    };
    let request = Request::release_merge("app".parse().unwrap(), seen, &holds);
    // A lead shows the person this command, and one without numbers would end nothing.
    let command = "nook task hold-merge 1 --release 1,2,3".to_owned();
    assert_eq!(request.allowed(), Allowed::WithYes(command));
    assert_eq!(
        command_to_release(task.id, &[]),
        "nook task hold-merge 1 --release"
    );
    let Request::HoldMerge {
        run, held, shown, ..
    } = request
    else {
        unreachable!();
    };
    assert_eq!((held, run), (false, Some(3)));
    let released = task.change_merge_holds(held, &shown).into_iter();
    let released = with(&task, released.map(Event::MergeHeld));
    assert_eq!(released.merge_holds(), []);
    assert_eq!(readiness(&released), "✓ ready, nook merges it");
}

/// What Nook cannot merge, whatever a person releases.
#[test]
fn a_task_without_anything_to_merge_says_so_and_cannot_be_released() {
    let is_closed = |task: &Task| told(task, |status| status.state = PullRequestState::Closed);
    let has_others = |task: &Task| told(task, |status| status.commit = "0123".to_owned());
    let moved = |to| {
        let change = crate::event::samples::change(TaskState::Verifying, to, "why");
        Event::StateChanged(change)
    };
    let is_in = |task: &Task, state| with(task, [moved(state)]);
    let closed = "nook does not merge it, because its pull request is closed";
    let others = "you merge it, because it has commits that nook did not push";
    let failed = "nook does not merge it, because the task did not pass";
    for task in [
        ready(),
        because(Origin::Lead),
        with(&ready(), [by_person()]),
    ] {
        for (task, says) in [
            (is_closed(&task), closed),
            (has_others(&task), others),
            (is_in(&task, TaskState::Failed), failed),
            (is_in(&task, TaskState::Error), failed),
        ] {
            let merger = merger(&task);
            assert_eq!(merger.to_string(), says);
            assert_eq!((merger.by, merger.can), (MergedBy::Person, None), "{says}");
            assert!(!task.allows(ActionKind::LetNookMerge), "{says}");
            let can_change = |change| task.can_change_hold(change);
            assert!(!can_change(HoldChange::Hold) && !can_change(HoldChange::Release));
        }
    }
    assert_eq!(
        merger(&is_in(&ready(), TaskState::Running)).by,
        MergedBy::Nook
    );

    // GitHub can still merge what it has, whatever became of the task.
    let queued = is_in(&in_queue(&ready()), TaskState::Failed);
    assert_eq!(merger(&queued).by, MergedBy::Nook);
    let started = Event::MergeStarted(sample_merge_started_of_ready());
    let sent = with(&ready(), [started, by_person(), moved(TaskState::Failed)]);
    assert!(merger(&sent).is_held_too_late());
}

/// The person merged it while the task could not be closed.
#[test]
fn a_task_whose_pull_request_was_merged_is_merged_by_nobody_anymore() {
    let task = told(&ready(), |status| status.state = PullRequestState::Merged);
    assert_eq!(merger(&task).to_string(), "a person merged it");
    assert_eq!(merger(&task).can, None);
}

/// Before the pull request can be merged, nobody is told that Nook merges it then.
#[test]
fn what_leaves_the_merge_to_a_person_is_said_while_the_checks_run() {
    type Change = fn(&mut PullRequestStatus);
    fn comment() -> Comment {
        Comment {
            author: "noor".to_owned(),
            path: Some("src/lib.rs".to_owned()),
            line: None,
            body: "Why?".to_owned(),
            by_member: true,
        }
    }
    let known: [(Change, &str); 4] = [
        (
            |it| it.base = "release".into(),
            "it goes into another branch now (release)",
        ),
        (
            |it| it.comments = vec![comment()],
            "a comment on a line is not resolved (noor)",
        ),
        (
            |it| it.has_more = true,
            "GitHub has more about it than nook reads",
        ),
        (
            |it| it.base_now.as_mut().unwrap().merge_base = Some("0ther".to_owned()),
            "GitHub compares it with another commit than the gates did",
        ),
    ];
    for (change, why) in known {
        let task = told(&ready(), |status| {
            change(status);
            status.has_checks_to_come = true;
        });
        let says = format!("you merge it, because {why}");
        assert_eq!(merger(&task).to_string(), says);
        assert_eq!(readiness(&task), "▸ checks run, then you merge it", "{why}");
        // It can change before the checks have ended.
        assert_eq!(merger(&task).can, Some(HoldChange::Hold));

        let silent = Event::PullRequestUnreachable(sample_unreachable());
        let silent = with(&told(&ready(), change), [silent]);
        assert_eq!(merger(&silent).to_string(), says);

        // GitHub has said it about the commit before the last one.
        let newer = Task {
            commit: Some("newer".to_owned()),
            ..task
        };
        assert_eq!(merger(&newer).by, MergedBy::Nook, "{why}");
    }
    let unknown = told(&ready(), |status| {
        status.base_now = None;
        status.has_checks_to_come = true;
    });
    assert_eq!(merger(&unknown).to_string(), "nook merges it by itself");
}

/// Beside another state, nothing else says it.
#[test]
fn a_task_that_is_not_ready_says_that_it_is_left_to_a_person() {
    let moved = |from, to| Event::StateChanged(crate::event::samples::change(from, to, "why"));
    let works = || moved(TaskState::Passed, TaskState::Running);
    let says = |task: &Task| task.left_to_person().map(|it| it.to_string());
    let held = with(&ready(), [by_person(), works()]);
    let expected = "you merge it, because you hold it back".to_owned();
    assert_eq!(says(&held), Some(expected));
    assert_eq!(says(&with(&ready(), [by_person()])), None, "it is ready");
    assert_eq!(says(&with(&ready(), [works()])), None, "nook merges it");
    let failed = with(&held, [moved(TaskState::Verifying, TaskState::Failed)]);
    assert_eq!(says(&failed), None, "its state says it");
    let merged = told(&held, |it| it.state = PullRequestState::Merged);
    assert_eq!(says(&merged), None);
}

/// Whether the files are of a gate is told from what had happened before.
#[test]
fn files_that_changed_after_a_gate_had_started_are_not_said_to_be_of_somebody() {
    let files = || Origin::Files {
        names: names(&["out.txt"]),
        more: 2,
    };
    let held = || held(HoldBy::Nobody, Some(files()));
    let starts = || {
        Event::CheckStarted(CheckStarted {
            name: "test".to_owned(),
            number: 1,
            total: 2,
        })
    };
    let moved = |from, to| Event::StateChanged(crate::event::samples::change(from, to, "why"));
    let gates = with(&ready(), [moved(TaskState::Passed, TaskState::Verifying)]);
    // The daemon was killed.
    let again = || moved(TaskState::Verifying, TaskState::Verifying);
    let in_gates = |is_interrupted| Origin::InGates {
        names: names(&["out.txt"]),
        more: 2,
        is_interrupted,
    };
    let ended = || Event::CheckResult(sample_result());
    for (before, origin) in [
        (vec![], files()),
        (vec![starts()], in_gates(true)),
        // The next one waits, or could not start.
        (vec![starts(), ended()], in_gates(false)),
        (vec![starts(), again()], in_gates(true)),
        (vec![starts(), ended(), again()], files()),
        (
            vec![starts(), moved(TaskState::Verifying, TaskState::Error)],
            in_gates(true),
        ),
        (
            vec![
                starts(),
                moved(TaskState::Verifying, TaskState::Running),
                moved(TaskState::Running, TaskState::Verifying),
            ],
            files(),
        ),
        (
            vec![
                starts(),
                ended(),
                moved(TaskState::Verifying, TaskState::Passed),
            ],
            files(),
        ),
    ] {
        let task = with(&with(&gates, before), [held()]);
        let held = task.merge_holds();
        let [held] = &held[..] else {
            panic!("{held:?}");
        };
        assert_eq!(held.what, HeldFor::By(origin));
    }
}

#[test]
fn a_hold_says_before_whether_it_comes_too_late() {
    let started = || Event::MergeStarted(sample_merge_started_of_ready());
    for (task, kind) in [
        (ready(), WhyKind::HeldByPerson),
        (with(&ready(), [started()]), WhyKind::HeldTooLate),
        (with(&in_queue(&ready()), [started()]), WhyKind::HeldInQueue),
        (in_queue(&ready()), WhyKind::HeldInQueue),
    ] {
        assert_eq!(task.if_held_now().kind, kind);
        let held = with(&task, [by_person()]);
        assert_eq!(merger(&held).why[0].kind, kind);
    }
}

#[test]
fn whatever_holds_a_task_in_the_merge_queue_says_that_it_can_still_be_merged() {
    let queued = with(
        &in_queue(&ready()),
        [held(HoldBy::Nobody, Some(Origin::Lead))],
    );
    let text = "it is held back, but the merge queue may still merge it";
    assert_eq!(
        merger(&queued).to_string(),
        format!("{text}; a lead started it or wrote something for it")
    );
    assert_eq!(
        readiness(&queued),
        format!("▸ in the merge queue, {text} +1")
    );
    assert!(!queued.needs_person());
}

/// A person who releases it would change nothing.
#[test]
fn what_needed_a_person_before_cannot_be_given_back_to_nook() {
    let waits = crate::event::samples::change(TaskState::Verifying, TaskState::NeedsReview, "why");
    let mut task = with(&ready(), [Event::StateChanged(waits)]);
    assert!(!task.needs_only_merge(), "it needs a decision first");
    assert_eq!(merger(&task).can, None);
    task.state = TaskState::Passed;
    assert_eq!(
        merger(&task).to_string(),
        "you merge it, because it needed you before"
    );
    assert!(task.needs_only_merge());
}

#[test]
fn a_hold_that_comes_too_late_says_so_and_asks_for_no_merge() {
    let started = || Event::MergeStarted(sample_merge_started_of_ready());
    let queued = with(&in_queue(&ready()), [started(), by_person()]);
    let text = "you hold it back, but the merge queue may still merge it";
    assert_eq!(merger(&queued).to_string(), text);
    assert_eq!(readiness(&queued), format!("▸ in the merge queue, {text}"));

    let sent = with(&ready(), [started(), by_person()]);
    let text = "you hold it back, but GitHub may still merge it";
    assert_eq!(merger(&sent).to_string(), text);
    assert_eq!(readiness(&sent), format!("✓ ready: {text}"));
    for task in [&queued, &sent] {
        assert_eq!(merger(task).can, Some(HoldChange::Release));
        assert!(!task.needs_person());
    }

    // A person put it into the queue and Nook did not, which the queue does not ask.
    let by_hand = with(&in_queue(&ready()), [by_person()]);
    assert_eq!(merger(&by_hand), merger(&queued));
}

fn sample_merge_started_of_ready() -> MergeStarted {
    MergeStarted {
        commit: sample_pull_request().commit,
        ..sample_merge_started()
    }
}

#[test]
fn what_comes_after_the_checks_is_said_while_they_run() {
    let runs = |task: &Task| told(task, |status| status.has_checks_to_come = true);
    assert_eq!(
        readiness(&runs(&ready())),
        "▸ checks run, then nook merges it"
    );
    let held = with(&ready(), [by_person()]);
    let held = runs(&held);
    assert_eq!(readiness(&held), "▸ checks run, then you merge it");
    assert!(!held.needs_person(), "it cannot be merged yet");
    let others = told(&ready(), |status| status.commit = "0123".to_owned());
    assert_eq!(readiness(&others), "has other commits, ✓ checks passed");
    assert_eq!(readiness(&in_queue(&ready())), "▸ in the merge queue");
}

#[test]
fn a_merged_task_says_who_merged_it() {
    let once_merged = |task: &Task| {
        let mut task = told(task, |status| status.state = PullRequestState::Merged);
        task.state = TaskState::Merged;
        merger(&task)
    };
    let by_nook = with(
        &ready(),
        [Event::MergeStarted(sample_merge_started_of_ready())],
    );
    for (task, by, says) in [
        (by_nook, MergedBy::Nook, "nook merged it"),
        (ready(), MergedBy::Person, "a person merged it"),
    ] {
        let merger = once_merged(&task);
        assert_eq!((merger.by, merger.is_merged), (by, true));
        assert_eq!(merger.to_string(), says);
        assert_eq!((merger.why, merger.can), (Vec::new(), None));
    }
}

#[test]
fn each_reason_has_words_of_its_own() {
    let mut texts: Vec<_> = WhyKind::VARIANTS.iter().map(|kind| kind.text()).collect();
    let count = texts.len();
    texts.sort_unstable();
    texts.dedup();
    assert_eq!(texts.len(), count);
}
