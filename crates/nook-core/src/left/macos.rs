//! What `ps` and `lsof` say about processes, on a system without `/proc`.
//!
//! The mutation tests of CI run on Linux, which does not compile this file, so
//! `scripts/mutants.sh` leaves it out there. Its tests run on macOS.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, PipeReader, PipeWriter};
use std::os::fd::{AsFd as _, OwnedFd};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use super::group::Asked;
use super::stop::Running;
use crate::event::LeftProcess;

/// The columns of `ps` that [`process`] reads.
const COLUMNS: &str = "pid=,stat=,lstart=,command=";

/// Opens a pipe for the trace of a step, whose two ends are a file on the disk that has no name anymore.
///
/// macOS tells the pipes of [`io::pipe`] apart only by an address in its memory, which another one can
/// get later. The number of a file is never used again. If there can be no such file, as on a full
/// disk, it is a pipe without a [mark](mark_of), and the step runs all the same.
///
/// It is made as `name`, which only one caller at a time may use.
pub(crate) fn trace_pipe(name: &Path) -> io::Result<(PipeReader, PipeWriter)> {
    named_pipe(name).or_else(|error| {
        tracing::warn!(%error, "could not create a pipe with a mark");
        io::pipe()
    })
}

fn named_pipe(name: &Path) -> io::Result<(PipeReader, PipeWriter)> {
    // Left by a daemon that was killed right here.
    let _ = fs::remove_file(name);
    nix::unistd::mkfifo(name, nix::sys::stat::Mode::S_IRWXU)?;
    let open = || {
        // It would wait for the other end.
        let flag = rustix::fs::OFlags::NONBLOCK.bits().cast_signed();
        let reader = File::options().read(true).custom_flags(flag).open(name)?;
        let writer = File::options().write(true).open(name)?;
        Ok((OwnedFd::from(reader).into(), OwnedFd::from(writer).into()))
    };
    let opened = open();
    fs::remove_file(name)?;
    opened
}

/// The mark of a pipe of [`trace_pipe`], as [`marks`] says it.
pub(super) fn mark_of(pipe: &PipeReader) -> io::Result<String> {
    let file = File::from(pipe.as_fd().try_clone_to_owned()?).metadata()?;
    // Only a file is on a device.
    if file.dev() == 0 {
        return Err(io::Error::other("the pipe is no file on the disk"));
    }
    Ok(mark(file.ino()))
}

/// The mark of the named pipe whose file has this `number`.
fn mark(number: impl std::fmt::Display) -> String {
    format!("fifo:[{number}]")
}

/// The other processes that have the pipe with this `mark`.
pub(super) async fn holders(mark: String) -> io::Result<Vec<LeftProcess>> {
    let files = open_files(&[]).await?;
    let own = std::process::id();
    let holders = marks(&files).filter(|(id, it)| *id != own && *it == mark);
    let ids: BTreeSet<u32> = holders.map(|(id, _)| id).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
    let args = ["-ww", "-o", COLUMNS, "-p", &ids.join(",")];
    let processes = output_of("/bin/ps", &args).await?;
    Ok(processes.lines().filter_map(process).collect())
}

/// The answer to each of `asked`, for which `lsof` runs once. If it fails, nobody knows any of them.
pub(super) async fn are_held(asked: Vec<Asked<'_>>) -> Vec<io::Result<bool>> {
    let own = std::process::id();
    let ids = asked.iter().flat_map(|asked| &asked.ids).chain([&own]);
    let ids: Vec<String> = ids.map(u32::to_string).collect();
    let files = open_files(&["-a", "-p", &ids.join(",")]).await;
    let files = files.map_err(|error| error.to_string()).and_then(|files| {
        // `lsof` can fail without a word. It lists this process if it works.
        let is_whole = files.lines().any(|line| line == format!("p{own}"));
        let failed = || "lsof does not list this process".to_owned();
        is_whole.then_some(files).ok_or_else(failed)
    });
    let answer = |Asked { ids, mark }: &Asked<'_>| match &files {
        Ok(files) => Ok(marks(files).any(|(id, it)| ids.contains(&id) && it == *mark)),
        Err(error) => Err(io::Error::other(error.clone())),
    };
    asked.iter().map(answer).collect()
}

/// What `lsof` says about the open files of the processes that `which` selects, for [`marks`].
async fn open_files(which: &[&str]) -> io::Result<String> {
    // Without names of hosts and ports, which take long to look up. `-b` as in `working_dirs`: the
    // number of a pipe is known also without the calls that can hang.
    let args = ["-w", "-b", "-n", "-P", "-d", "0-1048576", "-F", "pfti"];
    output_of("/usr/sbin/lsof", &[&args, which].concat()).await
}

