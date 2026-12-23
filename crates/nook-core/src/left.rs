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

use std::io::{self, PipeReader, Read};
use std::os::fd::AsRawFd;

use nook_agent::text::cut;
use rustix::io::ioctl_fionbio;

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
        let left = others.filter(|&id| has_pipe(id)).filter_map(|id| {
            let command = fs::read(format!("/proc/{id}/cmdline")).ok()?;
            let command = String::from_utf8_lossy(&command).replace('\0', " ");
            Some(LeftProcess {
                pid: id.cast_unsigned(),
                command: command.trim_end().to_owned(),
            })
        });
        Ok(left.collect())
    };
    tokio::task::spawn_blocking(find)
        .await
        .expect("looking for processes does not panic")
}

/// The processes that have the other end of `pipe`.
#[cfg(not(target_os = "linux"))]
async fn holders(pipe: &PipeReader) -> io::Result<Vec<LeftProcess>> {
    // Without names of hosts and ports, which take long to look up.
    let args = ["-w", "-n", "-P", "-d", "0-1048576", "-F", "pfdn"];
    let files = output_of("/usr/sbin/lsof", &args).await?;
    let ids = ids_of_holders(&files, std::process::id(), pipe.as_raw_fd())
        .ok_or_else(|| io::Error::other("lsof does not list the pipe"))?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
    let args = ["-ww", "-o", "pid=,command=", "-p", &ids.join(",")];
    let processes = output_of("/bin/ps", &args).await?;
    let processes = processes.lines().filter_map(|line| {
        let (pid, command) = line.trim().split_once(' ')?;
        Some(LeftProcess {
            pid: pid.parse().ok()?,
            command: command.trim_start().to_owned(),
        })
    });
    Ok(processes.collect())
}

/// What `program` prints. Its exit code says nothing: `lsof` and `ps` fail if one of many
/// processes has ended meanwhile.
#[cfg(not(target_os = "linux"))]
async fn output_of(program: &str, args: &[&str]) -> io::Result<String> {
    use std::process::Stdio;
    use std::time::Duration;

    /// `lsof` can hang on a network drive that does not answer.
    const LIMIT: Duration = Duration::from_secs(20);

    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let child = crate::spawn::spawn(&mut command)?;
    let output = tokio::time::timeout(LIMIT, child.wait_with_output())
        .await
        .map_err(|_| io::Error::other(format!("{program} did not end in {LIMIT:?}")))??;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The processes in `files`, the output of `lsof -F pfdn`, that have the other end of the
/// pipe that is the descriptor `fd` of the process `own`. `None` if that is not in there.
///
/// Each end of a pipe has a device of its own, and is named `->` and the device of the other.
#[cfg(not(target_os = "linux"))]
fn ids_of_holders(files: &str, own: u32, fd: i32) -> Option<Vec<u32>> {
    let (mut pid, mut number, mut device) = (0, "", "");
    let mut own_device = None;
    let mut ends = Vec::new();
    for line in files.lines() {
        let Some((field, value)) = line.split_at_checked(1) else {
            continue;
        };
        match field {
            "p" => pid = value.parse().unwrap_or(0),
            "f" => (number, device) = (value, ""),
            "d" => device = value,
            "n" => {
                if let Some(other) = value.strip_prefix("->") {
                    ends.push((pid, other));
                    if pid == own && number == fd.to_string() {
                        own_device = Some(device);
                    }
                }
            }
            _ => {}
        }
    }
    let own_device = own_device?;
    let mut ids: Vec<u32> = { ends.into_iter() }
        .filter_map(|(pid, other)| (other == own_device).then_some(pid))
        .collect();
    ids.dedup();
    Some(ids)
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

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn the_holders_of_a_pipe_are_told_from_those_of_other_pipes() {
        // Process 7 is Nook with the read ends of two pipes. 8 has the write end of the
        // first one twice, 9 that of the second one, and 10 a file.
        let files = "p7\nf3\nd0xa\nn->0xb\nf4\nd0xc\nn->0xd\n\
                     p8\nf10\nd0xb\nn->0xa\nf11\nd0xb\nn->0xa\n\
                     p9\nf10\nd0xd\nn->0xc\n\
                     p10\nf3\nd1,2\nn/a/file\n";

        assert_eq!(ids_of_holders(files, 7, 3), Some(vec![8]));
        assert_eq!(ids_of_holders(files, 7, 4), Some(vec![9]));
        assert_eq!(ids_of_holders(files, 7, 5), None);
        assert_eq!(ids_of_holders(files, 6, 3), None);
    }
}
