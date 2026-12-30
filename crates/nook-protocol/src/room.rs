//! The disks that are short, and how sizes are written.

pub mod size;

/// What a task writes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Worktrees,
    /// The directory for the temporary files of the tasks.
    Temporary,
    /// The Git directory of the repository, which grows with every commit.
    Repository,
}

/// A disk with less free space than there has to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortDisk {
    /// What a person knows on it, such as `~/.nook`.
    pub name: String,
    pub free: u64,
    /// The first [`Place`] on it.
    pub place: Place,
}
