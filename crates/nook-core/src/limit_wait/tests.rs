use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_agent::ReachedLimit;

use super::{LimitStep, NoResume};
use crate::by_hand::samples::sample_by_hand;
use crate::cause::SmallStep;
use crate::config::event::samples::sample_config;
use crate::config::{Failure, RetryRule};
use crate::event::{
    CommitsFound, ConfigRecorded, Event, HeardOfRefs, RecordedEvent, RefChange, RefsChanged,
    ResumeDeclined, RetryTakenOver, StartFailed, StateChanged,
};
use crate::lead::event::samples::sample_acted;
use crate::next_start::{NextStart, StartReason, StartReport};
use crate::store::EventStore;
use crate::store::fixture::{Fixture, created};
use crate::task::event::samples::sample_limit;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

/// In seconds.
const HOUR: u64 = 3_600;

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

    /// Nook starts the task again at `now`, and its agent begins at `begins`, and stops at `stops` at
    /// a limit which is over at `end`.
    fn work_again(&mut self, now: u64, [begins, stops, end]: [u64; 3]) {
        self.fire(now, Trigger::ConditionMetAtLimit);
        self.fire(begins, Trigger::SlotFreed);
        self.fire(begins, Trigger::PreparationSucceeded);
        self.record(stops, Event::StateChanged(limited(Some(end))));
    }

    /// Nook starts the task again at `now`, and that fails at `fails` in the state `from`, before
    /// its agent starts.
    fn fail_start(&mut self, now: u64, fails: u64, from: TaskState) {
        self.fire(now, Trigger::ConditionMet);
        if from == TaskState::Running {
            self.fire(now, Trigger::PreparationSucceeded);
        }
        let end = StateChanged::new(from, Trigger::DaemonCrashed, "it crashed".to_owned());
        let end = StateChanged {
            limit_step: Some(LimitStep::StillWaits),
            ..end.unwrap()
        };
        self.record(fails, Event::StateChanged(end));
    }

    /// How often Nook starts the task from now on, if its agent stops in the same second each time,
    /// at a limit that is over 30 seconds later.
    fn starts_until_a_person_is_needed(&mut self) -> u32 {
        let mut starts = 0;
        while let Some(due) = self.next() {
            starts += 1;
            assert!(starts < 100, "it goes around in circles");
            self.stop_again(due, Trigger::ConditionMet, Some(due + 30));
        }
        assert_eq!(self.never(), Some(NoResume::NoProgress));
        starts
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
    // A time beyond all that this machine can count is no reason to panic, nor to say nothing.
    let last = Told::stopped(100, Some(i64::MAX.unsigned_abs()));
    assert_eq!(last.never(), Some(NoResume::TimeUnknown));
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
    assert_eq!(told.never(), Some(NoResume::NoProgress));
    assert!(!told.task().can_decline_resume());
    let says = "no resume by itself: it got no further in 3 starts";
    assert_eq!(told.task().no_resume().unwrap().to_string(), says);

    // A person looked at it, so all of it begins anew.
    for trigger in [Trigger::Resume, Trigger::Retry] {
        let mut resumed = started_three_times();
        resumed.stop_again(5_000, trigger, Some(5_000));
        for now in [6_000, 7_000, 8_000] {
            assert!(resumed.next().is_some(), "{trigger} {now}");
            resumed.stop_again(now, Trigger::ConditionMetAtLimit, Some(now));
        }
        assert_eq!(resumed.never(), Some(NoResume::NoProgress), "{trigger}");
    }
}

