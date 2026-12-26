//! Changing several tasks in one transaction.

use std::collections::BTreeMap;
use std::slice;

use super::{EventStore, InDatabase as _, begin, insert, lock};
use crate::Error;
use crate::event::Event;
use crate::task::fold::fold_unarranged;
use crate::task::{Task, TaskId};

impl EventStore {
    /// Records the events that `decide` returns for tasks that wait to start, all of them or
    /// none, with what each means for the others. `decide` is given the tasks as they are, and
    /// nothing can change them before its events are recorded. Without any, nothing is.
    ///
    /// None of the events can make a task active, because that is not checked here.
    ///
    /// # Errors
    ///
    /// Returns the error of `decide`, and [`Error::EventStore`] if SQLite fails.
    pub(crate) fn change_all(
        &mut self,
        decide: impl FnOnce(&BTreeMap<TaskId, Task>) -> Result<Vec<(TaskId, Event)>, Error>,
    ) -> Result<(), Error> {
        let path = &self.path;
        // It is rolled back when it is dropped without a commit.
        let tx = begin(&mut self.conn).in_db(path)?;
        let mut then = {
            let mut folded = lock(&self.folded);
            folded.catch_up(&tx, path)?;
            folded.clone()
        };
        let events = decide(&then.tasks)?;
        if events.is_empty() {
            return Ok(());
        }
        for (id, event) in events {
            let settled = then.settle(id, slice::from_ref(&event))?;
            for (id, event) in [(id, event)].into_iter().chain(settled) {
                let recorded = insert(&tx, id, event).in_db(path)?;
                // What it says about the order of the tasks is not needed here.
                let _ = fold_unarranged(&mut then.tasks, &recorded);
            }
        }
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::Error;
    use crate::event::{Event, TaskCreated};
    use crate::queue::Reschedule;
    use crate::store::EventStore;
    use crate::store::fixture::{Fixture, change, created};
    use crate::task::TaskState::{Dropped, Queued, Waiting};
    use crate::task::{TaskId, TaskState};

    fn id(number: u64) -> TaskId {
        TaskId::new(number).unwrap()
    }

    /// Task 1 was dropped, and tasks 2 and 3 wait for it.
    fn two_behind(fixture: &Fixture) -> EventStore {
        let mut store = fixture.open();
        store.create_task(|_| created("nook/1")).unwrap();
        for branch in ["nook/2", "nook/3"] {
            let waiting = TaskCreated {
                state: Waiting,
                after: vec![id(1)],
                ..created(branch)
            };
            store.create_task(|_| waiting).unwrap();
        }
        let failed = change(TaskState::Preparing, TaskState::Failed, "test");
        store.change_state(id(1), failed).unwrap();
        let dropped = change(TaskState::Failed, Dropped, "test");
        store.change_state(id(1), dropped).unwrap();
        store
    }

    fn states(store: &EventStore) -> Vec<TaskState> {
        let tasks = store.tasks().unwrap().into_iter();
        tasks.map(|task| task.state).collect()
    }

    #[test]
    fn several_tasks_are_changed_at_once_and_go_on_in_the_same_step() {
        let fixture = Fixture::new();
        let mut store = two_behind(&fixture);
        let before = store.last_seq().unwrap();
        let recorded = store.recorded.subscribe();

        let free = Reschedule {
            not_after: vec![id(1)],
            ..Reschedule::default()
        };
        let changed = store.change_all(|tasks| {
            let free = |task| Ok((task, Event::Rescheduled(free.of(&tasks[&task])?)));
            [id(2), id(3)].into_iter().map(free).collect()
        });

        changed.unwrap();
        // Two were changed, and each of them was queued.
        assert_eq!(store.last_seq().unwrap(), before + 4);
        assert!(recorded.has_changed().unwrap());
        assert_eq!(states(&store), [Dropped, Queued, Queued]);
        assert_eq!(states(&fixture.open()), [Dropped, Queued, Queued]);
    }

    #[test]
    fn each_change_builds_on_those_before_it() {
        let fixture = Fixture::new();
        let mut store = two_behind(&fixture);
        let free = Reschedule {
            not_after: vec![id(1)],
            ..Reschedule::default()
        };
        let wait_again = Reschedule {
            after: vec![id(1)],
            ..Reschedule::default()
        };

        let changed = store.change_all(|tasks| {
            let change = |it: &Reschedule| Ok((id(2), Event::Rescheduled(it.of(&tasks[&id(2)])?)));
            [free, wait_again].iter().map(change).collect()
        });

        changed.unwrap();
        // The first change queued the task, so the second one has to take that back.
        assert_eq!(states(&store), [Dropped, Waiting, Waiting]);
    }

    #[test]
    fn nothing_is_recorded_without_an_event_or_with_a_mistake() {
        let fixture = Fixture::new();
        let mut store = two_behind(&fixture);
        let before = store.last_seq().unwrap();
        let recorded = store.recorded.subscribe();

        store.change_all(|_| Ok(Vec::new())).unwrap();
        let refused = store.change_all(|_| Err(Error::other("no")));

        assert_eq!(refused.unwrap_err().to_string(), "no");
        assert_eq!(store.last_seq().unwrap(), before);
        assert!(!recorded.has_changed().unwrap());
        assert_eq!(states(&store), [Dropped, Waiting, Waiting]);
    }

    #[test]
    fn if_the_second_change_cannot_be_recorded_the_first_is_not_either() {
        let fixture = Fixture::new();
        let mut store = two_behind(&fixture);
        let before = store.last_seq().unwrap();
        // As if the disk were full once the first task was dropped.
        store
            .conn()
            .execute_batch(
                "CREATE TEMP TRIGGER full BEFORE INSERT ON main.events WHEN NEW.task_id = 3 \
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
            )
            .unwrap();

        let drop = |task| (task, Event::StateChanged(change(Waiting, Dropped, "test")));
        let refused = store.change_all(|_| Ok(vec![drop(id(2)), drop(id(3))]));

        let error = refused.unwrap_err();
        assert!(matches!(error, Error::EventStore { .. }), "{error:?}");
        assert_eq!(store.last_seq().unwrap(), before);
        assert_eq!(states(&store), [Dropped, Waiting, Waiting]);
        assert_eq!(states(&fixture.open()), [Dropped, Waiting, Waiting]);
    }
}
