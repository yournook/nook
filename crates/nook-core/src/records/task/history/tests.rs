use std::io;
use std::path::PathBuf;

use nook_agent::{Adapter, Kind, RunRecords, Sandbox, Start, StartContext};
use nook_protocol::base::SettingsFrom;
use nook_protocol::config::event::ConfigRecorded;
use nook_protocol::event::{
    AgentPrompted, AgentStarted, AgentUnheard, CheckOutcome, CheckResult, CommitRecorded,
    ConversationLeft, CopiedFile, Decider, Decision, DoneSaid, EndAnnounced, Event,
    OperationRefused, ProcessGroupStarted, PromptAdded, PullRequest, Rescheduled, Retry,
    SessionReported, StateChanged, TaskCreated, TokensUsed, Unused, Verdict, WorktreeCreated,
    WorktreePrepared,
};
use nook_protocol::purpose::Purpose;
use nook_protocol::status::AgentReport;
use nook_protocol::tokens::{Amount, Tokens};
use nook_shell::{Rule, Rules};

use super::{History, OperationsSource, Readiness};
use crate::records::config::Agent;
use crate::records::config::event::samples::sample_config;
use crate::records::limit_wait::LimitStep;
use crate::records::note::event::samples::sample_note;
use crate::records::queue::Priority;
use crate::records::status::LAST_REFUSED;
use crate::records::store::fixture::{created, recorded};
use crate::records::task::{TaskId, TaskState};
use crate::records::transition::{Trigger, transitions};
use crate::run::agent::event::AgentExtended;
use crate::run::agent::event::samples::sample_extended;
use crate::run::check::event::samples::sample_result;
use crate::run::earlier::event::samples::{sample_built_on, sample_conflict};
use crate::run::earlier::event::{BuiltOn, Update, UpdateConflict};
use crate::run::fix::Fault;
use crate::run::operation::{Operation, Refusal};
use crate::run::recovery::event::Leader;

fn history(events: Vec<Event>) -> History {
    History::read(recorded(events))
}

fn changed(from: TaskState, trigger: Trigger) -> StateChanged {
    StateChanged::new(from, trigger, "test".to_owned()).unwrap()
}

/// No exit code means that a signal killed it.
fn ended(name: &str, outcome: CheckOutcome, exit_code: Option<i32>) -> Event {
    Event::CheckResult(CheckResult {
        name: name.to_owned(),
        outcome,
        exit_code,
        taken_from: None,
        ..sample_result()
    })
}

fn group(pgid: u32) -> ProcessGroupStarted {
    let leader = Leader {
        pgid,
        started: None,
        mark: None,
    };
    ProcessGroupStarted::new(leader, "a boot".to_owned())
}

/// The ID of an earlier group can be that of another program, which nobody may stop. A task whose
/// step could not be stopped is an Error.
#[test]
fn a_process_group_is_known_until_its_step_has_ended_or_after_an_error_until_the_next_run() {
    let find = |events: &[Event]| history(events.to_vec()).process_group;
    let mut events = vec![Event::TaskCreated(created("nook/1"))];
    for (pgid, from, trigger, is_known) in [
        (
            7,
            TaskState::Preparing,
            Trigger::PreparationSucceeded,
            false,
        ),
        (8, TaskState::Running, Trigger::AgentSucceeded, false),
        (9, TaskState::Verifying, Trigger::CheckNotStarted, true),
    ] {
        events.push(Event::ProcessGroupStarted(group(pgid)));
        assert_eq!(find(&events), Some(group(pgid)));
        events.push(Event::StateChanged(changed(from, trigger)));
        let expected = is_known.then(|| group(pgid));
        assert_eq!(find(&events), expected, "{trigger}");
    }
    let retry = changed(TaskState::Error, Trigger::Retry);
    events.push(Event::StateChanged(retry));
    assert_eq!(find(&events), None);
}

/// What the run before left can still run.
#[test]
fn a_process_group_is_known_again_after_a_conversation_in_which_nothing_happened() {
    let failed = changed(TaskState::Preparing, Trigger::PreparationFailed);
    let mut events = vec![
        Event::TaskCreated(created("nook/1")),
        Event::ProcessGroupStarted(group(7)),
        Event::StateChanged(failed.clone()),
    ];
    let find = |events: &[Event]| history(events.to_vec()).process_group;
    for pgid in [8, 9] {
        events.push(again(TaskState::Error, Trigger::Talk, None));
        assert_eq!(find(&events), None);
        events.push(Event::ProcessGroupStarted(group(pgid)));
        let mut ended = events.clone();
        events.push(Event::StateChanged(StateChanged::back_to(failed.clone())));

        assert_eq!(find(&events), Some(group(7)));
        let end = changed(TaskState::Running, Trigger::AgentFailed);
        ended.push(Event::StateChanged(end));
        assert_eq!(find(&ended), Some(group(pgid)));
    }
}

#[test]
fn only_the_last_check_that_ended_before_a_stop_can_have_been_killed_by_it() {
    use CheckOutcome::{Failed, Passed, TimedOut};
    let taken = |name: &str| {
        Event::CheckResult(CheckResult {
            name: name.to_owned(),
            outcome: Passed,
            taken_from: Some(1),
            ..sample_result()
        })
    };
    let restart = || {
        let (from, trigger) = (TaskState::Verifying, Trigger::ChecksRestarted);
        Event::StateChanged(changed(from, trigger))
    };
    let compared = |events: Vec<Event>| -> Vec<String> {
        let history = history(events);
        let interrupted = history.earlier_checks().interrupted.iter();
        interrupted.map(|check| check.result.name.clone()).collect()
    };

    let killed = |name| ended(name, Failed, None);
    assert_eq!(compared(vec![killed("a"), restart()]), [""; 0]);
    assert_eq!(compared(vec![killed("a"), killed("b"), restart()]), ["a"]);
    let passed = ended("b", Passed, Some(0));
    assert_eq!(compared(vec![killed("a"), passed, restart()]), ["a", "b"]);
    // One that did not run after it says nothing about when the signal came.
    let events = vec![killed("a"), taken("b"), restart()];
    assert_eq!(compared(events), ["b"]);
    for last in [ended("a", TimedOut, None), ended("a", Failed, Some(143))] {
        assert_eq!(compared(vec![last, restart()]), ["a"]);
    }
    // Each stop explains only one, and nothing of the checks before it.
    let events = vec![ended("a", Failed, Some(1)), restart(), restart()];
    assert_eq!(compared(events), ["a"]);
}