/// Only a person who starts the agent has looked at the task.
#[test]
fn an_automatic_retry_between_two_limits_does_not_let_an_agent_go_around_in_circles() {
    /// The agent of a resume that begins at `now` fails, and that of the retry stops at `stops`, at
    /// a limit which is over at `end`.
    fn retried(told: &mut Told, now: u64, [stops, end]: [u64; 2]) {
        told.fire(now, Trigger::ConditionMet);
        assert!(told.task().limit_wait.began_last());
        told.fire(now, Trigger::PreparationSucceeded);
        told.fire(now, Trigger::AgentFailed);
        told.fire(stops, Trigger::AutoRetry);
        assert!(!told.task().limit_wait.began_last(), "it is no resume");
        told.fire(stops, Trigger::PreparationSucceeded);
        told.record(stops, Event::StateChanged(limited(Some(end))));
    }

    // Each resume is followed by a retry, and each limit is a new one that ends soon.
    let mut told = Told::stopped(1_000, Some(1_030));
    let mut starts = 0;
    while let Some(due) = told.next() {
        starts += 1;
        assert!(starts < 100, "it goes around in circles");
        retried(&mut told, due, [due + 60, due + 90]);
    }
    assert_eq!((starts, told.never()), (3, Some(NoResume::NoProgress)));

    // The limit is still the one after which Nook had resumed the task.
    for (end, next) in [(5_000, None), (5_001, Some(5_061))] {
        let mut same = Told::stopped(100, Some(5_000));
        retried(&mut same, 5_060, [5_120, end]);
        assert_eq!(same.next(), next, "{end}");
        let never = next.is_none().then_some(NoResume::SameLimit);
        assert_eq!(same.task().no_resume(), never, "{end}");
    }

    // Whether the last of three resumes got further is as without the retry.
    let far = 1_270 + HOUR;
    for (stops, end, next) in [
        (far, 1_271, Some(1_331)),
        (far - 1, 1_271, None),
        (1_300, far - 60, Some(far)),
        (1_300, far - 61, None),
    ] {
        let mut works = Told::stopped(1_000, Some(1_030));
        works.stop_again(1_090, Trigger::ConditionMet, Some(1_120));
        works.stop_again(1_180, Trigger::ConditionMet, Some(1_210));
        retried(&mut works, 1_270, [stops, end]);
        assert_eq!(works.next(), next, "{stops} {end}");
    }
}

/// Nobody has looked at the task then, so the resumes are counted as if the agent had gone on.
#[test]
fn an_agent_that_solves_a_conflict_before_the_gates_changes_nothing_about_the_resumes() {
    let mut told = Told::stopped(1_000, Some(1_030));
    let mut starts = 0;
    while let Some(due) = told.next() {
        starts += 1;
        assert!(starts < 100, "it goes around in circles");
        told.fire(due, Trigger::ConditionMet);
        told.fire(due, Trigger::PreparationSucceeded);
        told.fire(due, Trigger::AgentSucceeded);
        told.fire(due, Trigger::ConflictToSolve);
        assert!(told.task().limit_wait.began_last());
        told.record(due + 60, Event::StateChanged(limited(Some(due + 90))));
    }
    assert_eq!((starts, told.never()), (3, Some(NoResume::NoProgress)));
}

/// While the automatic retries of the project are stopped, see [`crate::retry_stop`].
#[test]
fn a_retry_that_a_person_takes_over_in_the_queue_begins_the_count_of_resumes_anew() {
    // Nook resumes the task at 5,060, that fails, and its retry waits for a slot. Its agent stops at
    // 5,200 at the limit of before again.
    let stopped_again = |is_taken_over: bool| {
        let mut told = Told::stopped(100, Some(5_000));
        told.fire(5_060, Trigger::ConditionMet);
        told.fire(5_060, Trigger::PreparationSucceeded);
        told.fire(5_060, Trigger::AgentFailed);
        told.fire(5_100, Trigger::AutoRetryAtLimit);
        if is_taken_over {
            told.record(5_150, Event::RetryTakenOver(RetryTakenOver::default()));
        }
        told.fire(5_200, Trigger::SlotFreed);
        told.fire(5_200, Trigger::PreparationSucceeded);
        told.record(5_200, Event::StateChanged(limited(Some(5_000))));
        told
    };
    assert_eq!(stopped_again(false).never(), Some(NoResume::SameLimit));
    let mut taken_over = stopped_again(true);
    assert_eq!(taken_over.next(), Some(5_060));

    // As after any other start by a person, it is started three times without getting further.
    let mut by_hand = Told::stopped(100, Some(5_000));
    by_hand.stop_again(5_200, Trigger::Retry, Some(5_000));
    let starts = [&mut taken_over, &mut by_hand].map(Told::starts_until_a_person_is_needed);
    assert_eq!(starts, [3, 3]);
}

