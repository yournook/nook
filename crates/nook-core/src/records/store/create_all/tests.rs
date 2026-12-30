use nook_protocol::event::{Event, TaskCreated};

use crate::records::store::fixture::{Fixture, created};
use crate::records::task::{Task, TaskId, TaskState};

fn waiting(branch: &str, after: &[TaskId]) -> TaskCreated {
    TaskCreated {
        state: TaskState::Waiting,
        after: after.to_vec(),
        ..created(branch)
    }
}

fn queued(branch: &str) -> TaskCreated {
    TaskCreated {
        state: TaskState::Queued,
        ..created(branch)
    }
}

#[test]
fn an_attempt_shows_the_tasks_as_they_would_be_and_records_nothing_by_itself() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.create_task(|_| created("nook/1")).unwrap();
    let before = store.last_seq().unwrap();
    let recorded = store.recorded.subscribe();
    let mut create = |is_recorded| {
        let mut attempt = store.attempt().unwrap();
        assert_eq!(attempt.tasks().len(), 1);
        let first = attempt.next_id();
        let second = TaskId::new(first.get() + 1).unwrap();
        let events = vec![
            (first, Event::TaskCreated(queued("nook/2"))),
            (second, Event::TaskCreated(waiting("nook/3", &[first]))),
        ];
        attempt.add(events).unwrap();
        let made: Vec<_> = attempt.tasks().values().skip(1).cloned().collect();
        if is_recorded {
            attempt.record().unwrap();
        }
        made
    };
    let said = |tasks: &[Task]| -> Vec<_> {
        let of = |task: &Task| {
            let place = task.turn.as_ref().and_then(|turn| turn.place);
            (task.id.get(), place, task.held_back_by.len())
        };
        tasks.iter().map(of).collect()
    };

    let tried = create(false);

    assert_eq!(said(&tried), [(2, Some(1), 0), (3, Some(2), 1)]);
    assert!(!recorded.has_changed().unwrap());
    let made = create(true);
    assert_eq!(said(&made), said(&tried));
    assert!(recorded.has_changed().unwrap());
    assert_eq!(store.last_seq().unwrap(), before + 2);
    assert_eq!(fixture.open().tasks().unwrap()[1..], made);
}

#[test]
fn if_one_cannot_be_created_none_is() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut attempt = store.attempt().unwrap();
    let id = |id| TaskId::new(id).unwrap();
    // The last one can be created, which does not make up for the one before it.
    let events = [(1, "same"), (2, "same"), (3, "other")];
    let events = events.map(|(task, branch)| (id(task), Event::TaskCreated(queued(branch))));
    attempt.add(events.into()).unwrap();
    assert_eq!(
        attempt.record().unwrap_err().to_string(),
        "the branch \"same\" is already used by task 1"
    );
    assert_eq!(store.tasks().unwrap(), []);
    assert_eq!(fixture.open().tasks().unwrap(), []);
}
