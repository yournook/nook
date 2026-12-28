//! The order in which the event store starts tasks, and what it says about it before.
//! They protect `docs/task-model.md#which-task-is-next`.

use std::collections::BTreeSet;
use std::num::NonZeroUsize;

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::Config;

use super::Priority::{self, Low, Normal, Urgent};
use super::{Reschedule, TakenOver};
use crate::Error;
use crate::event::{Event, NotDropped, Retry, StateChanged, TaskCreated};
use crate::hold::{Hold, Limits};
use crate::pull_request::closing::samples::sample_not_dropped;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::{ClosedInQueue, PullRequestState, PullRequestStatus};
use crate::store::EventStore;
use crate::store::fixture::{Fixture, change};
use crate::task::TaskState::{self, Cleaned, Dropped, Failed, Passed, Preparing, Queued, Waiting};
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

const ONE: &Limits = &Limits::new(NonZeroUsize::MIN);

/// A project with one slot, in which task 1 runs.
struct Project {
    store: EventStore,
    _fixture: Fixture,
}

impl Project {
    /// The tasks from 2 on, each with its priority and what it waits for.
    fn new(tasks: &[(Priority, &[u64])]) -> Self {
        let fixture = Fixture::new();
        let mut project = Self {
            store: fixture.open(),
            _fixture: fixture,
        };
        project.add(Normal, &[]);
        for (priority, after) in tasks {
            project.add(*priority, after);
        }
        project
    }

    fn add(&mut self, priority: Priority, after: &[u64]) {
        let created = |id: TaskId, trigger: Trigger, _: Option<Hold>| {
            let (branch, worktree) = (format!("nook/{id}"), format!("/w/{id}").into());
            let created = TaskCreated::new(trigger, branch, worktree, "test".to_owned())?;
            Ok(TaskCreated {
                priority,
                ..created
            })
        };
        let added = { &mut self.store }.request_task(ONE, false, &ids(after), &[], created);
        let added = added.unwrap();
        assert_eq!(self.task(added.id.get()), added);
    }

    fn task(&self, id: u64) -> Task {
        self.store.task(id_of(id)).unwrap()
    }

    fn state(&self, id: u64) -> TaskState {
        self.task(id).state
    }

    fn move_to(&mut self, id: u64, to: TaskState) {
        let change = change(self.state(id), to, "test");
        self.store.change_state(id_of(id), change).unwrap();
    }

    fn change(
        &mut self,
        id: u64,
        priority: Option<Priority>,
        after: &[u64],
        not_after: &[u64],
    ) -> Result<Task, Error> {
        let (after, not_after) = (ids(after), ids(not_after));
        let change = Reschedule {
            priority,
            after,
            not_after,
            agent: None,
        };
        self.store.reschedule(id_of(id), &change)
    }

    /// The tasks in the order in which Nook says that they start.
    fn told(&self) -> Vec<u64> {
        let tasks = self.store.tasks().unwrap();
        let place = |task: &Task| Some((task.turn.as_ref()?.place?, task.id.get()));
        let mut told: Vec<_> = tasks.iter().filter_map(place).collect();
        told.sort_unstable();
        told.into_iter().map(|(_, id)| id).collect()
    }

    /// The tasks in the order in which they start if every one passes.
    fn started(&mut self) -> Vec<u64> {
        let mut started = Vec::new();
        loop {
            let tasks = self.store.tasks().unwrap();
            for task in tasks.iter().filter(|task| task.state.is_active()) {
                self.move_to(task.id.get(), Passed);
            }
            match self.store.start_next(ONE).unwrap() {
                Some(task) => started.push(task.id.get()),
                None => return started,
            }
        }
    }

    #[track_caller]
    fn assert_order(mut self, order: &[u64]) {
        assert_eq!(self.told(), order);
        assert_eq!(self.started(), order);
    }

    /// The tasks that this one is stuck behind.
    fn stuck_behind(&self, id: u64) -> Vec<(u64, TaskState)> {
        let task = self.task(id);
        let holders = task.stuck_behind().iter();
        holders.map(|it| (it.task.get(), it.state)).collect()
    }
}