/// A person has committed before its agent started, see [`crate::by_hand::start`].
#[test]
fn a_resume_that_gives_its_place_back_is_planned_again_and_does_not_count() {
    let mut told = Told::stopped(100, Some(5_000));
    let Event::StateChanged(stop) = told.0.last().unwrap().event.clone() else {
        panic!("the task has stopped");
    };
    for _ in 0..5 {
        told.fire(5_060, Trigger::ConditionMetAtLimit);
        assert!(told.task().is_begun_by_nook());
        let back = StateChanged {
            from: TaskState::Queued,
            ..StateChanged::back_to(stop.clone())
        };
        told.record(5_060, Event::StateChanged(back));
        assert_eq!(told.next(), Some(5_060));
    }
    assert_eq!(told.starts_until_a_person_is_needed(), 3);

    // A person takes it over, and it goes on whatever they commit.
    let mut told = Told::stopped(100, Some(5_000));
    told.fire(5_060, Trigger::ConditionMetAtLimit);
    told.record(5_070, Event::RetryTakenOver(RetryTakenOver::default()));
    assert!(!told.task().is_begun_by_nook());

    // One whose agent has run counts, also if an automatic retry after it gives its place back.
    let mut told = Told::stopped(100, Some(5_000));
    told.fire(5_060, Trigger::ConditionMet);
    told.fire(5_060, Trigger::PreparationSucceeded);
    told.fire(5_060, Trigger::AgentFailed);
    let Event::StateChanged(stop) = told.0.last().unwrap().event.clone() else {
        panic!("the task has stopped");
    };
    told.fire(5_070, Trigger::AutoRetryAtLimit);
    let back = StateChanged {
        from: TaskState::Queued,
        ..StateChanged::back_to(stop)
    };
    told.record(5_080, Event::StateChanged(back));
    told.stop_again(5_090, Trigger::AutoRetry, Some(5_120));
    assert_eq!(told.starts_until_a_person_is_needed(), 2);
}

/// The person works on their commits for longer than an hour, and undoes them then.
#[test]
fn a_resume_that_gives_its_place_back_does_not_hide_that_the_task_got_further() {
    let mut told = Told::stopped(100, Some(5_000));
    told.work_again(5_060, [5_060, 5_061, 5_091]);
    let Event::StateChanged(stop) = told.0.last().unwrap().event.clone() else {
        panic!("the task has stopped");
    };
    told.fire(5_151, Trigger::ConditionMetAtLimit);
    let back = StateChanged {
        from: TaskState::Queued,
        ..StateChanged::back_to(stop)
    };
    told.record(5_160, Event::StateChanged(back));
    let later = 5_060 + HOUR;
    told.stop_again(later, Trigger::ConditionMet, Some(later + 30));
    assert_eq!(told.starts_until_a_person_is_needed(), 2);
}

/// Nook does that by itself too, and the event does not say who it was.
#[test]
fn a_run_of_the_checks_alone_says_nothing_about_who_looked_at_the_task() {
    for (checks, starts_left) in [
        (Trigger::Update, 1),
        (Trigger::Recheck, 1),
        // A person started the agent.
        (Trigger::Retry, 3),
        (Trigger::RetryAtLimit, 3),
    ] {
        let mut told = Told::stopped(1_000, Some(1_030));
        told.stop_again(1_090, Trigger::ConditionMet, Some(1_120));
        told.fire(1_180, Trigger::ConditionMet);
        for trigger in [
            Trigger::PreparationSucceeded,
            Trigger::AgentSucceeded,
            Trigger::CheckFailed,
            checks,
        ] {
            told.fire(1_180, trigger);
        }
        if told.task().state == TaskState::Queued {
            told.fire(1_180, Trigger::SlotFreed);
        }
        if told.task().state == TaskState::Verifying {
            told.fire(1_180, Trigger::CheckFailed);
            told.fire(1_180, Trigger::AutoRetry);
        }
        told.fire(1_180, Trigger::PreparationSucceeded);
        told.record(1_180, Event::StateChanged(limited(Some(1_210))));
        assert_eq!(
            told.starts_until_a_person_is_needed(),
            starts_left,
            "{checks}"
        );
    }
}

