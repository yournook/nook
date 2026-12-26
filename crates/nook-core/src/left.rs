//! Noticing what a step leaves running.
//!
//! Stopping a step stops its process group. A process that moved to another group or
//! session goes on. Build tools leave such processes on purpose, so Nook only says so.
//!
//! Each step inherits the write end of a pipe, and so does everything that it starts. While
//! the pipe is open, something of the step still runs. A program that closes the
//! descriptors that it does not know is not noticed. The details are in
//! `docs/platform-behavior.md`, section 16.

pub(crate) mod event;
pub(crate) mod group;
#[cfg(not(target_os = "linux"))]
mod macos;
pub(crate) mod recorded;
pub(crate) mod remove;
pub(crate) mod snapshot;
pub(crate) mod stop;

use std::io::{self, PipeReader, Read};

use nook_agent::text::cut;
use rustix::io::ioctl_fionbio;

#[cfg(not(target_os = "linux"))]
use self::macos::holders;
use crate::event::LeftProcess;

/// How many characters of a command are kept. An agent can have a whole prompt in it.
const MAX_COMMAND: usize = 500;

/// The read end of the pipe whose write end a step and everything that it started have.
#[derive(Debug)]
pub(crate) struct Trace(PipeReader);

impl Trace {
    pub(crate) fn new(reader: PipeReader) -> io::Result<Self> {
        ioctl_fionbio(&reader, true)?;
        Ok(Self(reader))
    }

    /// Whether a process still has the write end.
    fn is_open(&self) -> bool {
        // Nobody should write to the pipe. If something did, the first read empties it.
        let mut written = vec![0; 64 * 1024];
        (0..2).all(|_| !matches!((&self.0).read(&mut written), Ok(0)))
    }

    /// The processes that a step whose process group is gone has left, or `None` if there
    /// are none. They are empty if something runs that could not be found.
    pub(crate) async fn left(&self) -> Option<Vec<LeftProcess>> {
        if !self.is_open() {
            return None;
        }
        let mut processes = holders(&self.0).await.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not find the processes that a step left");
            Vec::new()
        });
        for process in &mut processes {
            cut(&mut process.command, MAX_COMMAND);
        }
        // Whatever ended meanwhile was not left, but on its way out.
        self.is_open().then_some(processes)
    }
}

/// The processes that have the other end of `pipe`.
#[cfg(target_os = "linux")]
async fn holders(pipe: &PipeReader) -> io::Result<Vec<LeftProcess>> {
    use std::fs;
    use std::os::fd::AsRawFd as _;

    // Both ends lead to the same name, which has the inode.
    let name = fs::read_link(format!("/proc/self/fd/{}", pipe.as_raw_fd()))?;
    let find = move || -> io::Result<Vec<LeftProcess>> {
        let has_pipe = |id: i32| {
            // The files of a process of another user cannot be read.
            fs::read_dir(format!("/proc/{id}/fd")).is_ok_and(|files| {
                let mut files = files.flatten();
                files.any(|file| fs::read_link(file.path()).is_ok_and(|to| to == name))
            })
        };
        let ids = crate::supervisor::process_ids()?.into_iter();
        let others = ids.filter(|id| id.cast_unsigned() != std::process::id());
        let left = others.filter(|&id| has_pipe(id)).filter_map(process);
        Ok(left.collect())
    };
    tokio::task::spawn_blocking(find)
        .await
        .expect("looking for processes does not panic")
}

/// The process with this ID, unless it has exited.
#[cfg(target_os = "linux")]
fn process(id: i32) -> Option<LeftProcess> {
    let read = |file: &str| std::fs::read(format!("/proc/{id}/{file}")).ok();
    // Whether the process runs is for `stat` to say, because this can be missing for a moment.
    let command = read("cmdline").unwrap_or_default();
    let command = String::from_utf8_lossy(&command).replace('\0', " ");
    // The ticks begin again with each start of the system.
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let ticks = ticks_in(&read("stat")?)?;
    Some(LeftProcess {
        pid: id.cast_unsigned(),
        command: command.trim_end().to_owned(),
        started: Some(format!("{} {ticks}", boot.trim_end())),
    })
}

/// When the process whose `/proc/<id>/stat` is `stat` started, in ticks since the start of the
/// system, or `None` if it has exited and its parent has not asked for its end yet.
#[cfg(any(target_os = "linux", test))]
fn ticks_in(stat: &[u8]) -> Option<u64> {
    // The third field, the state, follows the name, which can contain any byte.
    let after_name = stat.rsplit(|&byte| byte == b')').next()?;
    let mut fields = str::from_utf8(after_name).ok()?.split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    // This is the 22nd field.
    fields.nth(22 - 4)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use nook_test_support::run_until_stopped;

    use super::*;
    use crate::spawn::spawn_leader;

    #[tokio::test]
    async fn a_process_that_still_runs_is_left() {
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        command.kill_on_drop(true);
        let (child, reader) = spawn_leader(command, None).unwrap();

        let left = Trace::new(reader).unwrap().left().await.unwrap();

        let ids: Vec<u32> = left.iter().map(|process| process.pid).collect();
        assert!(ids.contains(&child.id().unwrap()), "{left:?}");
    }

    #[test]
    fn the_start_is_read_from_the_file_of_linux_whatever_the_name_of_the_process() {
        let stat = "7 (a) b) S 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 8675309 1 2 3";
        assert_eq!(ticks_in(stat.as_bytes()), Some(8_675_309));
        assert_eq!(ticks_in(stat.replace(" S ", " Z ").as_bytes()), None);
        assert_eq!(ticks_in(b"7 (a) S 1"), None);
    }
}
