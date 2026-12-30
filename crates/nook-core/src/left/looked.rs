//! What the system says of one process, and whether that is all that was asked.

use std::io;
use std::time::Duration;

use tokio::time::sleep;

#[cfg(not(target_os = "linux"))]
use super::macos::with_environment;
use super::stop::Running;
use nook_protocol::event::LeftProcess;

/// How often it is asked for an environment that the system does not say for a moment.
const ASK_LIMIT: usize = 3;

/// How long is waited before it is asked again.
const PAUSE: Duration = Duration::from_millis(100);

/// A process that was looked at.
pub(super) struct Looked {
    pub(super) running: Running,
    /// Whether the system said all that was asked of it. If not, nobody knows what the rest would have
    /// proved.
    pub(super) is_whole: bool,
}

impl Looked {
    /// The process `id`, of which the system says only that it is there.
    pub(super) fn silent(id: u32) -> Self {
        let process = LeftProcess {
            pid: id,
            command: String::new(),
            started: None,
        };
        let running = Running {
            process,
            environment: String::new(),
        };
        Self {
            running,
            is_whole: false,
        }
    }
}

/// The process `id`, unless it has exited or the system does not say it, with its environment if it
/// `shows` that.
pub(super) async fn look(id: u32, shows: bool) -> Option<Looked> {
    // Linux shows an empty one while the process starts another program.
    let can_lack = cfg!(target_os = "linux");
    look_whole(shows, can_lack, || with_environment(id, shows)).await
}

/// The process that `look` finds. If it `shows` the environment and there is none, it is looked at
/// again, because that can be so for a moment. An empty one is only such a case if the system `can_lack`
/// it. The system refuses that of another user for good, so nothing more is to be known of it.
async fn look_whole<F: Future<Output = Option<(LeftProcess, io::Result<String>)>>>(
    shows: bool,
    can_lack: bool,
    look: impl Fn() -> F,
) -> Option<Looked> {
    let mut asked = 1;
    loop {
        let (process, environment) = look().await?;
        let is_refused = matches!(&environment, Err(error) if is_refusal(error));
        let is_there = matches!(&environment, Ok(it) if !(can_lack && it.is_empty()));
        if !shows || is_refused || is_there || asked == ASK_LIMIT {
            let is_whole = !shows || is_refused || environment.is_ok();
            let environment = environment.unwrap_or_default();
            let running = Running {
                process,
                environment,
            };
            return Some(Looked { running, is_whole });
        }
        asked += 1;
        sleep(PAUSE).await;
    }
}

/// Whether the system refuses it to this user, and will the next time too.
pub(super) fn is_refusal(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

#[cfg(target_os = "linux")]
async fn with_environment(id: u32, _shows: bool) -> Option<(LeftProcess, io::Result<String>)> {
    let look = move || super::stop::with_environment(id.cast_signed());
    // On a thread of its own, because a read can hang, and whoever waits has to be able to give up.
    let looked = tokio::task::spawn_blocking(look).await;
    looked.expect("looking at a process does not panic")
}

#[cfg(test)]
mod tests;
