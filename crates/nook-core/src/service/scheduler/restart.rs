//! Ending the daemon when nothing is active, so that the program that an update has put in its
//! place can go on.

use std::time::Duration;

use tokio::time::sleep;

use super::{Running, Scheduler};

/// How often a daemon that is to start again looks whether something is still active.
const LOOK_AGAIN: Duration = Duration::from_millis(200);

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
    /// next daemon goes on with the others. A lead whose screen shows that it works counts as
    /// active, and the others end.
    pub(crate) async fn closed_to_restart(&self) {
        self.0.restart.notified().await;
        while !self.close_if_idle() {
            sleep(LOOK_AGAIN).await;
        }
    }

    fn close_if_idle(&self) -> bool {
        let mut running = self.running();
        // The leads come last, because those that are quiet end with that.
        let is_idle =
            running.as_mut().is_none_or(Running::is_idle) && self.0.leads.close_unless_busy();
        if is_idle {
            running.take();
        }
        is_idle
    }
}

#[cfg(test)]
mod tests;