#[test]
fn why_a_run_and_its_checks_began_by_themselves_is_known_until_the_next_run() {
    let because = |mut change: StateChanged, reason: &str| {
        reason.clone_into(&mut change.reason);
        Event::StateChanged(change)
    };
    let restart = |reason: &str| {
        let (from, trigger) = (TaskState::Verifying, Trigger::ChecksRestarted);
        because(changed(from, trigger), reason)
    };
    let state = |events: &[Event]| {
        let history = history(events.to_vec());
        (history.restarts(), history.began_again())
    };
    let by_itself = |resumes| {
        let mut change = changed(TaskState::Error, Trigger::Retry);
        change.auto_retry = true;
        change.resumes = resumes;
        Event::StateChanged(change)
    };

    let mut events = vec![Event::TaskCreated(created("nook/1"))];
    assert_eq!(state(&events), (0, vec![]));
    let stopped = changed(TaskState::Running, Trigger::DaemonCrashed);
    events.push(because(stopped, "the daemon stopped"));
    assert_eq!(state(&events), (0, vec![]));
    let resumed = "nook resumed the task by itself after: the daemon stopped";
    events.push(by_itself(true));
    assert_eq!(state(&events), (0, vec![resumed.to_owned()]));
    events.extend([restart("first"), restart("second")]);
    let both = vec![resumed.to_owned(), "second".to_owned()];
    assert_eq!(state(&events), (2, both));

    let failed = changed(TaskState::Verifying, Trigger::CheckFailed);
    events.push(because(failed, "checks failed"));
    let mut retried = events.clone();
    retried.push(by_itself(false));
    let why = "nook retried the task by itself after: checks failed";
    assert_eq!(state(&retried), (0, vec![why.to_owned()]));
    let recheck = changed(TaskState::Failed, Trigger::Recheck);
    events.push(Event::StateChanged(recheck));
    assert_eq!(state(&events), (0, vec![]));
}

#[test]
fn a_run_after_a_limit_says_why_it_is_not_in_the_conversation_of_before() {
    let because =
        |from, trigger, reason: &str| StateChanged::new(from, trigger, reason.to_owned()).unwrap();
    let prompted = |anew_because: Option<&str>| {
        Event::AgentPrompted(AgentPrompted {
            agent: "plain".to_owned(),
            prompt: "go on".to_owned(),
            anew_because: anew_because.map(str::to_owned),
        })
    };
    let anew = "retried in a new conversation, because the old one is gone";
    let resumed = "nook resumed the task by itself after: usage limit";
    let lost = "its conversation could not go on, so the agent started a new one: it is gone";
    for (resumes, gone, expected) in [
        (true, None, &[resumed][..]),
        (true, Some("it is gone"), &[resumed, lost]),
        (false, None, &[anew]),
    ] {
        let stop = because(TaskState::Running, Trigger::AgentFailed, "usage limit");
        let start = because(TaskState::Error, Trigger::ConditionMet, anew);
        let mut events = vec![
            Event::TaskCreated(created("nook/1")),
            Event::StateChanged(stop.waiting_for_limit(true)),
            Event::StateChanged(start.resuming(resumes, false)),
            prompted(gone),
        ];
        assert_eq!(history(events.clone()).began_again(), expected);

        let restart = because(TaskState::Verifying, Trigger::ChecksRestarted, "a crash");
        events.push(Event::StateChanged(restart));
        let with_checks: Vec<_> = expected.iter().copied().chain(["a crash"]).collect();
        assert_eq!(history(events).began_again(), with_checks);
    }
}

#[test]
fn only_the_first_pull_request_after_a_closed_one_needs_no_new_answer() {
    let mut fix = changed(TaskState::Passed, Trigger::Fix);
    fix.retry = Some(Retry {
        prompt: None,
        agent: "fake".to_owned(),
        interactive: false,
        fix: vec![Fault::Closed],
    });
    let mut events = vec![Event::StateChanged(fix)];
    assert!(history(events.clone()).replaces_closed);
    events.push(Event::PullRequestRecorded(PullRequest {
        number: 41,
        url: "https://github.com/yournook/app/pull/41".to_owned(),
        title: "Fix it".to_owned(),
        commit: "c0de".to_owned(),
    }));
    assert!(!history(events).replaces_closed);
}

/// The branch can have any of the updates in a later run.
#[test]
fn every_update_counts_in_its_order_until_one_is_recorded_as_taken() {
    let at = |start: &str| BuiltOn {
        start: start.to_owned(),
        ..sample_built_on()
    };
    let prepared = |start| {
        Event::UpdatePrepared(Box::new(Update {
            commit: "c0ffee".to_owned(),
            merged: "c0de".to_owned(),
            built_on: at(start),
            base: None,
        }))
    };
    let conflicted = Event::UpdateConflicted(Box::new(UpdateConflict {
        built_on: at("two"),
        ..sample_conflict()
    }));
    let failed = changed(TaskState::Verifying, Trigger::CheckFailed);
    let mut events = vec![prepared("one"), Event::StateChanged(failed), conflicted];
    assert!(history(events[..1].to_vec()).update.is_some());
    assert!(history(events.clone()).update.is_none());
    events.push(prepared("three"));
    let before = history(events.clone());
    assert_eq!(before.offered, ["one", "two", "three"].map(at));
    events.push(Event::ChangesTaken(at("three")));
    let after = history(events);
    assert_eq!(after.offered, []);
    assert!(after.update.is_none());
}

/// A person merges the commit that GitHub shows.
#[test]
fn a_conflict_with_the_base_branch_is_solved_by_a_merge_of_either_commit() {
    let at = |start: &str| BuiltOn {
        start: start.to_owned(),
        from_github: Some("c0de".to_owned()),
        ..sample_built_on()
    };
    let offered = |start: &str, base: Option<&str>| {
        let conflicted = Event::UpdateConflicted(Box::new(UpdateConflict {
            built_on: at(start),
            base: base.map(Into::into),
            ..sample_conflict()
        }));
        history(vec![conflicted]).offered
    };
    assert_eq!(offered("made", Some("main")), ["c0de", "made"].map(at));
    assert_eq!(offered("c0de", Some("main")), [at("c0de")]);
    assert_eq!(offered("made", None), [at("made")]);
}

/// The branch can be at any of the merges if a run was cut short.
#[test]
fn the_merges_of_the_base_branch_are_known_until_what_the_branch_has_is_recorded() {
    let prepared = |merged: &str, base: Option<&str>| {
        Event::UpdatePrepared(Box::new(Update {
            commit: "c0ffee".to_owned(),
            merged: merged.to_owned(),
            built_on: sample_built_on(),
            base: base.map(Into::into),
        }))
    };
    let mut events = vec![
        prepared("one", Some("main")),
        prepared("two", None),
        prepared("three", Some("main")),
    ];
    assert_eq!(history(events.clone()).base_merges, ["one", "three"]);
    events.push(Event::ChangesTaken(sample_built_on()));
    assert_eq!(history(events).base_merges, [""; 0]);
}

#[test]
fn the_start_and_the_tasks_that_it_has_change_together() {
    let created = Event::WorktreeCreated(WorktreeCreated {
        base_commit: "ba5e".to_owned(),
        contains: vec![TaskId::new(5).unwrap()],
        from_github: None,
        base: None,
    });
    let taken = history(vec![created, Event::ChangesTaken(sample_built_on())]);
    assert_eq!(taken.base_commit, Some(sample_built_on().start));
    assert_eq!(taken.contains, [TaskId::new(1).unwrap()]);
}