fn id_of(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

fn ids(ids: &[u64]) -> Vec<TaskId> {
    ids.iter().copied().map(id_of).collect()
}

#[test]
fn the_highest_priority_starts_first_and_then_the_oldest() {
    let tasks: [(Priority, &[u64]); 5] = [
        (Normal, &[]),
        (Low, &[]),
        (Urgent, &[]),
        (Urgent, &[]),
        (Normal, &[]),
    ];
    Project::new(&tasks).assert_order(&[4, 5, 2, 6, 3]);
}

#[test]
fn a_task_takes_over_the_priority_of_one_that_waits_for_it_through_another() {
    let tasks: [(Priority, &[u64]); 4] =
        [(Normal, &[]), (Low, &[]), (Normal, &[3]), (Urgent, &[4])];
    let project = Project::new(&tasks);

    let from_5 = TakenOver {
        priority: Urgent,
        from: id_of(5),
    };
    let taken_over = |id| project.task(id).turn.unwrap().taken_over;
    assert_eq!(
        [2, 3, 4, 5].map(taken_over),
        [None, Some(from_5), Some(from_5), None]
    );
    assert_eq!(project.task(3).priority, Low);
    assert_eq!(project.task(3).effective_priority(), Urgent);
    project.assert_order(&[3, 4, 5, 2]);
}

#[test]
fn a_task_takes_over_nothing_from_one_with_the_same_priority() {
    for priority in [Low, Normal, Urgent] {
        let project = Project::new(&[(priority, &[]), (priority, &[2])]);
        let turn = project.task(2).turn.unwrap();
        assert_eq!(turn.taken_over, None, "{priority}");
    }
}

#[test]
fn a_change_moves_a_task_and_those_that_it_waits_for() {
    let tasks: [(Priority, &[u64]); 4] =
        [(Normal, &[]), (Low, &[]), (Normal, &[3]), (Urgent, &[4])];
    let changed = |id, priority, after: &[u64], not_after: &[u64]| {
        let mut project = Project::new(&tasks);
        let returned = project.change(id, priority, after, not_after).unwrap();
        assert_eq!(project.task(id), returned);
        project
    };
    changed(2, Some(Urgent), &[], &[]).assert_order(&[2, 3, 4, 5]);
    changed(5, Some(Low), &[], &[]).assert_order(&[2, 3, 4, 5]);
    changed(5, None, &[], &[4]).assert_order(&[5, 2, 3, 4]);
    changed(5, Some(Low), &[2, 3], &[4]).assert_order(&[2, 3, 4, 5]);
    changed(3, None, &[2], &[]).assert_order(&[2, 3, 4, 5]);
}

#[test]
fn without_its_last_dependency_a_task_is_queued_and_with_a_new_one_it_waits_again() {
    let mut project = Project::new(&[(Normal, &[1]), (Normal, &[1, 2])]);
    let still = project.change(3, None, &[], &[1]).unwrap();
    assert_eq!((still.state, still.after), (Waiting, ids(&[2])));

    let free = project.change(3, None, &[], &[2]).unwrap();
    assert_eq!((free.state, free.after), (Queued, Vec::new()));
    assert_eq!(free.held_back_by, Vec::new());
    assert_eq!(project.store.start_next(ONE).unwrap(), None);

    let again = project.change(3, None, &[1], &[]).unwrap();
    assert_eq!(again.state, Waiting);
    assert_eq!(again.held_back_by.len(), 1);
}

#[test]
fn a_change_that_makes_no_sense_is_refused_and_one_that_changes_nothing_is_not_recorded() {
    let mut project = Project::new(&[(Normal, &[1]), (Normal, &[2])]);
    let seq = project.store.last_seq().unwrap();
    let mut refused = |id, after: &[u64], not_after: &[u64]| {
        let refused = project.change(id, Some(Urgent), after, not_after);
        refused.unwrap_err().to_string()
    };
    assert_eq!(
        refused(2, &[3], &[1]),
        "the tasks would wait for each other in a circle: task 2 needs task 3 needs task 2"
    );
    assert_eq!(refused(2, &[], &[3]), "task 2 does not wait for task 3");
    assert_eq!(
        refused(1, &[], &[]),
        "task 1 is preparing; only a waiting or queued task can be changed"
    );
    assert_eq!(
        refused(2, &[9], &[]),
        Error::TaskNotFound { id: id_of(9) }.to_string()
    );

    project.change(2, Some(Normal), &[1], &[]).unwrap();
    assert_eq!(project.store.last_seq().unwrap(), seq);
    project.assert_order(&[2, 3]);
}

#[test]
fn a_retry_goes_behind_the_others_and_a_task_that_waits_again_keeps_its_place() {
    let mut project = Project::new(&[(Normal, &[]), (Normal, &[]), (Normal, &[])]);
    let since = project.task(3).turn.unwrap().since;
    // Task 3 waits and is queued again, which is not a new wish of the user.
    project.change(3, None, &[1], &[]).unwrap();
    project.change(3, None, &[], &[1]).unwrap();
    assert_eq!(project.task(3).turn.unwrap().since, since);

    project.move_to(1, Failed);
    project.store.start_next(ONE).unwrap();
    project.move_to(1, Queued);
    assert_eq!(project.told(), [3, 4, 1]);
    project.assert_order(&[3, 4, 1]);
}

#[test]
fn the_tasks_behind_a_dropped_one_are_stuck_until_a_person_frees_them() {
    // Task 3 needs task 2, and task 4 needs task 3.
    let mut project = Project::new(&[(Normal, &[]), (Normal, &[2]), (Normal, &[3])]);
    assert_eq!(project.stuck_behind(3), []);
    project.move_to(2, Dropped);
    for id in [3, 4] {
        assert_eq!(project.stuck_behind(id), [(2, Dropped)], "task {id}");
        assert_eq!((project.state(id), project.told()), (Waiting, vec![]));
    }

    // Dropping task 3 too leaves task 4 to the person.
    project.move_to(3, Dropped);
    assert_eq!(project.stuck_behind(4), [(3, Dropped)]);
    let freed = project.change(4, None, &[], &[3]).unwrap();
    assert_eq!((freed.state, freed.stuck_behind()), (Queued, &[][..]));
    project.assert_order(&[4]);
}

/// Each of these can be the last thing that is recorded for a while, so each of them arranges the
/// tasks anew.
#[test]
fn a_task_whose_drop_was_refused_has_no_place_nor_have_those_that_need_it() {
    let mut project = Project::new(&[(Urgent, &[]), (Normal, &[]), (Normal, &[2])]);
    let record = |project: &mut Project, event| project.store.record(id_of(2), event).unwrap();
    let on_github = |state| {
        let status = PullRequestStatus {
            state,
            ..sample_status()
        };
        Event::PullRequestObserved(Box::new(status))
    };
    project.move_to(2, Failed);
    let opened = Event::PullRequestRecorded(sample_pull_request());
    record(&mut project, opened);
    record(&mut project, on_github(PullRequestState::Closed));
    let by_nook = StateChanged {
        auto_retry: true,
        retry: Some(Retry {
            prompt: None,
            agent: "test".to_owned(),
            interactive: false,
            fix: Vec::new(),
        }),
        ..change(Failed, Queued, "again")
    };
    project.store.change_state(id_of(2), by_nook).unwrap();
    // As long as a rule may only drop it, it keeps its place.
    let task = project.task(2);
    assert_eq!(task.closed_in_queue(), Some(ClosedInQueue::Held));
    assert_eq!(project.told(), [2, 3, 4]);
    record(&mut project, Event::NotDropped(sample_not_dropped()));
    assert_eq!(project.told(), [2, 3, 4]);

    let refused = NotDropped {
        refused: true,
        ..sample_not_dropped()
    };
    record(&mut project, Event::NotDropped(refused));
    assert_eq!(project.told(), [3]);
    assert_eq!((project.state(2), project.state(4)), (Queued, Waiting));
    // Also if it waits for another task itself.
    project.change(2, None, &[3], &[]).unwrap();
    assert_eq!((project.state(2), project.told()), (Waiting, vec![3]));
    project.change(2, None, &[], &[3]).unwrap();

    record(&mut project, on_github(PullRequestState::Open));
    project.assert_order(&[2, 3, 4]);
}

#[test]
fn only_a_task_that_was_given_up_leaves_the_others_to_a_person() {
    for &state in <TaskState as strum::VariantArray>::VARIANTS {
        if state.is_done() {
            continue;
        }
        let mut project = Project::new(&[(Normal, &[]), (Normal, &[2])]);
        project.move_to(2, state);
        let is_stuck = !project.stuck_behind(3).is_empty();
        assert_eq!(is_stuck, matches!(state, Cleaned | Dropped), "{state}");
        let has_place = project.task(3).turn.unwrap().place.is_some();
        assert_eq!(has_place, !state.is_finished(), "{state}");
    }
}

#[test]
fn a_task_from_before_the_priorities_is_normal() {
    let created = crate::store::fixture::created("nook/1");
    let stored = serde_json::to_value(&created).unwrap();
    assert_eq!(stored.get("priority"), None);
    let read: TaskCreated = serde_json::from_value(stored).unwrap();
    assert_eq!(read.priority, Normal);
}

/// The next task by the rules as the user reads them, from what was asked for alone: of the
/// open tasks that wait for nothing, the one that the highest priority waits for or that has
/// it, and of these the oldest.
fn next_by_the_rules(wishes: &[(Priority, BTreeSet<u64>)], started: &[u64]) -> Option<u64> {
    let open = |id: &u64| *id != 1 && !started.contains(id);
    let after = |id: u64| &wishes[usize::try_from(id).unwrap() - 1].1;
    let needs = |from: u64, on: u64| {
        let mut reached = BTreeSet::from([from]);
        for _ in wishes {
            let next: Vec<_> = reached.iter().flat_map(|&id| after(id)).copied().collect();
            reached.extend(next);
        }
        reached.contains(&on)
    };
    let all = || (1..).take(wishes.len()).filter(open);
    let highest = |on: u64| {
        let waiting = all().filter(|&from| needs(from, on));
        let priorities = waiting.map(|from| wishes[usize::try_from(from).unwrap() - 1].0);
        priorities.max().unwrap()
    };
    let ready = all().filter(|&id| !after(id).iter().any(open));
    ready.min_by_key(|&id| (std::cmp::Reverse(highest(id)), id))
}

fn priority() -> impl Strategy<Value = Priority> {
    select(vec![Low, Normal, Urgent])
}

proptest! {
    // Every case has a database of its own.
    #![proptest_config(Config::with_cases(48))]

    #[test]
    fn tasks_start_by_the_rules_and_as_was_told(
        tasks in vec((priority(), vec(0..9_u64, 0..3)), 1..9),
        changes in vec((2..10_u64, priority(), 1..10_u64, any::<bool>()), 0..6),
    ) {
        let mut project = Project::new(&[]);
        let mut wishes = vec![(Normal, BTreeSet::new())];
        for (id, (priority, after)) in (2..).zip(tasks) {
            let after: BTreeSet<u64> = after.iter().map(|on| on % (id - 1) + 1).collect();
            project.add(priority, &after.iter().copied().collect::<Vec<_>>());
            wishes.push((priority, after));
        }
        for (id, priority, on, adds) in changes {
            let (after, not_after) = if adds { (vec![on], vec![]) } else { (vec![], vec![on]) };
            // It is refused if it makes no sense.
            if project.change(id, Some(priority), &after, &not_after).is_ok() {
                let wish = &mut wishes[usize::try_from(id).unwrap() - 1];
                wish.0 = priority;
                if adds { wish.1.insert(on) } else { wish.1.remove(&on) };
            }
        }

        let mut expected = Vec::new();
        while let Some(next) = next_by_the_rules(&wishes, &expected) {
            expected.push(next);
        }
        prop_assert_eq!(expected.len(), wishes.len() - 1);
        prop_assert_eq!(project.told(), expected.clone());
        prop_assert_eq!(project.state(1), Preparing);
        prop_assert_eq!(project.started(), expected);
    }
}
