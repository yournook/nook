use std::path::PathBuf;
use std::slice;

use nook_agent::{Adapter, Kind, Sandbox};
use nook_shell::{Rule, Rules};

use super::{History, OperationsSource, Readiness};
use crate::agent::event::AgentExtended;
use crate::agent::event::samples::sample_extended;
use crate::check::event::samples::sample_result;
use crate::config::Agent;
use crate::config::event::samples::sample_config;
use crate::earlier::event::samples::{sample_built_on, sample_conflict};
use crate::earlier::event::{BuiltOn, Update, UpdateConflict};
use crate::event::{
    AgentPrompted, AgentStarted, AgentUnheard, CheckOutcome, CheckResult, CommitRecorded,
    CopiedFile, Decider, Decision, Event, OperationRefused, ProcessGroupStarted, PromptAdded,
    PullRequest, Rescheduled, Retry, RetryTakenOver, SessionReported, StateChanged,
    TakenConversation, TaskCreated, Unused, Verdict, WorktreeCreated, WorktreePrepared,
};
use crate::fix::Fault;
use crate::limit_wait::LimitStep;
use crate::note::event::samples::sample_note;
use crate::operation::{Operation, Refusal};
use crate::queue::Priority;
use crate::reach::event::samples::{sample_changed, sample_repos};
use crate::reach::{RepoChanged, ReposCompared};
use crate::recovery::event::Leader;
use crate::status::LAST_REFUSED;
use crate::store::fixture::{created, recorded};
use crate::task::{TaskId, TaskState};
use crate::transition::{Trigger, transitions};

fn history(events: Vec<Event>) -> History {
    History::read(recorded(events))
}

fn changed(from: TaskState, trigger: Trigger) -> StateChanged {
    StateChanged::new(from, trigger, "test".to_owned()).unwrap()
}

/// The end of the check `name`. No exit code means that a signal killed it.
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
    ProcessGroupStarted::new(leader, "a boot".to_owned(), None)
}

/// After a while, the ID of the group of an earlier run can be that of another program, which
/// nobody may stop or wait for. A task whose step could not be stopped is an Error.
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

/// Whatever the run before a conversation left can still run after that, if nothing happened in
/// it.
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
        // Something happened in this one.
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
    // Nook or the check itself ended these.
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
    // The user asked for this one.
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
        // The reason of the change says all of it.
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

        // The checks begin again after all that.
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

/// The branch can turn out to have any of them in a later run, but only the run that
/// prepared an update brings it in.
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

/// A person merges the commit that GitHub shows, and never the one that Nook made on top of it.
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
    // The last one counts if the branch has both.
    assert_eq!(offered("made", Some("main")), ["c0de", "made"].map(at));
    assert_eq!(offered("c0de", Some("main")), [at("c0de")]);
    // An earlier task can have more than that.
    assert_eq!(offered("made", None), [at("made")]);
}

/// The branch can be at any of them if a run was cut short, and only Nook made them.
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
        // Somebody asked for this one.
        prepared("two", None),
        prepared("three", Some("main")),
    ];
    assert_eq!(history(events.clone()).base_merges, ["one", "three"]);
    events.push(Event::ChangesTaken(sample_built_on()));
    assert_eq!(history(events).base_merges, [""; 0]);
}

