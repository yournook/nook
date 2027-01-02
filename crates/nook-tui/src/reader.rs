//! The thread that reads what the details of a task show. Each machine has its own, so that one
//! that does not answer holds up nothing of another.
//!
//! Each [`Wanted`] replaces the one before, so that the thread skips what nobody sees anymore.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use nook_client::{Connection, NotWanted, Refusal, unexpected};
use nook_protocol::commits::TaskCommit;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::TaskId;
use nook_protocol::task_text::{Stream, TaskText};
use nook_protocol::timeline::Timeline;

use crate::Message;
use crate::daemon::Access;
use crate::details::operations;
use crate::machine::ProjectKey;
use crate::patch;

const FOLLOW_INTERVAL: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 200 });

/// How long to wait after a failure. A busy daemon goes on soon, but one that refuses the same
/// request every time must hardly notice it.
pub(crate) const PAUSE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) project: ProjectKey,
    pub(crate) task: TaskId,
    /// Another number if the results have to be read again.
    pub(crate) revision: u64,
    pub(crate) reading: u64,
    pub(crate) source: Option<Source>,
    /// Whether `source` is a log that still grows.
    pub(crate) grows: bool,
    /// The run of an agent that works, whose operations are to be counted.
    pub(crate) counts: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    File {
        base: String,
        commit: String,
        path: String,
    },
    Commit {
        base: String,
        commit: TaskCommit,
    },
    Log {
        step: String,
    },
    Operations {
        run: u32,
    },
    History,
}

#[derive(Debug)]
pub(crate) enum Read {
    Results {
        project: ProjectKey,
        task: TaskId,
        revision: u64,
        results: Result<Box<Results>, String>,
    },
    Text {
        reading: u64,
        /// One text, or the standard output and the standard error.
        text: Result<[Piece; 2], String>,
    },
    /// All of [`Source::History`], each time.
    History {
        reading: u64,
        history: Result<Timeline, String>,
    },
    Counted(Counted),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Counted {
    pub(crate) project: ProjectKey,
    pub(crate) task: TaskId,
    pub(crate) run: u32,
    pub(crate) count: (usize, bool),
}

#[derive(Debug, Clone)]
pub(crate) struct Results {
    pub(crate) details: Box<TaskDetails>,
    /// The oldest first.
    pub(crate) commits: Result<Vec<TaskCommit>, String>,
    pub(crate) running_gate: Option<RunningGate>,
}

/// The results from before stay while they are read again.
#[derive(Debug, Clone)]
pub(crate) struct Reading {
    pub(crate) task: TaskId,
    pub(crate) revision: u64,
    pub(crate) results: Option<Results>,
    pub(crate) failure: Option<String>,
    /// The revision since the last event of the task. An answer to it or to a later one has that
    /// event in it.
    since_event: u64,
    /// The revision that was answered last.
    answered: Option<u64>,
}

impl Reading {
    /// `number` is used for nothing else, and each is higher than the one before.
    pub(crate) fn new(task: TaskId, number: u64) -> Self {
        Self {
            task,
            revision: number,
            results: None,
            failure: None,
            since_event: number,
            answered: None,
        }
    }

    pub(crate) fn is_asked(&self) -> bool {
        self.answered != Some(self.revision)
    }

    pub(crate) fn outdated(&mut self, number: u64) {
        (self.revision, self.since_event) = (number, number);
    }

    /// Nothing happened to the task, so the results from before hold meanwhile, and so does an
    /// answer that is on its way.
    pub(crate) fn read_again(&mut self, number: u64) {
        self.revision = number;
    }

    pub(crate) fn take(&mut self, revision: u64, results: Result<Box<Results>, String>) {
        self.answered = Some(revision);
        match results {
            Ok(results) => (self.results, self.failure) = (Some(*results), None),
            Err(failure) => self.failure = Some(failure),
        }
    }

