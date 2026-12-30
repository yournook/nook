//! What the history of a task shows for each event. They protect
//! `docs/task-history.md#what-the-entries-say`.

use std::time::{Duration, UNIX_EPOCH};

use nook_agent::ReachedLimit;

use super::{By, Entry, MOST, Reader, Timeline, What};
use crate::by_hand::samples::sample_by_hand;
use crate::cause::SmallStep;
use crate::check::event::samples::sample_result;
use crate::config::event::samples::sample_config;
use crate::config::{Failure, OnFail, RetryRule};
use crate::earlier::event::samples::{sample_base_conflict, sample_built_on};
use crate::event::{
    AgentPrompted, AgentStarted, AgentUnheard, CheckOutcome, CheckResult, CommitRecorded,
    ConfigRecorded, ConversationLeft, Decider, Decision, Event, HeardOfRefs, PromptAdded,
    RecordedEvent, RefChange, RefsChanged, Rescheduled, ResumeDeclined, Retry, RetryTakenOver,
    StartFailed, StateChanged, TakenConversation, Unused, Update, Verdict,
};
use crate::fix::Fault;
use crate::issue::Issue;
use crate::lead::event::ByLead;
use crate::lead::event::samples::{sample_acted, sample_by_lead};
use crate::limit::GateLimit;
use crate::limit_wait::LimitStep;
use crate::next_start::StartReason;
use crate::protocol::samples::fix::sample_faults;
use crate::protocol::samples::issue::sample_issue;
use crate::pull_request::closing::samples::sample_retry;
use crate::queue::Priority;
use crate::resume::ask;
use crate::start::event::samples::sample_conflict;
use crate::store::fixture::{change, created};
use crate::task::event::samples::sample_limit;
use crate::task::{TaskId, TaskState};
use crate::transition::{Trigger, transitions};

/// The first prompt of the task.
const FIRST: &str = "add a table";

/// The history of a task that can be retried twice, one event after the other. Each event comes a
/// minute after the one before.
struct Told {
    reader: Reader,
    seq: u64,
}

impl Told {
    fn new() -> Self {
        let mut told = Self {
            reader: Reader::new(),
            seq: 0,
        };
        let mut task = created("nook/1");
        task.prompt = Some(FIRST.to_owned());
        told.take(Event::TaskCreated(task));
        told.take(Event::ConfigRecorded(ConfigRecorded {
            retry: RetryRule {
                max: 2,
                wait: Duration::from_mins(1),
                on: vec![Failure::Check, Failure::Agent],
            },
            ..sample_config()
        }));
        told
    }

    /// One whose last checks had these results, and ended with this trigger.
    fn checked(results: &[CheckResult], trigger: Trigger) -> Self {
        let mut told = Self::new();
        told.run();
        told.check(results, trigger);
        told
    }

    fn take(&mut self, event: Event) {
        self.seq += 1;
        self.reader.take(&RecordedEvent {
            seq: self.seq,
            task: TaskId::new(1).unwrap(),
            recorded_at: UNIX_EPOCH + Duration::from_mins(self.seq),
            event,
        });
    }

    fn state(&self) -> TaskState {
        self.reader.task.as_ref().unwrap().state
    }

    fn change(&self, trigger: Trigger, reason: &str) -> StateChanged {
        StateChanged::new(self.state(), trigger, reason.to_owned()).unwrap()
    }

    fn fire(&mut self, trigger: Trigger, reason: &str) {
        self.changes(self.change(trigger, reason));
    }

    fn changes(&mut self, change: StateChanged) {
        self.take(Event::StateChanged(change));
    }

    fn prompted(&mut self, prompt: &str) {
        self.take(Event::AgentPrompted(AgentPrompted {
            agent: "fake".to_owned(),
            prompt: prompt.to_owned(),
            anew_because: None,
        }));
    }

    /// The text for an agent that is to begin a new conversation. Nobody is asked about it anymore.
    fn prompted_anew(&mut self, prompt: &str) {
        self.take(Event::AgentPrompted(AgentPrompted {
            agent: "fake".to_owned(),
            prompt: prompt.to_owned(),
            anew_because: Some(ask("its conversation is gone".to_owned())),
        }));
    }

    fn started(&mut self) {
        self.take(Event::AgentStarted(AgentStarted { pgid: 7 }));
    }

    /// A task that is Preparing comes to its checks, with an agent that gets a text.
    fn run(&mut self) {
        self.fire(Trigger::PreparationSucceeded, "ready");
        self.prompted("some text");
        self.started();
        self.fire(Trigger::AgentSucceeded, "the agent is done");
    }

    fn check(&mut self, results: &[CheckResult], trigger: Trigger) {
        for result in results {
            self.take(Event::CheckResult(result.clone()));
        }
        self.fire(trigger, "the recorded reason");
    }

    fn history(self) -> Timeline {
        let in_details = self.reader.history.stops;
        let history = self.reader.finish();
        // The details of the task say it without this history.
        assert_eq!(history.stops, in_details);
        history
    }

    fn shown(self) -> Vec<String> {
        shown(self.history())
    }
}

/// Each entry on a line: the words, who did it, and what the agent was told.
fn shown(history: Timeline) -> Vec<String> {
    let entries = history.entries.into_iter();
    let shown = entries.map(|entry| {
        let by = entry.by.map_or_default(|by| format!(" [{by:?}]"));
        let reason = entry.reason.map_or_default(|it| format!(": {it}"));
        let told = entry.told.map_or_default(|it| format!(" < {it}"));
        format!("{:?}{by}{reason}{told}", entry.what)
    });
    shown.collect()
}

fn result(name: &str, outcome: CheckOutcome, exit_code: Option<i32>) -> CheckResult {
    CheckResult {
        name: name.to_owned(),
        on_fail: OnFail::Fail,
        outcome,
        exit_code,
        timeout: Duration::from_mins(45),
        ..sample_result()
    }
}

fn passed(name: &str) -> CheckResult {
    result(name, CheckOutcome::Passed, Some(0))
}

fn failed(name: &str) -> CheckResult {
    result(name, CheckOutcome::Failed, Some(101))
}

/// The run that a person asks for with `prompt`, as a change of the state has it.
fn retry(prompt: Option<&str>) -> Option<Retry> {
    let retry = Retry {
        prompt: prompt.map(str::to_owned),
        agent: "fake".to_owned(),
        interactive: false,
        fix: Vec::new(),
    };
    retry.into()
}

/// What Nook tells the agent of an automatic retry.
const WITH_LOGS: &str = "You go on.\n\n## Gates that did not pass\n\n- test exited with code 101";

/// The end at a limit after which Nook resumes the task, or not if its end is not known.
fn at_limit(told: &Told, is_known: bool) -> StateChanged {
    let mut limit = sample_limit();
    if !is_known {
        limit = ReachedLimit {
            ends_at: None,
            ..limit
        };
    }
    StateChanged {
        usage_limit: Some(limit),
        limit_step: Some(LimitStep::Waits),
        ..told.change(Trigger::AgentFailed, "usage limit")
    }
}

