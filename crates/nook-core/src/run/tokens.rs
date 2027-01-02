//! What an agent used is read once it has ended, and recorded before its task leaves Running: also
//! if it failed, if somebody stopped it, and if only the next daemon sees that it is gone. What
//! cannot be read or recorded stays unknown, and the task goes on all the same.
//!
//! The task waits for it, but not for long ([`WAIT`]), and hardly at all once somebody stops it
//! ([`AFTER_STOP`]). Once it has left Running, its next run can begin at once. That run would write
//! into the same conversation, where not every number says when it was added, and the event would
//! count for the wrong agent.
//!
//! A read can also hang forever, such as on a disk that does not answer. So it has a thread of its
//! own, for which nothing waits at the end either. What comes too late is unknown.
//!
//! A daemon that starts does not wait for it at all. It only notes what there is to read
//! ([`Uncounted`]), and reads once it answers its clients.
//!
//! The agent can write anything into the files that it names, so these numbers are only shown.

use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

use nook_agent::{Kind, ReadLimit, RunRecords, SpokenIn, Tokens};
use nook_protocol::event::SessionReported;
use nook_protocol::tokens::TokensSoFar;
use tokio::sync::oneshot;
use tokio::time::sleep;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::task_log;
use crate::repository::project::ProjectName;
use crate::system::error::describe;
use crate::system::paths::NookDir;

mod event;

/// Many times what the longest conversations need. What was read by then counts as a part.
const TIME: Duration = Duration::from_secs(2);

/// A read looks at [`TIME`] only between two pieces, and then still has to come here.
const WAIT: Duration = Duration::from_millis(2500);

/// Enough for most conversations, so that a stopped agent is counted too.
const AFTER_STOP: Duration = Duration::from_millis(500);

/// What is read stays in the memory in part.
const BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug)]
struct ToRead {
    kind: Kind,
    sessions: Vec<SessionReported>,
    files: PathBuf,
    since: SystemTime,
}

impl ToRead {
    /// `None` if there is nothing to read anymore. `logs` is the directory of the run.
    fn of(store: &EventStore, id: TaskId, logs: &Path) -> Result<Option<Self>, Error> {
        let history = store.history(id)?;
        let Some((kind, sessions)) = history.kind_of_agent().zip(history.to_count()) else {
            return Ok(None);
        };
        Ok(Some(Self {
            kind,
            sessions: sessions.to_vec(),
            files: task_log::agent_files(logs),
            // It is Running since just before the agent started.
            since: store.task(id)?.state_since,
        }))
    }

    fn read(&self, is_whole: bool) -> io::Result<Tokens> {
        let conversations = self.sessions.iter().map(|reported| SpokenIn {
            session: &reported.session,
            transcript: reported.transcript.as_deref(),
        });
        self.kind.tokens(&RunRecords {
            conversations: &conversations.collect::<Vec<_>>(),
            files: &self.files,
            since: self.since,
            is_whole,
            limit: ReadLimit {
                bytes: BYTES,
                time: TIME,
            },
        })
    }
}

/// How to read, which is [`ToRead::read`] but in tests.
type Read = fn(&ToRead, bool) -> io::Result<Tokens>;

/// The agent of the Running task `id` has ended. `is_whole` is as in [`RunRecords`]. Once `stop`
/// completes, somebody waits for the end of the task.
pub(super) async fn record(
    store: &mut EventStore,
    id: TaskId,
    logs: &Path,
    is_whole: bool,
    stop: impl Future<Output = ()>,
) {
    record_with(ToRead::read, store, id, logs, is_whole, stop).await;
}

async fn record_with(
    read: Read,
    store: &mut EventStore,
    id: TaskId,
    logs: &Path,
    is_whole: bool,
    stop: impl Future<Output = ()>,
) {
    let recorded = match ToRead::of(store, id, logs) {
        Ok(Some(to_read)) => match in_time(read, to_read, is_whole, stop).await {
            Ok(Some(tokens)) => store.record_tokens(id, tokens),
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        },
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    log_failure(id, recorded);
}

/// `None` if nothing is known.
async fn in_time(
    read: Read,
    to_read: ToRead,
    is_whole: bool,
    stop: impl Future<Output = ()>,
) -> Result<Option<Tokens>, Error> {
    let (tell, told) = oneshot::channel();
    let reads = move || {
        // Nobody may wait for it anymore.
        let _ = tell.send(read(&to_read, is_whole));
    };
    let failed = |error| Error::failed("could not read them", error);
    let thread = thread::Builder::new().name("tokens".to_owned());
    thread.spawn(reads).map_err(failed)?;
    let stopped = async {
        stop.await;
        sleep(AFTER_STOP).await;
    };
    let tokens = tokio::select! {
        biased;
        told = told => told.map_err(|_| Error::other("the thread that reads them has panicked"))?,
        () = sleep(WAIT) => return Err(Error::other("to read them takes too long")),
        () = stopped => return Err(Error::other("they were not read when somebody stopped")),
    };
    let tokens = tokens.map_err(failed)?;
    Ok(Some(tokens).filter(|tokens| !tokens.is_unknown()))
}

fn log_failure(id: TaskId, recorded: Result<(), Error>) {
    if let Err(error) = recorded {
        let error = describe(&error);
        tracing::warn!(task = %id, error, "could not record the tokens of an agent");
    }
}

/// What the agent of a daemon that is gone used, or of one that could not record its end. Nobody
/// has read that yet, and the task has left Running.
#[derive(Debug)]
pub(crate) struct Uncounted {
    pub(crate) project: ProjectName,
    id: TaskId,
    /// Both as they were when the agent had ended.
    runs: u32,
    tokens: TokensSoFar,
    to_read: ToRead,
}

impl Uncounted {
    /// This has to come before the `task` leaves Running, and reads only the `store`.
    pub(super) fn of(
        store: &EventStore,
        nook: &NookDir,
        project: &ProjectName,
        task: &Task,
    ) -> Option<Self> {
        if task.state != TaskState::Running {
            return None;
        }
        let logs = task_log::run_dir(&nook.task_logs(project, task.id), task.runs);
        let to_read = ToRead::of(store, task.id, &logs).unwrap_or_else(|error| {
            log_failure(task.id, Err(error));
            None
        });
        Some(Self {
            project: project.clone(),
            id: task.id,
            runs: task.runs,
            tokens: (*task.tokens).clone(),
            to_read: to_read?,
        })
    }

    /// Returns how to record it in the store of the project, or `None` if nothing is known.
    pub(crate) async fn read(
        self,
        stop: impl Future<Output = ()>,
    ) -> Option<impl FnOnce(Result<EventStore, Error>) + Send + 'static> {
        self.read_with(ToRead::read, stop).await
    }

    async fn read_with(
        self,
        read: Read,
        stop: impl Future<Output = ()>,
    ) -> Option<impl FnOnce(Result<EventStore, Error>) + Send + 'static> {
        let (id, runs, before) = (self.id, self.runs, self.tokens);
        // It was cut off, or nobody knows how it ended.
        let read = in_time(read, self.to_read, false, stop).await;
        let tokens = read.unwrap_or_else(|error| {
            log_failure(id, Err(error));
            None
        })?;
        Some(move |store: Result<EventStore, Error>| {
            // If a run has begun meanwhile, its agent could have written what was read, and the
            // event would count for that one.
            let is_last = |task: &Task| task.runs == runs && *task.tokens == before;
            let recorded = store.and_then(|mut store| store.record_tokens_if(id, tokens, is_last));
            log_failure(id, recorded);
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
