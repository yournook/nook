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
pub(crate) mod stop;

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
        let left = others.filter(|&id| has_pipe(id)).filter_map(process);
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
    let args = ["-ww", "-o", COLUMNS, "-p", &ids.join(",")];
    let processes = output_of("/bin/ps", &args).await?;
    Ok(processes.lines().filter_map(process).collect())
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

/// The columns of `ps` that [`process`] reads.
#[cfg(not(target_os = "linux"))]
const COLUMNS: &str = "pid=,stat=,lstart=,command=";

/// The process in a line of `ps` with [`COLUMNS`], unless it has exited.
#[cfg(not(target_os = "linux"))]
fn process(line: &str) -> Option<LeftProcess> {
    let mut rest = line.trim_start();
    let mut next = || {
        let (field, after) = rest.split_once(' ')?;
        rest = after.trim_start();
        Some(field)
    };
    let (pid, state) = (next()?.parse().ok()?, next()?);
    // The day of the week, the month, the day, the time, and the year.
    let started = [next()?, next()?, next()?, next()?, next()?].join(" ");
    (!state.starts_with('Z')).then(|| LeftProcess {
        pid,
        command: rest.trim_end().to_owned(),
        started: Some(started),
    })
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
        // A date has the same words for every user, and a path keeps its letters.
        .env_remove("LC_ALL")
        .env("LC_TIME", "C")
        // The start of a process stays the same when the user travels.
        .env("TZ", "UTC0")
        .env("LC_CTYPE", "en_US.UTF-8")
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

    #[test]
    fn the_start_is_read_from_the_file_of_linux_whatever_the_name_of_the_process() {
        let stat = "7 (a) b) S 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 8675309 1 2 3";
        assert_eq!(ticks_in(stat.as_bytes()), Some(8_675_309));
        assert_eq!(ticks_in(stat.replace(" S ", " Z ").as_bytes()), None);
        assert_eq!(ticks_in(b"7 (a) S 1"), None);
    }

    /// It would be another one after the user has changed the time zone.
    #[cfg(not(target_os = "linux"))]
    #[tokio::test]
    async fn the_start_of_a_process_is_in_utc() {
        let own = std::process::id().to_string();
        let listed = output_of("/bin/ps", &["-o", COLUMNS, "-p", &own]).await;
        let started = process(&listed.unwrap()).unwrap().started.unwrap();

        let mut date = std::process::Command::new("/bin/ps");
        date.args(["-o", "lstart=", "-p", &own]);
        date.env("LC_ALL", "C").env("TZ", "UTC0");
        let expected = crate::spawn::output(&mut date).unwrap().stdout;
        let expected = String::from_utf8(expected).unwrap();
        let expected: Vec<_> = expected.split_whitespace().collect();
        assert_eq!(started, expected.join(" "));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_line_of_ps_has_the_start_and_the_command_with_its_spaces() {
        let line = "  42 Ss   Fri Dec  5 09:01:02 2026     serve  --port 1 ";
        let expected = LeftProcess {
            pid: 42,
            command: "serve  --port 1".to_owned(),
            started: Some("Fri Dec 5 09:01:02 2026".to_owned()),
        };
        assert_eq!(process(line), Some(expected));
        assert_eq!(process(&line.replace("Ss", "Z ")), None);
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