/// The process `id`, unless it has exited or `ps` does not say.
pub(super) async fn process_with(id: u32) -> Option<LeftProcess> {
    let args = ["-ww", "-o", COLUMNS, "-p", &id.to_string()];
    let listed = output_of("/bin/ps", &args).await;
    let listed = listed.inspect_err(|error| tracing::warn!(%error, "could not look at a process"));
    listed.ok()?.lines().find_map(process)
}

/// Like [`running`], but without any environment, which takes `ps` a second call.
pub(super) async fn listed() -> io::Result<Vec<Running>> {
    let processes = output_of("/bin/ps", &["-Aww", "-o", COLUMNS]).await?;
    let listed = processes
        .lines()
        .filter_map(process)
        .map(|process| Running {
            process,
            environment: String::new(),
        });
    Ok(listed.collect())
}

/// Every process, without those that have exited.
pub(super) async fn running() -> io::Result<Vec<Running>> {
    let processes = listed().await?;
    // It prints the environment right after the arguments. Without them, an argument that
    // names the worktree would count.
    let args = ["-AEww", "-o", "pid=,command="];
    let with_environment = output_of("/bin/ps", &args).await?;
    let with_environment: HashMap<&str, &str> = with_environment
        .lines()
        .filter_map(|line| line.trim_start().split_once(' '))
        .collect();
    let running = processes.into_iter().map(|Running { process, .. }| {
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

/// The mark of each named pipe in `files`, the output of `lsof -F pfti`, with the process that has it
/// open. `lsof` does not say on which disk one is.
fn marks(files: &str) -> impl Iterator<Item = (u32, String)> {
    let (mut pid, mut kind) = (0, "");
    files.lines().filter_map(move |line| {
        let (field, value) = line.split_at_checked(1)?;
        match field {
            "p" => pid = value.parse().unwrap_or(0),
            // Another file, whose type can be missing.
            "f" => kind = "",
            "t" => kind = value,
            "i" if kind == "FIFO" => return Some((pid, mark(value))),
            _ => {}
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It would be another one after the user has changed the time zone.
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

    #[test]
    fn each_open_file_has_the_process_and_the_mark() {
        // Process 8 has a named pipe twice, and a socket, which has no number. 9 has another one, a
        // file with the number of the first one, and something of which the type is not known.
        let files = "p8\nf3\ntFIFO\ni7\nf4\ntFIFO\ni7\nf5\ntunix\n\
                     p9\nf3\ntFIFO\ni8\nf4\ntREG\ni7\nf5\ntFIFO\ni9\nf6\ni7\n";

        let found: Vec<_> = marks(files).collect();

        let found: Vec<_> = found.iter().map(|(id, mark)| (*id, &**mark)).collect();
        let expected = [
            (8, "fifo:[7]"),
            (8, "fifo:[7]"),
            (9, "fifo:[8]"),
            (9, "fifo:[9]"),
        ];
        assert_eq!(found, expected);
    }

    /// A step must not fail because the directory is gone.
    #[test]
    fn a_pipe_has_a_mark_of_its_own_and_none_if_there_can_be_no_file() {
        let home = nook_test_support::TempHome::new();
        let name = home.path().join("pipe");
        // Left by a daemon that was killed before it could delete it.
        std::fs::write(&name, "").unwrap();
        let [(one, _first), (two, _second)] = [(); 2].map(|()| trace_pipe(&name).unwrap());
        assert_ne!(mark_of(&one).unwrap(), mark_of(&two).unwrap());
        assert!(!name.exists());

        let (reader, _writer) = trace_pipe(&home.path().join("gone/pipe")).unwrap();
        mark_of(&reader).unwrap_err();
    }

    #[tokio::test]
    async fn a_pipe_is_held_by_whoever_has_it_open() {
        let home = nook_test_support::TempHome::new();
        let (reader, writer) = trace_pipe(&home.path().join("pipe")).unwrap();
        let mark = mark_of(&reader).unwrap();
        let own = std::process::id();
        let are_held = async || {
            let of = |ids: &[u32], mark| {
                let ids = ids.to_vec();
                Asked { ids, mark }
            };
            // One call answers for each by itself.
            let asked = vec![
                of(&[1, own], &*mark),
                of(&[1], &mark),
                of(&[own], "fifo:[0]"),
            ];
            let answers = are_held(asked).await.into_iter();
            answers.map(Result::unwrap).collect::<Vec<_>>()
        };
        assert_eq!(are_held().await, [true, false, false]);
        drop((reader, writer));
        assert_eq!(are_held().await, [false; 3]);
    }
}
