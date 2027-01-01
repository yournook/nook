//! Ending the daemon when nothing is active, so that the program that an update has put in its
//! place can go on.

use std::time::Duration;

use tokio::time::sleep;

use super::{Running, Scheduler};

const LOOK_AGAIN: Duration = Duration::from_millis(200);

impl Running {
    fn is_idle(&mut self) -> bool {
        while self.tasks.try_join_next().is_some() {}
        self.tasks.is_empty() && self.closing.is_empty() && self.pushing.is_empty()
    }
}

impl Scheduler {
    /// Returns how many tasks [`Self::closed_to_restart`] waits for.
    pub(crate) fn plan_restart(&self) -> u32 {
        // Kept if nobody waits for it yet.
        self.0.restart.notify_one();
        self.active_tasks()
    }

    /// Closes the scheduler in the moment in which nothing is active, so that no task starts after
    /// it. Queued tasks start until then. A lead whose screen shows that it works counts as active,
    /// and the others end.
    pub(crate) async fn closed_to_restart(&self) {
        self.0.restart.notified().await;
        while !self.close_if_idle() {
            sleep(LOOK_AGAIN).await;
        }
    }

    fn close_if_idle(&self) -> bool {
        let mut running = self.running();
        // The leads are last, because the quiet ones end with that.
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
