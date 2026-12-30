//! What the daemon and every client of Nook share: the types of the protocol and the events, with
//! the rules that come from them alone, and the words for people.
//!
//! Nothing here reads a file, starts a process, or asks Git, a database, or the clock of a timer.
//! That is in `nook-core`, which only the daemon and the commands of `nook` use. So a change there
//! rebuilds no client.

// The samples fill what a test wants, and only tests have them.
#![cfg_attr(any(test, feature = "samples"), allow(clippy::missing_panics_doc))]

pub mod account;
pub mod activity;
pub mod agent;
pub mod board;
pub mod branch;
pub mod by_hand;
pub mod cause;
pub mod changes;
pub mod check;
pub mod commit;
pub mod commits;
pub mod config;
pub mod decision;
pub mod dependency;
pub mod earlier;
pub mod error;
pub mod event;
pub mod exclusive;
pub mod file_plan;
pub mod fix;
pub mod github;
pub mod hold;
pub mod init;
pub mod issue;
pub mod judgment;
pub mod left;
pub mod limit;
pub mod limit_wait;
pub mod next_start;
pub mod note;
pub mod note_issue;
pub mod operation;
pub mod paths;
pub mod pattern;
pub mod prepared;
pub mod project;
pub mod project_history;
pub mod prompt;
pub mod protocol;
pub mod pull_request;
pub mod queue;
pub mod recovery;
pub mod refs;
pub mod requests;
pub mod resume;
pub mod retry;
pub mod room;
pub mod scheduler;
pub mod start;
pub mod start_time;
pub mod status;
pub mod stop;
pub mod subscription;
pub mod task;
pub mod task_log;
pub mod task_text;
pub mod terminal;
pub mod text;
pub mod timeline;
pub mod transition;
pub mod trial;
pub mod turn;
pub mod ui_settings;
pub mod usage;
pub mod worktree;

pub use error::Error;

/// The version of nook, taken from the workspace package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests;
