//! What an agent used is read once it has ended, and recorded before its task leaves Running: also
//! if it failed, if somebody stopped it, and if only the next daemon sees that it is gone. What
//! cannot be read or recorded stays unknown, and the task goes on all the same.
//!
//! The agent can write anything into the files that it names, so these numbers are only shown.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nook_agent::{Kind, RunRecords, SpokenIn, Tokens};
use nook_protocol::event::SessionReported;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::records::task_log;
use crate::system::error::describe;

mod event;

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
        })
    }
}

/// The agent of the Running task `id` has ended. `is_whole` is as in [`RunRecords`].
pub(super) async fn record(store: &mut EventStore, id: TaskId, logs: &Path, is_whole: bool) {
    let to_read = match ToRead::of(store, id, logs) {
        Ok(Some(to_read)) => to_read,
        Ok(None) => return,
        Err(error) => return not_recorded(id, &error),
    };
    let read = spawn_blocking(move || to_read.read(is_whole)).await;
    keep(store, id, read.expect("an adapter does not panic"));
}

/// For the agent of a daemon that is gone, or that could not record its end.
pub(super) fn record_left(store: &mut EventStore, id: TaskId, logs: &Path) {
    match ToRead::of(store, id, logs) {
        Ok(Some(to_read)) => keep(store, id, to_read.read(false)),
        Ok(None) => {}
        Err(error) => not_recorded(id, &error),
    }
}

fn keep(store: &mut EventStore, id: TaskId, read: io::Result<Tokens>) {
    let recorded = match read {
        Ok(tokens) if tokens.is_unknown() => return,
        Ok(tokens) => store.record_tokens(id, tokens),
        Err(error) => Err(Error::failed("could not read them", error)),
    };
    if let Err(error) = recorded {
        not_recorded(id, &error);
    }
}

fn not_recorded(id: TaskId, error: &Error) {
    let error = describe(error);
    tracing::warn!(task = %id, error, "could not record the tokens of an agent");
}

#[cfg(test)]
mod tests;
