use std::num::NonZeroUsize;
use std::time::Duration;

use rusqlite::params;

use crate::Error;
use crate::check::event::samples::sample_result;
use crate::config::event::samples::sample_config;
use crate::config::{Failure, OnFail, RetryRule};
use crate::event::{
    CheckOutcome, CheckResult, ConfigRecorded, Event, RecordedEvent, Retry, StateChanged,
};
use crate::hold::{Hold, Limits};
use crate::prompt::NewPrompt;
use crate::recovery::kept::StopOf;
use crate::retry_stop::{FAILURES_IN_A_ROW, RunEnd};
use crate::stop::StoppedBy;
use crate::store::EventStore;
use crate::store::fixture::{Fixture, created};
use crate::task::{TaskId, TaskState};
use crate::transition::Trigger;

const FIRST: &str = "the first text";

/// A project whose tasks may be retried often. Each step opens the database again, as a daemon does
/// that was killed after the last one.
struct Project(Fixture);

impl Project {
    fn new() -> Self {
        Self(Fixture::new())
    }

    fn store(&self) -> EventStore {
        self.0.open()
    }

    /// A task whose first run failed.
    fn failed(&self) -> TaskId {
        let mut store = self.store();
        let task = store.create_task(|id| {
            let mut created = created(&format!("nook/{id}"));
            created.prompt = Some(FIRST.to_owned());
            created
        });
        let id = task.unwrap().id;
        let config = ConfigRecorded {
            retry: RetryRule {
                max: 50,
                wait: Duration::ZERO,
                on: vec![Failure::Check, Failure::Agent, Failure::Timeout],
            },
            ..sample_config()
        };
        store.record(id, Event::ConfigRecorded(config)).unwrap();
        self.fire(id, Trigger::PreparationFailed);
        id
    }

    fn try_to_fire(&self, id: TaskId, trigger: Trigger) -> Result<(), Error> {
        let mut store = self.store();
        let state = store.task(id).unwrap().state;
        let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
        store.change_state(id, change).map(drop)
    }

    fn fire(&self, id: TaskId, trigger: Trigger) {
        self.try_to_fire(id, trigger).unwrap();
    }

    fn retry_fails(&self, id: TaskId) {
        self.fire(id, Trigger::AutoRetry);
        self.fire(id, Trigger::PreparationFailed);
    }

    /// Lets automatic retries of the task `id` fail until those of the project are stopped.
    fn stop_retries(&self, id: TaskId) {
        for _ in 0..FAILURES_IN_A_ROW {
            if self.store().retry_stop().unwrap().is_none() {
                self.retry_fails(id);
            }
        }
        assert!(self.store().retry_stop().unwrap().is_some());
    }

    fn events(&self, id: TaskId) -> Vec<RecordedEvent> {
        self.store().events(id).unwrap()
    }

    fn kinds_since(&self, id: TaskId, seq: u64) -> Vec<String> {
        let events = self.events(id).into_iter().filter(|it| it.seq > seq);
        let kind = |it: RecordedEvent| {
            let event = serde_json::to_value(it.event).unwrap();
            event["kind"].as_str().unwrap().to_owned()
        };
        events.map(kind).collect()
    }
}

fn limits() -> Limits {
    Limits::new(NonZeroUsize::new(1).unwrap())
}

#[test]
fn five_failures_stop_the_retries_of_the_project_and_nobody_else() {
    let project = Project::new();
    let [one, other] = [project.failed(), project.failed()];
    for id in [one, other, one, other] {
        project.retry_fails(id);
        assert_eq!(project.store().retry_stop().unwrap(), None);
    }

    project.retry_fails(one);

    let stop = project.store().retry_stop().unwrap().unwrap();
    assert_eq!(stop.task, one);
    assert_eq!(stop.at, project.events(one).pop().unwrap().recorded_at);
    let last = project.store().last_seq().unwrap();
    for trigger in [Trigger::AutoRetry, Trigger::AutoRetryAtLimit] {
        let refused = project.try_to_fire(other, trigger).unwrap_err();
        let says = "nook stopped the automatic retries: 5 failed in a row, the last one in task 1; \
                    `nook project allow-retries` allows them again";
        assert_eq!(refused.to_string(), says);
    }
    assert_eq!(project.store().last_seq().unwrap(), last);

    // A person can do it all the same, and a new task starts.
    project.fire(other, Trigger::Retry);
    project.failed();
}

