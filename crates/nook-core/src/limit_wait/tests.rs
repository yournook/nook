use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_agent::ReachedLimit;

use super::{LimitStep, NoResume};
use crate::config::event::samples::sample_config;
use crate::config::{Failure, RetryRule};
use crate::event::{
    ConfigRecorded, Event, HeardOfRefs, RecordedEvent, RefChange, RefsChanged, ResumeDeclined,
    StartFailed, StateChanged,
};
use crate::next_start::{NextStart, StartReason, StartReport};
use crate::store::EventStore;
use crate::store::fixture::{Fixture, created};
use crate::task::event::samples::sample_limit;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// The end of an agent that stopped at a limit which is over at `end`.
fn limited(end: Option<u64>) -> StateChanged {
    let stop = StateChanged::new(
        TaskState::Running,
        Trigger::AgentFailed,
        "usage limit".into(),
    );
    let limit = ReachedLimit {
        ends_at: end.map(at),
        ..sample_limit()
    };
    let stop = stop.unwrap().with_usage_limit(Some(limit));
    stop.waiting_for_limit(true)
}

/// The events of a task whose agent runs, each with the second in which it was recorded.
struct Told(Vec<RecordedEvent>);

impl Told {
    fn new() -> Self {
        let mut told = Self(Vec::new());
        told.record(0, Event::TaskCreated(created("nook/1")));
        told.fire(0, Trigger::PreparationSucceeded);
        told
    }

    /// The agent of a new task has stopped at `now` at a limit which is over at `end`.
    fn stopped(now: u64, end: Option<u64>) -> Self {
        let mut told = Self::new();
        told.record(now, Event::StateChanged(limited(end)));
        told
    }

    fn record(&mut self, now: u64, event: Event) {
        self.0.push(RecordedEvent {
            seq: self.0.len() as u64 + 1,
            task: TaskId::new(1).unwrap(),
            recorded_at: at(now),
            event,
        });
    }

    fn fire(&mut self, now: u64, trigger: Trigger) {
        let change = StateChanged::new(self.task().state, trigger, "test".to_owned());
        self.record(now, Event::StateChanged(change.unwrap()));
    }

    /// The task runs again at `now` because of `trigger`, and stops there at a limit which is over
    /// at `end`.
    fn stop_again(&mut self, now: u64, trigger: Trigger, end: Option<u64>) {
        self.fire(now, trigger);
        assert_eq!(self.next(), None, "it runs");
        if self.task().state == TaskState::Queued {
            self.fire(now, Trigger::SlotFreed);
        }
        self.fire(now, Trigger::PreparationSucceeded);
        self.record(now, Event::StateChanged(limited(end)));
    }

    /// The user opens a conversation and closes it, and nothing happens in it.
    fn talk_without_a_word(&mut self, stop: StateChanged) {
        self.fire(100, Trigger::Talk);
        assert_eq!((self.next(), self.task().no_resume()), (None, None));
        self.record(100, Event::StateChanged(StateChanged::back_to(stop)));
    }

    fn changes_setting(&mut self) {
        self.record(
            1,
            Event::RefsChanged(RefsChanged {
                changes: vec![RefChange {
                    name: "worktree config core.hookspath".to_owned(),
                    old: None,
                    new: Some("hooks".to_owned()),
                }],
                pulled: Vec::new(),
                heard: HeardOfRefs::NoChange,
            }),
        );
    }

    fn task(&self) -> Task {
        self.0.iter().fold(None, Task::after).unwrap()
    }

    /// In which second Nook resumes the task.
    fn next(&self) -> Option<u64> {
        let NextStart { at, why } = self.task().next_start()?;
        assert_eq!(why, StartReason::LimitOver);
        Some(at.duration_since(UNIX_EPOCH).unwrap().as_secs())
    }

    fn never(&self) -> Option<NoResume> {
        assert_eq!(self.next(), None);
        self.task().no_resume()
    }
}

#[test]
fn a_task_is_resumed_a_minute_after_the_end_of_its_limit_if_that_is_known() {
    let told = Told::stopped(100, Some(5_000));
    assert_eq!(told.next(), Some(5_060));
    assert_eq!(told.task().no_resume(), None);
    // It needs no `[retry]`, and is no automatic retry.
    assert_eq!(told.task().retries.report(), None);

    let unknown = Told::stopped(100, None);
    assert_eq!(unknown.never(), Some(NoResume::TimeUnknown));
    // A time beyond all that this machine can count is no reason to panic.
    let last = Told::stopped(100, Some(i64::MAX.unsigned_abs()));
    assert_eq!(last.next(), None);
}

