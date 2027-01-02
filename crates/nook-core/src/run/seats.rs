//! The programs that run beside the tasks, at most one for each key: the [leads](crate::run::lead)
//! and the [terminals](crate::run::shell).

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nook_protocol::project::ProjectName;
use tokio::sync::{OwnedMutexGuard, watch};
use tokio::task::JoinSet;

use crate::Error;

/// Held by whoever starts or ends the program of a seat, or takes away what it belongs to.
pub(crate) type Alone = OwnedMutexGuard<()>;

#[derive(Debug)]
pub(crate) struct Seat<P> {
    alone: Arc<tokio::sync::Mutex<()>>,
    program: Mutex<Option<Arc<P>>>,
    /// The projects whose clones a lead has, from before its program starts until that is over.
    works_in: Mutex<Vec<ProjectName>>,
}

impl<P> Default for Seat<P> {
    fn default() -> Self {
        Self {
            alone: Arc::default(),
            program: Mutex::default(),
            works_in: Mutex::default(),
        }
    }
}

impl<P> Seat<P> {
    pub(crate) async fn alone(&self) -> Alone {
        Arc::clone(&self.alone).lock_owned().await
    }

    /// For a thread that may block.
    pub(crate) fn alone_now(&self) -> Alone {
        Arc::clone(&self.alone).blocking_lock_owned()
    }

    /// `None` if somebody else is.
    pub(crate) fn try_alone(&self) -> Option<Alone> {
        Arc::clone(&self.alone).try_lock_owned().ok()
    }

    pub(crate) fn program(&self) -> Option<Arc<P>> {
        lock(&self.program).clone()
    }

    pub(crate) fn set_program(&self, program: Option<Arc<P>>) {
        *lock(&self.program) = program;
    }

    pub(crate) fn set_works_in(&self, projects: Vec<ProjectName>) {
        *lock(&self.works_in) = projects;
    }

    pub(crate) fn take_works_in(&self) -> Vec<ProjectName> {
        std::mem::take(&mut lock(&self.works_in))
    }

    pub(crate) fn works_in(&self, project: &ProjectName) -> bool {
        lock(&self.works_in).contains(project)
    }
}

#[derive(Debug)]
pub(crate) struct Seats<K, P>(Mutex<State<K, P>>);

#[derive(Debug)]
struct State<K, P> {
    seats: HashMap<K, Arc<Seat<P>>>,
    /// The end of the daemon waits for them.
    runners: JoinSet<()>,
    is_closed: bool,
}

impl<K, P> Default for Seats<K, P> {
    fn default() -> Self {
        Self(Mutex::new(State {
            seats: HashMap::new(),
            runners: JoinSet::new(),
            is_closed: false,
        }))
    }
}

impl<K: Clone + Eq + Hash, P> Seats<K, P> {
    pub(crate) fn seat(&self, of: &K) -> Arc<Seat<P>> {
        let mut state = lock(&self.0);
        Arc::clone(state.seats.entry(of.clone()).or_default())
    }

    pub(crate) fn all(&self) -> Vec<Arc<Seat<P>>> {
        lock(&self.0).seats.values().cloned().collect()
    }

    /// Those that run now.
    pub(crate) fn programs(&self) -> Vec<(K, Arc<P>)> {
        let state = lock(&self.0);
        let all = state.seats.iter();
        all.filter_map(|(of, seat)| Some((of.clone(), seat.program()?)))
            .collect()
    }

    /// Also if the client is gone that wanted it.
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

    /// `None` if a program `is_busy`, or starts or ends just now.
    pub(crate) fn if_quiet(&self, is_busy: impl Fn(&P) -> bool) -> Option<Quiet<'_, K, P>> {
        let state = lock(&self.0);
        let mut held = Vec::new();
        for seat in state.seats.values() {
            let alone = seat.try_alone()?;
            if seat.program().is_some_and(|it| is_busy(&it)) {
                return None;
            }
            held.push(alone);
        }
        Some(Quiet { state, _held: held })
    }

    /// Returns the programs that still run. To drop them ends them.
    pub(crate) fn close(&self) -> JoinSet<()> {
        let mut state = lock(&self.0);
        state.is_closed = true;
        std::mem::take(&mut state.runners)
    }
}

/// No program starts as long as this is there.
pub(crate) struct Quiet<'a, K, P> {
    state: MutexGuard<'a, State<K, P>>,
    _held: Vec<Alone>,
}

impl<K, P> Quiet<'_, K, P> {
    /// Does not wait for the end of the programs.
    pub(crate) fn close(mut self, stop: impl Fn(&P)) {
        for program in self.state.seats.values().filter_map(|seat| seat.program()) {
            stop(&program);
        }
        self.state.is_closed = true;
    }
}

/// Whether the end of a program is recorded.
#[derive(Debug)]
pub(crate) struct Over(watch::Sender<bool>);

impl Default for Over {
    fn default() -> Self {
        Self(watch::Sender::new(false))
    }
}

impl Over {
    pub(crate) fn set(&self) {
        self.0.send_replace(true);
    }

    pub(crate) async fn wait(&self) {
        let mut over = self.0.subscribe();
        let _ = over.wait_for(|&yes| yes).await;
    }
}

// A holder that panics leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
