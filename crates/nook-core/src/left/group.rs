//! What runs in a process group that an earlier daemon has started, and whether it is still that one.

use std::io;
use std::time::Duration;

use nook_agent::text::cut;
use tokio::time::sleep;

use super::MAX_COMMAND;
#[cfg(not(target_os = "linux"))]
use super::macos::{process_with, running};
#[cfg(target_os = "linux")]
use super::stop::running;
use super::stop::{Owner, Running};
use crate::event::LeftProcess;
use crate::supervisor::ProcessGroup;

/// How often the processes are listed if that fails.
const ASK_LIMIT: usize = 3;

/// How long it waits before it lists them again.
const PAUSE: Duration = Duration::from_millis(200);

/// What runs in a process group.
#[derive(Debug, Default)]
pub(crate) struct Members {
    pub(crate) processes: Vec<LeftProcess>,
    /// Whether one of them provably belongs to the owner that was asked about.
    pub(crate) is_proven: bool,
}

/// What runs now in each of `groups`, or in the session that its leader led, in this order. Each comes
/// with whom it may belong to.
///
/// # Errors
///
/// Fails if the processes cannot be listed.
pub(crate) async fn members_of(groups: Vec<(&ProcessGroup, &Owner)>) -> io::Result<Vec<Members>> {
    let running = whole_list(running).await?;
    let members = |(group, owner): (&ProcessGroup, &Owner)| {
        let mut members = Members::default();
        for running in &running {
            let mut process = running.process.clone();
            if group.reaches(process.pid.cast_signed()) {
                if owner.owns(running) {
                    members.is_proven = true;
                }
                cut(&mut process.command, MAX_COMMAND);
                members.processes.push(process);
            }
        }
        members
    };
    Ok(groups.into_iter().map(members).collect())
}

/// What `list` returns, which is every process that runs. It can fail for a moment, such as while too
/// many files are open, and what is decided by it is decided for good, so it is asked again. `ps` can
/// also fail without a word, but it lists this process if it works.
async fn whole_list(list: impl AsyncFn() -> io::Result<Vec<Running>>) -> io::Result<Vec<Running>> {
    let own = std::process::id();
    let mut asked = 1;
    loop {
        let listed = list().await.and_then(|listed| {
            if listed.iter().any(|running| running.process.pid == own) {
                Ok(listed)
            } else {
                Err(io::Error::other("the list of the processes is not whole"))
            }
        });
        if listed.is_ok() || asked == ASK_LIMIT {
            return listed;
        }
        asked += 1;
        sleep(PAUSE).await;
    }
}

/// When the process `id` started, as [`LeftProcess::started`], or `None` if it has exited or the
/// system does not say. It stays the same when the process becomes another program.
pub(crate) async fn started(id: u32) -> Option<String> {
    started_of(|| process_with(id)).await
}

/// When the process that `look` returns started. A look can fail for a moment as in [`whole_list`],
/// and a step that is recorded without its start is never proven by it, so it looks again.
async fn started_of<F: Future<Output = Option<LeftProcess>>>(
    look: impl Fn() -> F,
) -> Option<String> {
    let mut asked = 1;
    loop {
        let started = look().await.and_then(|process| process.started);
        if started.is_some() || asked == ASK_LIMIT {
            return started;
        }
        asked += 1;
        sleep(PAUSE).await;
    }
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

    /// A list with the process `id` alone.
    fn only(id: u32) -> Vec<Running> {
        let process = LeftProcess {
            pid: id,
            command: "one".to_owned(),
            started: None,
        };
        let environment = String::new();
        vec![Running {
            process,
            environment,
        }]
    }

    #[tokio::test(start_paused = true)]
    async fn the_start_of_a_process_is_asked_for_again_if_that_failed_for_a_moment() {
        for failures in 0..=ASK_LIMIT {
            let asked = std::cell::Cell::new(0);
            let started = started_of(|| {
                asked.set(asked.get() + 1);
                let process = (asked.get() > failures).then(|| LeftProcess {
                    pid: 7,
                    command: "one".to_owned(),
                    started: Some("then".to_owned()),
                });
                std::future::ready(process)
            });
            let started = started.await;

            let is_known = failures < ASK_LIMIT;
            assert_eq!(started, is_known.then(|| "then".to_owned()));
            assert_eq!(asked.get(), ASK_LIMIT.min(failures + 1));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_processes_are_listed_again_if_that_failed_for_a_moment() {
        let own = std::process::id();
        let failed = || Err(io::Error::other("too many open files"));
        // A list without this process is not whole, such as an empty one.
        for fails in [failed, || Ok(Vec::new()), || Ok(only(1))] {
            for failures in 0..=ASK_LIMIT {
                let asked = std::cell::Cell::new(0);
                let listed = whole_list(async || {
                    asked.set(asked.get() + 1);
                    if asked.get() <= failures {
                        fails()
                    } else {
                        Ok(only(own))
                    }
                });
                let listed = listed.await;

                if failures < ASK_LIMIT {
                    assert_eq!(listed.unwrap()[0].process.pid, own);
                    assert_eq!(asked.get(), failures + 1);
                } else {
                    assert!(listed.is_err());
                    assert_eq!(asked.get(), ASK_LIMIT);
                }
            }
        }
    }
}
