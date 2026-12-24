//! The thread that reads what the details of a task show: the results from the
//! daemon, the logs from their files, and the commits and patches from Git.
//!
//! The UI says what it wants, as one [`Wanted`] that replaces the one before. So
//! a user who moves fast makes the thread skip what nobody sees anymore.

use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use nook_client::{Attempt, attempt};
use nook_core::commits::{self, TaskCommit};
use nook_core::operation::log::count;
use nook_core::paths::NookDir;
use nook_core::project::{ProjectName, Registry};
use nook_core::status::{StepLog, TaskDetails};
use nook_core::task::TaskId;
use nook_core::task_log::SETTLED;

use crate::Message;
use crate::daemon::RUNS_OTHER_VERSION;
use crate::details::{is_gate, operations};
use crate::patch;

/// How often a log is looked at while its step runs.
const FOLLOW_INTERVAL: Duration = Duration::from_millis(200);

/// What the UI wants to have read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) project: ProjectName,
    pub(crate) task: TaskId,
    /// Another number than before if the results have to be read again.
    pub(crate) revision: u64,
    /// Another number than before if `source` has to be read from its beginning.
    pub(crate) reading: u64,
    pub(crate) source: Option<Source>,
    /// Whether `source` is a log that still grows.
    pub(crate) grows: bool,
    /// The file with the operations of an agent that works, which are to be counted.
    pub(crate) counts: Option<PathBuf>,
}

/// Where a text comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    /// What a task changed in one file.
    File {
        base: String,
        commit: String,
        path: String,
    },
    Commit {
        base: String,
        commit: TaskCommit,
    },
    /// The standard output and the standard error of a step.
    Log {
        files: [PathBuf; 2],
    },
    /// The operations of the agent of one run.
    Operations {
        file: PathBuf,
    },
}

/// What was read.
#[derive(Debug)]
pub(crate) enum Read {
    Results {
        project: ProjectName,
        task: TaskId,
        /// The one of the [`Wanted`] that asked for it.
        revision: u64,
        results: Result<Box<Results>, String>,
    },
    Text {
        reading: u64,
        /// The only text, or the standard output and the standard error.
        text: Result<[Piece; 2], String>,
    },
    /// How many operations are in a file now, and whether there were more.
    Counted { file: PathBuf, count: (usize, bool) },
}

/// Everything about the result of a task except for long texts.
#[derive(Debug, Clone)]
pub(crate) struct Results {
    pub(crate) details: TaskDetails,
    /// The commits, the oldest first, or why they cannot be read.
    pub(crate) commits: Result<Vec<TaskCommit>, String>,
    pub(crate) running_gate: Option<RunningGate>,
}

/// The results of a task that a part of the screen shows. They are read again after each
/// event of the task, and meanwhile the ones from before stay.
#[derive(Debug, Clone)]
pub(crate) struct Reading {
    pub(crate) task: TaskId,
    /// Another number when they have to be read again.
    pub(crate) revision: u64,
    /// What was read last, if anything was.
    pub(crate) results: Option<Results>,
    /// Why the results could not be read the last time.
    pub(crate) failure: Option<String>,
    /// Whether the last event of the task is in what was read last.
    is_current: bool,
}

impl Reading {
    /// The results of `task`, which have to be read. `number` is used for nothing else.
    pub(crate) fn new(task: TaskId, number: u64) -> Self {
        Self {
            task,
            revision: number,
            results: None,
            failure: None,
            is_current: false,
        }
    }

    /// Something happened to the task, so its results have to be read again.
    pub(crate) fn outdated(&mut self, number: u64) {
        self.revision = number;
        self.is_current = false;
    }

    /// Takes in what was read for `revision`.
    pub(crate) fn take(&mut self, revision: u64, results: Result<Box<Results>, String>) {
        self.is_current = revision == self.revision;
        match results {
            Ok(results) => (self.results, self.failure) = (Some(*results), None),
            Err(failure) => self.failure = Some(failure),
        }
    }

    /// The results, or why there are none, if they were read since the last event of the
    /// task.
    pub(crate) fn known(&self) -> Option<Result<&Results, &str>> {
        match (&self.failure, &self.results) {
            _ if !self.is_current => None,
            (Some(failure), _) => Some(Err(failure)),
            (None, results) => results.as_ref().map(Ok),
        }
    }
}

/// The gate that runs, if it is known when it began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunningGate {
    /// The step of its log.
    pub(crate) step: String,
    pub(crate) name: String,
    pub(crate) since: SystemTime,
}

