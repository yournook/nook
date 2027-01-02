//! A resume after a limit that ends before its agent starts. Nook began that run by itself, so
//! nobody may be there to begin another one, and its end says that the task still waits. Each place
//! that records such an end asks [`EventStore::end_of_start`].
//!
//! That an agent started follows from [`AgentStarted`](nook_protocol::event::AgentStarted), and not
//! from its process group, which is recorded while its command still waits. That event can be
//! missing, because an agent goes on if it cannot be recorded. So the end that was kept of the
//! agent counts too, and what the caller knows itself.

use nook_protocol::event::{AgentStarted, StateChanged};

use crate::Error;
use crate::records::limit_wait::LimitStep;
use crate::records::store::EventStore;
use crate::records::task::{TaskId, TaskState};

/// The agent of that run never started.
fn still_waiting(end: StateChanged) -> StateChanged {
    StateChanged {
        failure: None,
        limit_step: Some(LimitStep::StillWaits),
        ..end
    }
}

impl EventStore {
    /// The task waits as before if Nook had begun the run after a limit and its agent never
    /// started. Any other `end` stays as it is, also one that a person caused. `has_run` is whether
    /// the caller saw that the command of the agent ran.
    ///
    /// Another run would hide what the agent did to the Git settings. If it cannot be read how the
    /// agent ended, the settings cannot be compared either, and whoever does that lets nothing go
    /// on.
    pub(crate) fn end_of_start(
        &self,
        id: TaskId,
        end: StateChanged,
        has_run: bool,
    ) -> Result<StateChanged, Error> {
        let is_resume = self.task(id)?.limit_wait.began_last();
        if has_run || !is_resume || end.to != TaskState::Error || end.interrupted {
            return Ok(end);
        }
        if end.from == TaskState::Verifying {
            return Ok(end);
        }
        let kept = self.kept(id).map(|kept| kept.ended);
        let says_so = |ended: Option<StateChanged>| ended.is_some_and(|it| it.says_agent_ran());
        let history = self.history(id)?;
        // An agent that is to solve a conflict comes after the one that was resumed.
        if kept.is_ok_and(says_so) || history.agent_started() || history.solves() {
            return Ok(end);
        }
        Ok(still_waiting(end))
    }

    /// For a task that is still Running after the store failed for a while, if the error that ends
    /// it does not say that its agent ran. Without that, the sum of its tokens would pass for all
    /// of them.
    pub(crate) fn record_missed_start(&mut self, id: TaskId) -> Result<(), Error> {
        let has_run = self.kept(id)?.ended.is_some_and(|it| it.says_agent_ran());
        let history = self.history(id)?;
        let group = history.process_group.as_ref().map(|group| group.pgid);
        if let Some(pgid) = group.filter(|_| has_run && !history.agent_started()) {
            self.record_agent_started(id, AgentStarted { pgid })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