#[test]
fn a_stopped_project_is_told_first_and_a_person_allows_the_retries_there_too() {
    let project = Project::new();
    let one = project.failed();
    project.stop_retries(one);
    let mut store = project.store();
    let stop = store.stop_project(StoppedBy::User, None).unwrap();
    let refused = project.try_to_fire(one, Trigger::AutoRetry).unwrap_err();
    assert!(
        refused.to_string().starts_with(&stop.to_string()),
        "{refused}"
    );

    store.allow_retries().unwrap();
    assert_eq!(store.retry_stop().unwrap(), None);
    assert_eq!(store.stop().unwrap(), Some(stop));
}

#[test]
fn a_person_allows_the_retries_once_and_the_count_begins_anew() {
    let project = Project::new();
    let [one, other] = [project.failed(), project.failed()];
    project.retry_fails(one);
    let last = project.store().last_seq().unwrap();
    project.store().allow_retries().unwrap();
    assert_eq!(
        project.store().last_seq().unwrap(),
        last,
        "they were not stopped"
    );
    project.stop_retries(other);
    let last = project.store().last_seq().unwrap();

    // Two clients at the same moment.
    let [mut first, mut second] = [project.store(), project.store()];
    assert!(second.retry_stop().unwrap().is_some());
    first.allow_retries().unwrap();
    second.allow_retries().unwrap();

    assert_eq!(project.kinds_since(other, last), ["retries_allowed"]);
    assert_eq!(project.kinds_since(one, last), [""; 0]);
    for _ in 1..FAILURES_IN_A_ROW {
        project.retry_fails(one);
        assert_eq!(project.store().retry_stop().unwrap(), None);
    }
    project.retry_fails(one);
    assert_eq!(project.store().retry_stop().unwrap().unwrap().task, one);
}

/// Whether an automatic retry that fails after `before` counts.
fn counted(before: impl Fn(&mut EventStore, TaskId, &StateChanged)) -> bool {
    counted_as(Trigger::AgentFailed, before)
}

/// Whether an automatic retry whose agent `ends` so after `before` counts.
fn counted_as(ends: Trigger, before: impl Fn(&mut EventStore, TaskId, &StateChanged)) -> bool {
    let project = Project::new();
    let id = project.failed();
    for _ in 1..FAILURES_IN_A_ROW {
        project.retry_fails(id);
    }
    project.fire(id, Trigger::AutoRetry);
    project.fire(id, Trigger::PreparationSucceeded);
    let mut store = project.store();
    let end = StateChanged::new(TaskState::Running, ends, "end".to_owned()).unwrap();
    before(&mut store, id, &end);
    store.change_state(id, end).unwrap();
    project.store().retry_stop().unwrap().is_some()
}

#[test]
fn a_run_that_somebody_stopped_does_not_count_unless_it_had_failed_before() {
    assert!(counted(|_, _, _| {}));
    for by in [StopOf::User, StopOf::Daemon] {
        let stops = |store: &mut EventStore| assert!(store.keep_stop(by, |_| true));
        assert!(!counted(|store, _, _| stops(store)), "{by:?}");
        assert!(
            !counted(|store, id, end| {
                stops(store);
                store.keep_end(id, end);
            }),
            "{by:?}"
        );
        let failed_first = counted(|store, id, end| {
            store.keep_end(id, end);
            stops(store);
            // As the daemon does before it compares the settings once more.
            store.try_keep_end(id, end).unwrap();
        });
        assert!(failed_first, "{by:?}");
    }
    let succeeded_first = counted(|store, id, _| {
        let end = StateChanged::new(
            TaskState::Running,
            Trigger::AgentSucceeded,
            "it is done".to_owned(),
        );
        store.keep_end(id, &end.unwrap());
        store.keep_stop(StopOf::Daemon, |_| true);
    });
    assert!(!succeeded_first);
}

