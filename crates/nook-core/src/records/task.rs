//! Tasks: one run of a coding agent on its own branch and worktree, with what is read from its
//! events.

pub use nook_protocol::task::*;

pub mod conversations;
pub mod earlier_checks;
pub mod event;
pub mod fold;
pub(crate) mod history;
pub(crate) mod undelivered;
