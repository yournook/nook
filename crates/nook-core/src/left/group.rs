//! What runs in a process group that an earlier daemon has started.

use std::io;

use nook_agent::text::cut;

use super::MAX_COMMAND;
#[cfg(not(target_os = "linux"))]
use super::macos::{running, working_dirs};
use super::stop::Owner;
#[cfg(target_os = "linux")]
use super::stop::{running, working_dirs};
use crate::event::LeftProcess;
use crate::supervisor::ProcessGroup;

/// The processes that are in `group` now.
///
/// # Errors
///
/// Fails if the processes cannot be listed.
pub(crate) async fn processes_in(group: &ProcessGroup) -> io::Result<Vec<LeftProcess>> {
    let running = running().await?.into_iter();
    let mut processes: Vec<_> = running.map(|running| running.process).collect();
    processes.retain(|process| group.has(process.pid.cast_signed()));
    for process in &mut processes {
        cut(&mut process.command, MAX_COMMAND);
    }
    Ok(processes)
}

/// Whether one of `processes` works in the directories of `owner`. If the system does not say where
/// they work, none does.
pub(crate) async fn works_for(owner: &Owner, processes: &[LeftProcess]) -> bool {
    let ids = processes.iter().map(|process| process.pid).collect();
    let here = owner.which_are_here(ids, working_dirs).await;
    here.into_values().any(|is_here| is_here)
}