/// No person looked at the task.
#[test]
fn an_agent_that_a_lead_starts_does_not_begin_the_count_of_resumes_anew() {
    for (by_lead, starts_left) in [(true, 1), (false, 3)] {
        let mut told = Told::stopped(1_000, Some(1_030));
        told.stop_again(1_090, Trigger::ConditionMet, Some(1_120));
        told.fire(1_180, Trigger::ConditionMet);
        told.fire(1_180, Trigger::PreparationSucceeded);
        told.fire(1_180, Trigger::AgentFailed);
        if by_lead {
            told.record(
                1_180,
                Event::LeadActed(Box::new(sample_acted(Some(SmallStep::Retry), 1))),
            );
        }
        told.stop_again(1_180, Trigger::Retry, Some(1_210));
        assert_eq!(
            told.starts_until_a_person_is_needed(),
            starts_left,
            "{by_lead}"
        );
    }
}

/// Such as one with a short window, which moves with each request.
#[test]
fn an_agent_whose_limits_all_end_soon_is_not_started_for_ever() {
    for trigger in [Trigger::ConditionMet, Trigger::ConditionMetAtLimit] {
        let mut told = Told::stopped(1_000, Some(1_030));
        let mut starts = 0;
        while let Some(due) = told.next() {
            starts += 1;
            assert!(starts < 100, "it goes around in circles");
            told.stop_again(due, trigger, Some(due + 30));
        }
        assert_eq!(starts, 3);
        assert_eq!(told.task().runs, 4);
        assert_eq!(told.never(), Some(NoResume::NoProgress));
    }

    // However long each start waits for its slot: the task gets no further there.
    let mut queued = Told::stopped(1_000, Some(1_030));
    let mut starts = 0;
    while let Some(due) = queued.next() {
        starts += 1;
        assert!(starts < 100, "it goes around in circles");
        let begins = due + 2 * HOUR;
        queued.work_again(due, [begins, begins, begins + 30]);
    }
    assert_eq!((starts, queued.never()), (3, Some(NoResume::NoProgress)));
}

#[test]
fn a_task_goes_on_after_each_limit_that_is_hours_away_however_many_there_are() {
    // A limit of a week can come right after one of five hours.
    let mut told = Told::stopped(1_000, Some(5 * HOUR));
    for wait in [5, 7 * 24, 5, 5, 7 * 24, 7 * 24, 5, 5, 5, 5] {
        let due = told.next().expect("it is resumed");
        told.stop_again(due, Trigger::ConditionMet, Some(due + wait * HOUR));
    }
    assert!(told.next().is_some());

    // The agent worked for most of the five hours, so little of them is left.
    let mut works = Told::stopped(1_000, Some(5 * HOUR));
    for _ in 0..10 {
        let due = works.next().expect("it is resumed");
        let end = due + 5 * HOUR;
        works.work_again(due, [due, end - 1_200, end]);
    }
    assert!(works.next().is_some());
}

#[test]
fn a_start_got_further_if_the_next_one_comes_an_hour_after_its_agent_began() {
    // The last of three starts, whose agent begins at 10 000.
    let third = |stops, end| {
        let mut told = Told::stopped(1_000, Some(1_030));
        told.stop_again(1_090, Trigger::ConditionMet, Some(1_120));
        told.stop_again(1_180, Trigger::ConditionMet, Some(1_210));
        told.work_again(1_270, [10_000, stops, end]);
        told
    };
    let due = 10_000 + HOUR;
    // When the next one is due counts, and also when the end was recorded, if that is later.
    for (stops, end, next) in [
        (10_000, due - 60, Some(due)),
        (10_000, due - 61, None),
        (due, 10_001, Some(10_061)),
        (due - 1, 10_001, None),
    ] {
        let mut told = third(stops, end);
        assert_eq!(told.next(), next, "{stops} {end}");
        if next.is_none() {
            assert_eq!(told.never(), Some(NoResume::NoProgress), "{stops} {end}");
        } else {
            told.fire(due, Trigger::ConditionMet);
            told.fire(due, Trigger::PreparationSucceeded);
            told.record(due, Event::StateChanged(limited(Some(due + 30))));
            // That one was the first of three.
            assert_eq!(told.starts_until_a_person_is_needed(), 2);
        }
    }

    // The second start comes that late, or one second before.
    for (now, more) in [(due, 2), (due - 1, 1)] {
        let mut told = Told::stopped(1_000, Some(1_030));
        told.work_again(1_090, [10_000, 10_000, 10_030]);
        told.stop_again(now, Trigger::ConditionMet, Some(now + 30));
        assert_eq!(told.starts_until_a_person_is_needed(), more, "{now}");
    }
}

