//! What keeps a task from starting although every task that it needs is done.
//!
//! A conversation waits for no limit, because the user is there. In a [stopped](crate::stop)
//! project, nothing starts at all.
//!
//! None of it is recorded as a state. It comes from the settings and from what the tasks are at the
//! moment, so it is never out of date. The reason that is recorded when a task is queued can be, so
//! nobody is told from it that the machine lacks something, see [`without_lack`].

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroUsize;

use nook_words::{and, list, say};

use crate::event::ProcessGroupStarted;
use crate::pattern::PathPattern;
use crate::protocol::NoRoom;
use crate::pull_request::YOU_DECIDE;
use crate::room::{Place, ShortDisk, size};
use crate::task::{Task, TaskId, TaskState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub max_parallel: NonZeroUsize,
    pub max_in_review: Option<NonZeroUsize>,
    /// The tasks of the other projects are not known here, so the caller has counted them.
    pub total_reached: Option<NonZeroUsize>,
    /// This is measured before the store is asked.
    pub no_room: Option<Hold>,
    /// The teardowns of an earlier daemon that were looked for before the store is asked, and that
    /// are over. Any other one holds its task back.
    pub teardowns_over: Vec<ProcessGroupStarted>,
}

impl Limits {
    #[must_use]
    pub const fn new(max_parallel: NonZeroUsize) -> Self {
        Self {
            max_parallel,
            max_in_review: None,
            total_reached: None,
            no_room: None,
            teardowns_over: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    Stopped,
    /// As many as `max_in_review` allows.
    Review {
        limit: NonZeroUsize,
        tasks: Vec<TaskId>,
    },
    Slots {
        limit: NonZeroUsize,
    },
    /// As many as `max_parallel_total` allows.
    Total {
        limit: NonZeroUsize,
    },
    /// In bytes, `min` is `min_free_disk`.
    Disk {
        disks: Vec<ShortDisk>,
        min: u64,
        /// Whether the project has `worktree.reclaim`.
        can_reclaim: bool,
    },
    /// Memory is short, and something of Nook works that may give some back.
    Memory,
    /// These tasks may change the same files.
    SameFiles(Vec<TaskId>),
    /// An earlier daemon left a teardown of this task, in the process group `group`. It can still
    /// delete what a run would need.
    Teardown {
        group: u32,
    },
    /// Others that wait come first, or have to be done first.
    Others,
}

impl Hold {
    /// Such as `for one of 3 slots`.
    #[must_use]
    pub fn why(&self, limits: &Limits) -> String {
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

    #[must_use]
    pub fn is_no_room(&self) -> bool {
        matches!(self, Self::Disk { .. } | Self::Memory)
    }

    #[must_use]
    pub fn no_room(&self) -> NoRoom {
        let short = match self {
            Self::Disk { disks, .. } => {
                let free = |disk: &ShortDisk| {
                    say!(
                        "{size} free on {disk}",
                        size = size::show_free(disk.free),
                        disk = disk.name
                    )
                };
                disks.iter().map(free).collect::<Vec<_>>().join(", ")
            }
            Self::Memory => say!("memory is short").to_owned(),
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
            Self::Stopped => f.write_str(say!("the project is stopped")),
            Self::Review { limit, tasks } => {
                let is_one = tasks.len() == 1;
                let tasks = names(tasks);
                f.write_str(&if is_one {
                    say!("{tasks} needs review, and max_in_review is {limit}", tasks, limit)
                } else {
                    say!("{tasks} need review, and max_in_review is {limit}", tasks, limit)
                })
            }
            Self::Slots { limit } if limit.get() == 1 => f.write_str(say!("the only slot is in use")),
            Self::Slots { limit } => f.write_str(&say!("all {limit} slots are in use", limit)),
            Self::Total { limit } => f.write_str(&say!(
                "as many tasks run over all projects as max_parallel_total allows, which is {limit}",
                limit
            )),
            Self::Disk {
                disks,
                min,
                can_reclaim,
            } => {
                let each = disks.iter().map(|ShortDisk { name, free, .. }| {
                    let size = size::show_free(*free);
                    say!("the disk of {name} has {size} free", name, size)
                });
                let (each, min) = (list(each), size::show(*min));
                f.write_str(&say!("{disks}, and min_free_disk is {min}", disks = each, min))?;
                let has_worktrees = disks.iter().any(|disk| disk.place == Place::Worktrees);
                if has_worktrees && !can_reclaim {
                    let could = say!("with worktree.reclaim, nook could remove old build output");
                    write!(f, " ({could})")?;
                }
                Ok(())
            }
            Self::Memory => f.write_str(say!("memory is short, and wait_for_memory is true")),
            Self::SameFiles(tasks) => {
                let is_one = tasks.len() == 1;
                let tasks = names(tasks);
                f.write_str(&if is_one {
                    say!("{tasks} runs and may change the same files", tasks)
                } else {
                    say!("{tasks} run and may change the same files", tasks)
                })
            }
            Self::Teardown { group } => f.write_str(&say!(
                "its last teardown may still run, in process group {group}; that group may belong to \
                 another program by now, and if it does, drop the task and retry it to go on",
                group
            )),
            Self::Others => f.write_str(say!("other tasks come first")),
        }
    }
}

pub const DISK: &str = "space on the disk";
pub const MEMORY: &str = "memory";

fn names(tasks: &[TaskId]) -> String {
    and(tasks.iter().map(|id| say!("task {id}", id)))
}

/// Nobody knows the files of a task without a scope, so it is none of them, and has none.
#[must_use]
pub fn same_files<'a>(
    tasks: impl IntoIterator<Item = &'a Task>,
    scope: &[PathPattern],
) -> Vec<TaskId> {
    let overlaps = |task: &&Task| {
        let mut pairs =
            { task.scope.iter() }.flat_map(|one| scope.iter().map(move |two| (one, two)));
        task.state.is_active() && pairs.any(|(one, two)| one.may_overlap(two))
    };
    { tasks.into_iter() }
        .filter(overlaps)
        .map(|it| it.id)
        .collect()
}

const WAITS_BECAUSE: &str = "waiting because ";

/// In place of the recorded reason of a task that [does not start](Task::is_left_in_the_queue)
/// because its pull request was closed.
#[must_use]
pub fn as_closed() -> String {
    format!("{WAITS_BECAUSE}{YOU_DECIDE}")
}

/// This is `space on the disk` or `memory`, if the task was queued for that.
#[must_use]
pub fn lacks(reason: &str) -> Option<&'static str> {
    let is_lacking = |what: &&str| reason.ends_with(&format!("for {what}"));
    [DISK, MEMORY].into_iter().find(is_lacking)
}

/// For one who does not know that the machine lacks anything now. What it lacked when `reason` was
/// recorded may be there again, so it is not repeated: `waiting for its turn`.
#[must_use]
pub fn without_lack(reason: &str) -> String {
    now(reason, "for its turn")
}

/// What [`Hold::why`] says now replaces what the machine lacked then. Any other reason stays as it
/// is.
#[must_use]
pub fn now(reason: &str, why: &str) -> String {
    let lacked = lacks(reason).and_then(|what| reason.strip_suffix(&format!("for {what}")));
    lacked.map_or_else(|| reason.to_owned(), |start| format!("{start}{why}"))
}

const ALTHOUGH: &str = ", although ";

#[must_use]
pub fn although(reason: &str, no_room: Option<&Hold>) -> String {
    match no_room {
        Some(hold @ Hold::Disk { .. }) => format!("{reason}{ALTHOUGH}{hold}"),
        _ => reason.to_owned(),
    }
}

/// Such as `the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB`.
#[must_use]
pub fn warning(reason: &str) -> Option<&str> {
    Some(reason.split_once(ALTHOUGH)?.1)
}

/// The task `id`, if it is one of `tasks`, does not count, because it leaves its state when it
/// starts.
#[must_use]
pub fn by_limits(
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

/// There can be more than the limit after it was lowered.
#[must_use]
pub fn used_slots(tasks: &BTreeMap<TaskId, Task>) -> usize {
    tasks.values().filter(|task| task.takes_slot()).count()
}
