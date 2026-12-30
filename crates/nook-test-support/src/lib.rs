//! Helpers that make nook's tests deterministic.
//!
//! This crate is a dev-dependency only. It does not depend on `nook-core`, so
//! the unit tests of `nook-core` can use it without linking a second copy of
//! `nook-core`'s types.
//!
//! See the `README.md` of this crate for how to write a test with it.

#![allow(
    clippy::must_use_candidate,
    reason = "tests call helpers such as `commit` for their effect and ignore the result"
)]

mod agent;
mod answers;
mod cli;
mod copied;
mod git;
mod github;
mod golden;
mod home;
#[cfg(not(target_os = "linux"))]
mod locked;
mod other_agent;
mod process;
mod repo;
mod shared;
mod shell;
mod silent;
mod system;
mod terminal;
mod wait;

pub use agent::{AgentScript, FakeAgent, Step, write_executable};
pub use answers::{Allow, Change, FixedGh, assert_malformed_answers_refused};
pub use cli::{Cli, FakeCli};
pub use copied::Original;
pub use git::{git, isolate_git, worktree_paths};
pub use github::{CountedIssue, FakeGitHub, FakeJob, LabeledIssue, Merge, SaidLater};
pub use golden::assert_golden;
pub use home::TempHome;
#[cfg(not(target_os = "linux"))]
pub use locked::Locked;
pub use other_agent::{OTHER_AGENT, OtherAgent};
pub use process::{
    child_processes, end_with_the_parent, is_live_process, kill_process_group,
    live_processes_in_group, starting, stderr_of, stdout_of, waiter,
};
pub use repo::TestRepo;
pub use shell::{
    keep_printing, run_until_stopped, test_is_there, wait_for_a_new_second, wait_for_window_size,
    wait_until_exists, wait_until_written, wait_while_exists, wait_while_larger, wait_with_traps,
};
pub use silent::SilentFile;
pub use system::system_path;
pub use terminal::{Modes, SettingsRecord, Terminal, TerminalOptions};
pub use wait::wait_until;