/// Retried twice, resumed after the limit of its plan, and approved: what #478 is about.
#[test]
fn a_task_that_was_retried_resumed_and_approved_shows_each_step() {
    let mut told = Told::checked(&[passed("fmt"), failed("test")], Trigger::CheckFailed);
    told.changes(StateChanged {
        retry: retry(None),
        resumes: true,
        ..told.change(Trigger::AutoRetry, "nook retried the task by itself")
    });
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted(WITH_LOGS);
    told.started();
    told.fire(Trigger::AgentSucceeded, "the agent is done");
    told.check(&[failed("lint"), failed("test")], Trigger::CheckFailed);
    told.changes(StateChanged {
        retry: retry(None),
        ..told.change(Trigger::AutoRetryAtLimit, "nook retried the task by itself")
    });
    told.fire(Trigger::SlotFreed, "a slot became free");
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted(WITH_LOGS);
    told.started();
    told.changes(at_limit(&told, true));
    told.changes(StateChanged {
        retry: retry(None),
        resumes: true,
        ..told.change(Trigger::ConditionMet, "nook resumed the task by itself")
    });
    told.run();
    told.check(&[passed("lint"), passed("test")], Trigger::SignalsFound);
    told.changes(decided(Verdict::Approved { reason: None }));

    let history = told.reader.finish();
    assert_eq!((history.stops, history.left_out), (3, 0));
    let runs: Vec<_> = history.entries.iter().map(|entry| entry.run).collect();
    assert_eq!(runs, [1, 2, 2, 3, 3, 4, 4, 4]);
    let at = history.entries[0].at.duration_since(UNIX_EPOCH).unwrap();
    assert_eq!(at, Duration::from_mins(9));
    assert_eq!(
        shown(history),
        [
            "Stopped: test: exit code 101",
            "Retried [Nook]: by itself, 1 of 2 < the log of the gate",
            "Stopped: lint: exit code 101, test: exit code 101",
            "Retried [Nook]: by itself, 2 of 2 < the logs of 2 gates",
            "Paused: limit of the plan",
            "WentOn [Nook]: the limit is over",
            "GatesPassed",
            "Approved [User]: by you",
        ]
    );
}

fn decided(verdict: Verdict) -> StateChanged {
    let decision = Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict,
    };
    StateChanged::decided(TaskState::NeedsReview, decision).unwrap()
}

/// How the entry reads that each trigger leaves, from a task that was made ready for it with as few
/// events as possible. Whoever adds a trigger has to say here what the history shows for it.
fn entry_of(from: TaskState, trigger: Trigger) -> Option<What> {
    Some(match trigger {
        // The first start has no entry, and these are the steps of a run or moves in the queue.
        Trigger::Run
        | Trigger::RunAtLimit
        | Trigger::RunWaiting
        | Trigger::DependenciesMet
        | Trigger::DependencyOpen
        | Trigger::SlotFreed
        | Trigger::PreparationSucceeded
        | Trigger::AgentSucceeded
        | Trigger::SolvingFailed
        | Trigger::ResourcesLow => return None,
        Trigger::ConflictToSolve => What::Fixing,
        // From Queued, the disk has room again.
        Trigger::ConditionMet if from == TaskState::Queued => return None,
        Trigger::ConditionMet
        | Trigger::ConditionMetAtLimit
        | Trigger::Retry
        | Trigger::RetryAtLimit
        | Trigger::AutoRetry
        | Trigger::AutoRetryAtLimit
        // Without a fault, which only a real one has.
        | Trigger::Fix
        | Trigger::FixAtLimit => What::Retried,
        Trigger::Resume | Trigger::ResumeAtLimit => What::WentOn,
        Trigger::Talk => What::Talked,
        // An update has an event of its own before it.
        Trigger::Recheck | Trigger::Update | Trigger::ChecksRestarted => What::Rechecked,
        Trigger::ChangesConflict => What::Waits,
        Trigger::Interrupted => What::Paused,
        Trigger::PreparationFailed
        | Trigger::AgentFailed
        | Trigger::AgentTimedOut
        | Trigger::SettingsChanged
        | Trigger::CommitFailed
        | Trigger::CheckFailed
        | Trigger::CheckNotStarted
        | Trigger::DaemonCrashed
        | Trigger::ConversationGone => What::Stopped,
        Trigger::ChecksPassed => What::GatesPassed,
        Trigger::SignalsFound => What::ToReview,
        Trigger::Approve => What::Approved,
        Trigger::Reject => What::Rejected,
        Trigger::NothingChanged | Trigger::NothingFixed => What::AsBefore,
        Trigger::Cancel | Trigger::Clean => What::Cleaned,
        Trigger::Drop => What::Dropped,
        Trigger::Merge => What::Merged,
    })
}

#[test]
fn every_way_to_stop_or_start_a_task_has_its_entry() {
    for (from, trigger, _) in transitions() {
        // The first state is no change of one.
        let Some(from) = from else { continue };
        let mut told = Told::new();
        told.changes(change(TaskState::Preparing, from, "on the way"));
        let before = told.reader.entries.len();
        let reason = "why".to_owned();
        match trigger {
            Trigger::Approve => told.changes(decided(Verdict::Approved { reason: None })),
            Trigger::Reject => told.changes(decided(Verdict::Rejected { reason })),
            _ => told.fire(trigger, &reason),
        }
        let entries = told.history().entries;
        let shown = entries.get(before).map(|entry| entry.what);
        assert_eq!(shown, entry_of(from, trigger), "{trigger} from {from}");
    }
}

#[test]
fn a_gate_that_failed_says_how() {
    let review = CheckResult {
        on_fail: OnFail::Review,
        ..failed("mutants")
    };
    let cases = [
        (vec![failed("test")], "Stopped: test: exit code 101"),
        (
            vec![result("test", CheckOutcome::TimedOut, None)],
            "Stopped: test: did not finish in 45m",
        ),
        (
            vec![result("test", CheckOutcome::Failed, None)],
            "Stopped: test: ended by a signal",
        ),
        // One that only asks for a review did not fail the task.
        (vec![review, failed("e2e")], "Stopped: e2e: exit code 101"),
        (vec![], "Stopped: the recorded reason"),
    ];
    for (results, expected) in cases {
        let told = Told::checked(&results, Trigger::CheckFailed);
        assert_eq!(told.shown(), [expected]);
    }
}

#[test]
fn the_gates_passed_only_if_there_was_one_and_each_did() {
    let review = CheckResult {
        on_fail: OnFail::Review,
        ..failed("mutants")
    };
    let to_review = "ToReview: the recorded reason";
    let signals = Trigger::SignalsFound;
    let cases = [
        (vec![passed("test")], signals, "GatesPassed"),
        (vec![passed("test"), review], signals, to_review),
        (vec![], signals, to_review),
        (vec![passed("test")], Trigger::ChecksPassed, "GatesPassed"),
    ];
    for (results, trigger, expected) in cases {
        assert_eq!(Told::checked(&results, trigger).shown(), [expected]);
    }
}

#[test]
fn a_recheck_forgets_the_results_of_the_checks_before() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    told.fire(Trigger::Recheck, "the user asked for a recheck");
    told.check(&[failed("lint")], Trigger::CheckFailed);
    assert_eq!(
        told.shown(),
        [
            "Stopped: test: exit code 101",
            "Rechecked [User]: by you",
            "Stopped: lint: exit code 101",
        ]
    );
}

#[test]
fn checks_that_a_new_daemon_runs_again_say_so() {
    let mut told = Told::new();
    told.run();
    told.take(Event::CheckResult(failed("test")));
    let why = "daemon stopped unexpectedly, so the checks run again on the same commit (1 of 3)";
    told.fire(Trigger::ChecksRestarted, why);
    told.check(&[passed("test")], Trigger::SignalsFound);
    let restarted = format!("Rechecked [Nook]: {why}");
    assert_eq!(told.shown(), [restarted.as_str(), "GatesPassed"]);
}

#[test]
fn a_recheck_with_more_time_names_the_limits() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    let limit = |name: &str, minutes| GateLimit {
        name: name.to_owned(),
        timeout: Duration::from_mins(minutes),
    };
    told.changes(StateChanged {
        more_time: vec![limit("mutants", 90), limit("e2e", 120)],
        ..told.change(Trigger::Recheck, "the user gave more time")
    });
    assert_eq!(
        told.shown()[1],
        "Rechecked [User]: by you: more time for mutants 90m, e2e 2h"
    );
}

