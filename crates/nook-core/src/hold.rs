//! What keeps a task from starting although every task that it needs is done.
//!
//! A free slot is not always a good reason to start the next task. It also waits while as
//! many tasks run over all projects as the user allows, while too many wait for a person in
//! Needs review, while a disk or the memory is short (see [`crate::room`]), and while a task
//! runs that may change the same files. A conversation waits for none of this, because the
//! user is there. In a [stopped](crate::stop) project, nothing starts at all. And a task that Nook
//! queued by itself waits while [a rule](crate::pull_request::closing) may drop it, and one that it
//! queued for an automatic retry while those are [stopped](crate::retry_stop).
//!
//! None of it is recorded as a state. It comes from the settings and from what the tasks are
//! at the moment, so it is never out of date. The reason that is recorded when a task is queued
//! can be, so nobody is told from it that the machine lacks something, see [`without_lack`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::num::NonZeroUsize;

use crate::pattern::PathPattern;
use crate::protocol::NoRoom;
use crate::pull_request::ClosedInQueue;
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
    /// It starts as an automatic retry, and those of the project are [stopped](crate::retry_stop).
    Retries,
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
            Self::Retries => f.write_str("the automatic retries of the project are stopped"),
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
            Self::Others => f.write_str("other tasks come first"),
        }
    }
}

/// How the reason begins that says what holds a task back now.
const WAITS_BECAUSE: &str = "waiting because ";

/// Why a task waits whose pull request was `closed`: also for what `waits` says, if something else
/// holds it back too.
pub(crate) fn and_closed(waits: Option<&str>, closed: ClosedInQueue) -> String {
    waits.map_or_else(|| closed.to_string(), |waits| format!("{waits}; {closed}"))
}

/// The reason of a task that waits in the queue for an automatic retry while those of the project
/// are stopped, in the place of the recorded one.
pub(crate) fn as_held_retry() -> String {
    format!("{WAITS_BECAUSE}{}", Hold::Retries)
}

/// The reason of a queued task whose pull request was `closed`, and that `hold` holds back too, in
/// the place of the recorded one.
pub(crate) fn as_reason(hold: Option<&Hold>, closed: ClosedInQueue) -> String {
    let hold = hold.map(ToString::to_string);
    format!("{WAITS_BECAUSE}{}", and_closed(hold.as_deref(), closed))
}

/// What its closed pull request means for the start of a task, if the `reason` that the daemon
/// gives for it says that, and all that comes after `waiting because` there: that, and before it
/// what else a queued task waits for.
#[must_use]
pub fn by_closing(reason: &str) -> Option<(ClosedInQueue, &str)> {
    let why = reason.strip_prefix(WAITS_BECAUSE)?;
    let says = |closed: &ClosedInQueue| {
        let before = why.strip_suffix(&closed.to_string());
        before.is_some_and(|before| before.is_empty() || before.ends_with("; "))
    };
    let closed = [ClosedInQueue::Held, ClosedInQueue::Refused];
    Some((closed.into_iter().find(says)?, why))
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
mod tests;