#[test]
fn only_an_end_that_says_so_lets_the_task_wait() {
    // An older version recorded the limit alone, and did not compare the Git settings first.
    let mut told = Told::new();
    let older = limited(Some(5_000)).waiting_for_limit(false);
    told.record(100, Event::StateChanged(older));
    assert_eq!(told.never(), None);
    assert!(told.task().stopped_at_limit.is_some());

    let mut failed = Told::new();
    failed.fire(100, Trigger::AgentFailed);
    assert_eq!(failed.never(), None);
}

#[test]
fn a_limit_that_was_over_before_the_agent_stopped_there_is_waited_for_once() {
    let mut told = Told::stopped(6_000, Some(5_000));
    assert_eq!(told.next(), Some(5_060));

    told.stop_again(6_010, Trigger::ConditionMet, Some(5_000));
    assert_eq!(told.never(), Some(NoResume::SameLimit));
}

#[test]
fn a_task_that_stops_at_a_limit_again_waits_only_for_a_later_end() {
    for (trigger, now, end, next) in [
        (Trigger::ConditionMet, 5_100, 9_000, Some(9_060)),
        (Trigger::ConditionMetAtLimit, 5_100, 9_000, Some(9_060)),
        // The same end, and an earlier one.
        (Trigger::ConditionMet, 5_100, 5_000, None),
        (Trigger::ConditionMetAtLimit, 5_100, 4_000, None),
        // A later one, which was recorded only when it was over. The agent stopped long before.
        (Trigger::ConditionMet, 90_000, 9_000, Some(9_060)),
        (Trigger::ConditionMetAtLimit, 90_000, 5_001, Some(5_061)),
        // The clock was set back since, so nothing is over by it.
        (Trigger::ConditionMet, 10, 5_000, None),
        // A person did that, so it is no circle.
        (Trigger::Resume, 200, 5_000, Some(5_060)),
        (Trigger::Retry, 200, 5_000, Some(5_060)),
    ] {
        let mut told = Told::stopped(100, Some(5_000));
        told.stop_again(now, trigger, Some(end));
        assert_eq!(told.next(), next, "{trigger} at {now} until {end}");
        let never = next.is_none().then_some(NoResume::SameLimit);
        assert_eq!(told.task().no_resume(), never, "{trigger}");
    }

    let mut unknown = Told::stopped(100, Some(5_000));
    unknown.stop_again(5_100, Trigger::ConditionMet, None);
    assert_eq!(unknown.never(), Some(NoResume::TimeUnknown));

    // What happened long ago does not count: a person resumed it since.
    let mut later = Told::stopped(100, Some(5_000));
    later.stop_again(5_100, Trigger::ConditionMet, Some(5_000));
    later.stop_again(5_200, Trigger::Resume, Some(5_000));
    assert_eq!(later.next(), Some(5_060));
}

#[test]
fn an_agent_that_names_ends_that_are_over_again_and_again_is_not_started_for_ever() {
    // The first limit has ended in the second in which it is recorded, like all that follow.
    let started_three_times = || {
        let mut told = Told::stopped(1_000, Some(1_000));
        for now in [2_000, 3_000, 4_000] {
            assert_eq!(told.next(), Some(now - 1_000 + 60));
            told.stop_again(now, Trigger::ConditionMet, Some(now));
        }
        told
    };
    let told = started_three_times();
    assert_eq!(told.never(), Some(NoResume::KeepsStopping));
    assert!(!told.task().can_decline_resume());
    let says = "no resume by itself: it keeps stopping at limits that are over";
    assert_eq!(told.task().no_resume().unwrap().to_string(), says);

    // A person looked at it, so all of it begins anew.
    for trigger in [Trigger::Resume, Trigger::Retry] {
        let mut resumed = started_three_times();
        resumed.stop_again(5_000, trigger, Some(5_000));
        for now in [6_000, 7_000, 8_000] {
            assert!(resumed.next().is_some(), "{trigger} {now}");
            resumed.stop_again(now, Trigger::ConditionMetAtLimit, Some(now));
        }
        assert_eq!(resumed.never(), Some(NoResume::KeepsStopping), "{trigger}");
    }
}

