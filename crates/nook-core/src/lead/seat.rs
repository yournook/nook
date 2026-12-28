//! The leads of all projects, as far as this daemon has had something to do with them.
//!
//! What starts, ends, or looks after a lead holds its [`Seat::alone`] meanwhile, which can take long.
//! The locks of this file are held only for a moment, so no lead waits for another one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;
use tokio::task::JoinSet;

use super::decide::InTurn;
use super::program::Program;
use crate::Error;
use crate::project::ProjectName;

/// How long a program goes on after the last client has left it.
const IDLE_LIMIT: Duration = Duration::from_mins(10);

/// Held by whoever starts, ends, or looks after one lead, or changes its record or its copy.
pub(crate) type Alone = OwnedMutexGuard<()>;

/// The lead of one project.
#[derive(Debug, Default)]
pub(crate) struct Seat {
    alone: Arc<tokio::sync::Mutex<()>>,
    program: Mutex<Option<Arc<Program>>>,
}

impl Seat {
    /// Waits until nobody else has something to do with the lead.
    pub(crate) async fn alone(&self) -> Alone {
        Arc::clone(&self.alone).lock_owned().await
    }

    /// The program, from right before it starts until everything about its end is recorded.
    pub(crate) fn program(&self) -> Option<Arc<Program>> {
        lock(&self.program).clone()
    }

    pub(crate) fn set_program(&self, program: Option<Arc<Program>>) {
        *lock(&self.program) = program;
    }

    /// Whether a program runs that is in the middle of a turn.
    fn is_in_turn(&self) -> bool {
        { self.program() }.is_some_and(|program| program.in_turn() == InTurn::Yes)
    }
}

/// The seats, and what runs for them. A lead is no task, so nothing that counts tasks sees it.
#[derive(Debug)]
pub(crate) struct Leads(Mutex<State>);

#[derive(Debug)]
struct State {
    seats: HashMap<ProjectName, Arc<Seat>>,
    /// What looks after the leads. A program that waits does not keep the daemon from ending, but the
    /// end waits until its copy was looked at.
    runners: JoinSet<()>,
    is_closed: bool,
    idle_limit: Duration,
}

impl Default for Leads {
    fn default() -> Self {
        Self(Mutex::new(State {
            seats: HashMap::new(),
            runners: JoinSet::new(),
            is_closed: false,
            idle_limit: IDLE_LIMIT,
        }))
    }
}

impl Leads {
    /// The seat of the lead of `project`.
    pub(crate) fn seat(&self, project: &ProjectName) -> Arc<Seat> {
        let mut state = lock(&self.0);
        Arc::clone(state.seats.entry(project.clone()).or_default())
    }

    /// The project whose lead has the hook secret `secret`, its seat, and its program.
    pub(crate) fn with_secret(
        &self,
        secret: &str,
    ) -> Option<(ProjectName, Arc<Seat>, Arc<Program>)> {
        let state = lock(&self.0);
        state.seats.iter().find_map(|(project, seat)| {
            let program = seat.program().filter(|it| it.secret == secret)?;
            Some((project.clone(), Arc::clone(seat), program))
        })
    }

    /// Lets `runner` run until it ends, or the daemon does.
    ///
    /// # Errors
    ///
    /// Fails once the daemon is about to end.
    pub(crate) fn run(
        &self,
        runner: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), Error> {
        let mut state = lock(&self.0);
        if state.is_closed {
            return Err(Error::daemon_stopping());
        }
        while state.runners.try_join_next().is_some() {}
        state.runners.spawn(runner);
        Ok(())
    }

    /// How long a program goes on after the last client has left it.
    pub(crate) fn idle_limit(&self) -> Duration {
        lock(&self.0).idle_limit
    }

    #[cfg(test)]
    pub(crate) fn set_idle_limit(&self, limit: Duration) {
        lock(&self.0).idle_limit = limit;
    }

    /// How many leads are in the middle of a turn now.
    pub(crate) fn working(&self) -> u32 {
        let state = lock(&self.0);
        let working = state
            .seats
            .values()
            .filter(|seat| seat.is_in_turn())
            .count();
        u32::try_from(working).unwrap_or(u32::MAX)
    }

    /// Ends all programs because of `why` and starts no other one from now on, unless a lead is in the
    /// middle of an answer or somebody has something to do with one. Returns whether they end. It
    /// waits for nothing.
    pub(crate) fn close_unless_busy(&self, why: &str) -> bool {
        let mut state = lock(&self.0);
        let mut held = Vec::new();
        for seat in state.seats.values() {
            let Ok(alone) = Arc::clone(&seat.alone).try_lock_owned() else {
                return false;
            };
            held.push(alone);
            if seat.is_in_turn() {
                return false;
            }
        }
        // One can begin to work right now. Those that ended by then go on with the next talk.
        let mut programs = state.seats.values().filter_map(|seat| seat.program());
        let is_closed = programs.all(|program| program.end(why));
        state.is_closed = is_closed;
        is_closed
    }

    /// Starts nothing from now on, and returns what still runs. To drop it ends that.
    pub(crate) fn close(&self) -> JoinSet<()> {
        let mut state = lock(&self.0);
        state.is_closed = true;
        std::mem::take(&mut state.runners)
    }
}

/// A holder that panics leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
