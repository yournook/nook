//! What is recorded about branches, tags, and Git settings that changed while a task ran.

use crate::event::RefChange;
use crate::task::Task;

pub mod event;

/// Whether `change` keeps `task` from being committed and checked: a setting, or
/// a ref that is now an alias of the task branch. The commit that Nook makes
/// would move such a ref.
#[must_use]
pub fn stops(change: &RefChange, task: &Task) -> bool {
    let alias = format!("ref: refs/heads/{}", task.branch);
    !change.name.starts_with("refs/") || change.new == Some(alias)
}
