//! Ending the daemon when nothing is active, so that the program that an update has put in its
//! place can go on.

use std::time::Duration;

use nook_protocol::open_terminal::BusyTerminal;
use nook_protocol::task::event::StartedBy;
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
        let by = self.1;
        self.0.restart.send_if_modified(|wanted| {
            // What a person wants still counts if a lead asks for it after them.
            let is_more = wanted.is_none() || by == StartedBy::Person;
            if is_more {
                *wanted = Some(by);
            }
            is_more
        });
        active
    }

    /// How many tasks, leads, and terminals would be cut off, and which terminals these are. For a
    /// lead, that is each one that is open.
    pub(crate) async fn active(&self) -> (u32, Vec<BusyTerminal>) {
        let by = self.1;
        let busy = self.blocking(move |this| this.busy_terminals(by)).await;
        let terminals = u32::try_from(busy.len()).unwrap_or(u32::MAX);
        (self.active_tasks().saturating_add(terminals), busy)
    }

    /// Closes the scheduler in the moment in which nothing is active, so that no task starts after
    /// it. Queued tasks start until then. A lead whose screen shows that it works counts as active,
    /// and so does a terminal that is in use. The others end, but no terminal if only a lead wants
    /// the restart.
    pub(crate) async fn closed_to_restart(&self) {
        let mut wanted = self.0.restart.subscribe();
        loop {
            let by = { wanted.wait_for(Option::is_some).await }.ok();
            let by = by.and_then(|by| *by).unwrap_or(StartedBy::Lead);
            // The terminals are looked at only then, because that lists all processes.
            if self.active_tasks() > 0 {
                sleep(LOOK_AGAIN).await;
            } else if !self
                .blocking(move |this| this.busy_terminals(by))
                .await
                .is_empty()
            {
                sleep(LOOK_AT_TERMINALS).await;
            } else if self.close_if_idle(by) {
                return;
            } else {
                sleep(LOOK_AGAIN).await;
            }
        }
    }

    pub(super) fn close_if_idle(&self, by: StartedBy) -> bool {
        let mut running = self.running();
        if !running.as_mut().is_none_or(Running::is_idle) {
            return false;
        }
        let Some(leads) = self.0.leads.if_quiet(Program::works) else {
            return false;
        };
        // What runs in them was looked at right before this. One can have opened since.
        let is_busy = |shell: &Shell| by == StartedBy::Lead && !shell.is_ending();
        let Some(terminals) = self.0.terminals.if_quiet(is_busy) else {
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
