//! What runs in a process group that an earlier daemon has started, and whether it is still that one.

use std::io;
use std::time::Duration;

use nook_agent::text::cut;
use tokio::time::sleep;

use super::MAX_COMMAND;
#[cfg(target_os = "linux")]
use super::is_held;
#[cfg(not(target_os = "linux"))]
use super::macos::{is_held, process_with, running};
#[cfg(target_os = "linux")]
use super::stop::running;
use super::stop::{Owner, Running};
use crate::event::LeftProcess;
use crate::supervisor::ProcessGroup;

/// How often the system is asked if that fails.
const ASK_LIMIT: usize = 3;

/// How long it waits before it asks again.
const PAUSE: Duration = Duration::from_millis(200);

/// A process group that was recorded, and what can prove that the one with its ID is still that one.
pub(crate) struct Recorded<'a> {
    pub(crate) group: &'a ProcessGroup,
    /// Whom it belongs to. It names the leader.
    pub(crate) owner: &'a Owner,
    /// What everything has open that its step started, see [`Trace::mark`](super::Trace::mark).
    pub(crate) mark: Option<&'a str>,
}

/// Whether the group that has a recorded ID now is the one that was recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Proof {
    /// It is, because one of its processes provably belongs to the owner.
    Proven,
    /// It is not. Another process has the ID of the leader, which the system gives out only once
    /// nothing is left in the group and in the session of the leader.
    Gone,
    /// Nobody knows.
    #[default]
    Unknown,
}

/// What runs in a process group. Nothing if that is [gone](Proof::Gone).
#[derive(Debug, Default)]
pub(crate) struct Members {
    pub(crate) processes: Vec<LeftProcess>,
    pub(crate) proof: Proof,
}

/// What runs now in each of `groups`, or in the session that its leader led, in this order.
///
/// # Errors
///
/// Fails if the processes cannot be listed.
pub(crate) async fn members_of(groups: Vec<Recorded<'_>>) -> io::Result<Vec<Members>> {
    let running = whole_list(running).await?;
    let mut all = Vec::new();
    for Recorded { group, owner, mark } in groups {
        let mut members = Members::default();
        if { running.iter() }.any(|running| owner.is_after_a_named_one(&running.process)) {
            members.proof = Proof::Gone;
            all.push(members);
            continue;
        }
        for running in &running {
            let mut process = running.process.clone();
            if group.reaches(process.pid.cast_signed()) {
                if owner.owns(running) {
                    members.proof = Proof::Proven;
                }
                cut(&mut process.command, MAX_COMMAND);
                members.processes.push(process);
            }
        }
        if members.proof == Proof::Unknown
            && let Some(mark) = mark
            && one_has(mark, &members.processes).await
        {
            members.proof = Proof::Proven;
        }
        all.push(members);
    }
    Ok(all)
}

/// Whether one of `processes` has the file with this `mark` open. If nobody can say it, it is not
/// proven.
async fn one_has(mark: &str, processes: &[LeftProcess]) -> bool {
    let ids: Vec<u32> = processes.iter().map(|process| process.pid).collect();
    let is_held = asked_again(|| is_held(&ids, mark)).await;
    is_held.unwrap_or_else(|error| {
        tracing::warn!(?ids, %error, "could not find out whether processes are of a step");
        false
    })
}

/// What `ask` returns. It can fail for a moment, such as while too many files are open, and what is
/// decided by it is decided for good, so it is asked again.
async fn asked_again<T, F: Future<Output = io::Result<T>>>(ask: impl Fn() -> F) -> io::Result<T> {
    let mut asked = 1;
    loop {
        let answer = ask().await;
        if answer.is_ok() || asked == ASK_LIMIT {
            return answer;
        }
        asked += 1;
        sleep(PAUSE).await;
    }
}

/// What `list` returns, which is every process that runs. `ps` can fail without a word, but it lists
/// this process if it works.
async fn whole_list<F>(list: impl Fn() -> F) -> io::Result<Vec<Running>>
where
    F: Future<Output = io::Result<Vec<Running>>>,
{
    let own = std::process::id();
    let list = &list;
    let whole = || async move {
        let listed = list().await?;
        if listed.iter().any(|running| running.process.pid == own) {
            Ok(listed)
        } else {
            Err(io::Error::other("the list of the processes is not whole"))
        }
    };
    asked_again(whole).await
}

/// When the process `id` started, as [`LeftProcess::started`], or `None` if it has exited or the
/// system does not say. It stays the same when the process becomes another program.
pub(crate) async fn started(id: u32) -> Option<String> {
    started_of(|| process_with(id)).await
}

/// When the process that `look` returns started. A step that is recorded without its start is never
/// proven by it, so it looks again if it finds none.
async fn started_of<F: Future<Output = Option<LeftProcess>>>(
    look: impl Fn() -> F,
) -> Option<String> {
    let look = &look;
    let started = || async move {
        let started = look().await.and_then(|process| process.started);
        started.ok_or_else(|| io::Error::other("the process is not listed"))
    };
    asked_again(started).await.ok()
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
                let listed = whole_list(|| {
                    asked.set(asked.get() + 1);
                    std::future::ready(if asked.get() <= failures {
                        fails()
                    } else {
                        Ok(only(own))
                    })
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
