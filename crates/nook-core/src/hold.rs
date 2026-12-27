//! What keeps a task from starting although every task that it needs is done.
//!
//! A free slot is not always a good reason to start the next task. It also waits while as
//! many tasks run over all projects as the user allows, while too many wait for a person in
//! Needs review, while a disk or the memory is short (see [`crate::room`]), and while a task
//! runs that may change the same files. A conversation waits for none of this, because the
//! user is there. In a [stopped](crate::stop) project, nothing starts at all. And a task that Nook
//! queued by itself waits while [a rule](crate::pull_request::closing) may drop it.
//!
//! None of it is recorded as a state. It comes from the settings and from what the tasks are
//! at the moment, so it is never out of date. The reason that is recorded when a task is queued
//! can be, so nobody is told from it that the machine lacks something, see [`without_lack`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::num::NonZeroUsize;

use crate::pattern::PathPattern;
use crate::protocol::NoRoom;
use crate::room::{Place, ShortDisk, size};
use crate::task::{Task, TaskId, TaskState};

/// How many tasks may run, for one project at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// How many tasks of the project may run at once.
    pub max_parallel: NonZeroUsize,
    /// With how many tasks of the project in Needs review no other one starts.
    pub max_in_review: Option<NonZeroUsize>,
    /// How many tasks may run over all projects, if as many do now. The tasks of the other
    /// projects are not known here, so the caller has counted them.
    pub total_reached: Option<NonZeroUsize>,
    /// What the machine lacks for one more task. It is measured before the store is asked.
    pub no_room: Option<Hold>,
    /// The tasks whose pull request was closed and which no rule drops, as far as GitHub has said
    /// so. Any other task that [waits for a rule](Task::waits_for_a_rule) does not start.
    pub no_rule: BTreeSet<TaskId>,
}

impl Limits {
    /// Only the limit that every project has.
    #[must_use]
    pub const fn new(max_parallel: NonZeroUsize) -> Self {
        Self {
            max_parallel,
            max_in_review: None,
            total_reached: None,
            no_room: None,
            no_rule: BTreeSet::new(),
        }
    }
}

/// Why a task does not start, as text for people.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// The project is stopped.
    Stopped,
    /// As many tasks as `max_in_review` allows need review.
    Review {
        limit: NonZeroUsize,
        tasks: Vec<TaskId>,
    },
    /// Every slot of the project is in use.
    Slots { limit: NonZeroUsize },
    /// As many tasks as `max_parallel_total` allows run over all projects.
    Total { limit: NonZeroUsize },
    /// These disks have less than `min` bytes free, which is `min_free_disk`.
    Disk {
        disks: Vec<ShortDisk>,
        min: u64,
        /// Whether the project says which build output Nook can remove, with
        /// `worktree.reclaim`.
        can_reclaim: bool,
    },
    /// Memory is short, and something of Nook works that may give some back.
    Memory,
    /// These tasks run and may change the same files.
    SameFiles(Vec<TaskId>),
    /// Its pull request was closed while Nook let it wait for a slot by itself. A rule may drop it,
    /// or that was refused, and then a person has to decide.
    ClosedPullRequest { is_refused: bool },
    /// Others that wait come first, or have to be done first.
    Others,
}

impl Hold {
    /// The rest of a sentence that says that a task waits: `for one of 3 slots`.
    pub(crate) fn why(&self, limits: &Limits) -> String {
        match self {
            Self::Slots { .. } | Self::Others => {
                format!("for one of {} slots", limits.max_parallel)
            }
            // This is recorded, and how much is free soon changes.
            Self::Disk { .. } => format!("for {DISK}"),
            Self::Memory => format!("for {MEMORY}"),
            _ => format!("because {self}"),
        }
    }

    /// Whether the machine lacks something, so that nothing tells when this is over.
    pub(crate) fn is_no_room(&self) -> bool {
        matches!(self, Self::Disk { .. } | Self::Memory)
    }

    /// What a client shows on each task that waits for this.
    pub(crate) fn no_room(&self) -> NoRoom {
        let short = match self {
            Self::Disk { disks, .. } => {
                let free = |disk: &ShortDisk| {
                    format!("{} free on {}", size::show_free(disk.free), disk.name)
                };
                disks.iter().map(free).collect::<Vec<_>>().join(", ")
            }
            Self::Memory => "memory is short".to_owned(),
            _ => self.to_string(),
        };
        NoRoom {
            reason: self.to_string(),
            short,
        }
    }
}

