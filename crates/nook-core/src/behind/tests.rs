//! Which tasks are behind another one, what each way says, and why one is refused.

use std::collections::BTreeMap;

use super::{Behind, Way, ensure_given_up, listed};
use crate::dependency::{Blocker, BlockerStatus};
use crate::event::{Event, TaskCreated};
use crate::issue::known::IssueRef;
use crate::store::EventStore;
use crate::store::fixture::{Fixture, change, created};
use crate::task::TaskState::{self, Cleaned, Dropped, Failed, Merged, Preparing, Queued, Waiting};
use crate::task::{Task, TaskId};

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

fn ids(numbers: &[u64]) -> Vec<TaskId> {
    numbers.iter().map(|&number| id(number)).collect()
}

fn behind(direct: &[u64], through: &[u64]) -> Behind {
    Behind {
        direct: ids(direct),
        through: ids(through),
    }
}

/// A project whose task 1 was dropped.
struct Project {
    store: EventStore,
    _fixture: Fixture,
}

impl Project {
    fn new() -> Self {
        let fixture = Fixture::new();
        let store = fixture.open();
        let mut project = Self {
            store,
            _fixture: fixture,
        };
        project.add(Preparing, &[]);
        project.move_to(1, Failed);
        project.move_to(1, Dropped);
        project
    }

    fn add(&mut self, state: TaskState, after: &[u64]) {
        self.add_blocked(state, after, &[]);
    }

    /// Adds a task whose issue those of the tasks in `blockers` block.
    fn add_blocked(&mut self, state: TaskState, after: &[u64], blockers: &[u64]) {
        let blockers = blockers.iter().map(|&task| Blocker {
            issue: IssueRef {
                repository: None,
                number: 40 + task,
            },
            status: BlockerStatus::Task { task: id(task) },
        });
        let (after, blocked_by) = (ids(after), blockers.collect());
        let init = |id| TaskCreated {
            state,
            after,
            blocked_by,
            ..created(&format!("nook/{id}"))
        };
        self.store.create_task(init).unwrap();
    }

    fn move_to(&mut self, number: u64, to: TaskState) {
        let from = self.store.task(id(number)).unwrap().state;
        let change = change(from, to, "test");
        self.store.change_state(id(number), change).unwrap();
    }

    fn tasks(&self) -> BTreeMap<TaskId, Task> {
        let tasks = self.store.tasks().unwrap().into_iter();
        tasks.map(|task| (task.id, task)).collect()
    }

    fn behind(&self, number: u64) -> Behind {
        Behind::of(id(number), self.tasks().values())
    }

    /// What `way` records for the tasks behind task 1, or why it is refused. None of them has a
    /// worktree.
    fn events(&self, way: Way) -> Result<Vec<(TaskId, Event)>, String> {
        let events = { self.behind(1) }.events(id(1), way, &self.tasks(), |_| false);
        events.map_err(|error| error.to_string())
    }
}

#[test]
fn a_task_that_is_stuck_itself_is_nothing_to_wait_for() {
    let mut project = Project::new();
    project.add(Waiting, &[1]);
    project.add(Dropped, &[]);
    project.add(Cleaned, &[]);
    project.add(Waiting, &[3]);
    // It is stuck behind both, and only through task 5 behind one of them.
    project.add(Waiting, &[4, 5]);
    // It waits, but for a task that can still pass.
    project.add(Preparing, &[]);
    project.add(Waiting, &[7]);

    assert_eq!(
        project.events(Way::WaitFor(id(5))).unwrap_err(),
        "task 5 is stuck itself behind task 3, so whatever waits for it would be too; plan what \
         is behind that one first"
    );
    assert_eq!(
        project.events(Way::WaitFor(id(6))).unwrap_err(),
        "task 6 is stuck itself behind tasks 3, 4, so whatever waits for it would be too; plan \
         what is behind those first"
    );
    assert_eq!(project.events(Way::WaitFor(id(8))).unwrap().len(), 1);
}

#[test]
fn two_tasks_and_a_chain_are_behind_but_not_one_that_has_started() {
    let mut project = Project::new();
    project.add(Waiting, &[1]);
    project.add(Waiting, &[1]);
    // The chain after task 3: task 5 needs task 4, which needs task 3.
    project.add(Waiting, &[3]);
    project.add(Waiting, &[4]);
    // It waits for task 1 itself and through task 5.
    project.add(Waiting, &[1, 5]);
    // They have started, so task 9, which needs one of them, does not wait for task 1.
    project.add(Failed, &[1]);
    project.add(Preparing, &[2]);
    project.add(Waiting, &[7]);

    assert_eq!(project.behind(1), behind(&[2, 3, 6], &[4, 5]));
    assert_eq!(project.behind(3), behind(&[4], &[5, 6]));
    assert_eq!(project.behind(9), Behind::default());
    assert!(project.behind(9).is_empty() && !project.behind(3).is_empty());
    let all: Vec<_> = project.behind(1).all().collect();
    assert_eq!(all, ids(&[2, 3, 6, 4, 5]));
}