impl RunningGate {
    /// The gate among the steps with these `logs` that has not ended. The daemon does
    /// not tell when it began, but it creates the log of a gate right before it starts
    /// the gate. Some file systems do not know when a file was created.
    fn find(logs: &[StepLog]) -> Option<Self> {
        let log = logs.iter().rfind(|log| !log.ended && is_gate(log))?;
        let since = fs::metadata(&log.stdout).and_then(|file| file.created());
        Some(Self {
            step: log.step.clone(),
            name: log.name.clone(),
            since: since.ok()?,
        })
    }
}

/// The next bytes of a text.
#[derive(Debug, Default)]
pub(crate) struct Piece {
    /// Whether the text begins again, because its file was replaced.
    pub(crate) restarts: bool,
    pub(crate) bytes: Vec<u8>,
}

/// Reads what `wanted` asks for until the UI is gone.
pub(crate) fn serve(nook: &NookDir, wanted: &Receiver<Option<Wanted>>, updates: &Sender<Message>) {
    let mut reader = Reader {
        nook,
        other_version: false,
        commits: None,
    };
    let tell = |read| updates.send(Message::Read(read)).is_ok();
    let mut now: Option<Wanted> = None;
    let mut results_of: Option<(ProjectName, TaskId, u64)> = None;
    let mut open = (0, [0; 2]);
    let mut counted = None;
    loop {
        let follows = |now: &Wanted| now.grows || now.counts.is_some();
        let next = if now.as_ref().is_some_and(follows) {
            wanted.recv_timeout(FOLLOW_INTERVAL)
        } else {
            wanted.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match next {
            Ok(next) => now = wanted.try_iter().last().unwrap_or(next),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(now) = &now else { continue };

        let of_now = (now.project.clone(), now.task, now.revision);
        if results_of.as_ref() != Some(&of_now) {
            results_of = Some(of_now);
            let results = Read::Results {
                project: now.project.clone(),
                task: now.task,
                revision: now.revision,
                results: reader
                    .results(&now.project, now.task)
                    .map(Box::new)
                    .map_err(describe),
            };
            if !tell(results) {
                return;
            }
        }
        // A file that is gone says nothing new.
        let new_count = { now.counts.as_ref() }
            .and_then(|file| Some((file.clone(), count(file).ok()?)))
            .filter(|new| counted.as_ref() != Some(new));
        if let Some((file, count)) = new_count {
            counted = Some((file.clone(), count));
            if !tell(Read::Counted { file, count }) {
                return;
            }
        }
        let Some(source) = &now.source else { continue };
        let is_new = open.0 != now.reading;
        if is_new {
            open = (now.reading, [0; 2]);
        }
        let text = match source {
            Source::Log { files } => read_log(files, &mut open.1, now.grows),
            Source::Operations { file } => read_operations(file, &mut open.1[0]),
            Source::File { .. } | Source::Commit { .. } if !is_new => continue,
            Source::File { base, commit, path } => reader.file(&now.project, base, commit, path),
            Source::Commit { base, commit } => reader.commit(&now.project, base, commit),
        };
        let nothing_new = |pieces: &[Piece; 2]| {
            let mut pieces = pieces.iter();
            pieces.all(|piece| !piece.restarts && piece.bytes.is_empty())
        };
        if !is_new && text.as_ref().is_ok_and(nothing_new) {
            continue;
        }
        let read = Read::Text {
            reading: now.reading,
            text: text.map_err(describe),
        };
        if !tell(read) {
            return;
        }
    }
}

#[expect(clippy::needless_pass_by_value, reason = "it is used with map_err")]
fn describe(error: anyhow::Error) -> String {
    format!("{error:#}")
}

struct Reader<'a> {
    nook: &'a NookDir,
    /// Whether the daemon belongs to another version of nook. It is not asked
    /// again, because a handshake with an idle, older one stops it.
    other_version: bool,
    /// The last commits that were listed, of which project, with the two ends they
    /// lie between.
    commits: Option<(ProjectName, [String; 2], Vec<TaskCommit>)>,
}

impl Reader<'_> {
    fn results(&mut self, project: &ProjectName, task: TaskId) -> anyhow::Result<Results> {
        if self.other_version {
            bail!(RUNS_OTHER_VERSION);
        }
        let details = match attempt(self.nook)? {
            Attempt::Ready(mut connection) => connection.task_details(project.clone(), task)?,
            Attempt::NotRunning | Attempt::Stopping => bail!("the daemon does not run"),
            Attempt::OtherVersion { .. } => {
                self.other_version = true;
                bail!(RUNS_OTHER_VERSION);
            }
        };
        let commits = match (&details.diff, &details.commit) {
            (Some(diff), Some(commit)) => self
                .commits(project, [diff.base_commit.clone(), commit.clone()])
                .map_err(describe),
            _ => Ok(Vec::new()),
        };
        Ok(Results {
            running_gate: RunningGate::find(&details.logs),
            details,
            commits,
        })
    }

    fn commits(
        &mut self,
        project: &ProjectName,
        ends: [String; 2],
    ) -> anyhow::Result<Vec<TaskCommit>> {
        if let Some((of, known, commits)) = &self.commits
            && of == project
            && *known == ends
        {
            return Ok(commits.clone());
        }
        let commits = commits::list(&self.repository(project)?, &ends[0], &ends[1])?;
        self.commits = Some((project.clone(), ends, commits.clone()));
        Ok(commits)
    }

    fn file(
        &self,
        project: &ProjectName,
        base: &str,
        commit: &str,
        path: &str,
    ) -> anyhow::Result<[Piece; 2]> {
        let raw = commits::file_patch(&self.repository(project)?, base, commit, path)?;
        Ok(whole(patch::readable(&raw)))
    }

    fn commit(
        &self,
        project: &ProjectName,
        base: &str,
        commit: &TaskCommit,
    ) -> anyhow::Result<[Piece; 2]> {
        let patch = commits::commit_patch(&self.repository(project)?, base, &commit.hash)?;
        Ok(whole(patch::commit(commit, &patch)))
    }

    /// Looked up each time, because the repository can be moved meanwhile.
    fn repository(&self, project: &ProjectName) -> anyhow::Result<PathBuf> {
        Ok(Registry::load(self.nook)?.find_by_name(project)?.git_dir)
    }
}