#[test]
fn the_forbidden_commands_are_those_that_were_recorded_for_the_last_run() {
    let recorded = |command: &str| {
        let mut config = sample_config();
        config.forbid = Rules {
            off: Vec::new(),
            own: vec![Rule {
                commands: vec![command.parse().unwrap()],
                reason: "it changes the servers".to_owned(),
            }],
        };
        config
    };
    let (first, last) = (recorded("terraform apply"), recorded("kubectl delete"));
    let expected = last.forbid.clone();
    let events = vec![
        Event::ConfigRecorded(first),
        Event::StateChanged(changed(TaskState::Failed, Trigger::Retry)),
        Event::ConfigRecorded(last),
    ];
    assert_eq!(history(events).forbidden(), expected);
}

/// The proofs in `formal/` take this for granted, and
/// `docs/task-model.md#the-rules-of-a-single-task` says it.
#[test]
fn only_a_run_that_began_from_passed_and_resumes_nothing_passes_without_a_change() {
    let mut starts = 0;
    for (from, trigger, _) in transitions() {
        let Some(from) = from else { continue };
        for fix in [Vec::new(), vec![Fault::Closed]] {
            let mut change = changed(from, trigger);
            if !change.starts_run() {
                continue;
            }
            starts += 1;
            change.retry = Some(Retry {
                prompt: None,
                agent: "fake".to_owned(),
                interactive: false,
                fix,
            });
            let resumes = [Trigger::Resume, Trigger::ResumeAtLimit].contains(&trigger);
            let history = history(vec![Event::StateChanged(change)]);
            assert_eq!(history.agent_runs[0].resumed, resumes, "{trigger}");
            assert_eq!(
                history.if_unchanged == Some(Trigger::NothingChanged),
                from == TaskState::Passed && !resumes,
                "{from} on {trigger}"
            );
        }
    }
    assert_ne!(starts, 0);
}

/// The proofs take this for granted. Protects `docs/task-model.md#tasks-that-run-again`, "A resumed
/// Passed task gives up its verdict."
#[test]
fn an_untouched_conversation_goes_back_but_not_to_passed_if_it_was_resumed() {
    let back = |ended: Trigger, again: Option<Trigger>| {
        let mut change = changed(TaskState::Verifying, ended);
        let mut events = vec![Event::StateChanged(change.clone())];
        if let Some(again) = again {
            change = changed(change.to, again);
            events.push(Event::StateChanged(change));
        }
        history(events).if_untouched().map(|stop| stop.to)
    };
    for (ended, state) in [
        (Trigger::ChecksPassed, TaskState::Passed),
        (Trigger::CheckFailed, TaskState::Failed),
        (Trigger::SignalsFound, TaskState::NeedsReview),
    ] {
        assert_eq!(back(ended, Some(Trigger::Talk)), Some(state));
        let resumed = (state != TaskState::Passed).then_some(state);
        assert_eq!(back(ended, Some(Trigger::Resume)), resumed);
        assert_eq!(back(ended, Some(Trigger::ResumeAtLimit)), resumed);
    }
    let first = vec![Event::TaskCreated(created("nook/1"))];
    assert_eq!(history(first).if_untouched(), None);
}

fn said(session: &str) -> Event {
    Event::SessionReported(SessionReported {
        session: session.to_owned(),
        transcript: Some(format!("/{session}").into()),
    })
}

fn again(from: TaskState, trigger: Trigger, prompt: Option<&str>) -> Event {
    let mut change = changed(from, trigger);
    change.retry = Some(Retry {
        prompt: prompt.map(str::to_owned),
        agent: "plain".to_owned(),
        interactive: trigger == Trigger::Talk,
        fix: Vec::new(),
    });
    Event::StateChanged(change)
}

#[test]
fn a_task_goes_on_in_its_last_conversation_in_which_something_happened() {
    let step = |from, trigger| Event::StateChanged(changed(from, trigger));
    let ready = || step(TaskState::Preparing, Trigger::PreparationSucceeded);
    let fails = || step(TaskState::Running, Trigger::AgentFailed);
    let gone = |from| step(from, Trigger::ConversationGone);
    let failed = changed(TaskState::Running, Trigger::AgentFailed);
    let nothing_happened = Event::StateChanged(StateChanged::back_to(failed));
    let ends = |trigger, unused| {
        Event::StateChanged(changed(TaskState::Running, trigger).with_unused(unused))
    };
    let succeeded = Trigger::AgentSucceeded;
    let (did_nothing, not_started) = (Some(Unused::DidNothing), Some(Unused::NotStarted));
    let first = vec![
        Event::TaskCreated(created("nook/1")),
        Event::ConfigRecorded(sample_config()),
        ready(),
        said("a"),
        said("b"),
        fails(),
    ];
    let error = TaskState::Error;
    let retry = || again(error, Trigger::Retry, Some("x"));
    let resume = || again(error, Trigger::Resume, Some("x"));
    let talk = || again(error, Trigger::Talk, None);
    for (then, session, goes_on) in [
        (vec![], Some("b"), false),
        (vec![retry()], Some("b"), false),
        (vec![retry(), ready()], None, false),
        (vec![retry(), ready(), said("c"), fails()], Some("c"), false),
        (vec![resume()], Some("b"), true),
        (vec![resume(), ready()], Some("b"), true),
        (vec![resume(), ready(), said("c")], Some("c"), true),
        (vec![resume(), gone(TaskState::Preparing)], Some("b"), true),
        (
            vec![resume(), ready(), gone(TaskState::Running)],
            Some("b"),
            true,
        ),
        (vec![talk()], None, false),
        (vec![talk(), said("c"), fails()], Some("c"), false),
        (vec![talk(), said("c"), nothing_happened], Some("b"), false),
        (
            vec![talk(), said("c"), ends(succeeded, did_nothing)],
            Some("b"),
            false,
        ),
        (vec![talk(), ends(succeeded, not_started)], Some("b"), false),
        (
            vec![talk(), said("c"), ends(succeeded, None)],
            Some("c"),
            false,
        ),
        (
            vec![talk(), said("c"), ends(Trigger::AgentFailed, did_nothing)],
            Some("c"),
            false,
        ),
        (vec![step(error, Trigger::Recheck)], Some("b"), false),
        (vec![step(error, Trigger::Drop)], Some("b"), false),
    ] {
        let history = history([first.clone(), then.clone()].concat());
        let last = history.conversation().map(|it| it.session.as_str());
        assert_eq!(last, session, "{then:?}");
        assert_eq!(history.goes_on_in().is_some(), goes_on, "{then:?}");
    }
}

