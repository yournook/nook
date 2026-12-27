//! Every integration test of this crate, in one binary.
//!
//! macOS checks each new executable on its first run, one at a time, at about
//! 0.3 s each. With one binary per file, `cargo mutants` waited for about 40 of
//! these checks for every mutant.

#![allow(clippy::duplicate_mod, reason = "the files share the module `common`")]
#![allow(
    clippy::disallowed_methods,
    reason = "only the daemon has to start processes with `spawn`"
)]

#[path = "../agent.rs"]
mod agent;
#[path = "../check.rs"]
mod check;
#[path = "../clean.rs"]
mod clean;
#[path = "../commit.rs"]
mod commit;
#[path = "../daemon_shutdown.rs"]
mod daemon_shutdown;
#[path = "../environment.rs"]
mod environment;
#[path = "../logs.rs"]
mod logs;
#[path = "../prepare.rs"]
mod prepare;
#[path = "../reach.rs"]
mod reach;
#[path = "../reach_compared.rs"]
mod reach_compared;
#[path = "../refs.rs"]
mod refs;
#[path = "../repository_config.rs"]
mod repository_config;
#[path = "../scheduler.rs"]
mod scheduler;
#[path = "../serialize.rs"]
mod serialize;
#[path = "../source.rs"]
mod source;
#[path = "../sparse_checkout.rs"]
mod sparse_checkout;
#[path = "../store_processes.rs"]
mod store_processes;
#[path = "../tampering.rs"]
mod tampering;
#[path = "../task_model.rs"]
mod task_model;
#[path = "../worktree.rs"]
mod worktree;
