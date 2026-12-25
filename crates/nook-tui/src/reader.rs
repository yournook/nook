//! The thread that reads what the details of a task show: the results, the logs, and the
//! commits and patches. All of it comes from the daemon, which may be on another machine.
//!
//! The UI says what it wants, as one [`Wanted`] that replaces the one before. So
//! a user who moves fast makes the thread skip what nobody sees anymore.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime};

use nook_client::{Connection, Refusal, unexpected};
use nook_core::commits::TaskCommit;
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response};
use nook_core::status::TaskDetails;
use nook_core::task::TaskId;
use nook_core::task_text::{Stream, TaskText};

use crate::Message;
use crate::daemon::{Access, OtherVersion};
use crate::details::operations;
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
    /// The run of an agent that works, whose operations are to be counted.
    pub(crate) counts: Option<u32>,
}

/// Where a text comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    /// What a task changed in one file, between these two commits.
    File {
        base: String,
        commit: String,
        path: String,
    },
    Commit {
        base: String,
        commit: TaskCommit,
    },
    /// The standard output and the standard error of the step with this ID.
    Log {
        step: String,
    },
    /// The operations of the agent of one run.
    Operations {
        run: u32,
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
    /// How many operations the agent of a run has done now, and whether there were more.
    Counted(Counted),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Counted {
    pub(crate) project: ProjectName,
    pub(crate) task: TaskId,
    pub(crate) run: u32,
    pub(crate) count: (usize, bool),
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
    /// The gate among the steps of a task that has not ended.
    fn find(details: &TaskDetails) -> Option<Self> {
        let mut logs = details.logs.iter();
        let log = logs.rfind(|log| !log.ended && log.is_gate())?;
        Some(Self {
            step: log.step.clone(),
            name: log.name.clone(),
            since: details.gate_runs_since?,
        })
    }
}

/// The next bytes of a text.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Piece {
    /// Whether the text begins again, because its file was replaced.
    pub(crate) restarts: bool,
    pub(crate) bytes: Vec<u8>,
}

/// Reads what `wanted` asks for until the UI is gone.
pub(crate) fn serve(access: &Access, wanted: &Receiver<Option<Wanted>>, updates: &Sender<Message>) {
    let mut reader = Reader::new(access);
    let tell = |read| updates.send(Message::Read(read)).is_ok();
    let mut now: Option<Wanted> = None;
    let mut results_of: Option<(ProjectName, TaskId, u64)> = None;
    // The reading that is shown, and how much of each text it has.
    let mut open = (None, [0; 2]);
    let mut counted = None;
    // The run and the reading that got a final answer other than the text or the number, each
    // with the revision. They are not asked for again until one of the two changes.
    let (mut refused_run, mut refused_reading) = (None, None);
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
                results: reader.results(now).map(Box::new).map_err(describe),
            };
            if !tell(results) {
                return;
            }
        }
        if let Some(run) = now.counts
            && refused_run != Some((run, now.revision))
        {
            match reader.count(now, run) {
                Ok(new) if counted.as_ref() != Some(&new) => {
                    counted = Some(new.clone());
                    if !tell(Read::Counted(new)) {
                        return;
                    }
                }
                // A list that is gone says nothing new.
                Err(error) if is_final(&error) => refused_run = Some((run, now.revision)),
                Ok(_) | Err(_) => {}
            }
        }
        let Some(source) = &now.source else { continue };
        if refused_reading == Some((now.reading, now.revision)) {
            continue;
        }
        let is_new = open.0 != Some(now.reading);
        let mut offsets = if is_new { [0; 2] } else { open.1 };
        let text = match source {
            Source::Log { step } => reader.log(now, step, &mut offsets),
            Source::Operations { run } => reader.operations(now, *run, &mut offsets[0]),
            Source::File { .. } | Source::Commit { .. } if !is_new => continue,
            Source::File { path, .. } => reader.file(now, path),
            Source::Commit { commit, .. } => reader.commit(now, commit),
        };
        let has_news = match &text {
            Ok(pieces) => {
                open = (Some(now.reading), offsets);
                let mut pieces = pieces.iter();
                pieces.any(|piece| piece.restarts || !piece.bytes.is_empty())
            }
            // What is shown stays while the daemon is away or if the text is gone now. A text
            // that is not shown yet is tried again after a lost connection.
            Err(error) => {
                if is_final(error) {
                    refused_reading = Some((now.reading, now.revision));
                }
                false
            }
        };
        if !is_new && !has_news {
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

/// Whether the same request gets the same answer until something changes. Only after a lost
/// connection does it help to ask again.
fn is_final(error: &anyhow::Error) -> bool {
    Refusal::is_reason_of(error) || error.is::<OtherVersion>()
}

struct Reader<'a> {
    access: &'a Access,
    /// The connection of the last request, which the next one uses too.
    connection: Option<Connection>,
    /// The last commits that were listed, of which project, with the two ends they
    /// lie between.
    commits: Option<(ProjectName, [String; 2], Vec<TaskCommit>)>,
}

