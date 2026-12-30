//! Stopping a project, so that no agent and no gate starts in it until a person starts it
//! again.
//!
//! The stop is kept in the event store of the project, so it holds for the next daemon too.
//! The store refuses each event with which something would start ([`lets_start`]), whoever
//! asks, and starts no queued task. What runs already goes on to its end. A task that then
//! comes to its agent or its next gate [waits](wait_until_started) there without a change of
//! its state, because a stop never ends a task.
//!
//! Nook stops a project by itself if the shared Git settings changed while a task ran, see
//! [`crate::run::refs`], because every later task would run with them.

use std::pin::Pin;

use crate::Error;
use crate::records::store::EventStore;
use crate::system::supervisor::Supervisor;

pub use nook_protocol::stop::*;

/// Waits while the project of `store` is stopped. `step` is what comes next in the task.
///
/// # Errors
///
/// Fails if `cancel` completes or the daemon stops before the project is started again, and if
/// the event store cannot be read.
pub(crate) async fn wait_until_started(
    supervisor: &Supervisor,
    store: &mut EventStore,
    step: &str,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<(), Error> {
    // Subscribed before the stop is read, so that no start is missed.
    let mut recorded = store.subscribe();
    while store.stop()?.is_some() {
        let _rests = supervisor.room().rest();
        tokio::select! {
            biased;
            () = cancel.as_mut() => {
                return Err(Error::Interrupted { step: step.to_owned() });
            }
            () = supervisor.stopping() => return Err(Error::daemon_stopping()),
            changed = recorded.changed() => changed.expect("the store keeps the sender"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