#[test]
fn a_limit_says_if_nook_does_not_resume_the_task() {
    let running = || {
        let mut told = Told::new();
        told.fire(Trigger::PreparationSucceeded, "ready");
        told
    };
    let mut known = running();
    known.changes(at_limit(&known, true));
    known.take(Event::ResumeDeclined(ResumeDeclined {}));
    assert_eq!(
        known.shown(),
        ["Paused: limit of the plan", "NoResume [User]: by you"]
    );

    let mut unknown = running();
    unknown.changes(at_limit(&unknown, false));
    assert_eq!(
        unknown.shown(),
        ["Paused: limit of the plan, no resume by itself: the end of the limit is not known"]
    );

    let mut changed = running();
    changed.take(Event::RefsChanged(RefsChanged {
        changes: vec![RefChange {
            name: "core.hooksPath".to_owned(),
            old: None,
            new: Some("hooks".to_owned()),
        }],
        pulled: Vec::new(),
        heard: HeardOfRefs::NoChange,
    }));
    changed.changes(at_limit(&changed, true));
    assert_eq!(
        changed.shown(),
        ["Paused: limit of the plan, no resume by itself: a protected Git setting changed"]
    );

    // Without a step, nothing waits for the end of the limit, and only the reason says why.
    for (recorded, expected) in [
        (
            "usage limit; could not find out whether Git settings changed: no such file",
            "Paused: limit of the plan; could not find out whether Git settings changed: no such \
             file",
        ),
        (
            "some other words",
            "Paused: limit of the plan; some other words",
        ),
    ] {
        let mut told = running();
        told.changes(StateChanged {
            limit_step: None,
            reason: recorded.to_owned(),
            ..at_limit(&told, true)
        });
        assert_eq!(told.shown(), [expected]);
    }
    // Nook stopped the agent as it always does, and resumes the task.
    let mut waits = running();
    waits.changes(StateChanged {
        reason: "usage limit; nook stopped the agent and what it still ran".to_owned(),
        ..at_limit(&waits, true)
    });
    assert_eq!(waits.shown(), ["Paused: limit of the plan"]);
}

#[test]
fn the_last_of_the_starts_after_a_limit_says_that_nook_gives_up() {
    let mut told = Told::new();
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.changes(at_limit(&told, true));
    for _ in 0..3 {
        told.changes(StateChanged {
            limit_step: Some(LimitStep::Over),
            retry: retry(None),
            ..told.change(Trigger::ConditionMet, "the limit is over")
        });
        told.changes(StateChanged {
            limit_step: Some(LimitStep::StillWaits),
            ..told.change(Trigger::PreparationFailed, "the setup failed")
        });
    }
    let shown = told.shown();
    assert_eq!(shown[4], "Stopped: the setup failed");
    let last = "Stopped: the setup failed, no resume by itself: it got no further in 3 starts";
    assert_eq!(shown[6], last);
}

#[test]
fn a_run_that_ended_before_the_user_could_stop_it_says_both() {
    let running = || {
        let mut told = Told::new();
        told.fire(Trigger::PreparationSucceeded, "ready");
        told
    };
    let mut at_the_limit = running();
    let mut end = at_limit(&at_the_limit, true);
    end.stop_by_user();
    at_the_limit.changes(end);
    assert_eq!(
        at_the_limit.shown(),
        ["Paused: limit of the plan, and you stopped it"]
    );

    let mut crashed = running();
    let mut end = crashed.change(Trigger::AgentFailed, "exited with code 1");
    end.stop_by_user();
    crashed.changes(end);
    assert_eq!(
        crashed.shown(),
        ["Stopped: exited with code 1, and you stopped it"]
    );

    // What the next daemon found after that is not lost.
    let mut left = running();
    let mut end = left.change(Trigger::AgentFailed, "exited with code 1");
    end.stop_by_user();
    end.reason.push_str("; the index is locked");
    left.changes(end);
    assert_eq!(
        left.shown(),
        ["Stopped: exited with code 1; the index is locked, and you stopped it"]
    );

    let mut gate = Told::new();
    gate.run();
    gate.take(Event::CheckResult(failed("test")));
    let mut end = gate.change(Trigger::CheckFailed, "\"test\" exited with code 101");
    end.stop_by_user();
    gate.changes(end);
    assert_eq!(
        gate.shown(),
        ["Stopped: test: exit code 101, and you stopped it"]
    );

    // One gate failed, and the user stopped the task while the next one ran.
    let stop = "the check \"e2e\" was interrupted by the user; process 7 still runs";
    let mut next = Told::new();
    next.run();
    next.check(&[failed("test")], Trigger::CheckFailed);
    next.fire(Trigger::Recheck, "again");
    next.take(Event::CheckResult(failed("lint")));
    next.fire(Trigger::Interrupted, stop);
    assert_eq!(
        next.shown()[2],
        "Stopped: lint: exit code 101, and you stopped it; process 7 still runs"
    );
    let mut fine = Told::new();
    fine.run();
    fine.take(Event::CheckResult(passed("lint")));
    fine.fire(Trigger::Interrupted, stop);
    assert_eq!(
        fine.shown(),
        ["Paused [User]: by you; process 7 still runs"]
    );
    // What else ended the gates is why it stopped.
    let mut other = Told::new();
    other.run();
    other.take(Event::CheckResult(failed("lint")));
    other.fire(Trigger::CheckNotStarted, "\"e2e\" did not start");
    assert_eq!(other.shown(), ["Stopped: \"e2e\" did not start"]);
    // The gate that failed before the retry has nothing to do with this stop.
    let mut later = retried(None);
    later.fire(
        Trigger::Interrupted,
        "the agent was interrupted by the user",
    );
    assert_eq!(later.shown()[2], "Paused [User]: by you");

    for (recorded, expected) in [
        (
            "the agent was interrupted by the user",
            "Paused [User]: by you",
        ),
        (
            "the agent was interrupted by the user; process 7 still runs",
            "Paused [User]: by you; process 7 still runs",
        ),
        (
            "some other words",
            "Paused [User]: by you: some other words",
        ),
    ] {
        let mut stopped = running();
        stopped.fire(Trigger::Interrupted, recorded);
        assert_eq!(stopped.shown(), [expected]);
    }

    // An agent can print the same words, and nobody stopped anything.
    let mut said = running();
    said.fire(Trigger::AgentFailed, "it failed; the user stopped the task");
    assert_eq!(
        said.shown(),
        ["Stopped: it failed; the user stopped the task"]
    );
}

#[test]
fn a_start_says_who_wanted_it() {
    let stopped = || Told::checked(&[failed("test")], Trigger::CheckFailed);
    let started = |change: StateChanged| {
        let mut told = stopped();
        told.changes(change);
        told.shown().remove(1)
    };
    let new = |trigger| stopped().change(trigger, "the recorded reason");

    let fix = retry(Some("fix it")).map(|retry| Retry {
        fix: sample_faults()[..2].to_vec(),
        ..retry
    });
    let mut limit_over = new(Trigger::Retry);
    limit_over.limit_step = Some(LimitStep::Over);
    let cases = [
        (new(Trigger::Retry), "Retried [User]: by you"),
        (new(Trigger::ResumeAtLimit), "WentOn [User]: by you"),
        (new(Trigger::Talk), "Talked [User]: by you"),
        (
            StateChanged {
                retry: fix.clone(),
                ..new(Trigger::Fix)
            },
            "Fixing [User]: by you: gate did not pass: lint, conflict with the last changes of \
             task 5 and task 6",
        ),
        (
            StateChanged {
                retry: fix,
                rule: Some(Box::new(sample_retry(None))),
                ..new(Trigger::Fix)
            },
            "Retried [Comment]: the recorded reason",
        ),
        (
            limit_over,
            "Retried [Nook]: the limit is over, in a new conversation",
        ),
    ];
    for (change, expected) in cases {
        assert_eq!(started(change), expected);
    }
}

