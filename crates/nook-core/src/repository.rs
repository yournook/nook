//! The repositories of the user: Git, GitHub, which projects are registered, and what differs in a
//! worktree.

pub(crate) mod bases;
pub mod branch;
pub mod changes;
pub mod commits;
pub(crate) mod git;
pub(crate) mod github;
pub(crate) mod no_push;
pub(crate) mod prepared;
pub mod project;
pub mod repositories;
pub mod task_git;
