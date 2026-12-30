//! The run of a task: its worktree, the agent, the checks, the judgment, and the commit, also
//! after a crash of the daemon.

pub mod account;
pub mod agent;
pub mod by_hand;
pub mod check;
pub mod commit;
pub mod earlier;
pub mod fix;
pub(crate) mod git_step;
pub(crate) mod interruption;
pub(crate) mod judgment;
pub mod lead;
pub mod operation;
pub mod recheck;
pub mod recovery;
pub mod refs;
pub(crate) mod resume;
pub mod retry;
pub(crate) mod rust_tests;
pub(crate) mod start;
pub(crate) mod step;
pub(crate) mod task_run;
pub mod terminal;
pub(crate) mod test_files;
pub(crate) mod trial;
pub mod usage;
pub mod worktree;
