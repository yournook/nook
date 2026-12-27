//! Core library for nook.

pub mod account;
pub mod activity;
pub mod agent;
mod bases;
pub mod behind;
pub mod branch;
pub mod changes;
pub mod check;
pub mod commit;
pub mod commits;
pub mod config;
mod connection;
mod conversation;
pub mod daemon;
mod decision;
mod delete;
pub mod dependency;
pub mod during;
pub mod earlier;
mod engine;
pub mod environment;
mod error;
pub mod event;
pub mod exclusive;
pub mod file_plan;
pub mod fix;
mod git;
mod github;
pub mod hold;
pub mod init;
pub mod issue;
mod judgment;
pub mod launch;
mod left;
pub mod limit;
pub mod limit_wait;
pub mod lock;
pub mod logging;
pub mod next_start;
mod no_push;
pub mod note;
pub mod note_issue;
pub mod operation;
pub mod paths;
pub mod pattern;
mod peer;
mod prepared;
mod private;
pub mod project;
pub mod prompt;
pub mod protocol;
pub mod pull_request;
pub mod queue;
pub mod reach;
mod recheck;
pub mod recovery;
pub mod refs;
pub mod repositories;
pub mod requests;
mod resume;
pub mod retry;
pub mod room;
mod rust_tests;
pub mod scheduler;
mod spawn;
mod start;
mod start_time;
pub mod status;
mod step;
pub mod stop;
pub mod store;
pub mod subscription;
pub mod supervisor;
pub mod task;
mod task_dir;
pub mod task_file;
pub mod task_git;
pub mod task_log;
mod task_run;
pub mod task_text;
pub mod terminal;
mod test_files;
pub mod text;
pub mod transition;
mod trial;
pub mod turn;
pub mod update;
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
