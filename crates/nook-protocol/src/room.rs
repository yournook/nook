pub mod size;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Worktrees,
    Temporary,
    /// The Git directory, which grows with every commit.
    Repository,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortDisk {
    /// What a person knows on it, such as `~/.nook`.
    pub name: String,
    pub free: u64,
    /// The first [`Place`] on it.
    pub place: Place,
}
