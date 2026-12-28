//! What holds a task back, see `docs/task-model.md#what-else-holds-a-task-back`.

use std::num::NonZeroUsize;

use super::{Hold, Limits, by_closing, warning};
use crate::event::TaskCreated;
use crate::pull_request::ClosedInQueue;
use crate::queue::{Priority, Reschedule};
use crate::room::{Place, ShortDisk};
use crate::stop::StoppedBy;
use crate::store::EventStore;
use crate::store::fixture::{Fixture, change, created};
use crate::task::TaskState::{self, Failed, NeedsReview, Passed, Preparing, Queued, Waiting};
use crate::task::{Task, TaskId};

/// A project with ten slots, whose tasks are only recorded.
struct Project {
    store: EventStore,
    limits: Limits,
    _fixture: Fixture,
}

impl Project {
    fn new() -> Self {
        let fixture = Fixture::new();
        Self {
            store: fixture.open(),
            limits: Limits::new(NonZeroUsize::new(10).unwrap()),
            _fixture: fixture,
        }
    }

    /// Asks for a task, and returns what holds it back.
    fn add(&mut self, talks: bool, scope: &[&str]) -> (Task, Option<Hold>) {
        let scope: Vec<_> = scope.iter().map(|it| it.parse().unwrap()).collect();
        let mut held = None;
        let asked = { &mut self.store }.request_task(
            &self.limits,
            talks,
            &[],
            &scope,
            |id, trigger, hold| {
                held = hold;
                let worktree = format!("/w/{id}").into();
                TaskCreated::new(trigger, format!("nook/{id}"), worktree, "test".to_owned())
            },
        );
        (asked.unwrap(), held)
    }

    fn move_to(&mut self, id: u64, to: TaskState) {
        let from = self.state(id);
        let moved = self.store.change_state(id_of(id), change(from, to, "test"));
        moved.unwrap();
    }

    fn state(&self, id: u64) -> TaskState {
        self.store.task(id_of(id)).unwrap().state
    }

    fn same_files(&self, id: u64) -> Vec<TaskId> {
        self.store.task(id_of(id)).unwrap().same_files().to_vec()
    }

    fn start(&mut self) -> Option<u64> {
        let started = self.store.start_next(&self.limits).unwrap();
        started.map(|task| task.id.get())
    }
}

