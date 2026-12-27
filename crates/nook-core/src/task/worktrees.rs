//! Which worktrees Nook has made for a task.

/// The worktrees that a task has had, one after the other. Each run after a drop gets a new one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Worktrees {
    made: u32,
    /// Whether dropping the task removed the last one, or tried to.
    is_removed: bool,
}

impl Worktrees {
    pub(super) fn note_made(&mut self) {
        self.made += 1;
        self.is_removed = false;
    }

    pub(super) fn note_dropped(&mut self) {
        self.is_removed = self.made > 0;
    }

    /// The number of the last one, unless it was removed. Without one, what is at the path of the
    /// worktree can be somebody else's.
    pub(crate) fn current(self) -> Option<u32> {
        self.last().filter(|_| !self.is_removed)
    }

    /// The number of the last one, also if only what could not be removed is left of it.
    pub(crate) fn last(self) -> Option<u32> {
        (self.made > 0).then_some(self.made)
    }
}

#[cfg(test)]
mod tests;
