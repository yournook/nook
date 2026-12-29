use std::time::{Duration, UNIX_EPOCH};

use super::{AutoRetryReport, Failure, RetryRule};
use crate::by_hand::samples::sample_by_hand;
use crate::cause::small::SmallStep;
use crate::check::event::samples::sample_result;
use crate::config::OnFail;
use crate::config::event::samples::sample_config;
use crate::event::{
    CheckOutcome, CheckResult, ConfigRecorded, Event, HeardOfRefs, RefChange, RefsChanged,
    StateChanged,
};
use crate::lead::event::samples::sample_acted;
use crate::next_start::{NextStart, StartReason};
use crate::store::fixture::{created, recorded};
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

/// The events of a task that can be retried `max` times.
struct Told(Vec<Event>);

impl Told {
    fn new(max: u32) -> Self {
        let mut told = Self(vec![Event::TaskCreated(created("nook/1"))]);
        told.configure(RetryRule {
            max,
            wait: Duration::from_secs(60),
            on: vec![Failure::Check, Failure::Agent],
        });
        told
    }

    fn configure(&mut self, retry: RetryRule) {
        self.0.push(Event::ConfigRecorded(ConfigRecorded {
            retry,
            ..sample_config()
        }));
    }

    fn task(&self) -> Task {
        let events = recorded(self.0.clone());
        { events.iter() }.fold(None, Task::after).unwrap()
    }

    fn fire(&mut self, trigger: Trigger) {
        self.end(trigger, None);
    }

    fn end(&mut self, trigger: Trigger, failure: Option<Failure>) {
        let change = StateChanged::new(self.task().state, trigger, "test".to_owned()).unwrap();
        let failure = failure.or(change.failure);
        self.0
            .push(Event::StateChanged(change.with_failure(failure)));
    }

    fn result(&mut self, name: &str, outcome: CheckOutcome, on_fail: OnFail) {
        self.0.push(Event::CheckResult(CheckResult {
            name: name.to_owned(),
            outcome,
            on_fail,
            taken_from: None,
            ..sample_result()
        }));
    }

    /// The agent ends well, and then the gates `failing` fail.
    fn check(&mut self, failing: &[&str]) {
        if self.task().state == TaskState::Preparing {
            self.fire(Trigger::PreparationSucceeded);
        }
        if self.task().state == TaskState::Running {
            self.fire(Trigger::AgentSucceeded);
        }
        self.result("fmt", CheckOutcome::Passed, OnFail::Fail);
        for gate in failing {
            self.result(gate, CheckOutcome::Failed, OnFail::Fail);
        }
        self.fire(if failing.is_empty() {
            Trigger::ChecksPassed
        } else {
            Trigger::CheckFailed
        });
    }

    /// Nook finds that the ref or the setting `name` changed.
    fn changes(&mut self, name: &str) {
        self.0.push(Event::RefsChanged(RefsChanged {
            changes: vec![RefChange {
                name: name.to_owned(),
                old: None,
                new: Some("new".to_owned()),
            }],
            pulled: Vec::new(),
            heard: HeardOfRefs::NoChange,
        }));
    }

