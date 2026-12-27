//! Finding out that an agent stopped at a limit of its plan, also if its process does not end.
//!
//! Claude Code says that the limit is reached and then waits for the commands that it had started in
//! the background. That can take hours, in which it cannot do anything with what they print. So the
//! task would neither end nor wait for the end of the limit. An agent whose conversation ends with
//! the limit for a while has nothing more to do, and its run is over.

use std::io;
use std::time::Duration;

use nook_agent::ReachedLimit;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::AgentRun;
use crate::operation::Asking;

/// The most bytes of the end of a conversation that an adapter gets. One line of it can have
/// the whole output of a command.
const CONVERSATION_LIMIT: u64 = 1024 * 1024;

/// How often Nook looks whether an agent that runs has stopped at a limit. One that ends by itself
/// after the limit does so long before the second look.
pub const LOOK: Duration = Duration::from_secs(10);

/// The limit with which the conversation of the agent of `run`, which can talk through `asking`,
/// ends. An agent that goes on in a conversation can have the limit of an earlier run in its record,
/// so only what this run added counts.
///
/// # Errors
///
/// Fails if the record cannot be read.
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

/// Waits until the agent of `run`, which still runs, has nothing more to do because of a limit.
pub(super) async fn has_nothing_to_do(
    run: &AgentRun<'_>,
    asking: Option<&Asking<'_>>,
) -> ReachedLimit {
    let mut last = None;
    loop {
        sleep(run.look).await;
        // The agent may not have made its record yet. Once it is over, an error is logged.
        let found = in_record(run, asking).await.unwrap_or_default();
        if let Some(limit) = stays(&mut last, found) {
            return limit;
        }
    }
}

/// The limit that a look `found`, if the `last` look found the same. Keeps `found` for the next one.
fn stays(last: &mut Option<ReachedLimit>, found: Option<ReachedLimit>) -> Option<ReachedLimit> {
    let before = std::mem::replace(last, found);
    found.filter(|_| found == before)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use nook_agent::ReachedLimit;

    use super::stays;
    use crate::task::event::samples::sample_limit;

    #[test]
    fn an_agent_has_nothing_to_do_once_two_looks_in_a_row_find_the_same_limit() {
        let limit = sample_limit();
        let later = ReachedLimit {
            ends_at: Some(UNIX_EPOCH + Duration::from_hours(500_000)),
            ..limit
        };
        for (looks, expected) in [
            // It works, or its record cannot be read.
            (vec![None, None, None], None),
            (vec![Some(limit)], None),
            (vec![Some(limit), Some(limit)], Some(limit)),
            // It went on after the first look.
            (vec![Some(limit), None, Some(limit)], None),
            (
                vec![Some(limit), None, Some(limit), Some(limit)],
                Some(limit),
            ),
            (vec![Some(limit), Some(later)], None),
            (vec![Some(limit), Some(later), Some(later)], Some(later)),
        ] {
            let mut last = None;
            let found: Vec<_> = looks.iter().map(|look| stays(&mut last, *look)).collect();
            let (end, before) = found.split_last().unwrap();
            assert_eq!(*end, expected, "{looks:?}");
            assert!(before.iter().all(Option::is_none), "{looks:?}: {found:?}");
        }
    }
}
