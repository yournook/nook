//! The types that the daemon and every client of Nook share: the protocol, the events, and the
//! words for people.
//!
//! Nothing here reads a file, starts a process, or asks Git, a database, or the clock of a timer.
//! That is in `nook-core`, so a change there rebuilds no client.

// The samples fill what a test wants, and only tests have them.
#![cfg_attr(any(test, feature = "samples"), allow(clippy::missing_panics_doc))]

pub mod account;
pub mod activity;
pub mod agent;
pub mod base;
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
pub mod fix;
pub mod github;
pub mod hold;
pub mod init;
pub mod issue;
pub mod judgment;
pub mod lead;
pub mod left;
pub mod limit;
pub mod limit_wait;
pub mod next_start;
pub mod note;
pub mod note_issue;
pub mod open_terminal;
pub mod operation;
pub mod paths;
pub mod pattern;
pub mod prepared;
pub mod project;
pub mod prompt;
pub mod protocol;
pub mod pull_request;
pub mod purpose;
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
pub mod tokens;
pub mod transition;
pub mod turn;
pub mod usage;
pub mod worktree;

pub use error::Error;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether this is a build for everybody, and not one for developers. Only the release workflow
/// sets `NOOK_RELEASE`, when it builds nook.
#[must_use]
pub const fn is_release() -> bool {
    option_env!("NOOK_RELEASE").is_some()
}