#[test]
fn a_task_whose_issue_the_one_of_the_dropped_task_blocks_is_behind_it() {
    let mut project = Project::new();
    project.add_blocked(Waiting, &[], &[1]);
    assert_eq!(project.behind(1), behind(&[2], &[]));

    let on_github = "task 2 waits for task 1 because #41 blocks its issue; remove that on GitHub";
    // Also if a person named the task too, because it would wait all the same.
    project.add_blocked(Waiting, &[1], &[1]);
    let both = format!("{on_github}; {}", on_github.replacen("task 2", "task 3", 1));
    assert_eq!(project.events(Way::DoNotWait).unwrap_err(), both);
    project.add(Queued, &[]);
    assert_eq!(project.events(Way::WaitFor(id(4))).unwrap_err(), both);
    assert_eq!(project.events(Way::DropAll).unwrap().len(), 2);
}

#[test]
fn each_way_says_which_tasks_it_changes_and_which_stay_behind() {
    let (two, one) = (behind(&[2, 3], &[4]), behind(&[2], &[]));
    let (away, other, drop) = (Way::DoNotWait, Way::WaitFor(id(9)), Way::DropAll);
    let says = |behind: &Behind| [away, other, drop].map(|way| behind.says(id(1), way));

    assert_eq!(
        says(&two),
        [
            "takes task 1 away from tasks 2, 3, with task 4 still behind",
            "makes tasks 2, 3 wait for task 9 instead, with task 4 still behind",
            "drops tasks 2, 3, 4",
        ]
    );
    assert_eq!(
        says(&one),
        [
            "takes task 1 away from task 2",
            "makes task 2 wait for task 9 instead",
            "drops task 2",
        ]
    );
    let names = [away, other, drop].map(Way::name);
    assert_eq!(names, ["do not wait", "wait for another", "drop them all"]);
    assert_eq!(listed(&ids(&[4, 6])), "tasks 4, 6");
}

#[test]
fn a_circle_is_refused_for_each_task_that_would_be_in_one() {
    let mut project = Project::new();
    project.add(Waiting, &[1]);
    project.add(Waiting, &[1]);
    project.add(Waiting, &[2, 3]);
    let circle = |tasks| format!("the tasks would wait for each other in a circle: {tasks}");

    let through = project.events(Way::WaitFor(id(4))).unwrap_err();
    let both = [
        circle("task 2 needs task 4 needs task 2"),
        circle("task 3 needs task 4 needs task 3"),
    ];
    assert_eq!(through, both.join("; "));
    // One of the direct ones cannot wait for itself, although the other one could wait for it.
    let itself = project.events(Way::WaitFor(id(2))).unwrap_err();
    assert_eq!(itself, circle("task 2 needs task 2"));
}

#[test]
fn a_closed_task_and_one_that_does_not_exist_are_nothing_to_wait_for() {
    for state in [Merged, Cleaned, Dropped] {
        let mut project = Project::new();
        project.add(Waiting, &[1]);
        project.add(state, &[]);
        let refused = project.events(Way::WaitFor(id(3))).unwrap_err();
        let expected = format!("task 3 is {state}; only an open task can be waited for");
        assert_eq!(refused, expected);
        let refused = project.events(Way::WaitFor(id(9))).unwrap_err();
        assert_eq!(refused, "there is no task 9 in this project");
    }
}

#[test]
fn a_mistake_about_the_other_task_is_told_together_with_those_of_the_waiting_ones() {
    let mut project = Project::new();
    project.add_blocked(Waiting, &[], &[1]);
    assert_eq!(
        project.events(Way::WaitFor(id(9))).unwrap_err(),
        "there is no task 9 in this project; task 2 waits for task 1 because #41 blocks its \
         issue; remove that on GitHub"
    );
}

#[test]
fn two_mistakes_about_the_same_task_are_told_together() {
    let mut project = Project::new();
    project.add_blocked(Waiting, &[1], &[1]);
    project.add(Waiting, &[2]);
    assert_eq!(
        project.events(Way::WaitFor(id(3))).unwrap_err(),
        "task 2 waits for task 1 because #41 blocks its issue; remove that on GitHub; the tasks \
         would wait for each other in a circle: task 2 needs task 3 needs task 2"
    );
}

#[test]
fn only_what_is_behind_a_dropped_or_cleaned_task_needs_a_person() {
    let mut project = Project::new();
    for &state in <TaskState as strum::VariantArray>::VARIANTS {
        project.add(state, &[]);
    }
    for task in project.tasks().values() {
        let is_given_up = matches!(task.state, Dropped | Cleaned);
        assert_eq!(ensure_given_up(task).is_ok(), is_given_up, "{}", task.state);
        if task.state == TaskState::NeedsReview {
            let refused = ensure_given_up(task).unwrap_err().to_string();
            assert!(refused.contains("is needs review; only"), "{refused}");
        }
    }
}