fn whole(bytes: Vec<u8>) -> [Piece; 2] {
    let text = Piece {
        restarts: false,
        bytes,
    };
    [text, Piece::default()]
}

/// What comes after `offsets` in the two `files`, and moves `offsets` there.
fn read_log(
    files: &[PathBuf; 2],
    offsets: &mut [u64; 2],
    grows: bool,
) -> anyhow::Result<[Piece; 2]> {
    let [stdout, stderr] = files;
    let mut read = |path: &Path, at: usize| {
        read_after(path, &mut offsets[at], grows)
            .with_context(|| format!("could not read {}", path.display()))
    };
    Ok([read(stdout, 0)?, read(stderr, 1)?])
}

/// A row for each operation that comes after `offset` in `file`, and moves `offset` there.
fn read_operations(file: &Path, offset: &mut u64) -> anyhow::Result<[Piece; 2]> {
    // Only the daemon writes it, and never over what is there.
    let mut piece = read_after(file, offset, false)
        .with_context(|| format!("could not read {}", file.display()))?;
    // The end of the last line may not be written yet.
    let mut from_the_end = piece.bytes.rsplit(|&byte| byte == b'\n');
    let unfinished = from_the_end.next().unwrap_or_default();
    let whole = piece.bytes.strip_suffix(unfinished).unwrap_or_default();
    *offset -= unfinished.len() as u64;
    piece.bytes = operations::rows(whole);
    Ok([piece, Piece::default()])
}