#[test]
fn a_start_that_never_came_to_its_agent_is_tried_again_after_a_while_but_not_for_ever() {
    // The daemon can be gone for hours after each of them.
    for (from, gone) in [
        (TaskState::Preparing, 0),
        (TaskState::Preparing, 10 * HOUR),
        (TaskState::Running, 0),
        (TaskState::Running, 10 * HOUR),
    ] {
        let mut told = Told::stopped(100, Some(5_000));
        for wait in [300, HOUR] {
            let due = told.next().unwrap();
            let fails = due + gone;
            told.fail_start(due, fails, from);
            assert_eq!(told.next(), Some(fails + wait), "{from} {gone}");
            assert!(told.task().can_decline_resume());
            assert_eq!(told.task().no_resume(), None);
        }
        let due = told.next().unwrap();
        told.fail_start(due, due + gone, from);
        assert_eq!(told.never(), Some(NoResume::NoProgress), "{from} {gone}");
    }

    // Both kinds of starts got no further.
    let mut mixed = Told::stopped(1_000, Some(1_030));
    mixed.stop_again(1_090, Trigger::ConditionMet, Some(1_120));
    mixed.fail_start(1_180, 1_180, TaskState::Preparing);
    assert_eq!(mixed.next(), Some(1_180 + HOUR));
    mixed.stop_again(1_180 + HOUR, Trigger::ConditionMet, Some(1_190 + HOUR));
    assert_eq!(mixed.never(), Some(NoResume::NoProgress));
}

#[test]
fn a_start_that_never_came_to_its_agent_changes_nothing_else_about_the_limit() {
    let failed = || {
        let mut told = Told::stopped(100, Some(5_000));
        told.fail_start(5_060, 5_060, TaskState::Preparing);
        told
    };
    // It is still known after which limit it was.
    let mut same = failed();
    same.stop_again(5_360, Trigger::ConditionMet, Some(5_000));
    assert_eq!(same.never(), Some(NoResume::SameLimit));

    // The agent ran and then waits for hours, so the next start is the first one again.
    let mut later = failed();
    later.stop_again(5_360, Trigger::ConditionMet, Some(5 * HOUR));
    let due = 5 * HOUR + 60;
    assert_eq!(later.next(), Some(due));
    later.fail_start(due, due, TaskState::Preparing);
    assert_eq!(later.next(), Some(due + 300));

    // It holds after a conversation in which nothing happened, and a person can end it.
    let mut talked = failed();
    let stop = StateChanged::new(
        TaskState::Preparing,
        Trigger::DaemonCrashed,
        "it".to_owned(),
    );
    talked.talk_without_a_word(stop.unwrap());
    assert_eq!(talked.next(), Some(5_360));
    talked.record(5_100, Event::ResumeDeclined(ResumeDeclined {}));
    assert_eq!(talked.never(), Some(NoResume::Declined));

    // A person began that run, so nothing waits.
    let mut resumed = Told::stopped(100, Some(5_000));
    resumed.fire(200, Trigger::Resume);
    let end = StateChanged::new(
        TaskState::Preparing,
        Trigger::DaemonCrashed,
        "it".to_owned(),
    );
    let end = StateChanged {
        limit_step: Some(LimitStep::StillWaits),
        ..end.unwrap()
    };
    resumed.record(200, Event::StateChanged(end));
    assert_eq!(resumed.never(), None);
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
    assert_eq!(told.never(), Some(NoResume::NoProgress));
    // Two before the clock was right again. That looked like a long wait, so there are three more.
    assert_eq!(starts, 5);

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

#[test]
fn a_person_can_decline_a_resume_that_new_commits_put_off() {
    let mut told = Told::stopped(100, Some(5_000));
    let found = |by_hand| {
        Event::CommitsFound(CommitsFound {
            by_hand,
            kept: Vec::new(),
            without_base: false,
        })
    };
    told.record(200, found(Some(Box::new(sample_by_hand()))));
    assert_eq!(told.next(), None);
    assert!(told.task().can_decline_resume());
    // Without the commits, the plan is there again, unless the person declined it.
    let mut declined = Told(told.0.clone());
    told.record(300, found(None));
    assert_eq!(told.next(), Some(5_060));
    declined.record(300, Event::ResumeDeclined(ResumeDeclined {}));
    declined.record(400, found(None));
    assert_eq!(declined.never(), Some(NoResume::Declined));
}