/// Nook waits after a failure before it keeps anything about it, see
/// [`crate::retry_stop::with_daemon`]. What it does after that can end with the stop.
#[test]
fn a_failure_that_is_only_noted_counts_if_somebody_stops_the_run_after_it() {
    let stops = |store: &mut EventStore, by| assert!(store.keep_stop(by, |_| true));
    for ends in [Trigger::AgentFailed, Trigger::Interrupted] {
        for by in [StopOf::User, StopOf::Daemon] {
            let what = format!("{ends} {by:?}");
            let noted_first = counted_as(ends, |store, id, _| {
                store.note_failed(id);
                stops(store, by);
            });
            assert!(noted_first, "{what}");
            let kept_too = counted_as(ends, |store, id, end| {
                store.note_failed(id);
                stops(store, by);
                store.keep_end(id, end);
            });
            assert!(kept_too, "{what}");
            let stopped_first = counted_as(ends, |store, id, _| {
                stops(store, by);
                store.note_failed(id);
            });
            assert!(!stopped_first, "{what}");
            let forgotten = counted_as(ends, |store, id, _| {
                store.note_failed(id);
                store.forget_failed(id);
                stops(store, by);
            });
            assert!(!forgotten, "{what}");
        }
    }
    // It is of one run and one task.
    let of_another = counted_as(Trigger::Interrupted, |store, id, _| {
        let other = store.create_task(|_| created("nook/other")).unwrap().id;
        assert_ne!(other, id);
        store.note_failed(other);
        stops(store, StopOf::User);
    });
    assert!(!of_another);
}

/// What a run stopped that ends with `trigger` after `before`. What is kept is all that another
/// daemon knows of it.
fn stopped_by(
    trigger: Trigger,
    before: impl Fn(&mut EventStore, TaskId),
) -> Option<crate::task::StoppedBy> {
    let project = Project::new();
    let id = project.failed();
    project.fire(id, Trigger::Retry);
    let mut store = project.store();
    before(&mut store, id);
    let end = StateChanged::new(TaskState::Preparing, trigger, "end".to_owned());
    store.change_state(id, end.unwrap()).unwrap().stopped_by
}

#[test]
fn a_run_that_fails_because_the_daemon_stops_was_stopped_by_that() {
    use crate::task::StoppedBy::{Daemon, Person, Preparation};
    use Trigger::{Interrupted, PreparationFailed};

    let stops = |store: &mut EventStore, by| assert!(store.keep_stop(by, |_| true));
    let nothing = |_: &mut EventStore, _| {};
    assert_eq!(stopped_by(PreparationFailed, nothing), Some(Preparation));
    let with_daemon = |store: &mut EventStore, _| stops(store, StopOf::Daemon);
    assert_eq!(stopped_by(PreparationFailed, with_daemon), Some(Daemon));
    // The database cannot keep it, and this daemon knows it all the same.
    let not_kept = |store: &mut EventStore, _| {
        let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON refs_read
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
        store.conn().execute_batch(refuses).unwrap();
        store.keep_stop(StopOf::Daemon, |_| true);
    };
    assert_eq!(stopped_by(PreparationFailed, not_kept), Some(Daemon));
    let failed_before = |store: &mut EventStore, id| {
        store.note_failed(id);
        stops(store, StopOf::Daemon);
    };
    let found = stopped_by(PreparationFailed, failed_before);
    assert_eq!(found, Some(Preparation));
    let by_user = |store: &mut EventStore, _| stops(store, StopOf::User);
    assert_eq!(stopped_by(PreparationFailed, by_user), Some(Preparation));
    // A person stopped it before the daemon did.
    let by_both = |store: &mut EventStore, _| {
        stops(store, StopOf::User);
        stops(store, StopOf::Daemon);
    };
    assert_eq!(stopped_by(Interrupted, by_both), Some(Person));
    assert_eq!(stopped_by(Interrupted, with_daemon), Some(Person));

    // The daemon is killed after it kept how the step ended, and the next one records that.
    let project = Project::new();
    let id = project.failed();
    project.fire(id, Trigger::Retry);
    let mut store = project.store();
    stops(&mut store, StopOf::Daemon);
    let end = StateChanged::new(TaskState::Preparing, PreparationFailed, "end".to_owned());
    store.keep_end(id, &end.unwrap());
    drop(store);
    let mut next = project.store();
    let kept = next.kept(id).unwrap().ended.unwrap();
    assert_eq!(kept.stopped_by, Some(Daemon));
    let recorded = next.change_state(id, kept).unwrap();
    assert_eq!(recorded.stopped_by, Some(Daemon));

    // Only the database is left of the daemon that stopped it.
    let project = Project::new();
    let id = project.failed();
    project.fire(id, Trigger::Retry);
    stops(&mut project.store(), StopOf::Daemon);
    project.fire(id, PreparationFailed);
    assert_eq!(project.store().task(id).unwrap().stopped_by, Some(Daemon));
}