    /// `None` if something happened to the task since they were read.
    pub(crate) fn known(&self) -> Option<Result<&Results, &str>> {
        match (&self.failure, &self.results) {
            _ if self.answered < Some(self.since_event) => None,
            (Some(failure), _) => Some(Err(failure)),
            (None, results) => results.as_ref().map(Ok),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunningGate {
    pub(crate) step: String,
    pub(crate) name: String,
    pub(crate) since: SystemTime,
}

impl RunningGate {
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

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Piece {
    /// Whether the text begins again, because its file was replaced.
    pub(crate) restarts: bool,
    pub(crate) bytes: Vec<u8>,
}

/// What failed is asked for again after `pause`, or as soon as something else is wanted.
pub(crate) fn serve(
    access: &Access,
    wanted: &Receiver<Option<Wanted>>,
    updates: &Sender<Message>,
    pause: Duration,
) {
    let orders = Orders {
        wanted,
        newer: RefCell::default(),
    };
    let mut reader = Reader::new(access);
    reader.orders = Some(&orders);
    let mut job: Option<Job> = None;
    loop {
        let newer = orders.newer.take().pop();
        let next = match (newer, job.as_ref().and_then(Job::next)) {
            (Some(newer), _) => Ok(newer),
            (None, Some(next)) => {
                wanted.recv_timeout(next.saturating_duration_since(Instant::now()))
            }
            (None, None) => wanted.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(next) => {
                let last = wanted.try_iter().last().unwrap_or(next);
                job = last.map(|wanted| Job::after(job.take(), wanted));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(job) = &mut job else { continue };
        let parts = [Job::read_results, Job::read_count, Job::read_text];
        let mut news = { parts.iter() }.filter_map(|read| read(job, &mut reader, pause));
        if !news.all(|read| updates.send(Message::Read(read)).is_ok()) {
            return;
        }
    }
}

struct Orders<'a> {
    wanted: &'a Receiver<Option<Wanted>>,
    /// [`serve`] takes the last of them next.
    newer: RefCell<Vec<Option<Wanted>>>,
}

impl Orders<'_> {
    /// An event of the task changes what else is wanted, and does not make a long text begin again.
    fn still_want(&self, of: &Wanted) -> bool {
        let mut newer = self.newer.borrow_mut();
        newer.extend(self.wanted.try_iter());
        let text = |it: &Wanted| (it.project.clone(), it.task, it.reading, it.source.clone());
        match newer.last() {
            None => true,
            Some(newer) => newer.as_ref().is_some_and(|newer| text(newer) == text(of)),
        }
    }
}

#[expect(clippy::needless_pass_by_value, reason = "it is used with map_err")]
fn describe(error: anyhow::Error) -> String {
    format!("{error:#}")
}

/// What is wanted now, and when each part of it is asked for next.
///
/// Every [`Wanted`] begins a new one, so that nothing of another task, run, or text is taken for
/// this one, except for what [`Job::after`] names.
struct Job {
    wanted: Wanted,
    results: Option<Instant>,
    count: Option<Instant>,
    text: Option<Instant>,
    /// The number of operations that the UI knows.
    counted: Option<(usize, bool)>,
    /// How much of each text the UI has.
    shown: Option<[u64; 2]>,
}

impl Job {
    fn after(before: Option<Self>, wanted: Wanted) -> Self {
        let now = Some(Instant::now());
        let mut job = Self {
            results: now,
            count: wanted.counts.and(now),
            text: wanted.source.as_ref().and(now),
            counted: None,
            shown: None,
            wanted,
        };
        let Some(before) = before else { return job };
        let (old, new) = (&before.wanted, &job.wanted);
        if (&old.project, old.task) != (&new.project, new.task) {
            return job;
        }
        if old.revision == new.revision {
            job.results = before.results;
        }
        if old.counts == new.counts {
            job.counted = before.counted;
        }
        if old.reading == new.reading {
            job.shown = before.shown;
        }
        job
    }

    fn next(&self) -> Option<Instant> {
        let parts = [self.results, self.count, self.text];
        parts.into_iter().flatten().min()
    }

    fn read_results(&mut self, reader: &mut Reader<'_>, pause: Duration) -> Option<Read> {
        self.results.filter(is_due)?;
        let results = reader.results(&self.wanted);
        let is_whole = { results.as_ref() }.is_ok_and(|results| results.commits.is_ok());
        self.results = (!is_whole).then(|| later(pause));
        Some(Read::Results {
            project: self.wanted.project.clone(),
            task: self.wanted.task,
            revision: self.wanted.revision,
            results: results.map(Box::new).map_err(describe),
        })
    }

    fn read_count(&mut self, reader: &mut Reader<'_>, pause: Duration) -> Option<Read> {
        self.count.filter(is_due)?;
        let run = self.wanted.counts?;
        let count = reader.count(&self.wanted, run);
        let wait = count.as_ref().map_or(pause, |_| FOLLOW_INTERVAL);
        self.count = Some(later(wait));
        let count = count.ok().filter(|count| self.counted != Some(*count))?;
        self.counted = Some(count);
        Some(Read::Counted(Counted {
            project: self.wanted.project.clone(),
            task: self.wanted.task,
            run,
            count,
        }))
    }

    fn read_text(&mut self, reader: &mut Reader<'_>, pause: Duration) -> Option<Read> {
        self.text.filter(is_due)?;
        let wanted = &self.wanted;
        let is_shown = self.shown.is_some();
        let mut offsets = self.shown.unwrap_or_default();
        let text = match wanted.source.as_ref()? {
            Source::Log { step } => reader.log(wanted, step, &mut offsets),
            Source::Operations { run } => reader.operations(wanted, *run, &mut offsets[0]),
            // It never changes.
            Source::File { .. } | Source::Commit { .. } if is_shown => Ok(Default::default()),
            Source::File { path, .. } => reader.file(wanted, path),
            Source::Commit { commit, .. } => reader.commit(wanted, commit),
            Source::History => return self.read_history(reader, pause),
        };
        if text.as_ref().is_err_and(NotWanted::is_reason_of) {
            return None;
        }
        // What is shown stays while the daemon is away or cannot read the text.
        let mut has_news = false;
        self.text = Some(later(pause));
        if let Ok(pieces) = &text {
            let is_news = |piece: &Piece| piece.restarts || !piece.bytes.is_empty();
            has_news = pieces.iter().any(is_news);
            self.shown = Some(offsets);
            self.text = wanted.grows.then(|| later(FOLLOW_INTERVAL));
        }
        (has_news || !is_shown).then(|| Read::Text {
            reading: self.wanted.reading,
            text: text.map_err(describe),
        })
    }

    /// A failure is told also if a history is shown, because that can lack the last entries.
    fn read_history(&mut self, reader: &mut Reader<'_>, pause: Duration) -> Option<Read> {
        let history = reader.history(&self.wanted);
        if history.as_ref().is_err_and(NotWanted::is_reason_of) {
            return None;
        }
        self.text = history.is_err().then(|| later(pause));
        Some(Read::History {
            reading: self.wanted.reading,
            history: history.map_err(describe),
        })
    }
}

fn later(wait: Duration) -> Instant {
    Instant::now() + wait
}

fn is_due(at: &Instant) -> bool {
    *at <= Instant::now()
}

struct Reader<'a> {
    access: &'a Access,
    orders: Option<&'a Orders<'a>>,
    connection: Option<Connection>,
    /// Of which project, task, and revision. They stay for that revision, because a dialog takes
    /// what has the same one for what the user has seen.
    details: Option<(ProjectKey, TaskId, u64, TaskDetails)>,
    /// Of which project, with the two ends they lie between.
    commits: Option<(ProjectKey, [String; 2], Vec<TaskCommit>)>,
}

impl<'a> Reader<'a> {
    fn new(access: &'a Access) -> Self {
        Self {
            access,
            orders: None,
            connection: None,
            details: None,
            commits: None,
        }
    }

    /// If the connection from before has ended since, it asks once more on a new one. Nothing that
    /// is asked here changes anything.
    fn ask<T>(&mut self, ask: impl Fn(&mut Connection) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let _waiting = self.access.waits.begin(Instant::now());
        if let Some(mut kept) = self.connection.take() {
            match ask(&mut kept) {
                Ok(answer) => {
                    self.connection = Some(kept);
                    return Ok(answer);
                }
                Err(error) if Refusal::is_reason_of(&error) || NotWanted::is_reason_of(&error) => {
                    return Err(error);
                }
                Err(_) => {}
            }
        }
        let mut connection = self.access.connect()?;
        let answer = ask(&mut connection)?;
        self.connection = Some(connection);
        Ok(answer)
    }

    fn results(&mut self, of: &Wanted) -> anyhow::Result<Results> {
        let details = self.details(of)?;
        let commits = match (&details.diff, &details.commit) {
            (Some(diff), Some(commit)) => self
                .commits(of, [diff.base_commit.clone(), commit.clone()])
                .map_err(describe),
            _ => Ok(Vec::new()),
        };
        Ok(Results {
            running_gate: RunningGate::find(&details),
            details: Box::new(details),
            commits,
        })
    }

    fn details(&mut self, of: &Wanted) -> anyhow::Result<TaskDetails> {
        if let Some((project, task, revision, details)) = &self.details
            && (project, *task, *revision) == (&of.project, of.task, of.revision)
        {
            return Ok(details.clone());
        }
        let details = self.ask(|daemon| daemon.task_details(of.project.name.clone(), of.task))?;
        self.details = Some((of.project.clone(), of.task, of.revision, details.clone()));
        Ok(details)
    }

    fn commits(&mut self, of: &Wanted, ends: [String; 2]) -> anyhow::Result<Vec<TaskCommit>> {
        if let Some((project, known, commits)) = &self.commits
            && *project == of.project
            && *known == ends
        {
            return Ok(commits.clone());
        }
        let request = Request::ListCommits {
            project: of.project.name.clone(),
            task: of.task,
        };
        let commits = self.ask(|daemon| match daemon.request(&request)? {
            Response::Commits { commits } => Ok(commits),
            other => Err(unexpected(other)),
        })?;
        self.commits = Some((of.project.clone(), ends, commits.clone()));
        Ok(commits)
    }

    fn count(&mut self, of: &Wanted, run: u32) -> anyhow::Result<(usize, bool)> {
        let request = Request::CountOperations {
            project: of.project.name.clone(),
            task: of.task,
            run,
        };
        self.ask(|daemon| match daemon.request(&request)? {
            Response::OperationsCounted { total, is_cut } => Ok((total, is_cut)),
            other => Err(unexpected(other)),
        })
    }

    fn history(&mut self, of: &Wanted) -> anyhow::Result<Timeline> {
        let orders = self.orders;
        let still_wanted = || orders.is_none_or(|orders| orders.still_want(of));
        self.ask(|daemon| daemon.task_history(of.project.name.clone(), of.task, still_wanted))
    }

    fn file(&mut self, of: &Wanted, path: &str) -> anyhow::Result<[Piece; 2]> {
        let path = path.to_owned();
        let name = patch::file_line(&path);
        let changed = self.text(of, &TaskText::File { path })?;
        let text = patch::readable(&changed.bytes);
        // It stands above the text already.
        let rest = text.strip_prefix(name.as_slice());
        let rest = rest.filter(|rest| !rest.is_empty()).map(<[u8]>::to_vec);
        Ok(whole(rest.unwrap_or(text)))
    }

    fn commit(&mut self, of: &Wanted, commit: &TaskCommit) -> anyhow::Result<[Piece; 2]> {
        let hash = commit.hash.clone();
        let patch = self.text(of, &TaskText::Commit { hash })?;
        Ok(whole(patch::commit(commit, &patch.bytes)))
    }

    /// Moves `offsets` to the end of what it read.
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

    fn more(&mut self, of: &Wanted, text: &TaskText, offset: &mut u64) -> anyhow::Result<Piece> {
        let piece = self.text(of, text)?;
        if piece.restarts {
            *offset = 0;
        }
        *offset += piece.bytes.len() as u64;
        Ok(piece)
    }

    fn text(&mut self, of: &Wanted, text: &TaskText) -> anyhow::Result<Piece> {
        let orders = self.orders;
        let still_wanted = || orders.is_none_or(|orders| orders.still_want(of));
        let (restarts, bytes) = self.ask(|daemon| {
            daemon.whole_text(of.project.name.clone(), of.task, text.clone(), still_wanted)
        })?;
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
mod tests;