impl<'a> Reader<'a> {
    fn new(access: &'a Access) -> Self {
        Self {
            access,
            connection: None,
            commits: None,
        }
    }

    /// Asks the daemon with `ask`. If the connection from before has ended since, it asks once
    /// more on a new one. Nothing that is asked here changes anything.
    fn ask<T>(&mut self, ask: impl Fn(&mut Connection) -> anyhow::Result<T>) -> anyhow::Result<T> {
        if let Some(mut kept) = self.connection.take() {
            match ask(&mut kept) {
                Ok(answer) => {
                    self.connection = Some(kept);
                    return Ok(answer);
                }
                Err(error) if is_final(&error) => return Err(error),
                Err(_) => {}
            }
        }
        let mut connection = self.access.connect()?;
        let answer = ask(&mut connection)?;
        self.connection = Some(connection);
        Ok(answer)
    }

    fn results(&mut self, of: &Wanted) -> anyhow::Result<Results> {
        let details = self.ask(|daemon| daemon.task_details(of.project.clone(), of.task))?;
        let commits = match (&details.diff, &details.commit) {
            (Some(diff), Some(commit)) => self
                .commits(of, [diff.base_commit.clone(), commit.clone()])
                .map_err(describe),
            _ => Ok(Vec::new()),
        };
        Ok(Results {
            running_gate: RunningGate::find(&details),
            details,
            commits,
        })
    }

    /// The commits of the task, which lie between `ends`.
    fn commits(&mut self, of: &Wanted, ends: [String; 2]) -> anyhow::Result<Vec<TaskCommit>> {
        if let Some((project, known, commits)) = &self.commits
            && *project == of.project
            && *known == ends
        {
            return Ok(commits.clone());
        }
        let request = Request::ListCommits {
            project: of.project.clone(),
            task: of.task,
        };
        let commits = self.ask(|daemon| match daemon.request(&request)? {
            Response::Commits { commits } => Ok(commits),
            other => Err(unexpected(other)),
        })?;
        self.commits = Some((of.project.clone(), ends, commits.clone()));
        Ok(commits)
    }

    fn count(&mut self, of: &Wanted, run: u32) -> anyhow::Result<Counted> {
        let request = Request::CountOperations {
            project: of.project.clone(),
            task: of.task,
            run,
        };
        let count = self.ask(|daemon| match daemon.request(&request)? {
            Response::OperationsCounted { total, is_cut } => Ok((total, is_cut)),
            other => Err(unexpected(other)),
        })?;
        Ok(Counted {
            project: of.project.clone(),
            task: of.task,
            run,
            count,
        })
    }

    fn file(&mut self, of: &Wanted, path: &str) -> anyhow::Result<[Piece; 2]> {
        let path = path.to_owned();
        let changed = self.text(of, &TaskText::File { path })?;
        Ok(whole(patch::readable(&changed.bytes)))
    }