/// #644: the history says that Nook asked the agent, why, and what came of it.
#[test]
fn a_conflict_before_the_gates_shows_that_nook_asked_the_agent_and_what_came_of_it() {
    let commit = || {
        Event::CommitRecorded(CommitRecorded {
            commit: "c0ffee".to_owned(),
            created: true,
        })
    };
    let conflict = || Event::UpdateConflicted(Box::new(sample_base_conflict()));
    let ended = |is_solved: bool, trigger, reason: &str| {
        let mut told = Told::new();
        told.run();
        // What the first agent made says nothing about a conflict.
        told.take(commit());
        told.take(conflict());
        let mut asked = told.change(Trigger::ConflictToSolve, "main conflicts, so it is asked");
        asked.retry = retry(Some("solve it")).map(|retry| Retry {
            fix: vec![Fault::BaseConflict {
                base: "main".to_owned(),
            }],
            ..retry
        });
        asked.resumes = true;
        told.changes(asked);
        told.prompted("solve it");
        told.started();
        told.fire(trigger, reason);
        if is_solved {
            told.take(Event::ChangesTaken(sample_built_on()));
        }
        told.take(commit());
        told.check(&[passed("test")], Trigger::ChecksPassed);
        told.shown()
    };
    let asked = "Fixing [Nook]: main conflicts, so it is asked";
    assert_eq!(
        ended(true, Trigger::AgentSucceeded, "it is done"),
        [asked, "Solved", "GatesPassed"]
    );
    assert_eq!(
        ended(false, Trigger::SolvingFailed, "exit code 1"),
        [
            asked,
            "NotSolved: exit code 1: the last changes of main conflict in src/lib.rs",
            "GatesPassed"
        ]
    );
}

/// Protects `docs/lead.md#small-things`.
#[test]
fn a_step_of_a_lead_says_so_with_its_number_and_the_next_start_does_not() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    let retries = Some(SmallStep::Retry);
    // To leave it to the person starts nothing, and says nothing about who does.
    for step in [retries, None, retries, None] {
        told.take(Event::LeadActed(Box::new(sample_acted(step, told.seq))));
        told.fire(Trigger::Retry, "the recorded reason");
        told.run();
        told.check(&[failed("test")], Trigger::CheckFailed);
    }

    let stopped = "Stopped: test: exit code 101";
    let expected = [
        stopped,
        "Retried [Lead]: by the lead, 1 of 2: the lint gate failed",
        stopped,
        "Retried [User]: by you",
        stopped,
        "Retried [Lead]: by the lead, 2 of 2: the lint gate failed",
        stopped,
        "Retried [User]: by you",
        stopped,
    ];
    assert_eq!(told.shown(), expected);
}

#[test]
fn an_update_has_its_recorded_reason_and_the_next_recheck_does_not() {
    let mut told = Told::checked(&[passed("test")], Trigger::ChecksPassed);
    told.take(Event::UpdatePrepared(Box::new(Update {
        commit: "c0ffee".to_owned(),
        built_on: sample_built_on(),
        merged: "m3r6e".to_owned(),
        base: None,
    })));
    told.fire(Trigger::Update, "task 1 was merged");
    told.check(&[failed("test")], Trigger::CheckFailed);
    told.fire(Trigger::Recheck, "the user asked for a recheck");
    let shown = told.shown();
    assert_eq!(shown[1], "Updated: task 1 was merged");
    assert_eq!(shown[3], "Rechecked [User]: by you");
}

/// Nook does that in each run that changed something, so it says nothing about why one began.
#[test]
fn a_run_that_takes_the_base_branch_in_is_no_update() {
    let mut told = Told::new();
    told.run();
    let takes_in = |told: &mut Told| {
        told.take(Event::UpdatePrepared(Box::new(Update {
            commit: "c0ffee".to_owned(),
            built_on: sample_built_on(),
            merged: "m3r6e".to_owned(),
            base: Some("main".into()),
        })));
    };
    takes_in(&mut told);
    told.fire(Trigger::ChecksRestarted, "on the merge with main");
    told.check(&[failed("test")], Trigger::CheckFailed);
    told.fire(Trigger::Retry, "the user asked for a retry");
    told.run();
    takes_in(&mut told);
    told.check(&[failed("test")], Trigger::CheckFailed);
    told.fire(Trigger::Recheck, "the user asked for a recheck");

    let shown = told.shown();
    let failed = "Stopped: test: exit code 101";
    let expected = [
        "Rechecked [Nook]: on the merge with main",
        failed,
        "Retried [User]: by you",
        failed,
        "Rechecked [User]: by you",
    ];
    assert_eq!(shown, expected);
}

#[test]
fn a_retry_that_a_person_takes_over_is_theirs() {
    let cases = [
        (false, None, "Retried [User]: by you"),
        // All is as Nook had planned, so its agent goes on.
        (true, None, "WentOn [User]: by you"),
        (
            true,
            Some(TakenConversation::OrAsk),
            "WentOn [User]: by you",
        ),
        (
            true,
            Some(TakenConversation::Gone),
            "Retried [User]: by you",
        ),
    ];
    for (resumes, conversation, expected) in cases {
        let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
        told.changes(StateChanged {
            retry: retry(None),
            resumes,
            ..told.change(Trigger::AutoRetryAtLimit, "nook retried the task by itself")
        });
        told.reader.miss("note_left", UNIX_EPOCH, "not valid");
        told.take(Event::RetryTakenOver(RetryTakenOver { conversation }));
        let minutes = told.seq;
        let history = told.history();
        // In the order of time, and not where Nook had planned it.
        assert_eq!(history.entries.len(), 3);
        assert_eq!(history.entries[1].what, What::Unreadable);
        let entry = &history.entries[2];
        assert_eq!(entry.at, UNIX_EPOCH + Duration::from_mins(minutes));
        let reason = entry.reason.as_deref().unwrap();
        let shown = format!("{:?} [{:?}]: {reason}", entry.what, entry.by.unwrap());
        assert_eq!(shown, expected);
    }
}

#[test]
fn another_agent_does_not_go_on_in_the_conversation() {
    let after_another_agent = |change: fn(StateChanged) -> StateChanged, agent: Option<&str>| {
        let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
        told.changes(change(told.change(Trigger::ResumeAtLimit, "why")));
        told.take(Event::Rescheduled(Rescheduled {
            priority: Priority::Normal,
            after: Vec::new(),
            sets_priority: false,
            agent: agent.map(str::to_owned),
        }));
        told.shown().remove(1)
    };
    let by_user = |change: StateChanged| StateChanged {
        retry: retry(None),
        resumes: true,
        ..change
    };
    let by_nook = |change: StateChanged| StateChanged {
        retry: retry(None),
        resumes: true,
        limit_step: Some(LimitStep::Over),
        ..change
    };
    let other = Some("other");
    let expected = "Retried [User]: by you";
    assert_eq!(after_another_agent(by_user, other), expected);
    let expected = "Retried [Nook]: the limit is over, in a new conversation";
    assert_eq!(after_another_agent(by_nook, other), expected);
    let expected = "WentOn [Nook]: the limit is over";
    assert_eq!(after_another_agent(by_nook, None), expected);
    // An automatic retry is one with any agent.
    let auto = |change: StateChanged| StateChanged {
        retry: retry(None),
        auto_retry: true,
        ..change
    };
    let expected = "Retried [Nook]: by itself, 1 of 2";
    assert_eq!(after_another_agent(auto, other), expected);
}

