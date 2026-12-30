//! What clients see and what is recorded about the worktrees of tasks.

pub use clean::{KeptBecause, Outcome};
pub use drop_task::DropOutcome;
pub use protocol::Ended;

pub mod clean;
pub mod drop_task;
pub mod event;
pub mod protocol;