#[test]
fn a_run_that_waits_goes_on_in_the_conversation_only_with_the_agent_that_knows_it() {
    let step = |from, trigger| Event::StateChanged(changed(from, trigger));
    let ready = || step(TaskState::Preparing, Trigger::PreparationSucceeded);
    let mut begins = changed(TaskState::Error, Trigger::AutoRetryAtLimit).resuming(true, false);
    begins.retry = Some(Retry {
        prompt: None,
        agent: "plain".to_owned(),
        interactive: false,
        fix: Vec::new(),
    });
    let events = |agent: Option<&str>| {
        let rescheduled = Rescheduled {
            priority: Priority::Normal,
            after: Vec::new(),
            sets_priority: false,
            agent: agent.map(str::to_owned),
        };
        vec![
            Event::TaskCreated(TaskCreated {
                agent: Some("plain".to_owned()),
                ..created("nook/1")
            }),
            ready(),
            said("a"),
            step(TaskState::Running, Trigger::AgentFailed),
            Event::StateChanged(begins.clone()),
            Event::Rescheduled(rescheduled),
        ]
    };
    for (agent, goes_on) in [(None, true), (Some("plain"), true), (Some("other"), false)] {
        let waits = history(events(agent));
        assert_eq!(waits.goes_on_in().is_some(), goes_on, "{agent:?}");
        assert_eq!(waits.agent_runs[1].resumed, goes_on, "{agent:?}");
        assert_eq!(waits.agent_runs[1].purpose, Purpose::AutoRetry, "{agent:?}");
        assert_eq!(waits.agent(), Some(agent.unwrap_or("plain")));
        let began = [
            events(agent),
            vec![step(TaskState::Queued, Trigger::SlotFreed), ready()],
        ];
        let session = history(began.concat());
        let session = session.conversation().map(|it| it.session.as_str());
        assert_eq!(session, goes_on.then_some("a"), "{agent:?}");
    }

    let by_itself = history(events(None)).began_again();
    assert_eq!(by_itself, ["nook resumed the task by itself after: test"]);
}

/// #608 compares the tokens of runs with the same purpose, and a new conversation reads everything
/// again.
#[test]
fn a_resume_that_waits_is_a_retry_once_another_agent_is_to_do_it() {
    let purpose = |agent: Option<&str>, begins: Event| {
        let rescheduled = Rescheduled {
            priority: Priority::Normal,
            after: Vec::new(),
            sets_priority: false,
            agent: agent.map(str::to_owned),
        };
        let history = history(vec![
            Event::TaskCreated(TaskCreated {
                agent: Some("plain".to_owned()),
                ..created("nook/1")
            }),
            Event::StateChanged(changed(TaskState::Preparing, Trigger::PreparationSucceeded)),
            said("a"),
            Event::StateChanged(changed(TaskState::Running, Trigger::AgentFailed)),
            begins,
            Event::Rescheduled(rescheduled),
        ]);
        history.agent_runs[1].purpose
    };
    let resume = || again(TaskState::Error, Trigger::Resume, None);
    assert_eq!(purpose(None, resume()), Purpose::Resume);
    assert_eq!(purpose(Some("plain"), resume()), Purpose::Resume);
    assert_eq!(purpose(Some("other"), resume()), Purpose::Retry);
    let talk = again(TaskState::Error, Trigger::Talk, None);
    assert_eq!(purpose(Some("other"), talk), Purpose::Talk);
}

#[test]
fn a_task_that_was_resumed_without_a_word_still_has_what_was_asked_before() {
    let first = again(TaskState::Error, Trigger::Retry, Some("first"));
    let resume = again(TaskState::Error, Trigger::Resume, None);
    assert_eq!(history(vec![first, resume]).asked(), Some("first"));
}

#[test]
fn what_was_found_holds_again_if_the_conversation_to_go_on_with_is_gone() {
    let commit = Event::CommitRecorded(CommitRecorded {
        commit: "c0ffee".to_owned(),
        created: true,
    });
    let mut resume = changed(TaskState::Failed, Trigger::Resume);
    resume.retry = Some(Retry {
        prompt: None,
        agent: "fake".to_owned(),
        interactive: false,
        fix: Vec::new(),
    });
    let resumed = vec![commit, Event::StateChanged(resume)];
    assert_eq!(history(resumed.clone()).found.commit, None);

    let gone = |from| Event::StateChanged(changed(from, Trigger::ConversationGone));
    let started = changed(TaskState::Preparing, Trigger::PreparationSucceeded);
    for last in [
        vec![gone(TaskState::Preparing)],
        vec![Event::StateChanged(started), gone(TaskState::Running)],
    ] {
        let history = history([resumed.clone(), last].concat());
        assert_eq!(history.found.commit.as_deref(), Some("c0ffee"));
    }
}

#[test]
fn a_conversation_that_is_gone_leaves_the_worktree_as_ready_as_it_was() {
    let state = |from, trigger| Event::StateChanged(changed(from, trigger));
    let started = state(TaskState::Preparing, Trigger::PreparationSucceeded);
    let not_prepared = state(TaskState::Preparing, Trigger::PreparationFailed);
    let ready_and_not_set_up_again = vec![
        started.clone(),
        state(TaskState::Running, Trigger::AgentFailed),
        state(TaskState::Error, Trigger::Retry),
        not_prepared.clone(),
    ];
    let dropped = vec![
        started.clone(),
        state(TaskState::Running, Trigger::AgentFailed),
        state(TaskState::Error, Trigger::Drop),
        state(TaskState::Dropped, Trigger::Retry),
        Event::WorktreeCreated(WorktreeCreated {
            base_commit: "ba5e".to_owned(),
            contains: Vec::new(),
            from_github: None,
            base: None,
        }),
        not_prepared.clone(),
    ];
    for (ended, readiness) in [
        (ready_and_not_set_up_again, Readiness::Ready),
        (dropped, Readiness::Unprepared),
        (
            vec![
                started.clone(),
                state(TaskState::Running, Trigger::AgentFailed),
            ],
            Readiness::Ready,
        ),
        (vec![not_prepared], Readiness::Unprepared),
    ] {
        assert_eq!(history(ended.clone()).readiness, readiness);
        let mut events = ended;
        events.push(state(TaskState::Error, Trigger::Resume));
        events.push(state(TaskState::Preparing, Trigger::ConversationGone));
        assert_eq!(history(events).readiness, readiness);
    }
    let from_running = vec![
        started.clone(),
        state(TaskState::Running, Trigger::AgentFailed),
        state(TaskState::Error, Trigger::Resume),
        started,
        state(TaskState::Running, Trigger::ConversationGone),
    ];
    assert_eq!(history(from_running).readiness, Readiness::Ready);
}

#[test]
fn an_agent_that_goes_on_by_itself_does_not_keep_the_commit_from_before() {
    let commit = Event::CommitRecorded(CommitRecorded {
        commit: "c0ffee".to_owned(),
        created: true,
    });
    for (from, trigger, kept) in [
        (TaskState::Error, Trigger::ConditionMet, false),
        (TaskState::Error, Trigger::ConditionMetAtLimit, false),
        (TaskState::Failed, Trigger::AutoRetry, false),
        (TaskState::Failed, Trigger::Recheck, true),
    ] {
        let again = Event::StateChanged(changed(from, trigger));
        let found = history(vec![commit.clone(), again]).found.commit;
        assert_eq!(found.is_some(), kept, "{trigger}");
    }
}