impl fmt::Display for Hold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("the project is stopped"),
            Self::Review { limit, tasks } => {
                let verb = if tasks.len() == 1 { "needs" } else { "need" };
                let tasks = names(tasks);
                write!(f, "{tasks} {verb} review, and max_in_review is {limit}")
            }
            Self::Slots { limit } if limit.get() == 1 => f.write_str("the only slot is in use"),
            Self::Slots { limit } => write!(f, "all {limit} slots are in use"),
            Self::Total { limit } => write!(
                f,
                "as many tasks run over all projects as max_parallel_total allows, which is {limit}"
            ),
            Self::Disk {
                disks,
                min,
                can_reclaim,
            } => {
                for ShortDisk { name, free, .. } in disks {
                    write!(
                        f,
                        "the disk of {name} has {} free, ",
                        size::show_free(*free)
                    )?;
                }
                write!(f, "and min_free_disk is {}", size::show(*min))?;
                let has_worktrees = disks.iter().any(|disk| disk.place == Place::Worktrees);
                if has_worktrees && !can_reclaim {
                    f.write_str(" (with worktree.reclaim, Nook could remove old build output)")?;
                }
                Ok(())
            }
            Self::Memory => f.write_str("memory is short, and wait_for_memory is true"),
            Self::SameFiles(tasks) => {
                let verb = if tasks.len() == 1 { "runs" } else { "run" };
                write!(f, "{} {verb} and may change the same files", names(tasks))
            }
            Self::ClosedPullRequest { is_refused: false } => {
                f.write_str("its pull request was closed, and a rule may drop the task")
            }
            Self::ClosedPullRequest { is_refused: true } => f.write_str(
                "its pull request was closed, and Nook could not drop the task, so you decide",
            ),
            Self::Others => f.write_str("other tasks come first"),
        }
    }
}

const DISK: &str = "space on the disk";
const MEMORY: &str = "memory";

/// What the machine lacks for a task that has just been queued for this `reason`, if that is why:
/// `space on the disk` or `memory`.
#[must_use]
pub fn lacks(reason: &str) -> Option<&'static str> {
    let is_lacking = |what: &&str| reason.ends_with(&format!("for {what}"));
    [DISK, MEMORY].into_iter().find(is_lacking)
}

/// The recorded `reason` of a task that still waits, for one who does not know that the machine
/// lacks anything now. What it lacked when that was recorded may be there again, so it is not
/// repeated: `waiting for its turn`.
#[must_use]
pub fn without_lack(reason: &str) -> String {
    now(reason, "for its turn")
}

/// The recorded `reason` of a task that still waits, with `why` it waits now, as [`Hold::why`]
/// says it, in the place of what the machine lacked then. Any other reason stays as it is.
pub(crate) fn now(reason: &str, why: &str) -> String {
    let lacked = lacks(reason).and_then(|what| reason.strip_suffix(&format!("for {what}")));
    lacked.map_or_else(|| reason.to_owned(), |start| format!("{start}{why}"))
}

/// What comes between why a conversation has started and what the machine lacks for it.
const ALTHOUGH: &str = ", although ";

/// The `reason` why a conversation starts, and after it what the person has to know if a disk
/// is short.
pub(crate) fn although(reason: &str, no_room: Option<&Hold>) -> String {
    match no_room {
        Some(hold @ Hold::Disk { .. }) => format!("{reason}{ALTHOUGH}{hold}"),
        _ => reason.to_owned(),
    }
}

/// What the person has to know about a conversation that has just started for this `reason`,
/// if a disk is short: `the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB`.
#[must_use]
pub fn warning(reason: &str) -> Option<&str> {
    Some(reason.split_once(ALTHOUGH)?.1)
}

fn names(tasks: &[TaskId]) -> String {
    let names: Vec<_> = tasks.iter().map(|id| format!("task {id}")).collect();
    names.join(" and ")
}

/// The limit that keeps every task of the project from starting, if one does. `tasks` are
/// those of the project. The task `id`, if it is one of them, does not count, because it
/// leaves its state when it starts.
pub(crate) fn by_limits(
    limits: &Limits,
    tasks: &BTreeMap<TaskId, Task>,
    id: Option<TaskId>,
) -> Option<Hold> {
    // Said first, because only a person can end it.
    if let Some(limit) = limits.max_in_review {
        let in_review = |task: &&Task| task.state == TaskState::NeedsReview && Some(task.id) != id;
        let tasks: Vec<_> = tasks.values().filter(in_review).map(|it| it.id).collect();
        if tasks.len() >= limit.get() {
            return Some(Hold::Review { limit, tasks });
        }
    }
    let limit = limits.max_parallel;
    if used_slots(tasks) >= limit.get() {
        return Some(Hold::Slots { limit });
    }
    let total = limits.total_reached.map(|limit| Hold::Total { limit });
    total.or_else(|| limits.no_room.clone())
}

/// How many slots are in use. There can be more than the limit after it was lowered.
pub(crate) fn used_slots(tasks: &BTreeMap<TaskId, Task>) -> usize {
    tasks.values().filter(|task| task.takes_slot()).count()
}

/// Those of `tasks` that run and may change a file that a pattern in `scope` matches. Nobody
/// knows the files of a task without a scope, so it is none of them, and has none.
pub(crate) fn same_files(tasks: &BTreeMap<TaskId, Task>, scope: &[PathPattern]) -> Vec<TaskId> {
    let overlaps = |task: &&Task| {
        let mut pairs =
            { task.scope.iter() }.flat_map(|one| scope.iter().map(move |two| (one, two)));
        task.state.is_active() && pairs.any(|(one, two)| one.may_overlap(two))
    };
    tasks.values().filter(overlaps).map(|it| it.id).collect()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use super::{Hold, Limits, warning};
    use crate::event::TaskCreated;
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
            (
                Hold::ClosedPullRequest { is_refused: false },
                "its pull request was closed, and a rule may drop the task",
            ),
            (
                Hold::ClosedPullRequest { is_refused: true },
                "its pull request was closed, and Nook could not drop the task, so you decide",
            ),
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
}