#[test]
fn a_task_that_really_waited_for_a_limit_begins_the_count_of_the_others_anew() {
    let mut told = Told::stopped(1_000, Some(1_000));
    told.stop_again(2_000, Trigger::ConditionMet, Some(2_000));
    told.stop_again(3_000, Trigger::ConditionMet, Some(3_000));
    // One second is left of it.
    told.stop_again(3_999, Trigger::ConditionMet, Some(4_000));
    for now in [5_000, 6_000, 7_000] {
        told.stop_again(now, Trigger::ConditionMet, Some(now));
        assert_eq!(told.next(), Some(now + 60));
    }
    told.stop_again(8_000, Trigger::ConditionMet, Some(8_000));
    assert_eq!(told.never(), Some(NoResume::KeepsStopping));
}

#[test]
fn a_clock_that_is_set_does_not_let_an_agent_go_around_in_circles() {
    // Each end is one second after the last one. The clock is set back during the second run, and
    // the task waits until it is there again.
    let mut told = Told::stopped(9_000, Some(5_000));
    let mut starts = 0;
    while let Some(due) = told.next() {
        starts += 1;
        assert!(starts < 100, "it goes around in circles");
        let now = if starts == 2 { 100 } else { due };
        told.stop_again(now, Trigger::ConditionMet, Some(5_000 + starts));
    }
    assert_eq!(told.never(), Some(NoResume::KeepsStopping));
    // Two before that, one for the end that seemed to be still to come, and three more.
    assert_eq!(starts, 6);

    // An agent that names the same end is found by any clock.
    for now in [1, 5_000, 90_000] {
        let mut same = Told::stopped(9_000, Some(5_000));
        same.stop_again(now, Trigger::ConditionMet, Some(5_000));
        assert_eq!(same.never(), Some(NoResume::SameLimit), "{now}");
    }
}

#[test]
fn everything_else_that_happens_to_the_task_ends_the_wait() {
    for trigger in [
        Trigger::Drop,
        Trigger::Retry,
        Trigger::RetryAtLimit,
        Trigger::Resume,
        Trigger::ConditionMet,
        Trigger::ConditionMetAtLimit,
    ] {
        let mut told = Told::stopped(100, Some(5_000));
        told.fire(200, trigger);
        assert_eq!(told.never(), None, "{trigger}");
        assert!(!told.task().can_decline_resume(), "{trigger}");
    }
    let mut lost = Told::stopped(100, Some(5_000)).task();
    lost.lose_state("not readable".to_owned());
    assert_eq!((lost.next_start(), lost.no_resume()), (None, None));
}

#[test]
fn a_conversation_in_which_nothing_happened_changes_nothing_about_the_wait() {
    let stop = || limited(Some(5_000));
    let mut told = Told::stopped(100, Some(5_000));
    told.talk_without_a_word(stop());
    assert_eq!(told.next(), Some(5_060));

    // What a person decided holds too.
    told.record(100, Event::ResumeDeclined(ResumeDeclined {}));
    told.talk_without_a_word(stop());
    assert_eq!(told.never(), Some(NoResume::Declined));

    // They are asked what to do about a conversation that is gone.
    let mut gone = Told::stopped(100, Some(5_000));
    gone.fire(200, Trigger::Resume);
    gone.fire(200, Trigger::ConversationGone);
    assert_eq!(gone.never(), None);
}

#[test]
fn a_changed_git_setting_keeps_the_task_waiting_for_a_person() {
    let mut told = Told::new();
    told.changes_setting();
    told.record(100, Event::StateChanged(limited(Some(5_000))));
    assert_eq!(told.never(), Some(NoResume::SettingsChanged));
    assert!(!told.task().can_decline_resume());

    // Without a known end, that is the reason.
    let mut unknown = Told::new();
    unknown.changes_setting();
    unknown.record(100, Event::StateChanged(limited(None)));
    assert_eq!(unknown.never(), Some(NoResume::TimeUnknown));
}

#[test]
fn a_task_that_waits_for_its_slot_says_who_started_it() {
    for (trigger, by) in [
        (Trigger::ConditionMetAtLimit, Some(StartReason::LimitOver)),
        (Trigger::RetryAtLimit, None),
    ] {
        let mut told = Told::stopped(100, Some(5_000));
        told.fire(5_100, trigger);
        assert_eq!(StartReport::of(&told.task()).queued_by, by, "{trigger}");
        // It waits no more.
        told.fire(5_200, Trigger::SlotFreed);
        assert_eq!(StartReport::of(&told.task()).queued_by, None, "{trigger}");
    }
}