/// Only an end that says no more than that the run was stopped leaves open whether it had failed.
#[test]
fn an_end_that_was_no_stop_says_itself_whether_the_run_failed() {
    for (trigger, run_end) in [
        (Trigger::SignalsFound, None),
        (Trigger::Interrupted, Some(RunEnd::Failed)),
    ] {
        let project = Project::new();
        let id = project.failed();
        for trigger in [
            Trigger::AutoRetry,
            Trigger::PreparationSucceeded,
            Trigger::AgentSucceeded,
        ] {
            project.fire(id, trigger);
        }
        let mut store = project.store();
        let end = StateChanged::new(TaskState::Verifying, trigger, "test".to_owned());
        store.note_failed(id);
        store.keep_end(id, &end.unwrap());
        let kept = store.kept(id).unwrap().ended.unwrap();
        assert_eq!(kept.run_end, run_end, "{trigger}");
    }
}

#[test]
fn a_failure_that_was_noted_says_nothing_about_the_next_run() {
    let project = Project::new();
    let id = project.failed();
    // One store, because only the daemon that noted it knows it.
    let mut store = project.store();
    let mut fire = |trigger| {
        let state = store.task(id).unwrap().state;
        let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
        store.note_failed(id);
        store.change_state(id, change).unwrap();
        store.retry_stop().unwrap()
    };
    for _ in 1..FAILURES_IN_A_ROW {
        fire(Trigger::AutoRetry);
        assert_eq!(fire(Trigger::PreparationFailed), None);
    }
    let state = store.task(id).unwrap().state;
    let again = StateChanged::new(state, Trigger::AutoRetry, "test".to_owned()).unwrap();
    store.change_state(id, again).unwrap();
    store.keep_stop(StopOf::User, |_| true);
    let stopped = StateChanged::new(
        TaskState::Preparing,
        Trigger::Interrupted,
        "test".to_owned(),
    );
    store.change_state(id, stopped.unwrap()).unwrap();
    assert_eq!(store.retry_stop().unwrap(), None);
}

#[test]
fn a_run_that_passes_although_somebody_stops_it_begins_the_count_anew() {
    for by in [StopOf::User, StopOf::Daemon] {
        let project = Project::new();
        let id = project.failed();
        for _ in 1..FAILURES_IN_A_ROW {
            project.retry_fails(id);
        }
        project.fire(id, Trigger::AutoRetry);
        for trigger in [
            Trigger::PreparationSucceeded,
            Trigger::AgentSucceeded,
            Trigger::ChecksPassed,
        ] {
            assert!(project.store().keep_stop(by, |_| true));
            project.fire(id, trigger);
        }
        let other = project.failed();
        for _ in 1..FAILURES_IN_A_ROW {
            project.retry_fails(other);
        }
        assert_eq!(project.store().retry_stop().unwrap(), None, "{by:?}");
        project.retry_fails(other);
        assert!(project.store().retry_stop().unwrap().is_some(), "{by:?}");
    }
}

#[test]
fn a_run_does_not_count_if_nobody_can_tell_whether_it_was_stopped() {
    let unreadable = counted(|store, id, _| {
        let sql = "INSERT OR REPLACE INTO refs_read (task_id, data) VALUES (?1, 'broken')";
        store.conn().execute(sql, params![id]).unwrap();
    });
    assert!(!unreadable);
}

/// As on a full disk, or while another program locks the database.
fn cannot_keep(store: &EventStore) {
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON refs_read
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    store.conn().execute_batch(refuses).unwrap();
}

#[test]
fn a_run_that_was_stopped_does_not_count_also_if_that_could_not_be_kept() {
    for by in [StopOf::User, StopOf::Daemon] {
        let stopped = counted(|store, _, _| {
            cannot_keep(store);
            assert!(store.keep_stop(by, |_| true));
        });
        assert!(!stopped, "{by:?}");
        let failed_first = counted(|store, id, end| {
            store.keep_end(id, end);
            cannot_keep(store);
            store.keep_stop(by, |_| true);
        });
        assert!(failed_first, "{by:?}");
    }
}

/// Whether an automatic retry counts whose gate `result` was recorded before `stops`, and whose
/// other gates could not end after that. It must not matter whether this daemon still records that.
fn counted_with(result: &CheckResult, stops: impl Fn(&Project, &mut EventStore)) -> bool {
    let [by_this, by_the_next] = [false, true].map(|by_the_next| {
        let project = Project::new();
        ends_stopped(&project, result.clone(), &stops, by_the_next);
        project.store().retry_stop().unwrap().is_some()
    });
    assert_eq!(by_this, by_the_next);
    by_this
}

