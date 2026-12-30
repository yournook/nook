//! The board: in which group a task is, and in which order the tasks are.

use crate::subscription::LiveTasks;
use crate::task::{Task, TaskId, TaskState};

/// The four groups of tasks that the board shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Queued,
    Working,
    NeedsYou,
    Ready,
}

impl Group {
    /// From left to right on the board.
    pub const COLUMNS: [Self; 4] = [Self::Queued, Self::Working, Self::NeedsYou, Self::Ready];
    /// From top to bottom in the list, and in the order of the keys that go
    /// through all tasks.
    pub const LIST: [Self; 4] = [Self::NeedsYou, Self::Working, Self::Queued, Self::Ready];

    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Working => "Working",
            Self::NeedsYou => "Needs you",
            Self::Ready => "Ready",
        }
    }

    #[must_use]
    pub fn column(self) -> usize {
        match self {
            Self::Queued => 0,
            Self::Working => 1,
            Self::NeedsYou => 2,
            Self::Ready => 3,
        }
    }
}

impl Task {
    /// Where the task is on the board, or `None` for one that is not there. One that passed needs
    /// the user as long as its pull request does or a task that it started from has other changes
    /// now, one that runs as long as its agent waits for them, and one that waits as long as it is
    /// behind a task that was dropped or cleaned, or as long as the changes that it needs conflict.
    /// One that failed does not, as long as Nook is to start it again by itself.
    #[must_use]
    pub fn group(&self) -> Option<Group> {
        match self.state {
            _ if self.next_start().is_some() => Some(Group::Queued),
            // The issue of the task says it by the same rule.
            _ if self.needs_person() => Some(Group::NeedsYou),
            TaskState::Waiting | TaskState::Queued => Some(Group::Queued),
            TaskState::Preparing | TaskState::Running | TaskState::Verifying => {
                Some(Group::Working)
            }
            TaskState::NeedsReview | TaskState::Failed | TaskState::Error | TaskState::Passed => {
                Some(Group::Ready)
            }
            TaskState::Cleaned | TaskState::Dropped | TaskState::Merged => None,
        }
    }
}

/// The tasks of the board in their groups, in the order they are shown.
#[derive(Debug)]
pub struct Board<K = TaskId> {
    columns: [Vec<K>; 4],
    /// How many tasks are closed, so that they are not on the board.
    pub closed: usize,
    /// How many tasks have a slot. A conversation has none.
    pub running: usize,
}

impl Board {
    #[must_use]
    pub fn new(live: &LiveTasks) -> Self {
        Self::of(live.tasks().map(|overview| (0, overview.id, overview)))
    }
}

impl<K: Copy + PartialEq> Board<K> {
    /// The board with `tasks`: the place of the project of each among those of the board,
    /// what the task is known by, and the task.
    #[must_use]
    pub fn of<'a>(tasks: impl Iterator<Item = (usize, K, &'a Task)>) -> Self {
        let mut columns: [Vec<(usize, K, &Task)>; 4] = Default::default();
        let (mut closed, mut running) = (0, 0);
        for entry in tasks {
            match entry.2.group() {
                Some(group) => columns[group.column()].push(entry),
                None => closed += 1,
            }
            if entry.2.takes_slot() {
                running += 1;
            }
        }
        // Those that have not started are in the order in which they will, and the ones of
        // which nobody knows that are last.
        columns[Group::Queued.column()].sort_by_key(|(project, _, overview)| {
            let place = overview.turn.as_ref().and_then(|turn| turn.place);
            (place.is_none(), place, *project, overview.id)
        });
        // Every other group shows the newest of each project first.
        for group in [Group::Working, Group::Ready] {
            columns[group.column()]
                .sort_by_key(|(project, _, overview)| (*project, std::cmp::Reverse(overview.id)));
        }
        // What only waits for a decision or an answer comes first, a pull request that
        // needs the user among it, then what failed a gate, and then what went wrong.
        columns[Group::NeedsYou.column()].sort_by_key(|(project, _, overview)| {
            let rank = match overview.state {
                TaskState::Error => 2,
                TaskState::Failed => 1,
                _ => 0,
            };
            (rank, *project, std::cmp::Reverse(overview.id))
        });
        Self {
            columns: columns.map(|column| column.into_iter().map(|(_, key, _)| key).collect()),
            closed,
            running,
        }
    }

    #[must_use]
    pub fn column(&self, group: Group) -> &[K] {
        &self.columns[group.column()]
    }

    /// The tasks in the order of the list.
    #[must_use]
    pub fn in_list_order(&self) -> Vec<K> {
        Group::LIST
            .into_iter()
            .flat_map(|group| self.column(group).iter().copied())
            .collect()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.columns.iter().all(Vec::is_empty)
    }

    /// The group of a task and its place in the group.
    #[must_use]
    pub fn position(&self, id: K) -> Option<(Group, usize)> {
        Group::COLUMNS.into_iter().find_map(|group| {
            self.column(group)
                .iter()
                .position(|&other| other == id)
                .map(|index| (group, index))
        })
    }

    /// The task that a person sees first: the first that needs them, else the
    /// first of the list.
    #[must_use]
    pub fn first(&self) -> Option<K> {
        self.in_list_order().first().copied()
    }

    /// The place that is now where `anchor` was: that place of the group, or
    /// the last one of it. If the group has no task, it is in the next group
    /// of the list that has some, and else in the nearest one before.
    #[must_use]
    pub fn near(&self, (group, index): (Group, usize)) -> Option<(Group, usize)> {
        let at = Group::LIST.iter().position(|&other| other == group)?;
        (0..Group::LIST.len())
            .flat_map(|distance| [at.checked_add(distance), at.checked_sub(distance)])
            .flatten()
            .filter_map(|at| Group::LIST.get(at).copied())
            .find_map(|group| {
                let last = self.column(group).len().checked_sub(1)?;
                Some((group, index.min(last)))
            })
    }
}

#[cfg(test)]
mod tests;