/// The retries of a task are for what its agent can fix.
#[test]
fn a_resume_after_a_limit_uses_up_no_automatic_retry() {
    let mut told = Told::new();
    told.record(
        0,
        Event::ConfigRecorded(ConfigRecorded {
            retry: RetryRule {
                max: 1,
                wait: Duration::from_secs(60),
                on: vec![Failure::Agent],
            },
            ..sample_config()
        }),
    );
    told.record(100, Event::StateChanged(limited(Some(5_000))));
    assert_eq!(told.next(), Some(5_060));
    told.stop_again(5_100, Trigger::ConditionMet, Some(9_000));
    let report = told.task().retries.report().unwrap();
    assert_eq!((report.had, report.left), (0, 1));

    // Its next run fails, and that is retried.
    told.fire(9_100, Trigger::ConditionMet);
    told.fire(9_100, Trigger::PreparationSucceeded);
    let failed = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "it".to_owned());
    let failed = failed.unwrap().with_failure(Some(Failure::Agent));
    told.record(9_200, Event::StateChanged(failed));
    let next = told.task().next_start().unwrap();
    assert_eq!((next.at, next.why), (at(9_260), StartReason::AutoRetry));
}

#[test]
fn a_task_without_a_limit_says_nothing_about_one() {
    let says = |told: &Told| serde_json::to_string(&told.task()).unwrap();
    assert!(!says(&Told::new()).contains("limit_wait"));
    assert!(says(&Told::stopped(100, None)).contains("limit_wait"));
}

#[test]
fn a_person_can_keep_nook_from_resuming_a_task_that_waits_for_a_limit() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let fire = |store: &mut EventStore, trigger| {
        let state = store.task(id).unwrap().state;
        let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
        store.change_state(id, change).unwrap();
    };
    fire(&mut store, Trigger::PreparationSucceeded);
    let refused = store.decline_resume(id).unwrap_err().to_string();
    let says = "task 1 has started already and is running; `nook task stop 1` stops it";
    assert_eq!(refused, says);
    store.change_state(id, limited(Some(5_000))).unwrap();

    // Also if Nook could not start it when that was due.
    let planned = store.task(id).unwrap().next_start().unwrap();
    store
        .record_start_failed(id, planned, "no settings".to_owned())
        .unwrap();
    assert_eq!(store.task(id).unwrap().next_start(), None);
    let declined = store.decline_resume(id).unwrap();

    assert_eq!(declined, store.task(id).unwrap());
    assert_eq!(declined.state, TaskState::Error);
    assert_eq!(declined.no_resume(), Some(NoResume::Declined));
    assert_eq!(declined.planned_start(), None);
    assert_eq!(declined.start_failed, None);
    let events = store.events(id).unwrap().len();
    let refused = store.decline_resume(id).unwrap_err().to_string();
    let says = "task 1 is error and does not wait for the end of a usage limit, so nothing was \
                changed";
    assert_eq!(refused, says);
    assert_eq!(store.events(id).unwrap().len(), events);

    fire(&mut store, Trigger::RetryAtLimit);
    let refused = store.decline_resume(id).unwrap_err().to_string();
    let says = "task 1 is queued and starts when it is its turn, so nothing was changed; `nook \
                task drop 1` cancels it";
    assert_eq!(refused, says);
}

#[test]
fn a_task_that_waits_for_a_retry_cannot_decline_a_resume() {
    let retried = crate::retry::auto::samples::will_be_retried();
    assert!(retried.next_start().is_some());
    assert!(!retried.can_decline_resume());
}

#[test]
fn each_step_is_only_of_the_change_that_it_is_about() {
    for (from, trigger, step) in [
        (TaskState::Error, Trigger::ConditionMet, true),
        (TaskState::Error, Trigger::ConditionMetAtLimit, true),
        // About the disk space and the memory.
        (TaskState::Queued, Trigger::ConditionMet, false),
        (TaskState::Error, Trigger::Resume, false),
    ] {
        let change = StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        let over = step.then_some(LimitStep::Over);
        assert_eq!(change.limit_step, over, "{from} {trigger}");
        assert_eq!(change.is_by_nook(), step, "{from} {trigger}");
    }
    assert!(!limited(None).is_by_nook());
    let failed: Option<StartFailed> = Told::stopped(1, None).task().start_failed;
    assert_eq!(failed, None);
}
