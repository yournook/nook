//! Ending the daemon when nothing is active, so that the program that an update has put in its
//! place can go on.

use std::time::Duration;

use nook_protocol::open_terminal::BusyTerminal;
use tokio::time::sleep;

use super::{Running, Scheduler};
use crate::run::lead::Program;
use crate::run::shell::Shell;

const LOOK_AGAIN: Duration = Duration::from_millis(200);
const LOOK_AT_TERMINALS: Duration = Duration::from_secs(1);

impl Running {
    fn is_idle(&mut self) -> bool {
        while self.tasks.try_join_next().is_some() {}
        self.tasks.is_empty() && self.closing.is_empty() && self.pushing.is_empty()
    }
}

impl Scheduler {
    /// Returns what [`Self::closed_to_restart`] waits for, as [`Self::active`].
    pub(crate) async fn plan_restart(&self) -> (u32, Vec<BusyTerminal>) {
        let active = self.active().await;
        // Kept if nobody waits for it yet.
        self.0.restart.notify_one();
        active
    }

    /// How many tasks, leads, and terminals do something, and which terminals these are.
    pub(crate) async fn active(&self) -> (u32, Vec<BusyTerminal>) {
        let busy = self.blocking(Self::busy_terminals).await;
        let terminals = u32::try_from(busy.len()).unwrap_or(u32::MAX);
        (self.active_tasks().saturating_add(terminals), busy)
    }

    /// Closes the scheduler in the moment in which nothing is active, so that no task starts after
    /// it. Queued tasks start until then. A lead whose screen shows that it works counts as active,
    /// and so does a terminal in which a program runs. The others end.
    pub(crate) async fn closed_to_restart(&self) {
        self.0.restart.notified().await;
        loop {
            // The terminals are looked at only then, because that lists all processes.
            if self.active_tasks() > 0 {
                sleep(LOOK_AGAIN).await;
            } else if !self.blocking(Self::busy_terminals).await.is_empty() {
                sleep(LOOK_AT_TERMINALS).await;
            } else if self.close_if_idle() {
                return;
            } else {
                sleep(LOOK_AGAIN).await;
            }
        }
    }

    fn close_if_idle(&self) -> bool {
        let mut running = self.running();
        if !running.as_mut().is_none_or(Running::is_idle) {
            return false;
        }
        let Some(leads) = self.0.leads.if_quiet(Program::works) else {
            return false;
        };
        // What runs in them was looked at right before this.
        let Some(terminals) = self.0.terminals.if_quiet(|_| false) else {
            return false;
        };
        leads.close(Program::stop);
        terminals.close(Shell::stop);
        running.take();
        true
    }
}

#[cfg(test)]
mod tests;
