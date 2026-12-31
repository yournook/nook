use std::io;
use std::time::Duration;

use tokio::time::sleep;

#[cfg(not(target_os = "linux"))]
use super::macos::with_environment;
use super::stop::Running;
use nook_protocol::event::LeftProcess;

/// The system can fail to say an environment for a moment.
const ASK_LIMIT: usize = 3;

const PAUSE: Duration = Duration::from_millis(100);

pub(super) struct Looked {
    pub(super) running: Running,
    /// If false, nobody knows what the rest would have proved.
    pub(super) is_whole: bool,
}

impl Looked {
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

/// `None` if the process has exited or the system does not say it. `shows` asks for its
/// environment.
pub(super) async fn look(id: u32, shows: bool) -> Option<Looked> {
    // Linux shows an empty one while the process starts another program.
    let can_lack = cfg!(target_os = "linux");
    look_whole(shows, can_lack, || with_environment(id, shows)).await
}

/// An environment can be missing for a moment, so the process is looked at again. An empty one is
/// only such a case if the system `can_lack` it. The system refuses that of another user for good.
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

pub(super) fn is_refusal(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

#[cfg(target_os = "linux")]
async fn with_environment(id: u32, _shows: bool) -> Option<(LeftProcess, io::Result<String>)> {
    let look = move || super::stop::with_environment(id.cast_signed());
    // A read can hang, and whoever waits has to be able to give up.
    let looked = tokio::task::spawn_blocking(look).await;
    looked.expect("looking at a process does not panic")
}

#[cfg(test)]
mod tests;