#[test]
fn a_task_that_waits_for_memory_is_still_in_the_run_that_it_was_queued_for() {
    let mut retry = changed(TaskState::Failed, Trigger::RetryAtLimit);
    retry.retry = Some(Retry {
        prompt: Some("again".to_owned()),
        agent: "fake".to_owned(),
        interactive: false,
        fix: vec![Fault::Closed],
    });
    let low = changed(TaskState::Queued, Trigger::ResourcesLow);
    let met = changed(TaskState::Queued, Trigger::ConditionMet);
    let created = Event::TaskCreated(created("nook/1"));
    let events = [retry, low, met].map(Event::StateChanged);
    let history = history([vec![created], events.to_vec()].concat());
    assert_eq!((history.run(), history.agent_runs.len()), (2, 2));
    assert_eq!(history.asked(), None);
    assert_eq!(history.prompt().as_deref(), Some("again"));
    assert_eq!(history.if_unchanged, Some(Trigger::NothingFixed));
}

#[test]
fn refused_operations_are_counted_for_the_run_that_they_were_in() {
    let refused = Event::OperationRefused(OperationRefused {
        operation: Operation::Command {
            command: "git push".to_owned(),
        },
        refusal: Refusal {
            reason: "It leaves the machine.".to_owned(),
            instead: "Commit it.".to_owned(),
        },
    });
    let mut retry = changed(TaskState::Failed, Trigger::Retry);
    retry.retry = Some(Retry {
        prompt: None,
        agent: "fake".to_owned(),
        interactive: false,
        fix: Vec::new(),
    });

    let history = history(vec![
        Event::TaskCreated(created("nook/1")),
        refused.clone(),
        refused.clone(),
        Event::StateChanged(retry),
        refused,
    ]);

    let runs = history.agent_runs.iter();
    let counts: Vec<u32> = runs.map(|run| run.operations.refused).collect();
    assert_eq!(counts, [2, 1]);
}

#[test]
fn a_run_has_the_last_operations_that_were_refused_in_order() {
    let refused = |number: usize| OperationRefused {
        operation: Operation::Read {
            path: number.to_string(),
        },
        refusal: Refusal {
            reason: "no".to_owned(),
            instead: "go on".to_owned(),
        },
    };
    let last_refused = |count: usize| {
        let mut events = vec![Event::TaskCreated(created("nook/1"))];
        events.extend((1..=count).map(|number| Event::OperationRefused(refused(number))));
        history(events).agent_runs.remove(0).operations.last_refused
    };
    let all: Vec<_> = (1..=LAST_REFUSED).map(refused).collect();
    assert_eq!(last_refused(LAST_REFUSED), all);
    let last: Vec<_> = (3..=LAST_REFUSED + 2).map(refused).collect();
    assert_eq!(last_refused(LAST_REFUSED + 2), last);
}

#[derive(Debug)]
struct Mute;

impl Adapter for Mute {
    fn name(&self) -> &'static str {
        "mute"
    }

    fn title(&self) -> &'static str {
        "Mute"
    }

    fn program(&self) -> &'static str {
        "mute"
    }

    fn settings(&self) -> &'static str {
        ".mute"
    }

    fn template(&self, _: &[&str], _: &Sandbox) -> String {
        String::new()
    }

    fn start(&self, context: &StartContext<'_>) -> Result<Start, String> {
        Ok(Start::unchanged(context.args))
    }

    fn tokens(&self, _: &RunRecords<'_>) -> io::Result<Tokens> {
        Ok(Tokens::UNKNOWN)
    }
}

#[test]
fn each_run_says_whether_nook_hears_of_the_operations_and_if_not_why() {
    use OperationsSource::{Hook, NoHook, NoKind, NotStarted, Unheard};
    let mut config = sample_config();
    let agent = config.agents.remove(0);
    let kinds = [
        ("bare", None),
        ("mute", Some(Kind::new(&Mute))),
        ("asks", Some(Kind::of_template())),
    ];
    config.agents.extend(kinds.map(|(name, kind)| Agent {
        name: name.to_owned(),
        kind,
        ..agent.clone()
    }));
    let configured = Event::ConfigRecorded(config);
    let retry = |trigger, to, agent: &str| {
        Event::StateChanged(StateChanged {
            to,
            retry: Some(Retry {
                prompt: None,
                agent: agent.to_owned(),
                interactive: false,
                fix: Vec::new(),
            }),
            ..changed(TaskState::Failed, trigger)
        })
    };
    let starts = || {
        let trigger = Trigger::PreparationSucceeded;
        Event::StateChanged(changed(TaskState::Preparing, trigger))
    };
    let sources = |events: &[Event]| -> Vec<OperationsSource> {
        let runs = history(events.to_vec()).agent_runs.into_iter();
        runs.map(|run| run.operations.source).collect()
    };

    let mut events = vec![Event::TaskCreated(created("nook/1"))];
    let mut expected = vec![NotStarted];
    for (agent, source) in [("bare", NoKind), ("mute", NoHook), ("asks", Hook)] {
        events.push(retry(Trigger::Retry, TaskState::Queued, agent));
        events.push(configured.clone());
        expected.push(NotStarted);
        assert_eq!(sources(&events), expected, "{agent} has not started");
        events.push(starts());
        *expected.last_mut().unwrap() = source;
        assert_eq!(sources(&events), expected, "{agent}");
    }
    let recheck = changed(TaskState::Failed, Trigger::Recheck);
    events.push(Event::StateChanged(recheck));
    events.push(Event::ConfigRecorded(sample_config()));
    assert_eq!(sources(&events), expected);

    events.push(retry(Trigger::Talk, TaskState::Running, "asks"));
    events.push(configured.clone());
    expected.push(Hook);
    assert_eq!(sources(&events), expected);
    events.push(Event::AgentUnheard(AgentUnheard {
        advice: None,
        agent: "Claude Code".to_owned(),
    }));
    *expected.last_mut().unwrap() = Unheard;
    assert_eq!(sources(&events), expected);

    for (from, trigger) in [
        (TaskState::Running, Trigger::AgentSucceeded),
        (TaskState::Verifying, Trigger::ChecksRestarted),
    ] {
        events.push(Event::StateChanged(changed(from, trigger)));
    }
    events.push(configured);
    assert_eq!(sources(&events), expected);
}

#[test]
fn a_run_has_an_account_once_its_agent_has_started_if_its_kind_has_any() {
    let named = |kind: Option<Kind>, command: &str| {
        let mut config = sample_config();
        let agent = Agent {
            name: "it".to_owned(),
            kind,
            command: command.to_owned(),
            ..config.agents.remove(0)
        };
        config.agents = vec![agent];
        let first = TaskCreated {
            agent: Some("it".to_owned()),
            ..created("nook/1")
        };
        let mut events = vec![Event::TaskCreated(first), Event::ConfigRecorded(config)];
        let name = |events: &[Event]| {
            let run = history(events.to_vec()).agent_runs.remove(0);
            run.account_name().map(str::to_owned)
        };
        assert_eq!(name(&events), None, "it has not started");
        let starts = changed(TaskState::Preparing, Trigger::PreparationSucceeded);
        events.push(Event::StateChanged(starts));
        name(&events)
    };
    let kind = |name: &str| Some(name.parse::<Kind>().unwrap());
    for (kind, command, has_one) in [
        (kind("claude-code"), "wrapper", true),
        (kind("codex"), "codex", true),
        (None, "claude", true),
        (kind("opencode"), "opencode", true),
        (None, "wrapper", false),
    ] {
        let expected = has_one.then(|| "default".to_owned());
        assert_eq!(named(kind, command), expected, "{kind:?} {command}");
    }
}