/// The details name the tasks next to the commit.
#[test]
fn the_start_and_the_tasks_that_it_has_change_together() {
    let created = Event::WorktreeCreated(WorktreeCreated {
        base_commit: "ba5e".to_owned(),
        contains: vec![TaskId::new(5).unwrap()],
        from_github: None,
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

/// The proofs in `formal/` take this for granted, because the transition table does not
/// say it. `docs/task-model.md#the-rules-of-a-single-task` does.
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

/// The proofs take this for granted too. Protects `docs/task-model.md#tasks-that-run-again`,
/// "A resumed Passed task gives up its verdict."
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

/// A run that begins with `trigger`, in which the user writes `prompt`.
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
        // The agent of the retry has not started, so the one before is still the last.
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
        // The checks run after it, because of something else or because something happened.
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
        // Nobody knows whether it began.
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
    // What the user decided about the conversation, whether the run is still one that goes on in it,
    // and whether they are asked if it is gone when the agent starts.
    for (conversation, goes_on, asks) in [
        (None, true, false),
        (Some(TakenConversation::OrAsk), true, true),
        (Some(TakenConversation::Gone), false, false),
    ] {
        let taken_over = Event::RetryTakenOver(RetryTakenOver { conversation });
        let taken_over = history([events(None), vec![taken_over]].concat());
        assert_eq!(taken_over.began_again(), [""; 0], "it is a run of the user");
        assert_eq!(taken_over.goes_on_in().is_some(), goes_on);
        assert_eq!(taken_over.agent_runs[1].resumed, goes_on);
        assert_eq!(taken_over.asks_if_gone(), asks);
    }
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
        // No agent runs in it.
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

/// A kind of agent that cannot tell what it does.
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
    // Another kind in the settings for a recheck says nothing about the agent before it.
    let recheck = changed(TaskState::Failed, Trigger::Recheck);
    events.push(Event::StateChanged(recheck));
    events.push(Event::ConfigRecorded(sample_config()));
    assert_eq!(sources(&events), expected);

    // A conversation starts at once, and its settings are recorded then.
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

    // Its checks begin again in the same run, and the settings are recorded for them.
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
        // It is known by its command.
        (None, "claude", true),
        (kind("opencode"), "opencode", true),
        (None, "wrapper", false),
    ] {
        let expected = has_one.then(|| "default".to_owned());
        assert_eq!(named(kind, command), expected, "{kind:?} {command}");
    }
}

#[test]
fn each_run_has_the_repositories_and_arguments_that_its_agent_got_last() {
    let first = sample_repos();
    let mut anew = sample_repos();
    anew.given.clear();
    let created = TaskCreated {
        agent: Some("claude".to_owned()),
        ..created("nook/1")
    };
    let history = history(vec![
        Event::TaskCreated(created),
        Event::ReposGiven(first.clone()),
        again(TaskState::Error, Trigger::Retry, None),
        Event::ReposGiven(first.clone()),
        Event::ReposGiven(anew.clone()),
        Event::AgentExtended(sample_extended()),
        again(TaskState::Error, Trigger::Retry, None),
    ]);
    let got = { history.agent_runs.into_iter() }.map(|run| (run.repositories, run.added));
    assert_eq!(
        got.collect::<Vec<_>>(),
        [
            (Some(first), AgentExtended::default()),
            (Some(anew), sample_extended()),
            (None, AgentExtended::default()),
        ]
    );
}

fn step(from: TaskState, trigger: Trigger) -> Event {
    Event::StateChanged(changed(from, trigger))
}

/// A task whose agent runs and can read other repositories.
fn reads_others() -> Vec<Event> {
    let created = TaskCreated {
        agent: Some("claude".to_owned()),
        ..created("nook/1")
    };
    vec![
        Event::TaskCreated(created),
        step(TaskState::Preparing, Trigger::PreparationSucceeded),
        Event::ReposGiven(sample_repos()),
        started(7),
    ]
}

fn started(pgid: u32) -> Event {
    Event::ProcessGroupStarted(group(pgid))
}

fn compared(changed: Vec<RepoChanged>) -> Event {
    Event::ReposCompared(ReposCompared { changed })
}

#[test]
fn what_changed_in_another_repository_is_kept_until_a_person_decides() {
    use TaskState::{Error, Failed, NeedsReview, Preparing, Running, Verifying};
    let runs = |events: &[Event]| -> Vec<u32> {
        let found = history(events.to_vec()).others_changed;
        found.into_iter().map(|(run, _)| run).collect()
    };
    let mut events = reads_others();
    events.push(compared(sample_changed()));
    assert_eq!(runs(&events), [1, 1]);
    // Nobody has seen it yet, whatever happens to the task by itself.
    events.extend([
        step(Running, Trigger::AgentFailed),
        again(Error, Trigger::Retry, None),
        step(Preparing, Trigger::PreparationSucceeded),
        Event::ReposGiven(sample_repos()),
        started(8),
        compared(sample_changed()[..1].to_vec()),
        step(Running, Trigger::AgentSucceeded),
        step(Verifying, Trigger::CheckFailed),
        step(Failed, Trigger::Recheck),
        step(Verifying, Trigger::SignalsFound),
    ]);
    assert_eq!(runs(&events), [1, 1, 2]);

    // Nor does a person decide with any of these, after which the checks look at it again.
    let runs_again = |trigger, compared: Event, ends: StateChanged| {
        vec![
            again(NeedsReview, trigger, None),
            step(Preparing, Trigger::PreparationSucceeded),
            Event::ReposGiven(sample_repos()),
            started(9),
            compared,
            Event::StateChanged(ends),
        ]
    };
    let found = || changed(Verifying, Trigger::SignalsFound);
    let nothing_happened = StateChanged::back_to(found());
    let worked = || changed(Running, Trigger::AgentSucceeded);
    let recheck = || vec![step(NeedsReview, Trigger::Recheck)];
    let nothing = || compared(Vec::new());
    for (ways, more) in [
        (recheck(), vec![]),
        (runs_again(Trigger::Update, nothing(), worked()), vec![]),
        (runs_again(Trigger::Fix, nothing(), worked()), vec![]),
        (
            runs_again(Trigger::Talk, nothing(), nothing_happened),
            recheck(),
        ),
    ] {
        let mut then = events.clone();
        then.extend(ways.clone());
        then.extend(more);
        assert_eq!(runs(&then), [1, 1, 2], "{ways:?}");
        then.push(Event::StateChanged(found()));
        assert_eq!(runs(&then), [1, 1, 2], "{ways:?}");
    }

    for (trigger, verdict) in [
        (Trigger::Approve, Verdict::Approved { reason: None }),
        (
            Trigger::Reject,
            Verdict::Rejected {
                reason: "no".to_owned(),
            },
        ),
    ] {
        let mut then = events.clone();
        then.push(Event::StateChanged(StateChanged {
            decision: Some(Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict,
            }),
            ..changed(NeedsReview, trigger)
        }));
        assert_eq!(runs(&then), Vec::<u32>::new(), "{trigger}");
        // What the runs found stays to be read.
        let kept: Vec<_> = { history(then).agent_runs.into_iter() }
            .filter_map(|run| run.repositories_changed)
            .collect();
        let expected = [sample_changed(), sample_changed()[..1].to_vec()];
        assert_eq!(kept, expected, "{trigger}");
    }
}