#[test]
fn a_run_that_changed_nothing_is_no_stop() {
    let failed_once = || Told::checked(&[failed("test")], Trigger::CheckFailed);
    let back = |told: &Told, reason: &str, unused| StateChanged {
        back_from: Some(TaskState::Verifying),
        unused,
        ..change(told.state(), TaskState::Failed, reason)
    };
    for (unused, expected) in [
        (None, "AsBefore: nothing changed"),
        (Some(Unused::DidNothing), "AsBefore: nothing changed"),
        (Some(Unused::NotStarted), "AsBefore: it did not start"),
    ] {
        let mut told = failed_once();
        told.fire(Trigger::Talk, "the user started a conversation");
        told.changes(back(&told, "it did not start", unused));
        let history = told.history();
        assert_eq!(history.stops, 1);
        let last = history.entries.last().unwrap();
        let reason = last.reason.as_deref().unwrap();
        assert_eq!(format!("{:?}: {reason}", last.what), expected);
    }

    // Here the reason is of this run, and no earlier stop comes back.
    let mut told = Told::checked(&[passed("test")], Trigger::ChecksPassed);
    told.fire(Trigger::Talk, "the user started a conversation");
    let why = "nothing changed in the conversation: there is no such program";
    told.fire(Trigger::NothingChanged, why);
    assert_eq!(told.shown()[2], format!("AsBefore: {why}"));

    // Nobody drops a dropped task once more.
    let mut told = failed_once();
    told.fire(Trigger::Drop, "dropped by the user");
    told.fire(Trigger::Retry, "the user asked for a retry");
    told.fire(Trigger::PreparationSucceeded, "ready");
    let dropped = change(TaskState::Failed, TaskState::Dropped, "dropped by the user");
    told.changes(StateChanged::back_to(dropped));
    let shown = told.shown();
    assert_eq!(shown[1], "Dropped: dropped by the user");
    assert_eq!(shown[3], "AsBefore: nothing changed");
}

#[test]
fn a_conversation_that_is_gone_stops_the_task_with_its_reason() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    told.fire(Trigger::Resume, "the user resumed the task");
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.fire(Trigger::ConversationGone, "its conversation is gone");
    // Not the gate that had failed before.
    assert_eq!(told.shown()[2], "Stopped: its conversation is gone");
}

#[test]
fn a_retry_that_gives_way_to_the_commits_of_a_person_says_so() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    let stop = told.change(Trigger::AutoRetry, "why");
    told.changes(stop);
    let task = told.reader.task.as_ref().unwrap();
    let mut failed = change(TaskState::Verifying, TaskState::Failed, "the gate failed");
    failed.back_from = Some(TaskState::Verifying);
    failed.from = task.state;
    told.changes(failed);
    let expected = "AsBefore: not started, because the branch has changed or cannot be read";
    assert_eq!(told.shown()[2], expected);
}

#[test]
fn a_recheck_names_the_commits_that_it_takes_over_and_the_next_one_does_not() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    let taken = sample_by_hand();
    let expected = format!("Rechecked [User]: by you: {}", taken.describe());
    told.take(Event::CommitsTaken(Box::new(taken)));
    told.fire(Trigger::Recheck, "why");
    told.check(&[failed("test")], Trigger::CheckFailed);
    told.fire(Trigger::Recheck, "why");
    let shown = told.shown();
    assert_eq!(shown[1], expected);
    assert_eq!(shown[3], "Rechecked [User]: by you");
}

#[test]
fn a_recheck_with_more_time_names_the_commits_too() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    let taken = sample_by_hand();
    let commits = taken.describe();
    told.take(Event::CommitsTaken(Box::new(taken)));
    let mut recheck = told.change(Trigger::Recheck, "why");
    recheck.more_time = vec![GateLimit {
        name: "test".to_owned(),
        timeout: Duration::from_mins(90),
    }];
    told.changes(recheck);
    let shown = told.shown()[1].clone();
    assert!(shown.contains(&commits), "{shown}");
    assert!(shown.contains("more time for test"), "{shown}");
}

#[test]
fn a_decision_has_its_reason() {
    let reviewed = || Told::checked(&[], Trigger::SignalsFound);
    let reason = || "read it".to_owned();
    let cases = [
        (
            Verdict::Approved {
                reason: Some(reason()),
            },
            "Approved [User]: by you: read it",
        ),
        (
            Verdict::Approved { reason: None },
            "Approved [User]: by you",
        ),
        (
            Verdict::Rejected { reason: reason() },
            "Rejected [User]: by you: read it",
        ),
    ];
    for (verdict, expected) in cases {
        let mut told = reviewed();
        told.changes(decided(verdict));
        assert_eq!(told.shown()[1], expected);
    }
}

#[test]
fn a_start_that_did_not_come_about_says_why() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    told.take(Event::StartFailed(StartFailed {
        why: StartReason::AutoRetry,
        detail: "the worktree is gone".to_owned(),
    }));
    assert_eq!(told.shown()[1], "NoStart [Nook]: the worktree is gone");
}

#[test]
fn a_task_whose_earlier_tasks_conflict_waits_until_that_is_solved() {
    let mut told = Told::new();
    told.fire(Trigger::ChangesConflict, "the changes conflict");
    told.take(Event::StartConflicted(sample_conflict()));
    told.fire(Trigger::DependenciesMet, "task 1 has another commit");
    // Without a conflict, that is only a move in the queue.
    told.fire(Trigger::DependencyOpen, "task 1 runs again");
    told.fire(Trigger::DependenciesMet, "task 1 is done");
    assert_eq!(
        told.shown(),
        [
            "Waits: the changes conflict",
            "WentOn: task 1 has another commit"
        ]
    );
}

/// The task was retried by the user with `prompt`, and its agent is about to get a text.
fn retried(prompt: Option<&str>) -> Told {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    told.changes(StateChanged {
        retry: retry(prompt),
        ..told.change(Trigger::Retry, "the user asked for a retry")
    });
    told.fire(Trigger::PreparationSucceeded, "ready");
    told
}

/// What the agents of the runs after the first one were told, by [`Told::shown`].
fn told_in(told: Told) -> Vec<Option<String>> {
    let entries = told.history().entries.into_iter();
    let starts = entries.filter(|entry| entry.what.sign() == '↻');
    starts.map(|entry| entry.told).collect()
}

fn some(texts: &[&str]) -> Vec<Option<String>> {
    texts.iter().map(|text| Some((*text).to_owned())).collect()
}

#[test]
fn an_agent_was_told_what_the_user_wrote_once_it_runs() {
    for (prompt, expected) in [
        (
            "keep \u{1b}[31mthe\u{1b}[0m\n\n old name",
            "keep the old name",
        ),
        (FIRST, "the first prompt"),
    ] {
        let mut told = retried(Some(prompt));
        told.prompted(prompt);
        assert_eq!(told.reader.entries[1].told, None);
        told.started();
        assert_eq!(told_in(told), some(&[expected]));
    }
    // An agent that was started without a text got none.
    let mut told = retried(Some("rename it"));
    told.started();
    assert_eq!(told_in(told), [None]);
    let mut told = retried(None);
    told.prompted("");
    told.started();
    assert_eq!(told_in(told), [None]);
}

#[test]
fn what_an_agent_got_is_not_told_once_more() {
    let mut told = retried(Some("rename it"));
    told.prompted("rename it");
    told.started();
    told.fire(Trigger::AgentTimedOut, "it ran out of time");
    told.changes(StateChanged {
        retry: retry(Some("test it")),
        ..told.change(Trigger::Retry, "the user asked for a retry")
    });
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted("rename it and test it");
    told.started();
    assert_eq!(told_in(told), some(&["rename it", "test it"]));
}

#[test]
fn an_automatic_retry_has_no_count_if_the_settings_cannot_be_read() {
    let mut told = Told {
        reader: Reader::new(),
        seq: 0,
    };
    told.take(Event::TaskCreated(created("nook/1")));
    told.reader
        .miss("config_recorded", UNIX_EPOCH, "event 2 is not valid");
    told.fire(Trigger::PreparationFailed, "the setup failed");
    told.fire(Trigger::AutoRetry, "nook retried the task by itself");
    let shown = told.shown();
    assert_eq!(
        shown[0],
        "Unreadable: config_recorded: event 2 is not valid"
    );
    assert_eq!(shown[2], "Retried [Nook]: by itself");
}

