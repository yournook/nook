//! Where the hook of an agent does not run, for example because the user has not trusted it, the
//! first line of the output can have the ID too. nook looks while the agent runs, so that the ID is
//! known also if the daemon is killed then.

use std::io::{self, BufRead as _, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::time::Duration;

use nook_agent::Printed;
use nook_protocol::event::SessionReported;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::record;
use crate::records::task_log;
use crate::run::operation::Asking;

/// Only the first line can have an ID. The next ones can have whole files.
const LINE_LIMIT: u64 = 1 << 14;

/// How long nook waits before the next look: at first, and at most. The wait doubles each time.
const PAUSES: (Duration, Duration) = (Duration::from_millis(100), Duration::from_secs(5));

#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    Nothing,
    /// Its ID, but no file for it yet.
    Session(String),
    All(Option<SessionReported>),
}

impl Found {
    fn look(self, printed: &Printed, output: &Path) -> Self {
        let session = match self {
            Self::Nothing => match first_line(output) {
                Ok(Line::Incomplete) => return Self::Nothing,
                Ok(Line::NoFile) => return Self::All(None),
                Ok(Line::Complete(line)) => match (printed.session)(&line) {
                    Some(session) => session,
                    None => return Self::All(None),
                },
                // The output is not there yet, or there are too many open files.
                Err(error) => {
                    tracing::debug!(path = %output.display(), %error, "could not look for an ID");
                    return Self::Nothing;
                }
            },
            Self::Session(session) => session,
            Self::All(_) => return self,
        };
        match (printed.record)(&printed.records, &session) {
            None => Self::Session(session),
            transcript => Self::All(Some(SessionReported {
                session,
                transcript,
            })),
        }
    }

    fn to_report(&self) -> Option<SessionReported> {
        match self {
            Self::Nothing => None,
            Self::Session(session) => Some(SessionReported {
                session: session.clone(),
                transcript: None,
            }),
            Self::All(found) => found.clone(),
        }
    }

    /// If `record` returns `false`, the same is news again the next time.
    fn recorded(self, before: Self, record: impl FnOnce(SessionReported) -> bool) -> Self {
        if self == before {
            return before;
        }
        if self.to_report().is_none_or(record) {
            self
        } else {
            before
        }
    }
}

enum Line {
    Incomplete,
    /// One that is too long is cut.
    Complete(Vec<u8>),
    NoFile,
}

fn first_line(path: &Path) -> io::Result<Line> {
    let Some(file) = record::open(path)? else {
        return Ok(Line::NoFile);
    };
    let mut line = Vec::new();
    BufReader::new(file.take(LINE_LIMIT)).read_until(b'\n', &mut line)?;
    let is_complete = line.ends_with(b"\n") || line.len() as u64 == LINE_LIMIT;
    Ok(if is_complete {
        Line::Complete(line)
    } else {
        Line::Incomplete
    })
}

struct Search<'a> {
    printed: Printed,
    asking: &'a Asking<'a>,
    output: PathBuf,
    found: Found,
}

impl Search<'_> {
    async fn look(&mut self) {
        let (printed, output) = (self.printed.clone(), self.output.clone());
        let before = self.found.clone();
        let looked = spawn_blocking(move || before.look(&printed, &output));
        let found = looked.await.expect("looking for an ID does not panic");
        let before = self.found.clone();
        self.found = found.recorded(before, |news| self.asking.finds(news));
    }

    async fn look_until_all(&mut self) {
        let (mut pause, longest) = PAUSES;
        while !self.asking.is_heard() {
            sleep(pause).await;
            self.look().await;
            if let Found::All(_) = self.found {
                return;
            }
            pause = longest.min(pause * 2);
        }
    }
}

/// Records meanwhile which conversation the agent has. `logs` is the directory of its run.
pub(crate) async fn follow<T>(
    asking: Option<&Asking<'_>>,
    logs: &Path,
    work: impl Future<Output = T>,
) -> T {
    let Some((asking, printed)) = asking.and_then(|it| Some((it, it.printed.clone()?))) else {
        return work.await;
    };
    let mut search = Search {
        printed,
        asking,
        output: task_log::agent_stdout(logs),
        found: Found::Nothing,
    };
    let mut work = pin!(work);
    let ended = tokio::select! {
        biased;
        ended = &mut work => Some(ended),
        () = search.look_until_all() => None,
    };
    let Some(ended) = ended else {
        return work.await;
    };
    search.look().await;
    ended
}

#[cfg(test)]
mod tests;