/// Whoever rejected the task did not know what came after that. A conversation without a word brings
/// the rejection back, and is none.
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
    let mut events = reads_others();
    events.extend([
        note(),
        unheard(),
        compared(sample_changed()),
        step(Running, Trigger::AgentSucceeded),
        step(Verifying, Trigger::SignalsFound),
        Event::StateChanged(StateChanged::decided(NeedsReview, rejected.clone()).unwrap()),
        // The user resumes the task.
        again(Failed, Trigger::Resume, None),
        step(Preparing, Trigger::PreparationSucceeded),
        Event::ReposGiven(sample_repos()),
        started(8),
        note(),
        unheard(),
        compared(sample_changed()[..1].to_vec()),
        step(Running, Trigger::ConversationGone),
        again(Failed, Trigger::Talk, None),
    ]);
    let kept = |events: &[Event]| {
        let history = history(events.to_vec());
        let changed: Vec<_> = history.others_changed.iter().map(|it| it.0).collect();
        let notes: Vec<_> = history.unread_notes.iter().map(|it| it.0).collect();
        let unheard: Vec<_> = history.unheard.iter().map(|it| it.0).collect();
        [changed, notes, unheard]
    };
    let of_run_2 = || [vec![2], vec![2], vec![2]];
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
    assert_eq!(kept(&events), [const { Vec::<u32>::new() }; 3]);
}

#[test]
fn a_repository_that_nobody_compared_after_the_agent_is_not_known_to_be_as_it_was() {
    let unknown = RepoChanged::unknown(
        sample_repos().given.remove(0),
        "it was not compared after the agent had ended".to_owned(),
    );
    let after = |more: &[Event]| {
        let mut events = reads_others();
        events.extend_from_slice(more);
        let history = history(events);
        let reported = history.agent_runs[0].repositories_changed.clone();
        let changed = history.others_changed.into_iter();
        let changed: Vec<_> = changed.map(|(_, repo)| repo).collect();
        assert_eq!(reported.clone().unwrap_or_default(), changed);
        (history.uncompared, reported)
    };
    let given = sample_repos().given;
    assert_eq!(after(&[]), (given.clone(), None));
    let crashed = step(TaskState::Running, Trigger::DaemonCrashed);
    assert_eq!(
        after(slice::from_ref(&crashed)),
        (vec![], Some(vec![unknown.clone()]))
    );
    assert_eq!(
        after(&[compared(vec![]), crashed.clone()]),
        (vec![], Some(vec![]))
    );

    // One of an agent that started anew in the same run was not compared either.
    let anew = [compared(vec![]), started(8), crashed.clone()];
    assert_eq!(after(&anew), (vec![], Some(vec![unknown])));
    // A check cannot change them for the agent.
    let checks = [
        compared(vec![]),
        step(TaskState::Running, Trigger::AgentSucceeded),
        started(8),
        step(TaskState::Verifying, Trigger::DaemonCrashed),
    ];
    assert_eq!(after(&checks), (vec![], Some(vec![])));
}

#[test]
fn an_agent_that_never_started_has_nothing_to_compare() {
    let mut events = reads_others();
    events.truncate(3);
    events.push(step(TaskState::Running, Trigger::DaemonCrashed));
    let history = history(events);
    assert_eq!(history.others_changed, []);
    assert_eq!(history.agent_runs[0].repositories_changed, None);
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

/// What says that Nook does not ask again is recorded. So another daemon knows it too, and a retry
/// by Nook itself does not ask, but whatever a person begins does.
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
    let over = Event::RetryTakenOver(RetryTakenOver::default());
    for (begins, then, solves, was_asked) in [
        (&not_asked, vec![], false, false),
        (&not_asked, vec![fails(), retry()], false, false),
        (&asked, vec![], true, true),
        // It is still the run in which it was asked, however that ends.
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
        (&asked, vec![fails(), retry(), over], false, false),
        // It solved that one, so what a retry after a gate conflicts with is another one.
        (
            &asked,
            vec![succeeds(), taken(), no_gate(), retry()],
            false,
            false,
        ),
        // It took in newer changes of an earlier task, and the base branch still conflicts.
        (
            &asked,
            vec![succeeds(), taken(), conflict(false), no_gate(), retry()],
            false,
            true,
        ),
        // The branch has the merge, but not solved.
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

/// The start of before is no newer one.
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
        // Another preparation, which was cut short.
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