#[test]
fn what_no_agent_got_is_told_to_the_next_one() {
    let mut told = retried(Some("rename it"));
    told.fire(Trigger::DaemonCrashed, "daemon stopped unexpectedly");
    // The same text once more is no second one.
    told.changes(StateChanged {
        retry: retry(Some("rename it")),
        ..told.change(Trigger::Resume, "the user resumed the task")
    });
    told.take(Event::PromptAdded(PromptAdded {
        prompt: "and test it".to_owned(),
    }));
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted("go on");
    told.started();
    let expected = [None, Some("rename it; and test it".to_owned())];
    assert_eq!(told_in(told), expected);
}

#[test]
fn an_agent_that_never_worked_was_told_nothing() {
    let ends: [fn(&Told) -> StateChanged; 3] = [
        |told| told.change(Trigger::ConversationGone, "gone"),
        |told| StateChanged {
            agent_in_doubt: true,
            ..told.change(Trigger::DaemonCrashed, "daemon stopped unexpectedly")
        },
        |told| StateChanged {
            unused: Some(Unused::DidNothing),
            failure: Some(Failure::Agent),
            ..told.change(Trigger::AgentFailed, "exited with code 1")
        },
    ];
    for end in ends {
        let mut told = retried(Some("rename it"));
        told.prompted("rename it");
        told.started();
        told.changes(end(&told));
        assert_eq!(told_twice(told), [None, Some("rename it".to_owned())]);
    }

    // It was never heard, and did not do its work.
    let mut told = retried(Some("rename it"));
    told.prompted("rename it");
    told.started();
    told.take(Event::AgentUnheard(AgentUnheard {
        agent: "An Agent".to_owned(),
        advice: None,
    }));
    told.fire(Trigger::AgentFailed, "exited with code 1");
    assert_eq!(told_twice(told), [None, Some("rename it".to_owned())]);

    // Nor did it get the logs of the gates.
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    told.fire(Trigger::AutoRetry, "nook retried the task by itself");
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted(WITH_LOGS);
    told.started();
    told.changes(StateChanged {
        agent_in_doubt: true,
        ..told.change(Trigger::DaemonCrashed, "daemon stopped unexpectedly")
    });
    assert_eq!(told_in(told), [None]);

    // Its command never ran.
    let mut told = retried(Some("rename it"));
    told.prompted("rename it");
    told.fire(Trigger::AgentFailed, "there is no such program");
    assert_eq!(told_twice(told), [None, Some("rename it".to_owned())]);

    // Nor did anybody say a word in the conversation.
    let mut told = retried(Some("rename it"));
    told.fire(Trigger::DaemonCrashed, "daemon stopped unexpectedly");
    let stop = change(TaskState::Running, TaskState::Error, "it crashed");
    told.changes(StateChanged {
        retry: retry(Some("rename it")),
        ..told.change(Trigger::Talk, "the user started a conversation")
    });
    told.prompted("rename it");
    told.started();
    told.changes(StateChanged::back_to(stop));
    let expected = [None, None, Some("rename it".to_owned())];
    assert_eq!(told_twice(told), expected);
}

/// What the agents were told after one more retry, for which the user wrote the same.
fn told_twice(mut told: Told) -> Vec<Option<String>> {
    told.changes(StateChanged {
        retry: retry(Some("rename it")),
        ..told.change(Trigger::Retry, "the user asked for a retry")
    });
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted("rename it");
    told.started();
    told_in(told)
}

#[test]
fn an_agent_that_did_its_work_keeps_what_it_was_told() {
    // The daemon is killed while the gates run, and the agent had told nothing.
    let mut told = retried(Some("rename it"));
    told.prompted("rename it");
    told.started();
    told.fire(Trigger::AgentSucceeded, "done");
    told.changes(StateChanged {
        agent_in_doubt: true,
        ..told.change(Trigger::DaemonCrashed, "daemon stopped unexpectedly")
    });
    assert_eq!(told_in(told), some(&["rename it"]));

    // The setup of the next run fails, which says nothing about this one.
    let mut told = retried(Some("rename it"));
    told.prompted("rename it");
    told.started();
    told.fire(Trigger::AgentTimedOut, "it ran out of time");
    told.fire(Trigger::Retry, "the user asked for a retry");
    told.fire(Trigger::PreparationFailed, "the setup failed");
    assert_eq!(told_in(told), [Some("rename it".to_owned()), None]);
}

#[test]
fn a_retry_with_the_first_prompt_alone_is_not_told_the_rest() {
    let mut told = retried(Some("rename it"));
    told.fire(Trigger::DaemonCrashed, "daemon stopped unexpectedly");
    let again = |told: &mut Told, change: StateChanged| {
        told.changes(change);
        told.fire(Trigger::PreparationSucceeded, "ready");
        told.prompted("text");
        told.started();
        told.fire(Trigger::AgentTimedOut, "it ran out of time");
    };
    let first = StateChanged {
        retry: retry(Some(FIRST)),
        ..told.change(Trigger::Retry, "the user asked for a retry")
    };
    again(&mut told, first);
    let resumed = StateChanged {
        retry: retry(Some(FIRST)),
        resumes: true,
        ..told.change(Trigger::Resume, "the user resumed the task")
    };
    again(&mut told, resumed);
    let texts = [
        None,
        Some("the first prompt".to_owned()),
        Some("rename it; the first prompt".to_owned()),
    ];
    assert_eq!(told_in(told), texts);
}

#[test]
fn a_first_prompt_that_no_agent_got_is_told_once_when_it_is_asked_for_again() {
    let mut told = Told::new();
    told.fire(Trigger::PreparationFailed, "the setup failed");
    told.changes(StateChanged {
        retry: retry(Some(FIRST)),
        ..told.change(Trigger::Retry, "the user asked for a retry")
    });
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted(FIRST);
    told.started();
    assert_eq!(told_in(told), some(&["the first prompt"]));
}

#[test]
fn a_text_that_was_written_twice_is_told_once() {
    let mut told = retried(Some("rename it"));
    for prompt in ["test it", "rename it"] {
        told.fire(Trigger::DaemonCrashed, "daemon stopped unexpectedly");
        told.changes(StateChanged {
            retry: retry(Some(prompt)),
            ..told.change(Trigger::Retry, "the user asked for a retry")
        });
        told.fire(Trigger::PreparationSucceeded, "ready");
    }
    told.prompted("text");
    told.started();
    let expected = Some("test it; rename it".to_owned());
    assert_eq!(told_in(told), [None, None, expected]);
}

#[test]
fn a_comment_is_told_only_in_the_run_that_it_started() {
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    told.changes(StateChanged {
        retry: retry(Some("what Nook made of it")).map(|retry| Retry {
            fix: sample_faults(),
            ..retry
        }),
        rule: Some(Box::new(sample_retry(Some("keep the old name")))),
        ..told.change(Trigger::Fix, "why")
    });
    told.fire(Trigger::PreparationFailed, "the setup failed");
    let expected = [None, Some("rename it".to_owned())];
    assert_eq!(told_twice(told), expected);
}