    /// How the task has stopped last.
    fn stop(&self) -> StateChanged {
        let mut changes = self.0.iter().rev().filter_map(|event| match event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
        changes.next().expect("the task has stopped").clone()
    }

    /// The user opens a conversation and closes it, and nothing happens in it.
    fn talk_without_a_word(&mut self) {
        let stop = self.stop();
        self.fire(Trigger::Talk);
        assert_eq!(self.next(), None, "it runs");
        let back = StateChanged::back_to(stop);
        self.0.push(Event::StateChanged(back));
    }

    /// The agent runs and fails.
    fn fail(&mut self, failure: Option<Failure>) {
        self.fire(Trigger::PreparationSucceeded);
        self.end(Trigger::AgentFailed, failure);
    }

    /// After how many seconds the next retry comes. Every event is at the epoch.
    fn next(&self) -> Option<u64> {
        let NextStart { at, why } = self.task().next_start()?;
        assert_eq!(why, StartReason::AutoRetry);
        Some(at.duration_since(UNIX_EPOCH).unwrap().as_secs())
    }

    fn report(&self) -> AutoRetryReport {
        self.task().retries.report().unwrap()
    }
}

#[test]
fn a_task_that_never_failed_says_nothing_about_retries() {
    let mut told = Told(vec![Event::TaskCreated(created("nook/1"))]);
    let says = |told: &Told| {
        serde_json::to_string(&told.task())
            .unwrap()
            .contains("\"retries\"")
    };
    assert!(!says(&told));
    told.configure(RetryRule {
        max: 1,
        wait: Duration::from_secs(60),
        on: vec![Failure::Agent],
    });
    assert!(says(&told));
}

#[test]
fn a_task_is_retried_until_its_limit_and_waits_longer_each_time() {
    let mut told = Told::new(2);
    told.check(&["a"]);
    assert_eq!(told.next(), Some(60));
    assert_eq!(told.report().describe(), "0 of 2");
    told.fire(Trigger::AutoRetry);
    assert_eq!(told.next(), None, "it runs");
    told.check(&["b"]);
    assert_eq!(told.next(), Some(120));
    told.fire(Trigger::AutoRetryAtLimit);
    told.fire(Trigger::SlotFreed);
    told.check(&["c"]);
    assert_eq!(told.next(), None);
    assert_eq!((told.report().had, told.report().left), (2, 0));

    // The user starts it again, which gives it no new retries.
    told.fire(Trigger::Retry);
    told.check(&["d"]);
    assert_eq!(told.next(), None);
    assert_eq!(told.report().describe(), "2 of 2");
}

/// Nobody began that run, so it neither uses up a retry nor hides who began the one before, and a
/// gate that fails after it as before has failed twice in a row.
#[test]
fn an_agent_that_solves_a_conflict_before_the_gates_changes_nothing_about_the_retries() {
    let asked = |told: &mut Told| {
        told.fire(Trigger::PreparationSucceeded);
        told.fire(Trigger::AgentSucceeded);
        let before = told.task().is_begun_by_nook();
        told.fire(Trigger::ConflictToSolve);
        assert_eq!(told.task().is_begun_by_nook(), before);
    };
    for (gate, next) in [("a", None), ("b", Some(120))] {
        let mut told = Told::new(2);
        asked(&mut told);
        told.check(&["a"]);
        assert_eq!(told.next(), Some(60));
        told.fire(Trigger::AutoRetry);
        assert!(told.task().is_begun_by_nook());
        asked(&mut told);
        told.check(&[gate]);
        assert_eq!(told.next(), next, "{gate}");
        assert_eq!(told.report().had, 1, "{gate}");
    }
}

/// A person has committed before its agent started, see [`crate::by_hand::start`].
#[test]
fn a_retry_that_gives_its_place_back_is_planned_again_and_does_not_count() {
    let mut told = Told::new(1);
    told.fail(Some(Failure::Agent));
    for steps in [
        &[Trigger::AutoRetryAtLimit][..],
        &[Trigger::AutoRetryAtLimit, Trigger::SlotFreed],
        &[Trigger::AutoRetry, Trigger::PreparationSucceeded],
    ] {
        let stop = told.stop();
        for &step in steps {
            told.fire(step);
        }
        assert!(told.task().is_begun_by_nook());
        let from = told.task().state;
        let back = StateChanged {
            from,
            ..StateChanged::back_to(stop)
        };
        told.0.push(Event::StateChanged(back));
        assert_eq!(told.task().state, TaskState::Error);
        assert_eq!(told.next(), Some(60), "from {from}");
        assert_eq!(told.report().describe(), "0 of 1");
    }

    // One whose agent has run does.
    told.fire(Trigger::AutoRetry);
    told.fail(Some(Failure::Agent));
    told.talk_without_a_word();
    assert_eq!(told.report().describe(), "1 of 1");
    assert_eq!(told.next(), None);
}

/// It gives way to the commits of a person like a retry of Nook, but is none of those.
#[test]
fn a_run_of_a_lead_is_begun_by_nook_until_it_ends_and_uses_up_no_retry() {
    let acts = |told: &mut Told| {
        let acted = sample_acted(Some(SmallStep::Retry), 1);
        told.0.push(Event::LeadActed(Box::new(acted)));
        told.fire(Trigger::Retry);
    };
    let mut told = Told::new(2);
    told.fail(Some(Failure::Agent));
    let stop = told.stop();
    acts(&mut told);
    assert!(told.task().is_begun_by_nook());
    let back = StateChanged {
        from: told.task().state,
        ..StateChanged::back_to(stop)
    };
    told.0.push(Event::StateChanged(back));
    assert!(!told.task().is_begun_by_nook());
    assert_eq!(told.report().describe(), "0 of 2");

    acts(&mut told);
    told.fire(Trigger::PreparationSucceeded);
    assert!(told.task().is_begun_by_nook());
    told.end(Trigger::AgentFailed, Some(Failure::Agent));
    assert!(!told.task().is_begun_by_nook());
    assert_eq!(told.report().describe(), "0 of 2");
    told.fire(Trigger::Retry);
    assert!(!told.task().is_begun_by_nook(), "a person began this one");
    told.fail(Some(Failure::Agent));

    // One that leaves the task to the person begins nothing.
    let left = sample_acted(None, 1);
    told.0.push(Event::LeadActed(Box::new(left)));
    told.fire(Trigger::Retry);
    assert!(!told.task().is_begun_by_nook());
}

#[test]
fn only_a_failure_that_the_rule_names_is_retried() {
    for (failure, next) in [
        (Some(Failure::Agent), Some(60)),
        (Some(Failure::Timeout), None),
        (None, None),
    ] {
        let mut told = Told::new(1);
        told.fail(failure);
        assert_eq!(told.next(), next, "{failure:?}");
    }
    let mut off = Told::new(0);
    off.check(&["a"]);
    assert_eq!(off.next(), None);
    assert_eq!(off.task().retries.report(), None);
}

#[test]
fn a_task_keeps_the_rule_that_it_started_with() {
    let mut told = Told::new(0);
    told.configure(RetryRule {
        max: 5,
        ..RetryRule::default()
    });
    told.check(&["a"]);
    assert_eq!(told.next(), None);
}

#[test]
fn a_gate_that_fails_twice_in_a_row_ends_the_retries() {
    let mut told = Told::new(9);
    told.check(&["a", "b"]);
    told.fire(Trigger::AutoRetry);
    told.check(&["b", "c"]);
    assert_eq!(told.next(), None);
    let report = told.report();
    assert_eq!(report.same_gate.as_deref(), Some("b"));
    assert_eq!(
        report.describe(),
        "1 of 9, no more because \"b\" failed twice in a row"
    );

    // After a retry of the user, another gate is another failure.
    told.fire(Trigger::Retry);
    told.check(&["a"]);
    assert_eq!(told.next(), Some(120));
    assert_eq!(told.report().same_gate, None);
}

#[test]
fn a_result_that_a_recheck_takes_over_is_no_second_failure() {
    let recheck = |told: &mut Told| {
        told.fire(Trigger::Recheck);
        told.0.push(Event::CheckResult(CheckResult {
            name: "a".to_owned(),
            outcome: CheckOutcome::Failed,
            on_fail: OnFail::Fail,
            taken_from: Some(1),
            ..sample_result()
        }));
        told.fire(Trigger::CheckFailed);
    };
    let mut told = Told::new(9);
    told.check(&["a", "slow"]);
    recheck(&mut told);
    assert_eq!(told.next(), Some(60));
    // It is still the failure that the next one is compared with.
    told.fire(Trigger::AutoRetry);
    told.check(&["a"]);
    assert_eq!(told.report().same_gate.as_deref(), Some("a"));
    recheck(&mut told);
    assert_eq!(told.report().same_gate.as_deref(), Some("a"));
}

#[test]
fn no_agent_starts_by_itself_on_the_commits_of_a_person_until_somebody_starts_one() {
    let mut told = Told::new(9);
    told.check(&["a"]);
    assert_eq!(told.next(), Some(60));
    told.0.push(Event::CommitsTaken(Box::new(sample_by_hand())));
    told.fire(Trigger::Recheck);
    told.check(&["b"]);
    assert_eq!(told.next(), None);
    // Nor after another run of the checks alone, or a conversation in which nothing happened.
    told.fire(Trigger::Recheck);
    told.check(&["c"]);
    assert_eq!(told.next(), None);
    told.talk_without_a_word();
    assert_eq!(told.next(), None);

    told.fire(Trigger::Retry);
    told.check(&["d"]);
    assert_eq!(told.next(), Some(60));
}

#[test]
fn a_recheck_that_solves_one_of_two_gates_that_failed_twice_leaves_the_other_one() {
    let mut told = Told::new(9);
    told.check(&["slow", "a"]);
    told.fire(Trigger::AutoRetry);
    told.check(&["slow", "a"]);
    assert_eq!(told.report().same_gate.as_deref(), Some("slow"));

    told.fire(Trigger::Recheck);
    told.result("slow", CheckOutcome::Passed, OnFail::Fail);
    told.0.push(Event::CheckResult(CheckResult {
        name: "a".to_owned(),
        outcome: CheckOutcome::Failed,
        on_fail: OnFail::Fail,
        taken_from: Some(2),
        ..sample_result()
    }));
    told.fire(Trigger::CheckFailed);

    assert_eq!(told.report().same_gate.as_deref(), Some("a"));
    assert_eq!(told.next(), None);
}

#[test]
fn a_run_that_changed_a_git_setting_is_not_retried_whatever_else_failed() {
    for (name, next) in [("core.hooksPath", None), ("refs/heads/other", Some(60))] {
        let mut told = Told::new(9);
        told.fail(Some(Failure::Agent));
        told.changes(name);
        assert_eq!(told.next(), next, "{name}");
        told.fire(Trigger::Retry);
        told.fail(Some(Failure::Agent));
        assert_eq!(told.next(), Some(60), "{name}: the next run");
    }
}

#[test]
fn a_failed_agent_between_two_failures_of_a_gate_does_not_make_them_new() {
    let mut told = Told::new(9);
    told.check(&["a"]);
    told.fire(Trigger::AutoRetry);
    told.fail(Some(Failure::Agent));
    assert_eq!(told.next(), Some(120));
    told.fire(Trigger::AutoRetry);
    told.check(&["a"]);
    assert_eq!(told.next(), None);

    // The agent failing is another failure than that of the gate.
    told.fire(Trigger::Retry);
    told.fail(Some(Failure::Agent));
    assert_eq!(told.next(), Some(240));
    assert_eq!(told.report().same_gate, None);
}

#[test]
fn checks_that_passed_or_were_not_finished_are_no_failure_of_a_gate() {
    let mut told = Told::new(9);
    told.check(&["a"]);
    told.fire(Trigger::Recheck);
    told.check(&[]);
    told.fire(Trigger::Talk);
    told.check(&["a"]);
    assert_eq!(told.next(), Some(60), "it passed in between");

    let mut told = Told::new(9);
    told.fire(Trigger::PreparationSucceeded);
    told.fire(Trigger::AgentSucceeded);
    told.result("a", CheckOutcome::Failed, OnFail::Fail);
    told.fire(Trigger::Interrupted);
    assert_eq!(told.next(), None);
    told.fire(Trigger::Recheck);
    told.check(&["a"]);
    assert_eq!(told.next(), Some(60), "the first checks had no verdict");
}

#[test]
fn a_gate_that_only_asks_for_a_review_does_not_count() {
    let mut told = Told::new(9);
    for _ in 0..2 {
        told.fire(match told.task().state {
            TaskState::Failed => Trigger::AutoRetry,
            _ => Trigger::PreparationSucceeded,
        });
        if told.task().state == TaskState::Preparing {
            told.fire(Trigger::PreparationSucceeded);
        }
        told.fire(Trigger::AgentSucceeded);
        told.result("review", CheckOutcome::Failed, OnFail::Review);
        told.fire(Trigger::CheckFailed);
    }
    assert_eq!(told.next(), Some(120));
}

#[test]
fn what_the_user_does_takes_the_next_retry_away_unless_nothing_happened() {
    for trigger in [Trigger::Drop, Trigger::Clean, Trigger::Merge, Trigger::Talk] {
        let mut told = Told::new(9);
        told.check(&["a"]);
        told.fire(trigger);
        assert_eq!(told.next(), None, "{trigger}");
    }

    let mut told = Told::new(9);
    told.check(&["a"]);
    for _ in 0..2 {
        told.talk_without_a_word();
        assert_eq!(told.next(), Some(60));
    }
}

#[test]
fn a_changed_git_setting_still_counts_after_a_conversation_in_which_nothing_happened() {
    let mut told = Told::new(9);
    told.fail(Some(Failure::Agent));
    told.changes("core.hooksPath");
    for _ in 0..2 {
        told.talk_without_a_word();
        assert_eq!(told.next(), None);
    }
}

#[test]
fn a_fix_that_changed_nothing_leaves_the_next_retry_as_it_was() {
    let fix = |told: &mut Told| {
        told.fire(Trigger::Fix);
        told.fire(Trigger::PreparationSucceeded);
        assert_eq!(told.next(), None, "it runs");
        told.fire(Trigger::NothingFixed);
    };
    let mut told = Told::new(9);
    told.check(&["a"]);
    fix(&mut told);
    assert_eq!(told.next(), Some(60));
    // The user can open a conversation after that too.
    told.talk_without_a_word();
    assert_eq!(told.next(), Some(60));

    told.fire(Trigger::AutoRetry);
    told.check(&["a"]);
    fix(&mut told);
    assert_eq!(told.next(), None);
    assert_eq!(told.report().same_gate.as_deref(), Some("a"));

    // A task that had passed has nothing to retry after such a run either.
    let mut told = Told::new(9);
    told.check(&[]);
    told.fire(Trigger::Talk);
    told.fire(Trigger::NothingChanged);
    assert_eq!(told.next(), None);
}

#[test]
fn a_task_whose_conversation_is_gone_waits_for_the_user() {
    let mut told = Told::new(9);
    told.check(&["a"]);
    told.fire(Trigger::Resume);
    told.fire(Trigger::ConversationGone);
    assert_eq!(told.next(), None);
    told.talk_without_a_word();
    assert_eq!(told.next(), None);

    // The next failure is still compared with the gate that failed before.
    told.fire(Trigger::Retry);
    told.check(&["a"]);
    assert_eq!(told.report().same_gate.as_deref(), Some("a"));

    // A retry that found that counts.
    let mut told = Told::new(9);
    told.fail(Some(Failure::Agent));
    told.fire(Trigger::AutoRetry);
    told.fire(Trigger::ConversationGone);
    assert_eq!(told.report().had, 1);
}

#[test]
fn a_task_whose_state_cannot_be_read_is_not_retried() {
    let mut told = Told::new(9);
    told.check(&["a"]);
    let mut task = told.task();
    assert!(task.next_start().is_some());
    task.lose_state("unknown".to_owned());
    assert_eq!(task.next_start(), None);
}