#[test]
fn each_run_has_the_arguments_that_its_agent_got_last() {
    let created = TaskCreated {
        agent: Some("claude".to_owned()),
        ..created("nook/1")
    };
    let history = history(vec![
        Event::TaskCreated(created),
        again(TaskState::Error, Trigger::Retry, None),
        Event::AgentExtended(sample_extended()),
        again(TaskState::Error, Trigger::Retry, None),
    ]);
    let got = history.agent_runs.into_iter().map(|run| run.added);
    let nothing = AgentExtended::default;
    assert_eq!(
        got.collect::<Vec<_>>(),
        [nothing(), sample_extended(), nothing()]
    );
}

fn step(from: TaskState, trigger: Trigger) -> Event {
    Event::StateChanged(changed(from, trigger))
}

fn runs() -> Vec<Event> {
    let created = TaskCreated {
        agent: Some("claude".to_owned()),
        ..created("nook/1")
    };
    vec![
        Event::TaskCreated(created),
        step(TaskState::Preparing, Trigger::PreparationSucceeded),
        started(7),
    ]
}

fn started(pgid: u32) -> Event {
    Event::ProcessGroupStarted(group(pgid))
}

#[test]
fn an_earlier_decision_that_comes_back_ends_nothing_that_came_after_it() {
    use TaskState::{Failed, NeedsReview, Preparing, Running, Verifying};
    let note = || Event::NoteLeft(sample_note());
    let unheard = || {
        Event::AgentUnheard(AgentUnheard {
            advice: None,
            agent: "Claude Code".to_owned(),
        })
    };
    let reason = "no".to_owned();
    let rejected = Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict: Verdict::Rejected { reason },
    };
    let mut events = runs();
    events.extend([
        note(),
        unheard(),
        step(Running, Trigger::AgentSucceeded),
        step(Verifying, Trigger::SignalsFound),
        Event::StateChanged(StateChanged::decided(NeedsReview, rejected.clone()).unwrap()),
        again(Failed, Trigger::Resume, None),
        step(Preparing, Trigger::PreparationSucceeded),
        started(8),
        note(),
        unheard(),
        step(Running, Trigger::ConversationGone),
        again(Failed, Trigger::Talk, None),
    ]);
    let kept = |events: &[Event]| {
        let history = history(events.to_vec());
        let notes: Vec<_> = history.unread_notes.iter().map(|it| it.0).collect();
        let unheard: Vec<_> = history.unheard.iter().map(|it| it.0).collect();
        [notes, unheard]
    };
    let of_run_2 = || [vec![2], vec![2]];
    assert_eq!(kept(&events), of_run_2());

    let stop = history(events.clone()).if_untouched().unwrap();
    let back = StateChanged::back_to(stop);
    assert_eq!(back.decision, Some(rejected));
    events.push(Event::StateChanged(back));
    assert_eq!(kept(&events), of_run_2());
    events.push(step(Failed, Trigger::Recheck));
    assert_eq!(kept(&events), of_run_2());
    events.push(step(Verifying, Trigger::SignalsFound));
    let approved = Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict: Verdict::Approved { reason: None },
    };
    let approved = StateChanged::decided(NeedsReview, approved).unwrap();
    events.push(Event::StateChanged(approved));
    assert_eq!(kept(&events), [const { Vec::<u32>::new() }; 2]);
}

/// What is shown as the reason comes from that run, and a later one in which nothing happened has
/// none.
#[test]
fn a_decision_after_an_untouched_conversation_is_about_the_run_before_it() {
    use TaskState::{NeedsReview, Preparing, Running, Verifying};
    let mut events = runs();
    events.extend([
        step(Running, Trigger::AgentSucceeded),
        step(Verifying, Trigger::SignalsFound),
        again(NeedsReview, Trigger::Talk, None),
        step(Preparing, Trigger::PreparationSucceeded),
        started(8),
    ]);
    let stop = history(events.clone()).if_untouched().unwrap();
    events.push(Event::StateChanged(StateChanged::back_to(stop)));
    assert_eq!(history(events.clone()).stopped_in(), 1);

    let approved = Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict: Verdict::Approved { reason: None },
    };
    let approved = StateChanged::decided(NeedsReview, approved).unwrap();
    events.push(Event::StateChanged(approved));

    assert_eq!(history(events).stopped_in(), 1);
}

#[test]
fn an_agent_that_was_not_heard_needs_no_look_if_nothing_happened_in_its_run() {
    let unheard = Event::AgentUnheard(AgentUnheard {
        advice: None,
        agent: "Claude Code".to_owned(),
    });
    let failed = changed(TaskState::Running, Trigger::AgentFailed);
    let talk = again(TaskState::Error, Trigger::Talk, None);
    let mut events = vec![
        Event::TaskCreated(created("nook/1")),
        unheard.clone(),
        Event::StateChanged(failed.clone()),
        talk.clone(),
        unheard.clone(),
    ];
    let runs = |events: &[Event]| {
        let unheard = history(events.to_vec()).unheard.into_iter();
        unheard.map(|(run, _)| run).collect::<Vec<_>>()
    };
    assert_eq!(runs(&events), [1, 2]);
    events.push(Event::StateChanged(StateChanged::back_to(failed.clone())));
    assert_eq!(runs(&events), [1]);
    events.extend([talk, unheard, Event::StateChanged(failed)]);
    assert_eq!(runs(&events), [1, 3]);
}