#[test]
fn an_agent_that_begins_anew_in_the_same_run_is_told_it_instead() {
    let mut told = retried(Some("rename it"));
    told.prompted("rename it");
    told.started();
    told.take(Event::ConversationLeft(ConversationLeft {
        reason: "its conversation is gone".to_owned(),
    }));
    // Whether another one begins is not known yet: something else can go wrong first.
    assert_eq!(told.reader.entries.len(), 2);
    assert_eq!(told.reader.entries[1].told, None);
    told.prompted_anew("everything and rename it");
    assert_eq!(told.reader.entries.len(), 2);
    told.started();
    told.fire(Trigger::AgentSucceeded, "done");
    assert_eq!(
        told.shown()[1..],
        [
            "Retried [User]: by you",
            "BeganAnew [Nook]: its conversation is gone < rename it"
        ]
    );

    // It did not start, and the agent of the next run has a conversation of its own.
    let mut told = retried(Some("rename it"));
    told.prompted_anew("everything and rename it");
    told.fire(Trigger::AgentFailed, "there is no such program");
    told.fire(Trigger::Retry, "the user asked for a retry");
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.started();
    assert_eq!(
        told.shown()[1..],
        [
            "Retried [User]: by you",
            "Stopped: there is no such program",
            "Retried [User]: by you"
        ]
    );
}

#[test]
fn an_agent_did_not_get_a_text_if_what_says_so_cannot_be_read() {
    let resumed = || {
        let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
        told.changes(StateChanged {
            retry: retry(None),
            resumes: true,
            ..told.change(Trigger::Resume, "the user resumed the task")
        });
        told.fire(Trigger::PreparationSucceeded, "ready");
        told.prompted(WITH_LOGS);
        told.started();
        told
    };
    let miss = |told: &mut Told, kind| told.reader.miss(kind, UNIX_EPOCH, "not valid");
    // The text of an agent that began anew.
    let mut told = resumed();
    told.take(Event::ConversationLeft(ConversationLeft {
        reason: "its conversation is gone".to_owned(),
    }));
    miss(&mut told, "agent_prompted");
    told.started();
    assert_eq!(told_in(told), [None]);

    let mut told = resumed();
    miss(&mut told, "agent_unheard");
    assert_eq!(told.reader.entries[1].told, None);
    told.fire(Trigger::AgentFailed, "exited with code 1");
    assert_eq!(told_in(told), [None]);

    // What is known for good stays.
    let mut told = resumed();
    told.fire(Trigger::AgentSucceeded, "done");
    miss(&mut told, "note_left");
    assert_eq!(told_in(told), some(&["the log of the gate"]));
}

#[test]
fn a_conversation_that_did_not_begin_says_so_also_if_the_gates_run() {
    let ended = |unused| {
        let mut told = Told::checked(&[passed("test")], Trigger::ChecksPassed);
        told.fire(Trigger::Talk, "the user started a conversation");
        let end = told.change(Trigger::AgentSucceeded, "there is no such program");
        told.changes(end.with_unused(unused));
        told.check(&[passed("test")], Trigger::SignalsFound);
        told.shown().split_off(2)
    };
    let no_start = "NoStart: there is no such program";
    assert_eq!(ended(Some(Unused::NotStarted)), [no_start, "GatesPassed"]);
    assert_eq!(ended(Some(Unused::DidNothing)), ["GatesPassed"]);
}

#[test]
fn what_nook_wrote_is_not_shown_as_a_text_of_the_user() {
    let told_after = |change: fn(StateChanged) -> StateChanged, trigger| {
        let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
        told.changes(change(told.change(trigger, "why")));
        if told.state() == TaskState::Preparing {
            told.fire(Trigger::PreparationSucceeded, "ready");
        }
        told.prompted("whatever Nook made of it");
        told.started();
        told_in(told)
    };
    // A conversation has the last text again, which can be the first prompt.
    let talk = |change: StateChanged| StateChanged {
        retry: retry(Some(FIRST)),
        ..change
    };
    assert_eq!(told_after(talk, Trigger::Talk), [None]);
    let by_nook = |change: StateChanged| StateChanged {
        retry: retry(None),
        ..change
    };
    assert_eq!(told_after(by_nook, Trigger::AutoRetry), [None]);
    let fix = |change: StateChanged| StateChanged {
        retry: retry(Some("some text")).map(|retry| Retry {
            fix: sample_faults(),
            ..retry
        }),
        ..change
    };
    assert_eq!(told_after(fix, Trigger::Fix), [None]);
    // Only what the comment says is from a person.
    let comment = |change: StateChanged| StateChanged {
        retry: retry(Some("some text")).map(|retry| Retry {
            fix: sample_faults(),
            ..retry
        }),
        rule: Some(Box::new(sample_retry(Some("keep the old name")))),
        ..change
    };
    assert_eq!(
        told_after(comment, Trigger::Fix),
        some(&["keep the old name"])
    );
}

#[test]
fn what_the_user_took_out_of_the_text_of_a_fix_was_not_told() {
    for (is_fix, text, expected) in [
        (true, "Fix the gate.", None),
        (true, "Fix the gate.\n\nrename it", Some("rename it")),
        // Any other text is not shown to the user before.
        (false, "Go on.", Some("rename it")),
    ] {
        let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
        told.take(Event::PromptAdded(PromptAdded {
            prompt: "rename it\n".to_owned(),
        }));
        let asked = retry(Some(text)).map(|retry| Retry {
            fix: if is_fix { sample_faults() } else { Vec::new() },
            ..retry
        });
        let trigger = if is_fix {
            Trigger::Fix
        } else {
            Trigger::Resume
        };
        told.changes(StateChanged {
            retry: asked,
            ..told.change(trigger, "why")
        });
        told.fire(Trigger::PreparationSucceeded, "ready");
        told.prompted(text);
        told.started();
        let shown = told_in(told).remove(0);
        let has = |part| {
            shown
                .as_deref()
                .is_some_and(|told: &str| told.contains(part))
        };
        assert_eq!(has("rename it"), expected.is_some(), "{shown:?}");
    }
}

#[test]
fn only_nook_tells_an_agent_the_logs_of_gates() {
    let told_with = |results: &[CheckResult], trigger, prompt: &str| {
        let mut told = Told::checked(results, Trigger::CheckFailed);
        told.fire(trigger, "why");
        told.fire(Trigger::PreparationSucceeded, "ready");
        told.prompted(prompt);
        told.started();
        told_in(told)
    };
    let one = [failed("test")];
    let logs = some(&["the log of the gate"]);
    assert_eq!(told_with(&one, Trigger::AutoRetry, WITH_LOGS), logs);
    assert_eq!(told_with(&one, Trigger::AutoRetry, "go on"), [None]);
    // A person can write such a heading, also for a later run of Nook.
    assert_eq!(told_with(&one, Trigger::Retry, WITH_LOGS), [None]);
    let passed = [passed("test")];
    assert_eq!(told_with(&passed, Trigger::AutoRetry, WITH_LOGS), [None]);
}

#[test]
fn an_agent_that_goes_on_or_talks_is_told_why_the_task_stopped() {
    let rejected = "You go on.\n\n## Why the user rejected it\n\nuse a table\n";
    let told_with = |trigger, resumes, prompt: &str| {
        let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
        told.changes(StateChanged {
            retry: retry(None),
            resumes,
            ..told.change(trigger, "why")
        });
        if told.state() == TaskState::Preparing {
            told.fire(Trigger::PreparationSucceeded, "ready");
        }
        told.prompted(prompt);
        told.started();
        told_in(told)
    };
    let logs = some(&["the log of the gate"]);
    assert_eq!(told_with(Trigger::Resume, true, WITH_LOGS), logs);
    assert_eq!(told_with(Trigger::Talk, false, WITH_LOGS), logs);
    let why = some(&["why you rejected it"]);
    assert_eq!(told_with(Trigger::Resume, true, rejected), why);
    assert_eq!(told_with(Trigger::Retry, false, rejected), [None]);

    // The user wrote that heading, so nothing says that Nook did too.
    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    told.take(Event::PromptAdded(PromptAdded {
        prompt: "## Why the user rejected it\n\nuse a table".to_owned(),
    }));
    told.fire(Trigger::AutoRetry, "nook retried the task by itself");
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted(rejected);
    told.started();
    let text = "## Why the user rejected it use a table";
    assert_eq!(told_in(told), some(&[text]));
}