fn ends_stopped(
    project: &Project,
    result: CheckResult,
    stops: impl Fn(&Project, &mut EventStore),
    by_the_next: bool,
) {
    let id = project.failed();
    for _ in 1..FAILURES_IN_A_ROW {
        project.retry_fails(id);
    }
    project.fire(id, Trigger::AutoRetry);
    project.fire(id, Trigger::PreparationSucceeded);
    project.fire(id, Trigger::AgentSucceeded);
    let mut store = project.store();
    store.record(id, Event::CheckResult(result)).unwrap();
    stops(project, &mut store);
    let end = StateChanged::new(
        TaskState::Verifying,
        Trigger::CheckNotStarted,
        "it was stopped".to_owned(),
    );
    let end = end.unwrap();
    store.keep_end(id, &end);
    if by_the_next {
        let mut next = project.store();
        let kept = next.kept(id).unwrap().ended.unwrap();
        next.change_state(id, kept).unwrap();
    } else {
        store.change_state(id, end).unwrap();
    }
}

#[test]
fn a_required_gate_that_failed_counts_also_if_somebody_stops_the_run_before_the_others_ended() {
    let result = |outcome, on_fail| CheckResult {
        on_fail,
        outcome,
        ..sample_result()
    };
    let failed = result(CheckOutcome::Failed, OnFail::Fail);
    let stops = |by| {
        move |_: &Project, store: &mut EventStore| {
            assert!(store.keep_stop(by, |_| true));
        }
    };
    for by in [StopOf::User, StopOf::Daemon] {
        assert!(counted_with(&failed, stops(by)), "{by:?}");
        // Nobody knows what the others would have said.
        for (outcome, on_fail) in [
            (CheckOutcome::Passed, OnFail::Fail),
            (CheckOutcome::Failed, OnFail::Review),
        ] {
            let counts = counted_with(&result(outcome, on_fail), stops(by));
            assert!(!counts, "{by:?} {outcome:?}");
        }
    }
}

#[test]
fn a_gate_that_failed_in_an_earlier_run_says_nothing_about_an_agent_that_the_daemon_stops() {
    let project = Project::new();
    let id = project.failed();
    for _ in 2..FAILURES_IN_A_ROW {
        project.retry_fails(id);
    }
    // The checks come to no verdict.
    for trigger in [
        Trigger::AutoRetry,
        Trigger::PreparationSucceeded,
        Trigger::AgentSucceeded,
    ] {
        project.fire(id, trigger);
    }
    let failed = CheckResult {
        outcome: CheckOutcome::Failed,
        on_fail: OnFail::Fail,
        ..sample_result()
    };
    let mut store = project.store();
    store.record(id, Event::CheckResult(failed)).unwrap();
    project.fire(id, Trigger::CheckNotStarted);
    project.fire(id, Trigger::AutoRetry);
    project.fire(id, Trigger::PreparationSucceeded);
    store.keep_stop(StopOf::Daemon, |_| true);

    project.fire(id, Trigger::AgentFailed);

    assert_eq!(project.store().retry_stop().unwrap(), None);
    project.retry_fails(id);
    assert!(project.store().retry_stop().unwrap().is_some());
}

#[test]
fn a_retry_that_waits_already_stays_in_the_queue_and_lets_the_others_go_first() {
    let project = Project::new();
    let [fails, held, asked] = [(); 3].map(|()| project.failed());
    project.fire(held, Trigger::AutoRetryAtLimit);
    let kept_by = |id| project.store().hold(&limits(), id).unwrap();
    let no_room = |hold: &Hold| {
        let limits = Limits {
            no_room: Some(hold.clone()),
            ..limits()
        };
        project.store().no_room(&limits).unwrap()
    };
    assert_eq!(kept_by(held), None);
    assert_eq!(no_room(&Hold::Memory), Some(Hold::Memory));
    assert!(!project.store().holds_retry(held).unwrap());

    project.stop_retries(fails);

    assert!(project.store().holds_retry(held).unwrap());
    assert_eq!(kept_by(held), Some(Hold::Retries));
    assert_eq!(no_room(&Hold::Memory), None, "it would not start with room");
    assert_eq!(project.store().start_next(&limits()).unwrap(), None);
    project.fire(asked, Trigger::RetryAtLimit);
    assert_eq!(kept_by(asked), None);
    assert!(!project.store().holds_retry(asked).unwrap());
    let started = project.store().start_next(&limits()).unwrap().unwrap();
    assert_eq!(started.id, asked);
    project.fire(asked, Trigger::PreparationFailed);

    project.store().allow_retries().unwrap();
    assert_eq!(kept_by(held), None);
    let started = project.store().start_next(&limits()).unwrap().unwrap();
    assert_eq!(started.id, held);
}