    fn commit(&mut self, of: &Wanted, commit: &TaskCommit) -> anyhow::Result<[Piece; 2]> {
        let hash = commit.hash.clone();
        let patch = self.text(of, &TaskText::Commit { hash })?;
        Ok(whole(patch::commit(commit, &patch.bytes)))
    }

    /// What comes after `offsets` in the two outputs of `step`, and moves `offsets` there.
    fn log(
        &mut self,
        of: &Wanted,
        step: &str,
        offsets: &mut [u64; 2],
    ) -> anyhow::Result<[Piece; 2]> {
        let [stdout, stderr] = offsets;
        let mut read = |stream, offset: &mut u64| {
            let text = TaskText::Log {
                step: step.to_owned(),
                stream,
                from: *offset,
                only_settled: of.grows,
            };
            self.more(of, &text, offset)
        };
        Ok([read(Stream::Stdout, stdout)?, read(Stream::Stderr, stderr)?])
    }

    /// A row for each operation that comes after `offset` in the list of `run`, and moves
    /// `offset` there.
    fn operations(
        &mut self,
        of: &Wanted,
        run: u32,
        offset: &mut u64,
    ) -> anyhow::Result<[Piece; 2]> {
        let text = TaskText::Operations { run, from: *offset };
        let mut piece = self.more(of, &text, offset)?;
        // The end of the last line may not be written yet.
        let mut from_the_end = piece.bytes.rsplit(|&byte| byte == b'\n');
        let unfinished = from_the_end.next().unwrap_or_default();
        let whole = piece.bytes.strip_suffix(unfinished).unwrap_or_default();
        *offset -= unfinished.len() as u64;
        piece.bytes = operations::rows(whole);
        Ok([piece, Piece::default()])
    }

    /// Reads `text`, which begins at `offset`, and moves `offset` to its end.
    fn more(&mut self, of: &Wanted, text: &TaskText, offset: &mut u64) -> anyhow::Result<Piece> {
        let piece = self.text(of, text)?;
        if piece.restarts {
            *offset = 0;
        }
        *offset += piece.bytes.len() as u64;
        Ok(piece)
    }

    fn text(&mut self, of: &Wanted, text: &TaskText) -> anyhow::Result<Piece> {
        let (restarts, bytes) =
            self.ask(|daemon| daemon.whole_text(of.project.clone(), of.task, text.clone()))?;
        Ok(Piece { restarts, bytes })
    }
}