#[test]
fn an_event_that_cannot_be_read_spoils_only_its_own_entry() {
    let mut told = Told::new();
    told.run();
    let at = UNIX_EPOCH;
    told.reader
        .miss("state_changed", at, "event 9 is not valid");
    told.fire(Trigger::Retry, "the user asked for a retry");
    told.reader.miss("note_left", at, "event 11 is not valid");
    told.run();
    told.take(Event::CheckResult(passed("fmt")));
    told.reader
        .miss("check_result", at, "event 15 is not valid");
    told.take(Event::CheckResult(passed("test")));
    told.fire(Trigger::SignalsFound, "\"lint\" exited with code 1");
    let history = told.history();
    // Whether the task stopped with the first one is not known.
    assert_eq!(history.stops, 0);
    assert_eq!(
        shown(history),
        [
            "Unreadable: the reason is not known: event 9 is not valid",
            "Retried [User]: by you",
            "Unreadable: note_left: event 11 is not valid",
            "Unreadable: check_result: event 15 is not valid",
            // Nobody knows whether every gate passed.
            "ToReview: \"lint\" exited with code 1",
        ]
    );
}

#[test]
fn a_change_that_cannot_be_read_does_not_mix_two_runs() {
    // The checks of the second run began with it, and nobody knows whether these are all.
    let mut told = Told::checked(&[passed("test")], Trigger::SignalsFound);
    let again = change(TaskState::NeedsReview, TaskState::Preparing, "again");
    told.changes(again);
    told.reader.miss("state_changed", UNIX_EPOCH, "not valid");
    told.take(Event::CheckResult(passed("test")));
    let end = change(
        TaskState::Verifying,
        TaskState::NeedsReview,
        "it deleted a test",
    );
    told.changes(end);
    assert_eq!(told.shown()[3], "ToReview: it deleted a test");

    // The second start is lost, so the first one did not get what the agent after it did.
    let mut told = retried(Some("rename it"));
    told.fire(Trigger::DaemonCrashed, "daemon stopped unexpectedly");
    told.reader.miss("state_changed", UNIX_EPOCH, "not valid");
    told.prompted("rename it");
    told.started();
    assert_eq!(told_in(told), [None]);
}

#[test]
fn the_kind_of_an_event_that_cannot_be_read_still_counts() {
    let mut told = Told::checked(&[passed("test")], Trigger::ChecksPassed);
    told.reader.miss("update_prepared", UNIX_EPOCH, "not valid");
    told.fire(Trigger::Update, "task 1 was merged");
    assert_eq!(told.shown()[2], "Updated: task 1 was merged");

    let mut told = Told::checked(&[failed("test")], Trigger::CheckFailed);
    told.fire(Trigger::AutoRetryAtLimit, "nook retried the task by itself");
    told.reader
        .miss("retry_taken_over", UNIX_EPOCH, "not valid");
    assert_eq!(told.shown()[1], "Retried [User]: by you");

    // Without the task there is nothing to say.
    let mut reader = Reader::new();
    reader.miss("task_created", UNIX_EPOCH, "not valid");
    assert_eq!(reader.finish(), Timeline::default());
}

#[test]
fn the_logs_of_gates_whose_results_cannot_be_read_are_not_counted() {
    let mut told = Told::new();
    told.run();
    told.reader.miss("check_result", UNIX_EPOCH, "not valid");
    told.check(&[], Trigger::CheckFailed);
    told.fire(Trigger::AutoRetry, "nook retried the task by itself");
    told.fire(Trigger::PreparationSucceeded, "ready");
    told.prompted(WITH_LOGS);
    told.started();
    assert_eq!(told_in(told), some(&["the logs of the gates"]));
}

#[test]
fn a_long_history_keeps_its_end_and_says_what_is_left_out() {
    let stop_and_go = |times: usize| {
        let mut told = Told::new();
        for _ in 0..times {
            told.fire(Trigger::PreparationFailed, "the setup failed");
            told.fire(Trigger::Retry, "the user asked for a retry");
        }
        told.history()
    };
    let whole = stop_and_go(MOST / 2);
    assert_eq!((whole.entries.len(), whole.left_out), (200, 0));
    let cut = stop_and_go(MOST / 2 + 1);
    assert_eq!((cut.entries.len(), cut.left_out, cut.stops), (200, 2, 101));
    assert_eq!(cut.entries[0].what, What::Stopped);
    assert_eq!(cut.entries.last().unwrap().run, 102);
}

#[test]
fn a_long_text_is_shortened() {
    let mut told = retried(Some(&"é".repeat(201)));
    told.prompted("text");
    told.started();
    told.fire(Trigger::AgentFailed, &"é".repeat(501));
    let entries = told.history().entries;
    let told = entries[1].told.as_deref().unwrap();
    assert_eq!(told, "é".repeat(200) + "…");
    let reason = entries[2].reason.as_deref().unwrap();
    assert_eq!(reason, "é".repeat(500) + "…");
}

/// Only what nobody has asked for needs a reason.
/// docs/task-history.md#what-the-entries-say
#[test]
fn a_task_that_a_lead_added_by_itself_says_so_first_with_its_reason() {
    let first = |by_itself, reason: Option<&str>, issue| {
        let mut told = Told {
            reader: Reader::new(),
            seq: 0,
        };
        let mut task = created("nook/1");
        task.issue = issue;
        task.by_lead = Some(Box::new(ByLead {
            by_itself,
            reason: reason.map(str::to_owned),
            ..sample_by_lead()
        }));
        told.take(Event::TaskCreated(task));
        let Timeline { stops, entries, .. } = told.reader.finish();
        assert_eq!(stops, 0);
        let said = |it: Entry| (it.run, it.what, it.by, it.reason.unwrap());
        entries.into_iter().map(said).collect::<Vec<_>>()
    };
    let issue = Issue {
        number: 52,
        ..sample_issue()
    };
    let expected = |reason: &str| [(1, What::Added, Some(By::Lead), reason.to_owned())];
    let why = Some("Nothing\nblocks it.");
    assert_eq!(
        first(true, why, Some(issue.clone())),
        expected("by the lead, from #52: Nothing blocks it.")
    );
    assert_eq!(first(true, None, None), expected("by the lead"));
    assert_eq!(first(false, why, Some(issue)), []);
}

/// The words and the signs were agreed on in #478, and the terminal UI shows the same ones.
#[test]
fn each_entry_has_its_sign_and_word() {
    let cases = [
        (What::Added, "+ added"),
        (What::Stopped, "✗ stopped"),
        (What::Paused, "‖ stopped"),
        (What::Unreadable, "? unreadable"),
        (What::Retried, "↻ retried"),
        (What::WentOn, "↻ went on"),
        (What::Fixing, "↻ fixing"),
        (What::Solved, "✓ solved"),
        (What::NotSolved, "! not solved"),
        (What::Talked, "↻ talked"),
        (What::Rechecked, "↻ rechecked"),
        (What::Updated, "↻ updated"),
        (What::BeganAnew, "↻ began anew"),
        (What::AsBefore, "= as before"),
        (What::Waits, "‖ waits"),
        (What::GatesPassed, "✓ gates passed"),
        (What::ToReview, "! to review"),
        (What::Approved, "✓ approved"),
        (What::Rejected, "✗ rejected"),
        (What::NoStart, "✗ no start"),
        (What::NoResume, "‖ no resume"),
        (What::Merged, "✓ merged"),
        (What::Dropped, "✗ dropped"),
        (What::Cleaned, "✓ cleaned"),
    ];
    for (what, expected) in cases {
        assert_eq!(format!("{} {}", what.sign(), what.word()), expected);
    }
}