fn id_of(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

#[test]
fn tasks_that_may_change_the_same_files_run_one_after_the_other_and_others_go_first() {
    let mut project = Project::new();
    assert_eq!(project.add(false, &["src/**"]).1, None);
    let (second, held) = project.add(false, &["docs/*", "**/*.rs"]);
    assert_eq!(held, Some(Hold::SameFiles(vec![id_of(1)])));
    assert_eq!(
        (second.state, second.same_files()),
        (Queued, &[id_of(1)][..])
    );
    let urgent = Reschedule {
        priority: Some(Priority::Urgent),
        ..Reschedule::default()
    };
    project.store.reschedule(id_of(2), &urgent).unwrap();
    assert_eq!(project.start(), None);

    // They wait only because task 2 is queued, and go first because they can start.
    assert_eq!(project.add(false, &["web/*.css"]).1, Some(Hold::Others));
    assert_eq!(project.add(false, &[]).1, Some(Hold::Others));
    assert_eq!((project.start(), project.start()), (Some(3), Some(4)));
    assert_eq!(project.start(), None);

    project.move_to(1, NeedsReview);
    assert_eq!(project.same_files(2), []);
    assert_eq!(project.start(), Some(2));
    // The first one is held back in its turn.
    project.move_to(1, Failed);
    project.move_to(1, Queued);
    assert_eq!(project.same_files(1), [id_of(2)]);
    assert_eq!(project.start(), None);
}

#[test]
fn a_task_that_waits_for_another_one_does_not_name_those_with_its_files() {
    let mut project = Project::new();
    project.add(false, &["src/**"]);
    project.add(false, &["src/**"]);
    assert_eq!(project.same_files(2), [id_of(1)]);
    let after = Reschedule {
        after: [id_of(1)].into(),
        ..Reschedule::default()
    };
    project.store.reschedule(id_of(2), &after).unwrap();
    assert_eq!((project.state(2), project.same_files(2)), (Waiting, vec![]));
}

#[test]
fn a_conversation_waits_for_no_other_task_and_holds_back_those_with_its_files() {
    let mut project = Project::new();
    project.add(false, &["src/**"]);
    let (talks, held) = project.add(true, &["src/**"]);
    assert_eq!((talks.state, held), (Preparing, None));
    project.move_to(1, Passed);
    let (_, held) = project.add(false, &["src/lib.rs"]);
    assert_eq!(held, Some(Hold::SameFiles(vec![id_of(2)])));
}

#[test]
fn with_enough_tasks_in_review_only_a_conversation_starts_until_one_is_decided() {
    let mut project = Project::new();
    project.limits.max_in_review = NonZeroUsize::new(2);
    for _ in 0..3 {
        assert_eq!(project.add(false, &[]).1, None);
    }
    project.move_to(1, NeedsReview);
    project.move_to(2, NeedsReview);
    let review = Hold::Review {
        limit: NonZeroUsize::new(2).unwrap(),
        tasks: vec![id_of(1), id_of(2)],
    };
    assert_eq!(project.add(false, &[]).1, Some(review.clone()));
    assert_eq!(project.start(), None);
    assert_eq!(project.add(true, &[]).0.state, Preparing);
    let asked = project.store.hold(&project.limits, id_of(4)).unwrap();
    assert_eq!(asked, Some(review));

    project.move_to(1, Passed);
    assert_eq!((project.start(), project.start()), (Some(4), None));
}

#[test]
fn a_task_that_is_checked_again_leaves_the_review_and_does_not_count() {
    let mut project = Project::new();
    project.limits.max_in_review = NonZeroUsize::new(1);
    project.add(false, &["src/**"]);
    project.add(false, &["docs/**"]);
    project.move_to(1, NeedsReview);
    let recheck = |project: &mut Project, id| {
        let again = change(project.state(id), TaskState::Verifying, "test");
        let store = &mut project.store;
        store.change_state_in_slot(id_of(id), Vec::new(), again, &project.limits)
    };
    project.move_to(2, Failed);
    assert_eq!(
        recheck(&mut project, 2).unwrap_err().to_string(),
        "task 1 needs review, and max_in_review is 1, so the task was not rechecked; try \
         again when that has changed"
    );
    assert_eq!(
        recheck(&mut project, 1).unwrap().state,
        TaskState::Verifying
    );
}

#[test]
fn at_the_total_of_all_projects_only_a_conversation_starts() {
    let mut project = Project::new();
    let limit = NonZeroUsize::new(3).unwrap();
    project.limits.total_reached = Some(limit);
    assert_eq!(project.add(false, &[]).1, Some(Hold::Total { limit }));
    assert_eq!(project.add(true, &[]).0.state, Preparing);
    assert_eq!(project.start(), None);
    project.limits.total_reached = None;
    assert_eq!(project.start(), Some(1));
}

#[test]
fn without_room_only_a_conversation_starts_and_who_asks_for_the_checks_hears_why() {
    let mut project = Project::new();
    project.add(false, &[]);
    project.limits.no_room = Some(Hold::Memory);
    assert_eq!(project.add(false, &[]).1, Some(Hold::Memory));
    assert_eq!(project.add(true, &[]).0.state, Preparing);
    assert_eq!(project.start(), None);
    project.move_to(1, Failed);
    let again = change(Failed, TaskState::Verifying, "test");
    let store = &mut project.store;
    let refused = store.change_state_in_slot(id_of(1), Vec::new(), again, &project.limits);
    assert_eq!(
        refused.unwrap_err().to_string(),
        "memory is short, and wait_for_memory is true, so the task was not rechecked; try \
         again when that has changed"
    );
    // Those that a person can end are said first.
    let limit = NonZeroUsize::new(3).unwrap();
    project.limits.total_reached = Some(limit);
    let hold = project.store.hold(&project.limits, id_of(2)).unwrap();
    assert_eq!(hold, Some(Hold::Total { limit }));
    project.limits.total_reached = None;
    project.limits.no_room = None;
    assert_eq!(project.start(), Some(2));
}

#[test]
fn the_queue_waits_for_room_only_if_a_task_could_start_otherwise() {
    let mut project = Project::new();
    project.limits.no_room = Some(Hold::Memory);
    let no_room = |project: &Project| project.store.no_room(&project.limits).unwrap();
    assert_eq!(no_room(&project), None);
    // A conversation that is queued is held back by nothing of this.
    let talks = TaskCreated {
        state: Queued,
        interactive: true,
        ..created("talks")
    };
    project.store.create_task(|_| talks).unwrap();
    assert_eq!(no_room(&project), None);
    project.add(false, &[]);
    assert_eq!(no_room(&project), Some(Hold::Memory));
    project.limits.total_reached = NonZeroUsize::new(3);
    assert_eq!(no_room(&project), None);
    project.limits.total_reached = None;
    project.store.stop_project(StoppedBy::User, None).unwrap();
    assert_eq!(no_room(&project), None);
}

#[test]
fn in_a_stopped_project_nothing_starts_and_afterwards_all_go_on_in_their_order() {
    let mut project = Project::new();
    project.limits.max_in_review = NonZeroUsize::new(1);
    project.add(false, &[]);
    project.move_to(1, NeedsReview);
    project.store.stop_project(StoppedBy::User, None).unwrap();
    // It is said first, also if there is another reason.
    assert_eq!(project.add(false, &[]).1, Some(Hold::Stopped));
    project.move_to(1, Passed);
    project.add(false, &[]);
    let urgent = Reschedule {
        priority: Some(Priority::Urgent),
        ..Reschedule::default()
    };
    project.store.reschedule(id_of(3), &urgent).unwrap();
    // A conversation that waited for another task is queued like every other one.
    let talks = TaskCreated {
        state: Queued,
        interactive: true,
        ..created("talks")
    };
    project.store.create_task(|_| talks).unwrap();
    assert_eq!(project.start(), None);
    for id in [2, 3, 4] {
        let hold = project.store.hold(&project.limits, id_of(id)).unwrap();
        assert_eq!(hold, Some(Hold::Stopped), "task {id}");
    }

    project.store.start_project().unwrap();
    let hold = project.store.hold(&project.limits, id_of(4)).unwrap();
    assert_eq!(hold, None);
    let started: Vec<_> = std::iter::from_fn(|| project.start()).collect();
    assert_eq!(started, [3, 2, 4]);
}

#[test]
fn a_client_finds_in_the_reason_only_what_the_closed_pull_request_means() {
    for (closed, says) in [
        (
            ClosedInQueue::Held,
            "its pull request was closed, and a rule may drop the task",
        ),
        (
            ClosedInQueue::Refused,
            "its pull request was closed, and Nook could not drop the task, so you decide",
        ),
    ] {
        let reason = super::as_reason(None, closed);
        assert_eq!(reason, format!("waiting because {says}"));
        assert_eq!(by_closing(&reason), Some((closed, says)));
        // Something else holds it back too.
        let both = format!("the project is stopped; {says}");
        let reason = super::as_reason(Some(&Hold::Stopped), closed);
        assert_eq!(reason, format!("waiting because {both}"));
        assert_eq!(by_closing(&reason), Some((closed, &*both)));

        // Nook writes neither of these.
        assert_eq!(by_closing(says), None);
        assert_eq!(by_closing(&format!("waiting because not {says}")), None);
    }
    for other in [Hold::Memory, Hold::Stopped, Hold::Others] {
        assert_eq!(by_closing(&format!("waiting because {other}")), None);
    }
}

#[test]
fn a_hold_says_which_limit_it_is_and_which_tasks_are_in_the_way() {
    let limit = |limit| NonZeroUsize::new(limit).unwrap();
    let ids = |ids: &[u64]| ids.iter().map(|&id| TaskId::new(id).unwrap()).collect();
    let review = |tasks: &[u64]| Hold::Review {
        limit: limit(tasks.len()),
        tasks: ids(tasks),
    };
    let disk = |disks: &[(&str, u64, Place)], can_reclaim| Hold::Disk {
        disks: { disks.iter() }
            .map(|&(name, free, place)| ShortDisk {
                name: name.to_owned(),
                free,
                place,
            })
            .collect(),
        min: 5_000_000_000,
        can_reclaim,
    };
    let of_nook = ("~/.nook", 3_140_000_000, Place::Worktrees);
    let of_app = ("/app", 2_000_000, Place::Repository);
    let rows = [
        (
            disk(&[of_nook], true),
            "the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB",
        ),
        (
            disk(&[of_nook, of_app], false),
            "the disk of ~/.nook has 3.1 GB free, the disk of /app has 2 MB free, and \
             min_free_disk is 5 GB (with worktree.reclaim, Nook could remove old build \
             output)",
        ),
        (
            disk(&[of_app], false),
            "the disk of /app has 2 MB free, and min_free_disk is 5 GB",
        ),
        (Hold::Memory, "memory is short, and wait_for_memory is true"),
        (Hold::Stopped, "the project is stopped"),
        (review(&[4]), "task 4 needs review, and max_in_review is 1"),
        (
            review(&[4, 7]),
            "task 4 and task 7 need review, and max_in_review is 2",
        ),
        (Hold::Slots { limit: limit(1) }, "the only slot is in use"),
        (Hold::Slots { limit: limit(3) }, "all 3 slots are in use"),
        (
            Hold::Total { limit: limit(3) },
            "as many tasks run over all projects as max_parallel_total allows, which is 3",
        ),
        (
            Hold::SameFiles(ids(&[4])),
            "task 4 runs and may change the same files",
        ),
        (
            Hold::SameFiles(ids(&[4, 7])),
            "task 4 and task 7 run and may change the same files",
        ),
    ];
    let limits = Limits::new(limit(3));
    for (hold, text) in rows {
        assert_eq!(hold.to_string(), text);
        let told = matches!(hold, Hold::Disk { .. }).then_some(text);
        assert_eq!(warning(&super::although("why", Some(&hold))), told);
        let why = match hold {
            Hold::Slots { .. } => "for one of 3 slots".to_owned(),
            Hold::Disk { .. } => "for space on the disk".to_owned(),
            Hold::Memory => "for memory".to_owned(),
            _ => format!("because {text}"),
        };
        assert_eq!(hold.why(&limits), why);
        let lacks = match hold {
            Hold::Disk { .. } => Some("space on the disk"),
            Hold::Memory => Some("memory"),
            _ => None,
        };
        let recorded = format!("a retry, which waits {why}");
        assert_eq!(super::lacks(&recorded), lacks);
        // Only what the machine lacked is not repeated.
        let without = match lacks {
            Some(_) => "a retry, which waits for its turn",
            None => &recorded,
        };
        assert_eq!(super::without_lack(&recorded), without);
        assert_eq!(hold.no_room().reason, text);
    }
    let short = |hold: Hold| hold.no_room().short;
    assert_eq!(
        short(disk(&[of_nook, of_app], false)),
        "3.1 GB free on ~/.nook, 2 MB free on /app"
    );
    assert_eq!(short(Hold::Memory), "memory is short");
    assert_eq!(Hold::Others.why(&limits), "for one of 3 slots");
}
