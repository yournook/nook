//! Claude Code says that the limit is reached and then waits for the commands that it had started
//! in the background, which can take hours. The task would neither end nor wait for the end of the
//! limit. So the run of an agent whose conversation ends with the limit for a while is over.

use std::io;
use std::time::Duration;

use nook_agent::ReachedLimit;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::AgentRun;
use crate::run::operation::Asking;

/// In bytes. One line of a conversation can have the whole output of a command.
const CONVERSATION_LIMIT: u64 = 1024 * 1024;

/// An agent that ends by itself after the limit does so long before the second look.
pub const LOOK: Duration = Duration::from_secs(10);

/// The record can have the limit of an earlier run, so only what this run added counts.
pub(super) async fn in_record(
    run: &AgentRun<'_>,
    asking: Option<&Asking<'_>>,
) -> io::Result<Option<ReachedLimit>> {
    let record = asking.and_then(|asking| asking.transcript().zip(asking.mark.clone()));
    let Some(((path, mark), kind)) = record.zip(run.agent.kind) else {
        return Ok(None);
    };
    let read = spawn_blocking(move || {
        let added = mark.added_to(&path, CONVERSATION_LIMIT)?;
        Ok(added.and_then(|added| kind.reached_limit(&added)))
    });
    read.await.expect("an adapter does not panic")
}

pub(super) async fn has_nothing_to_do(
    run: &AgentRun<'_>,
    asking: Option<&Asking<'_>>,
) -> ReachedLimit {
    let mut last = None;
    loop {
        sleep(run.look).await;
        // The agent may not have made its record yet.
        let found = in_record(run, asking).await.unwrap_or_default();
        if let Some(limit) = stays(&mut last, found) {
            return limit;
        }
    }
}

/// Returns the limit that was `found`, if the `last` look found the same.
fn stays(last: &mut Option<ReachedLimit>, found: Option<ReachedLimit>) -> Option<ReachedLimit> {
    let before = std::mem::replace(last, found);
    found.filter(|_| found == before)
}

#[cfg(test)]
mod tests;