/// That Nook has asked is recorded, so another daemon does not ask again either.
#[test]
fn the_agent_is_asked_to_solve_a_conflict_once_until_a_person_begins_another_run() {
    use TaskState::{Error, Running, Verifying};
    let step = |from, trigger| Event::StateChanged(changed(from, trigger));
    let by_nook = |trigger| {
        let mut change = changed(Error, trigger);
        change.auto_retry = trigger == Trigger::AutoRetry;
        change.limit_step = (trigger == Trigger::ConditionMet).then_some(LimitStep::Over);
        assert!(change.is_by_nook());
        Event::StateChanged(change)
    };
    let retry = || by_nook(Trigger::AutoRetry);
    let taken = || Event::ChangesTaken(sample_built_on());
    let conflict = |is_merged: bool| {
        Event::UpdateConflicted(Box::new(UpdateConflict {
            base: Some("main".into()),
            left_in: is_merged.then(|| "c0ffee".to_owned()),
            ..sample_conflict()
        }))
    };
    let fails = || step(Running, Trigger::AgentFailed);
    let succeeds = || step(Running, Trigger::AgentSucceeded);
    let no_gate = || step(Verifying, Trigger::CheckNotStarted);
    let not_asked = vec![
        Event::TaskCreated(created("nook/1")),
        step(TaskState::Preparing, Trigger::PreparationSucceeded),
    ];
    let mut asked = not_asked.clone();
    let asks = step(Verifying, Trigger::ConflictToSolve);
    asked.extend([succeeds(), conflict(false), asks]);
    let not_prepared = step(TaskState::Preparing, Trigger::PreparationFailed);
    let by_person = step(Error, Trigger::Retry);
    for (begins, then, solves, was_asked) in [
        (&not_asked, vec![], false, false),
        (&not_asked, vec![fails(), retry()], false, false),
        (&asked, vec![], true, true),
        (&asked, vec![fails()], true, true),
        (&asked, vec![taken()], true, true),
        (&asked, vec![fails(), retry()], false, true),
        (
            &asked,
            vec![fails(), by_nook(Trigger::ConditionMet)],
            false,
            true,
        ),
        (
            &asked,
            vec![fails(), retry(), not_prepared, retry()],
            false,
            true,
        ),
        (&asked, vec![fails(), by_person], false, false),
        (
            &asked,
            vec![succeeds(), taken(), no_gate(), retry()],
            false,
            false,
        ),
        (
            &asked,
            vec![succeeds(), taken(), conflict(false), no_gate(), retry()],
            false,
            true,
        ),
        (
            &asked,
            vec![succeeds(), taken(), conflict(true), no_gate(), retry()],
            false,
            true,
        ),
    ] {
        let read = history([begins.clone(), then.clone()].concat());
        let found = (read.solves(), read.was_asked_to_solve());
        assert_eq!(found, (solves, was_asked), "{then:?}");
    }
}

/// The gates run after it in any case, so that they run does not say that it read anything.
#[test]
fn an_agent_that_was_to_solve_a_conflict_got_the_text_only_if_it_was_heard_or_its_kind_is_silent() {
    let step = |from, trigger| Event::StateChanged(changed(from, trigger));
    let unheard = |advice: Option<&str>| {
        Event::AgentUnheard(AgentUnheard {
            agent: "Claude Code".to_owned(),
            advice: advice.map(str::to_owned),
        })
    };
    let told = Event::AgentPrompted(AgentPrompted {
        agent: "fake".to_owned(),
        prompt: "solve it, and sort them".to_owned(),
        anew_because: None,
    });
    let mut asks = changed(TaskState::Verifying, Trigger::ConflictToSolve);
    asks.resumes = true;
    asks.retry = Some(Retry {
        prompt: Some("solve it, and sort them".to_owned()),
        agent: "fake".to_owned(),
        interactive: false,
        fix: vec![Fault::BaseConflict {
            base: "main".to_owned(),
        }],
    });
    for (heard, left) in [
        (None, vec![]),
        (Some(unheard(None)), vec!["sort them"]),
        (Some(unheard(Some("trust the hooks"))), vec![]),
    ] {
        let mut events = vec![
            Event::TaskCreated(created("nook/1")),
            step(TaskState::Preparing, Trigger::PreparationSucceeded),
            step(TaskState::Running, Trigger::AgentSucceeded),
            Event::PromptAdded(PromptAdded {
                prompt: "sort them".to_owned(),
            }),
            Event::StateChanged(asks.clone()),
            told.clone(),
            Event::AgentStarted(AgentStarted { pgid: 7 }),
        ];
        events.extend(heard.clone());
        events.push(step(TaskState::Running, Trigger::SolvingFailed));
        let undelivered = history(events).undelivered;
        assert_eq!(undelivered.prompts(), left, "{heard:?}");
    }
}

#[test]
fn a_merge_that_the_branch_has_without_being_solved_is_not_offered_again() {
    let conflict = UpdateConflict {
        base: Some("main".into()),
        left_in: Some("c0ffee".to_owned()),
        ..sample_conflict()
    };
    let created = Event::TaskCreated(created("nook/1"));
    let conflicted = Event::UpdateConflicted(Box::new(conflict));
    assert_eq!(history(vec![created, conflicted]).offered, []);
}

#[test]
fn what_was_put_in_a_worktree_is_forgotten_when_it_is_removed() {
    let copied = CopiedFile {
        path: PathBuf::from(".env"),
        sha256: "5ec7e7".to_owned(),
    };
    let mut events = vec![Event::WorktreePrepared(WorktreePrepared {
        copied: vec![copied],
        ..WorktreePrepared::default()
    })];
    assert!(history(events.clone()).placed.is_some());
    events.push(Event::StateChanged(changed(
        TaskState::Failed,
        Trigger::Drop,
    )));
    assert!(history(events).placed.is_none());
}

#[test]
fn the_work_of_an_agent_can_be_in_a_worktree_until_that_is_removed() {
    let mut events = Vec::new();
    for (from, trigger, has_run) in [
        (TaskState::Preparing, Trigger::PreparationFailed, false),
        (TaskState::Preparing, Trigger::PreparationSucceeded, true),
        (TaskState::Running, Trigger::AgentFailed, true),
        (TaskState::Preparing, Trigger::PreparationFailed, true),
        (TaskState::Preparing, Trigger::PreparationSucceeded, true),
        (TaskState::Error, Trigger::Drop, false),
    ] {
        events.push(Event::StateChanged(changed(from, trigger)));
        let history = history(events.clone());
        assert_eq!(history.has_run_here, has_run, "{from} {trigger}");
    }
}

#[test]
fn a_worktree_is_recorded_until_a_drop_and_its_base_stays() {
    let step = |from, trigger| {
        Event::StateChanged(StateChanged::new(from, trigger, "why".to_owned()).unwrap())
    };
    let made = || {
        Event::WorktreeCreated(WorktreeCreated {
            base_commit: "ba5e".to_owned(),
            contains: Vec::new(),
            from_github: None,
            base: None,
        })
    };
    let events = [
        (Event::TaskCreated(created("nook/1")), false, false),
        (made(), true, true),
        (
            step(TaskState::Preparing, Trigger::PreparationFailed),
            true,
            true,
        ),
        (step(TaskState::Error, Trigger::Drop), false, true),
        (step(TaskState::Dropped, Trigger::Retry), false, true),
        (made(), true, true),
    ];
    let mut so_far = Vec::new();
    for (event, has_one, has_base) in events {
        so_far.push(event);
        let history = History::read(recorded(so_far.clone()));
        assert_eq!(history.has_recorded_worktree(), has_one);
        assert_eq!(history.base_commit.is_some(), has_base);
    }
}

