//! Ending the daemon when nothing is active, so that the program that an update has put in its
//! place can go on.

use std::time::Duration;

use tokio::time::sleep;

use super::{Running, Scheduler};

/// How often a daemon that is to start again looks whether something is still active.
const LOOK_AGAIN: Duration = Duration::from_millis(200);

/// What a person is told whose lead waited for them then.
const END_OF_LEADS: &str = "Nook ended the program of the lead, because its daemon started again \
                            after an update.";

impl Running {
    /// Whether a stop would interrupt nothing: no task, no clean or drop, and no push.
    fn is_idle(&mut self) -> bool {
        while self.tasks.try_join_next().is_some() {}
        self.tasks.is_empty() && self.closing.is_empty() && self.pushing.is_empty()
    }
}

impl Scheduler {
    /// Lets [`Self::closed_to_restart`] go on, and returns how many tasks it waits for.
    pub(crate) fn plan_restart(&self) -> u32 {
        // Kept if nobody waits for it yet.
        self.0.restart.notify_one();
        self.active_tasks()
    }

    /// Waits until a restart is planned and nothing is active, and closes the scheduler in
    /// that moment, so that no task starts after it. Queued tasks start until then, and the
    /// next daemon goes on with the others. A lead in the middle of an answer counts as active,
    /// also if it asks the person something, but not [for ever](crate::lead::decide::Does::holds_up).
    /// One that is done ends.
    pub(crate) async fn closed_to_restart(&self) {
        self.0.restart.notified().await;
        while !self.close_if_idle() {
            sleep(LOOK_AGAIN).await;
        }
    }

    fn close_if_idle(&self) -> bool {
        let mut running = self.running();
        // The leads come last, because those that are done end with that.
        let is_idle = running.as_mut().is_none_or(Running::is_idle)
            && self.0.leads.close_unless_busy(END_OF_LEADS);
        if is_idle {
            running.take();
        }
        is_idle
    }
}

#[cfg(test)]
mod tests;
