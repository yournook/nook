//! `nook task`: manage the tasks of a project.

pub mod attach;
pub mod clean;
pub mod decide;
pub mod delete_logs;
pub mod diff;
pub mod drop;
pub mod log;
pub mod message;
pub mod pull_request;
pub mod recheck;
pub mod retry;
pub mod stop;

use std::fs::File;
use std::path::Path;

use anyhow::Context;

fn open(path: &Path) -> anyhow::Result<File> {
    File::open(path).with_context(|| format!("could not open {}", path.display()))
}