/// #607: "tokens of each run and of the task", with what it was started for.
#[test]
fn each_run_has_the_tokens_of_every_agent_that_started_in_it() {
    let started = || Event::AgentStarted(AgentStarted { pgid: 7 });
    let told = |count| {
        let total = Amount::exactly(count);
        let tokens = Tokens {
            total,
            ..Tokens::UNKNOWN
        };
        Event::TokensUsed(TokensUsed { tokens })
    };
    let totals = |events: &[Event]| -> Vec<_> {
        let runs = history(events.to_vec()).agent_runs;
        let total = |run: AgentReport| (run.purpose, run.tokens.map(|tokens| tokens.total));
        runs.into_iter().map(total).collect()
    };
    let mut events = vec![Event::TaskCreated(created("nook/1"))];
    assert_eq!(totals(&events), [(Purpose::First, None)]);
    events.push(started());
    let unknown = Some(Amount::UNKNOWN);
    assert_eq!(totals(&events), [(Purpose::First, unknown)]);
    events.push(told(5));
    assert_eq!(
        totals(&events),
        [(Purpose::First, Some(Amount::exactly(5)))]
    );
    // Its conversation was gone, so another agent started in the same run.
    events.push(started());
    assert_eq!(
        totals(&events),
        [(Purpose::First, Some(Amount::at_least(5)))]
    );
    events.push(told(7));
    events.push(again(TaskState::Failed, Trigger::Retry, None));
    let first = (Purpose::First, Some(Amount::exactly(12)));
    assert_eq!(totals(&events), [first, (Purpose::Retry, None)]);
}

/// #607: what a run was started for stands next to its tokens, and a new conversation costs others
/// than one that goes on.
#[test]
fn a_resumed_run_that_had_to_begin_a_new_conversation_says_so() {
    let prompted = |anew_because: Option<&str>| {
        Event::AgentPrompted(AgentPrompted {
            agent: "plain".to_owned(),
            prompt: "go on".to_owned(),
            anew_because: anew_because.map(str::to_owned),
        })
    };
    let resumed = again(TaskState::Failed, Trigger::Resume, None);
    let Event::StateChanged(resumed) = resumed else {
        panic!("{resumed:?}");
    };
    let mut events = vec![
        Event::TaskCreated(created("nook/1")),
        Event::StateChanged(resumed.resuming(true, true)),
        prompted(None),
    ];
    let last = |events: &[Event]| {
        let last = history(events.to_vec()).agent_runs.pop().unwrap();
        (last.purpose, last.resumed)
    };
    assert_eq!(last(&events), (Purpose::Resume, true));
    let left = ConversationLeft {
        reason: "it is gone".to_owned(),
    };
    events.push(Event::ConversationLeft(left));
    events.push(prompted(Some("it is gone")));
    assert_eq!(last(&events), (Purpose::Retry, false));
}

/// Otherwise the next daemon counts them a second time.
#[test]
fn the_agent_that_started_last_is_counted_once_and_with_its_own_conversations() {
    let sessions = |events: &[Event]| {
        let history = history(events.to_vec());
        let to_count = history.to_count()?.iter();
        Some(to_count.map(|it| it.session.clone()).collect::<Vec<_>>())
    };
    let mut events = vec![Event::TaskCreated(created("nook/1")), said("one")];
    assert_eq!(sessions(&events), None);
    events.push(Event::AgentStarted(AgentStarted { pgid: 7 }));
    // It names the same one again once it knows the file.
    events.extend([said("one"), said("two")]);
    assert_eq!(sessions(&events).unwrap(), ["one", "two"]);
    let tokens = Tokens::UNKNOWN;
    events.push(Event::TokensUsed(TokensUsed { tokens }));
    assert_eq!(sessions(&events), None);
    events.push(again(TaskState::Failed, Trigger::Retry, None));
    events.push(Event::AgentStarted(AgentStarted { pgid: 7 }));
    assert_eq!(sessions(&events).unwrap(), [""; 0]);

    // The next agent of the same run has nothing to do with the conversation that is gone.
    events.push(said("gone"));
    events.push(Event::TokensUsed(TokensUsed { tokens }));
    events.push(Event::ConversationLeft(ConversationLeft {
        reason: "test".to_owned(),
    }));
    events.push(Event::AgentStarted(AgentStarted { pgid: 7 }));
    events.push(said("new"));
    assert_eq!(sessions(&events).unwrap(), ["new"]);
}

#[test]
fn work_is_unfinished_from_the_end_of_an_agent_that_was_told_until_one_says_that_it_is_done() {
    use TaskState::{Error, NeedsReview, Preparing, Running, Verifying};
    let told = || Event::EndAnnounced(EndAnnounced {});
    let done = || Event::DoneSaid(DoneSaid {});
    let by = |trigger| step(Running, trigger);
    let ends = || by(Trigger::AgentSucceeded);
    let goes_on = || {
        [
            step(Verifying, Trigger::WorkUnfinished),
            again(Error, Trigger::Resume, None),
            step(Preparing, Trigger::PreparationSucceeded),
        ]
    };
    let unfinished = |more: &[Vec<Event>]| {
        let events = [runs()].into_iter().chain(more.iter().cloned()).flatten();
        history(events.collect()).unfinished
    };
    let approved = Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict: Verdict::Approved { reason: None },
    };
    let approved = StateChanged::decided(NeedsReview, approved).unwrap();
    let solves = || step(Verifying, Trigger::ConflictToSolve);
    for (more, expected) in [
        (vec![vec![ends()]], None),
        (vec![vec![told()]], None),
        (vec![vec![told(), ends()]], Some(1)),
        (vec![vec![told(), done(), ends()]], None),
        (vec![vec![told(), done(), by(Trigger::AgentFailed)]], None),
        (
            vec![vec![
                told(),
                ends(),
                solves(),
                told(),
                by(Trigger::AgentFailed),
            ]],
            Some(1),
        ),
        (
            vec![vec![ends(), solves(), told(), by(Trigger::DaemonCrashed)]],
            None,
        ),
        (vec![vec![told(), ends()], goes_on().into()], Some(1)),
        (
            vec![vec![told(), ends()], goes_on().into(), vec![ends()]],
            Some(1),
        ),
        (
            vec![vec![told(), ends()], goes_on().into(), vec![told(), ends()]],
            Some(2),
        ),
        (
            vec![vec![told(), ends()], goes_on().into(), vec![done(), ends()]],
            None,
        ),
        // An agent that only solves a conflict neither begins nor ends it.
        (vec![vec![ends(), solves(), told(), ends()]], None),
        (vec![vec![told(), ends(), solves(), ends()]], Some(1)),
        (
            vec![vec![
                told(),
                ends(),
                step(Verifying, Trigger::SignalsFound),
                Event::StateChanged(approved),
            ]],
            None,
        ),
    ] {
        assert_eq!(unfinished(&more), expected, "{more:?}");
    }
    for end in [
        Trigger::AgentFailed,
        Trigger::AgentTimedOut,
        Trigger::Interrupted,
        Trigger::DaemonCrashed,
    ] {
        let ended = vec![told(), by(end)];
        assert_eq!(unfinished(&[ended]), Some(1), "{end}");
    }
}

#[test]
fn the_settings_that_counted_are_those_of_the_last_run() {
    let config = |settings_from| {
        let sample = sample_config();
        Event::ConfigRecorded(ConfigRecorded {
            settings_from,
            ..sample
        })
    };
    let from = SettingsFrom::GitHub {
        branch: "main".to_owned(),
        newer: 2,
    };
    let (github, same) = (config(Some(from.clone())), config(None));
    let events = [&same, &github].map(Clone::clone).to_vec();
    assert_eq!(history(events).settings_from(), Some(&from));
    assert_eq!(history(vec![github, same]).settings_from(), None);
}
