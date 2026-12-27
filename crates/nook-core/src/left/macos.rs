//! What `ps` and `lsof` say about processes, on a system without `/proc`.
//!
//! The mutation tests of CI run on Linux, which does not compile this file, so
//! `scripts/mutants.sh` leaves it out there. Its tests run on macOS.

use std::collections::HashMap;
use std::io::{self, PipeReader};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use super::stop::Running;
use crate::event::LeftProcess;

/// The columns of `ps` that [`process`] reads.
const COLUMNS: &str = "pid=,stat=,lstart=,command=";

/// The processes that have the other end of `pipe`.
pub(super) async fn holders(pipe: &PipeReader) -> io::Result<Vec<LeftProcess>> {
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

/// Every process, without those that have exited.
pub(super) async fn running() -> io::Result<Vec<Running>> {
    let processes = output_of("/bin/ps", &["-Aww", "-o", COLUMNS]).await?;
    // It prints the environment right after the arguments. Without them, an argument that
    // names the worktree would count.
    let args = ["-AEww", "-o", "pid=,command="];
    let with_environment = output_of("/bin/ps", &args).await?;
    let with_environment: HashMap<&str, &str> = with_environment
        .lines()
        .filter_map(|line| line.trim_start().split_once(' '))
        .collect();
    let running = processes.lines().filter_map(process).map(|process| {
        // It has no line, or one with another command, if it has ended or started another program
        // since the first call. It is listed all the same, or it would count as ended.
        let whole = with_environment.get(&*process.pid.to_string());
        let environment = whole.and_then(|whole| whole.trim_start().strip_prefix(&process.command));
        Running {
            environment: environment.unwrap_or_default().trim_start().to_owned(),
            process,
        }
    });
    Ok(running.collect())
}

/// The working directory of each process in `ids` that can be read, by its ID.
pub(super) async fn working_dirs(ids: Vec<u32>) -> io::Result<HashMap<u32, PathBuf>> {
    let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
    let ids = ids.join(",");
    // With `-b`, it avoids the calls of the system that wait for a network drive that does not
    // answer.
    let args = ["-w", "-b", "-a", "-p", &ids, "-d", "cwd", "-F", "pn"];
    let files = output_of("/usr/sbin/lsof", &args).await?;
    let (mut pid, mut dirs) = (None, HashMap::new());
    for line in files.lines() {
        if let Some(id) = line.strip_prefix('p') {
            pid = id.parse::<u32>().ok();
        } else if let (Some(dir), Some(pid)) = (line.strip_prefix('n'), pid) {
            dirs.insert(pid, PathBuf::from(dir));
        }
    }
    Ok(dirs)
}

/// The process in a line of `ps` with [`COLUMNS`], unless it has exited.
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
async fn output_of(program: &str, args: &[&str]) -> io::Result<String> {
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
mod tests;
