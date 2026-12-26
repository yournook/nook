//! What runs in a process group that an earlier daemon has started, and whether it is still that one.

use std::io;

use nook_agent::text::cut;

use super::MAX_COMMAND;
#[cfg(not(target_os = "linux"))]
use super::macos::{process_with, running};
#[cfg(target_os = "linux")]
use super::stop::running;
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

/// When the process `id` started, as [`LeftProcess::started`], or `None` if it has exited or the
/// system does not say. It stays the same when the process becomes another program.
pub(crate) async fn started(id: u32) -> Option<String> {
    process_with(id).await?.started
}

/// The process `id`, unless it has exited.
#[cfg(target_os = "linux")]
fn process_with(id: u32) -> std::future::Ready<Option<LeftProcess>> {
    std::future::ready(super::process(id.cast_signed()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn::spawn_blocking;

    #[tokio::test]
    async fn the_start_of_a_process_is_that_of_the_list_and_gone_with_it() {
        let mut command = std::process::Command::new("cat");
        command.stdin(std::process::Stdio::piped());
        let mut cat = spawn_blocking(&mut command).unwrap();
        let listed = running().await.unwrap().into_iter();
        let mut listed = listed.map(|running| running.process);
        let listed = listed.find(|process| process.pid == cat.id()).unwrap();

        let started_at = started(cat.id()).await;

        assert!(started_at.is_some());
        assert_eq!(started_at, listed.started);
        drop(cat.stdin.take());
        cat.wait().unwrap();
        assert_eq!(started(cat.id()).await, None);
    }
}