/// The run that a person asks for.
fn by_a_person(prompt: Option<&str>, agent: &str) -> Retry {
    Retry {
        prompt: prompt.map(str::to_owned),
        agent: agent.to_owned(),
        interactive: false,
        fix: Vec::new(),
    }
}

#[test]
fn a_person_takes_over_a_retry_that_is_held_and_only_such_a_one() {
    let project = Project::new();
    let [fails, held, asked] = [(); 3].map(|()| project.failed());
    project.fire(held, Trigger::AutoRetryAtLimit);
    project.fire(asked, Trigger::RetryAtLimit);
    let had = || {
        let task = project.store().task(held).unwrap();
        task.retries.report().unwrap().had
    };
    assert_eq!(had(), 1);
    let last = || project.store().last_seq().unwrap();
    let is_refused = |id| {
        let before = last();
        let retry = by_a_person(Some("more"), "other");
        let refused = project.store().take_over_retry(id, retry, None);
        let says = "is not held back anymore, so nothing was changed";
        assert!(refused.unwrap_err().to_string().contains(says));
        assert_eq!(last(), before);
    };
    is_refused(held);
    project.stop_retries(fails);
    is_refused(fails);
    is_refused(asked);
    let last = last();

    let retry = by_a_person(Some("more"), "other");
    let taken = project.store().take_over_retry(held, retry, None).unwrap();

    assert_eq!((taken.id, taken.state), (held, TaskState::Queued));
    assert_eq!(taken.agent.as_deref(), Some("other"));
    let expected = ["prompt_added", "rescheduled", "retry_taken_over"];
    assert_eq!(project.kinds_since(held, last), expected);
    let history = project.store().history(held).unwrap();
    assert_eq!(history.asked.last().unwrap().text, "more");
    // It is no automatic one anymore, so it is not held, and its end says nothing.
    assert_eq!(had(), 0);
    is_refused(held);
    let started = project.store().start_next(&limits()).unwrap().unwrap();
    assert!([held, asked].contains(&started.id));
}

#[test]
fn a_text_that_a_person_repeats_for_a_held_retry_is_recorded_too() {
    // One that begins anew is told all of them. The last one is there once, and an earlier one again
    // at the end.
    for (added, repeated, asked) in [
        (vec![], FIRST, vec![FIRST]),
        (vec!["b"], "b", vec![FIRST, "b"]),
        (vec!["b"], FIRST, vec![FIRST, "b", FIRST]),
    ] {
        let project = Project::new();
        let [fails, held] = [(); 2].map(|()| project.failed());
        project.fire(held, Trigger::AutoRetryAtLimit);
        for text in added {
            let new = NewPrompt {
                text: text.to_owned(),
                expects: None,
            };
            project.store().edit_prompt(held, &new).unwrap();
        }
        project.stop_retries(fails);
        let last = project.store().last_seq().unwrap();

        let mut store = project.store();
        // The agent stays, so nothing says that it is another one.
        let agent = store.history(held).unwrap().agent().unwrap().to_owned();
        let retry = by_a_person(Some(repeated), &agent);
        store.take_over_retry(held, retry, None).unwrap();

        let expected = ["prompt_added", "retry_taken_over"];
        assert_eq!(project.kinds_since(held, last), expected);
        let history = store.history(held).unwrap();
        let texts: Vec<_> = { history.asked.iter() }.map(|part| &*part.text).collect();
        assert_eq!(texts, asked);
        // One that goes on is told only what no agent got.
        let waits = history.undelivered.prompts().last().unwrap();
        assert_eq!(waits, repeated);
        assert_eq!(history.last_asked(), Some(repeated));
    }
}

#[test]
fn a_run_that_was_taken_over_does_not_count() {
    let project = Project::new();
    let [fails, held] = [(); 2].map(|()| project.failed());
    project.fire(held, Trigger::AutoRetryAtLimit);
    project.stop_retries(fails);
    let retry = by_a_person(None, "fake");
    project.store().take_over_retry(held, retry, None).unwrap();
    project.store().allow_retries().unwrap();
    for _ in 1..FAILURES_IN_A_ROW {
        project.retry_fails(fails);
    }

    project.fire(held, Trigger::SlotFreed);
    project.fire(held, Trigger::PreparationFailed);

    assert_eq!(project.store().retry_stop().unwrap(), None);
    project.retry_fails(held);
    assert!(project.store().retry_stop().unwrap().is_some());
}
