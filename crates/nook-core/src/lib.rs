//! Core library for nook.

#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "only the daemon has to start processes with `spawn`"
    )
)]

pub mod activity;
pub mod agent;
mod bases;
pub mod branch;
pub mod changes;
pub mod check;
pub mod commit;
pub mod commits;
pub mod config;
mod connection;
mod conversation;
pub mod daemon;
pub mod decision;
pub mod dependency;
pub mod earlier;
pub mod engine;
pub mod environment;
pub mod error;
pub mod event;
pub mod exclusive;
pub mod fix;
mod git;
mod github;
pub mod init;
pub mod issue;
pub mod judgment;
mod left;
pub mod limit;
pub mod lock;
pub mod logging;
mod no_push;
pub mod note;
pub mod note_issue;
pub mod operation;
pub mod paths;
pub mod pattern;
pub mod peer;
mod prepared;
mod private;
pub mod project;
pub mod protocol;
pub mod pull_request;
pub mod queue;
mod recheck;
pub mod recovery;
pub mod refs;
pub mod repositories;
pub mod requests;
mod retry;
pub mod rust_tests;
pub mod scheduler;
mod spawn;
pub mod start;
pub mod status;
mod step;
pub mod store;
pub mod subscription;
pub mod supervisor;
pub mod task;
pub mod task_git;
pub mod task_log;
mod task_run;
pub mod terminal;
pub mod text;
pub mod transition;
pub mod turn;
pub mod usage;
pub mod worktree;

pub use error::Error;

/// The version of nook, taken from the workspace package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_has_three_numeric_parts() {
        let parts: Vec<&str> = VERSION.split('.').collect();
        assert_eq!(parts.len(), 3, "unexpected version: {VERSION}");
        assert!(
            parts.iter().all(|part| part.parse::<u64>().is_ok()),
            "unexpected version: {VERSION}"
        );
    }
}