fn read_after(path: &Path, offset: &mut u64, grows: bool) -> io::Result<Piece> {
    let mut file = File::open(path)?;
    let restarts = file.metadata()?.len() < *offset;
    if restarts {
        *offset = 0;
    }
    file.seek(SeekFrom::Start(*offset))?;
    // What comes after it can still be replaced while the step runs.
    let limit = if grows {
        SETTLED.saturating_sub(*offset)
    } else {
        u64::MAX
    };
    let mut bytes = Vec::new();
    *offset += file.take(limit).read_to_end(&mut bytes)? as u64;
    Ok(Piece { restarts, bytes })
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write as _;
    use std::sync::mpsc;
    use std::thread;

    use nook_core::operation::Answer;
    use nook_core::paths::NookDir;
    use nook_core::status::StepLog;
    use nook_core::task::TaskId;
    use nook_test_support::TempHome;

    use super::{Read, RunningGate, Source, Wanted, read_log, read_operations, serve};
    use crate::Message;
    use crate::fixtures::{command, log, logged, many_operations};

    #[test]
    fn operations_are_read_in_pieces_and_a_line_only_once_it_is_whole() {
        let home = TempHome::new();
        let file = home.path().join("agent.operations");
        let line = |number, name| logged(number, command(name), Answer::Allow);
        let (one, two) = (line(1, "one"), line(2, "two"));
        let (begin, end) = two.split_at(20);
        fs::write(&file, format!("{one}{begin}")).unwrap();
        let mut offset = 0;
        let mut read = || {
            let [piece, _] = read_operations(&file, &mut offset).unwrap();
            assert!(!piece.restarts);
            String::from_utf8(piece.bytes).unwrap()
        };

        assert_eq!(read(), "  command   one\n");
        assert_eq!(read(), "");
        fs::write(&file, format!("{one}{begin}{end}")).unwrap();
        assert_eq!(read(), "  command   two\n");
        assert_eq!(read(), "");
    }

    #[test]
    fn the_operations_of_an_agent_that_works_are_counted_and_read_again_as_they_come() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let file = home.path().join("agent.operations");
        fs::write(&file, many_operations(2)).unwrap();
        let (want, wanted) = mpsc::channel();
        let (updates, told) = mpsc::channel();
        let thread = thread::spawn(move || serve(&nook, &wanted, &updates));
        let next = || match told.recv().unwrap() {
            Message::Read(read) => read,
            _ => panic!("the reader only reads"),
        };
        let counted = |read| match read {
            Read::Counted { file, count } => (file, count),
            other => panic!("it did not count: {other:?}"),
        };
        let rows = |read| match read {
            Read::Text { text, .. } => String::from_utf8(text.unwrap()[0].bytes.clone()).unwrap(),
            other => panic!("it did not read the list: {other:?}"),
        };
        let mut now = Wanted {
            project: "app".parse().unwrap(),
            task: TaskId::new(1).unwrap(),
            revision: 1,
            reading: 1,
            source: None,
            grows: false,
            counts: Some(file.clone()),
        };

        // The list is not chosen, but the heading has the number.
        want.send(Some(now.clone())).unwrap();
        assert!(matches!(next(), Read::Results { .. }));
        assert_eq!(counted(next()), (file.clone(), (2, false)));
        let add = |number| {
            let mut file = OpenOptions::new().append(true).open(&file).unwrap();
            let line = logged(number, command("more"), Answer::Allow);
            file.write_all(line.as_bytes()).unwrap();
        };
        add(3);
        assert_eq!(counted(next()), (file.clone(), (3, false)));

        now.source = Some(Source::Operations { file: file.clone() });
        (now.reading, now.grows) = (2, true);
        want.send(Some(now)).unwrap();
        let shown = rows(next());
        assert_eq!(shown.lines().count(), 3, "{shown}");
        add(4);
        // The file can grow between the two, so the number can come after the row.
        let (first, second) = (next(), next());
        let (count, row) = match first {
            Read::Counted { .. } => (first, second),
            _ => (second, first),
        };
        assert_eq!(counted(count), (file.clone(), (4, false)));
        assert_eq!(rows(row), "  command   more\n");

        drop(want);
        thread.join().unwrap();
    }

    #[test]
    fn a_gate_runs_since_its_log_was_created() {
        let home = TempHome::new();
        let path = home.path().join("check-2.stdout");
        fs::write(&path, "").unwrap();
        let created = fs::metadata(&path).unwrap().created().unwrap();
        let of = |step, name, ended| StepLog {
            stdout: path.clone(),
            ..log(step, name, ended)
        };
        let ended = [of("agent", "agent", true), of("check-1", "fmt", true)];
        let find = |last| RunningGate::find(&[&ended[..], &[last]].concat());

        let test = RunningGate {
            step: "check-2".to_owned(),
            name: "test".to_owned(),
            since: created,
        };
        assert_eq!(find(of("check-2", "test", false)), Some(test));
        assert_eq!(find(of("check-2", "test", true)), None);
        assert_eq!(find(of("run-2/agent", "agent", false)), None);
        // Without its file, nobody knows when it began.
        assert_eq!(find(log("check-2", "test", false)), None);
    }

    #[test]
    fn a_log_is_read_in_pieces_and_again_from_its_start_when_it_was_replaced() {
        let home = TempHome::new();
        let files = ["out", "err"].map(|name| home.path().join(name));
        fs::write(&files[0], "one\n").unwrap();
        fs::write(&files[1], "").unwrap();
        let mut offsets = [0; 2];
        let mut read = || {
            read_log(&files, &mut offsets, true)
                .unwrap()
                .map(|piece| (piece.restarts, String::from_utf8(piece.bytes).unwrap()))
        };
        let none = || (false, String::new());

        assert_eq!(read(), [(false, "one\n".to_owned()), none()]);
        assert_eq!(read(), [none(), none()]);
        fs::write(&files[0], "one\ntwo\n").unwrap();
        fs::write(&files[1], "bad\n").unwrap();
        let more = [(false, "two\n".to_owned()), (false, "bad\n".to_owned())];
        assert_eq!(read(), more);
        fs::write(&files[0], "new\n").unwrap();
        assert_eq!(read(), [(true, "new\n".to_owned()), none()]);
    }
}