fn whole(bytes: Vec<u8>) -> [Piece; 2] {
    let text = Piece {
        restarts: false,
        bytes,
    };
    [text, Piece::default()]
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use anyhow::anyhow;
    use nook_client::unexpected;
    use nook_core::operation::Answer;
    use nook_core::protocol::{ErrorCode, Request, Response};
    use nook_core::task::{TaskId, TaskState};
    use nook_core::task_text::{Stream, TaskText, TextPiece};

    use super::{Counted, Piece, Read, Reader, RunningGate, Source, Wanted, is_final, serve};
    use crate::Message;
    use crate::daemon::OtherVersion;
    use crate::fixtures::{
        FakeDaemon, changed, command, log, logged, many_operations, now, results, task,
    };

    /// What a daemon has of task 1, which a test changes.
    #[derive(Default)]
    struct Files {
        stdout: String,
        stderr: String,
        operations: String,
        /// Whether it answers nothing, and closes the connection instead.
        is_away: bool,
        /// Whether the lists of operations were deleted.
        has_no_list: bool,
        /// The requests that it got.
        asked: Vec<Request>,
    }

    /// Waits until the reader has asked for the operations or for a text this often in all.
    fn wait_for(files: &Mutex<Files>, is_it: fn(&Request) -> bool, times: usize) {
        while files.lock().unwrap().times(is_it) < times {
            thread::yield_now();
        }
    }

    fn is_count(request: &Request) -> bool {
        matches!(request, Request::CountOperations { .. })
    }

    fn is_text(request: &Request) -> bool {
        matches!(request, Request::ReadText { .. })
    }

    impl Files {
        fn times(&self, is_it: fn(&Request) -> bool) -> usize {
            self.asked.iter().filter(|request| is_it(request)).count()
        }

        fn answer(&mut self, request: Request) -> Option<Response> {
            self.asked.push(request.clone());
            if self.is_away {
                return None;
            }
            let overview = task(1, TaskState::Passed, "all checks passed", 60);
            let results = changed(results(&overview), &["Add a"], &[("a", Some((1, 0)))]);
            Some(match request {
                Request::ShowTask { .. } => Response::TaskDetails(Box::new(results.details)),
                Request::ListCommits { .. } => Response::Commits {
                    commits: results.commits.unwrap(),
                },
                Request::CountOperations { .. } if self.has_no_list => {
                    Response::error(ErrorCode::RequestFailed, "there is no such list")
                }
                Request::CountOperations { .. } => Response::OperationsCounted {
                    total: self.operations.lines().count(),
                    is_cut: false,
                },
                Request::ReadText { text, .. } => self.text(&text),
                other => panic!("{other:?} is not for the reader"),
            })
        }

        fn text(&self, text: &TaskText) -> Response {
            let (all, from) = match text {
                TaskText::Log { stream, from, .. } => match stream {
                    Stream::Stdout => (&*self.stdout, *from),
                    Stream::Stderr => (&*self.stderr, *from),
                },
                TaskText::Operations { run: 1, from } => (&*self.operations, *from),
                TaskText::File { path } if path == "a" => ("+new\n", 0),
                TaskText::Commit { .. } => ("1\t0\ta\n\n+new\n", 0),
                _ => return Response::error(ErrorCode::RequestFailed, "there is no such text"),
            };
            let rest = all.as_bytes().get(usize::try_from(from).unwrap()..);
            Response::TaskText(TextPiece {
                restarts: rest.is_none(),
                bytes: rest.unwrap_or(all.as_bytes()).to_owned(),
                is_last: true,
            })
        }
    }

    fn daemon(files: Files) -> (FakeDaemon, Arc<Mutex<Files>>) {
        let files = Arc::new(Mutex::new(files));
        let of_daemon = Arc::clone(&files);
        let answer = move |request| of_daemon.lock().unwrap().answer(request);
        (FakeDaemon::start(answer), files)
    }

    fn wanted() -> Wanted {
        Wanted {
            project: "app".parse().unwrap(),
            task: TaskId::new(1).unwrap(),
            revision: 1,
            reading: 1,
            source: None,
            grows: false,
            counts: None,
        }
    }

    fn piece(restarts: bool, text: &str) -> Piece {
        Piece {
            restarts,
            bytes: text.into(),
        }
    }

    #[test]
    fn a_log_is_read_in_pieces_and_again_from_its_start_when_it_was_replaced() {
        let (daemon, files) = daemon(Files {
            stdout: "one\n".to_owned(),
            ..Files::default()
        });
        let mut reader = Reader::new(&daemon.access);
        let mut offsets = [0; 2];
        let mut read = |grows| {
            let of = Wanted { grows, ..wanted() };
            reader.log(&of, "agent", &mut offsets).unwrap()
        };
        let none = || piece(false, "");

        assert_eq!(read(true), [piece(false, "one\n"), none()]);
        assert_eq!(read(true), [none(), none()]);
        files.lock().unwrap().stdout += "two\n";
        files.lock().unwrap().stderr += "bad\n";
        assert_eq!(read(true), [piece(false, "two\n"), piece(false, "bad\n")]);
        files.lock().unwrap().stdout = "new\n".to_owned();
        assert_eq!(read(true), [piece(true, "new\n"), none()]);
        assert_eq!(
            read(false),
            [none(), none()],
            "it goes on after the new one"
        );

        // What can still be replaced is left out only while the step runs.
        let asked = &files.lock().unwrap().asked;
        let settled: Vec<_> = { asked.iter() }
            .map(|request| match request {
                Request::ReadText {
                    text: TaskText::Log { only_settled, .. },
                    ..
                } => *only_settled,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(settled, [[true; 8].as_slice(), &[false; 2]].concat());
    }

    #[test]
    fn operations_are_read_in_pieces_and_a_line_only_once_it_is_whole() {
        let line = |number, name| logged(number, command(name), Answer::Allow);
        let (one, two) = (line(1, "one"), line(2, "two"));
        let (begin, end) = two.split_at(20);
        let (daemon, files) = daemon(Files {
            operations: format!("{one}{begin}"),
            ..Files::default()
        });
        let mut reader = Reader::new(&daemon.access);
        let mut offset = 0;
        let mut read = || {
            let [rows, _] = reader.operations(&wanted(), 1, &mut offset).unwrap();
            rows
        };

        assert_eq!(read(), piece(false, "  command   one\n"));
        assert_eq!(read(), piece(false, ""));
        files.lock().unwrap().operations += end;
        assert_eq!(read(), piece(false, "  command   two\n"));
        assert_eq!(read(), piece(false, ""));
    }

    #[test]
    fn the_commits_are_listed_once_for_the_same_ends_and_a_patch_is_made_readable() {
        let (daemon, files) = daemon(Files::default());
        let mut reader = Reader::new(&daemon.access);
        let lists = || {
            let asked = &files.lock().unwrap().asked;
            let is_list = |it: &&Request| matches!(it, Request::ListCommits { .. });
            asked.iter().filter(is_list).count()
        };

        let commits = reader.results(&wanted()).unwrap().commits.unwrap();
        assert_eq!(commits[0].message, "Add a");
        assert_eq!(reader.results(&wanted()).unwrap().commits.unwrap(), commits);
        assert_eq!(lists(), 1);
        let ends = |commit: &str| ["ba5e".to_owned(), commit.to_owned()];
        reader.commits(&wanted(), ends("c0de")).unwrap();
        assert_eq!(lists(), 1);
        reader.commits(&wanted(), ends("0dd")).unwrap();
        assert_eq!(lists(), 2, "the task has another commit now");
        let web = Wanted {
            project: "web".parse().unwrap(),
            ..wanted()
        };
        reader.commits(&web, ends("0dd")).unwrap();
        assert_eq!(lists(), 3, "it is another project");

        let shown = |[text, _]: [Piece; 2]| String::from_utf8(text.bytes).unwrap();
        let file = shown(reader.file(&wanted(), "a").unwrap());
        assert!(file.contains("+new"), "{file}");
        let commit = shown(reader.commit(&wanted(), &commits[0]).unwrap());
        assert!(
            commit.contains("Add a") && commit.contains("+1"),
            "{commit}"
        );
        let error = reader.file(&wanted(), "b").unwrap_err();
        assert_eq!(error.to_string(), "there is no such text");
    }

    #[test]
    fn a_connection_is_kept_and_a_lost_one_is_replaced_once() {
        let (daemon, files) = daemon(Files::default());
        let mut reader = Reader::new(&daemon.access);
        let of = wanted();

        reader.count(&of, 1).unwrap();
        reader.count(&of, 1).unwrap();
        assert_eq!(daemon.connections(), 1);

        files.lock().unwrap().is_away = true;
        files.lock().unwrap().asked.clear();
        reader.count(&of, 1).unwrap_err();
        assert_eq!(files.lock().unwrap().asked.len(), 2);
        assert_eq!(daemon.connections(), 2);

        files.lock().unwrap().is_away = false;
        reader.count(&of, 1).unwrap();
        assert_eq!(daemon.connections(), 3);

        // What the daemon refuses, it would refuse on a new connection too.
        reader.file(&of, "b").unwrap_err();
        assert_eq!(files.lock().unwrap().times(is_text), 1);
    }

    #[test]
    fn only_a_lost_connection_is_worth_another_try() {
        let refused = Response::error(ErrorCode::RequestFailed, "there is no such text");
        assert!(is_final(&unexpected(refused)));
        assert!(is_final(&OtherVersion.into()));
        assert!(!is_final(&anyhow!("the daemon does not run")));
    }

    #[test]
    fn a_gate_runs_since_the_daemon_says_so() {
        let find = |last, since| {
            let overview = task(1, TaskState::Verifying, "agent finished", 60);
            let mut details = results(&overview).details;
            details.logs.push(log("check-1", "fmt", true));
            details.logs.push(last);
            details.gate_runs_since = since;
            RunningGate::find(&details)
        };

        let test = RunningGate {
            step: "check-2".to_owned(),
            name: "test".to_owned(),
            since: now(),
        };
        let runs = || log("check-2", "test", false);
        assert_eq!(find(runs(), Some(now())), Some(test));
        assert_eq!(find(runs(), None), None);
        assert_eq!(find(log("check-2", "test", true), Some(now())), None);
        assert_eq!(find(log("run-2/agent", "agent", false), Some(now())), None);
    }

    /// Long enough for every machine. A test that passes does not wait for it.
    const LONG: Duration = Duration::from_secs(60);

    fn next(told: &Receiver<Message>) -> Read {
        match told.recv_timeout(LONG).unwrap() {
            Message::Read(read) => read,
            _ => panic!("the reader only reads"),
        }
    }

    /// The first of the two texts.
    fn text(read: Read) -> Result<String, String> {
        match read {
            Read::Text { text, .. } => text.map(|[text, _]| String::from_utf8(text.bytes).unwrap()),
            other => panic!("it did not read a text: {other:?}"),
        }
    }

    #[test]
    fn the_operations_of_an_agent_that_works_are_counted_and_read_again_as_they_come() {
        let (daemon, files) = daemon(Files {
            operations: many_operations(2),
            ..Files::default()
        });
        let (want, asked) = mpsc::channel();
        let (updates, told) = mpsc::channel();
        let access = daemon.access.clone();
        let thread = thread::spawn(move || serve(&access, &asked, &updates));
        let counted = |read| match read {
            Read::Counted(Counted { run: 1, count, .. }) => count,
            other => panic!("it did not count: {other:?}"),
        };
        let mut now = Wanted {
            counts: Some(1),
            ..wanted()
        };

        // The list is not chosen, but the heading has the number.
        want.send(Some(now.clone())).unwrap();
        assert!(matches!(next(&told), Read::Results { .. }));
        assert_eq!(counted(next(&told)), (2, false));
        let add = |number| {
            let line = logged(number, command("more"), Answer::Allow);
            files.lock().unwrap().operations += &line;
        };
        add(3);
        assert_eq!(counted(next(&told)), (3, false));

        // They are counted again once the daemon is back.
        let times = files.lock().unwrap().times(is_count);
        files.lock().unwrap().is_away = true;
        wait_for(&files, is_count, times + 4);
        files.lock().unwrap().is_away = false;
        add(4);
        assert_eq!(counted(next(&told)), (4, false));

        now.source = Some(Source::Operations { run: 1 });
        (now.reading, now.grows) = (2, true);
        want.send(Some(now)).unwrap();
        let shown = text(next(&told)).unwrap();
        assert_eq!(shown.lines().count(), 4, "{shown}");
        add(5);
        // The list can grow between the two, so the number can come after the row.
        let (first, second) = (next(&told), next(&told));
        let (count, row) = match first {
            Read::Counted(_) => (first, second),
            _ => (second, first),
        };
        assert_eq!(counted(count), (5, false));
        assert_eq!(text(row), Ok("  command   more\n".to_owned()));

        drop(want);
        thread.join().unwrap();
    }

    #[test]
    fn a_text_that_the_daemon_refuses_is_asked_for_again_only_after_something_changed() {
        let (daemon, files) = daemon(Files::default());
        let (want, asked) = mpsc::channel();
        let (updates, told) = mpsc::channel();
        let access = daemon.access.clone();
        let thread = thread::spawn(move || serve(&access, &asked, &updates));
        // The count goes on, which shows that the reader looks again and again.
        let mut now = Wanted {
            source: Some(Source::Operations { run: 2 }),
            grows: true,
            counts: Some(1),
            ..wanted()
        };

        want.send(Some(now.clone())).unwrap();
        assert!(matches!(next(&told), Read::Results { .. }));
        assert!(matches!(next(&told), Read::Counted(_)));
        let refused = Err("there is no such text".to_owned());
        assert_eq!(text(next(&told)), refused);
        let stays_at = |times| {
            let counts = files.lock().unwrap().times(is_count);
            wait_for(&files, is_count, counts + 3);
            assert_eq!(files.lock().unwrap().times(is_text), times);
        };
        stays_at(1);

        now.revision = 2;
        want.send(Some(now.clone())).unwrap();
        assert!(matches!(next(&told), Read::Results { .. }));
        assert_eq!(text(next(&told)), refused);
        stays_at(2);

        now.reading = 2;
        want.send(Some(now)).unwrap();
        assert_eq!(text(next(&told)), refused);
        stays_at(3);

        drop(want);
        thread.join().unwrap();
    }

    #[test]
    fn a_count_that_the_daemon_refuses_is_asked_for_again_only_after_something_changed() {
        let (daemon, files) = daemon(Files {
            has_no_list: true,
            ..Files::default()
        });
        let (want, asked) = mpsc::channel();
        let (updates, told) = mpsc::channel();
        let access = daemon.access.clone();
        let thread = thread::spawn(move || serve(&access, &asked, &updates));
        // The log goes on, which shows that the reader looks again and again.
        let mut now = Wanted {
            source: Some(Source::Log {
                step: "agent".to_owned(),
            }),
            grows: true,
            counts: Some(1),
            ..wanted()
        };
        let stays_at = |times| {
            wait_for(&files, is_count, times);
            // Each look reads the two outputs.
            let texts = files.lock().unwrap().times(is_text);
            wait_for(&files, is_text, texts + 6);
            assert_eq!(files.lock().unwrap().times(is_count), times);
        };

        want.send(Some(now.clone())).unwrap();
        stays_at(1);
        now.revision = 2;
        want.send(Some(now.clone())).unwrap();
        stays_at(2);
        now.counts = Some(2);
        want.send(Some(now)).unwrap();
        stays_at(3);

        drop(want);
        thread.join().unwrap();
        // A list that is gone is not worth a message.
        let is_told = |read| matches!(read, Message::Read(Read::Counted(_)));
        assert!(!told.try_iter().any(is_told));
    }

    #[test]
    fn a_text_that_is_shown_stays_while_the_daemon_is_away_and_another_one_is_tried_again() {
        let (daemon, files) = daemon(Files {
            stdout: "one\n".to_owned(),
            ..Files::default()
        });
        let (want, asked) = mpsc::channel();
        let (updates, told) = mpsc::channel();
        let access = daemon.access.clone();
        let thread = thread::spawn(move || serve(&access, &asked, &updates));
        let log = |reading| Wanted {
            reading,
            source: Some(Source::Log {
                step: "agent".to_owned(),
            }),
            grows: true,
            ..wanted()
        };
        want.send(Some(log(1))).unwrap();
        assert!(matches!(next(&told), Read::Results { .. }));
        assert_eq!(text(next(&told)), Ok("one\n".to_owned()));

        {
            let mut files = files.lock().unwrap();
            files.is_away = true;
            files.asked.clear();
        }
        while files.lock().unwrap().asked.len() < 3 {
            thread::yield_now();
        }
        {
            let mut files = files.lock().unwrap();
            files.is_away = false;
            files.stdout += "two\n";
        }
        // Nothing was said about the time without the daemon.
        assert_eq!(text(next(&told)), Ok("two\n".to_owned()));

        files.lock().unwrap().is_away = true;
        want.send(Some(log(2))).unwrap();
        text(next(&told)).unwrap_err();
        files.lock().unwrap().is_away = false;
        let shown = std::iter::repeat_with(|| text(next(&told))).find_map(Result::ok);
        assert_eq!(shown.unwrap(), "one\ntwo\n");

        drop(want);
        thread.join().unwrap();
    }
}
