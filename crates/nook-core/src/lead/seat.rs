//! The leads of all projects and groups, as far as this daemon has had something to do with them.
//!
//! What starts, ends, or looks after a lead holds its [`Seat::alone`] meanwhile, which can take long.
//! The locks of this file are held only for a moment, so no lead waits for another one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::{OwnedMutexGuard, watch};
use tokio::task::JoinSet;

use super::decide::InTurn;
use super::key::LeadKey;
use super::program::Program;
use super::wake::Wakes;
use crate::Error;
use crate::project::ProjectName;

/// How long a program goes on after the last client has left it.
const IDLE_LIMIT: Duration = Duration::from_mins(10);

/// How long a lead waits with a message until all its copies are up to date. Its hook gives up a while
/// after that, and the lead would hear nothing then.
const MESSAGE_LIMIT: Duration = Duration::from_secs(45);

/// Held by whoever starts, ends, or looks after one lead, or changes its record or its copies.
pub(crate) type Alone = OwnedMutexGuard<()>;

/// One lead.
#[derive(Debug, Default)]
pub(crate) struct Seat {
    alone: Arc<tokio::sync::Mutex<()>>,
    program: Mutex<Option<Arc<Program>>>,
    /// The projects that have left its group since the last look, also if they are back.
    gone: Mutex<Vec<ProjectName>>,
}

impl Seat {
    /// Takes in that these projects have left its group.
    pub(crate) fn lost(&self, projects: impl IntoIterator<Item = ProjectName>) {
        lock(&self.gone).extend(projects);
    }

    /// The projects that have left its group and whose conversation is not over yet, if there is one.
    pub(crate) fn gone(&self) -> Vec<ProjectName> {
        lock(&self.gone).clone()
    }

    /// Takes in that no conversation knows those anymore that [`gone`](Self::gone) had. One that has
    /// left since stays.
    pub(crate) fn forget_gone(&self, had: &[ProjectName]) {
        lock(&self.gone).drain(..had.len());
    }

    /// Waits until nobody else has something to do with the lead.
    pub(crate) async fn alone(&self) -> Alone {
        Arc::clone(&self.alone).lock_owned().await
    }

    /// The same if nobody else has something to do with it now.
    pub(crate) fn try_alone(&self) -> Option<Alone> {
        Arc::clone(&self.alone).try_lock_owned().ok()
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
    seats: HashMap<LeadKey, Arc<Seat>>,
    /// What looks after the leads. A program that waits does not keep the daemon from ending, but the
    /// end waits until its copies were looked at.
    runners: JoinSet<()>,
    is_closed: bool,
    idle_limit: Duration,
    message_limit: Duration,
    changed: watch::Sender<()>,
    /// Those that wait for the repository of a project that did not answer in time.
    hanging: HashMap<ProjectName, JoinHandle<()>>,
    wakes: Arc<Wakes>,
}

impl Default for Leads {
    fn default() -> Self {
        Self(Mutex::new(State {
            seats: HashMap::new(),
            runners: JoinSet::new(),
            is_closed: false,
            idle_limit: IDLE_LIMIT,
            message_limit: MESSAGE_LIMIT,
            changed: watch::Sender::new(()),
            hanging: HashMap::new(),
            wakes: Arc::default(),
        }))
    }
}

impl Leads {
    /// The seat of `lead`.
    pub(crate) fn seat(&self, lead: &LeadKey) -> Arc<Seat> {
        let mut state = lock(&self.0);
        Arc::clone(state.seats.entry(lead.clone()).or_default())
    }

    /// The leads that this daemon has had something to do with.
    pub(crate) fn known(&self) -> BTreeSet<LeadKey> {
        lock(&self.0).seats.keys().cloned().collect()
    }

    /// The lead that has the hook secret `secret`, its seat, and its program.
    pub(crate) fn with_secret(&self, secret: &str) -> Option<(LeadKey, Arc<Seat>, Arc<Program>)> {
        let state = lock(&self.0);
        state.seats.iter().find_map(|(lead, seat)| {
            let program = seat.program().filter(|it| it.secret == secret)?;
            Some((lead.clone(), Arc::clone(seat), program))
        })
    }

    /// The programs that run, each with its lead.
    pub(crate) fn programs(&self) -> BTreeMap<LeadKey, Arc<Program>> {
        let state = lock(&self.0);
        let programs =
            { state.seats.iter() }.filter_map(|(lead, seat)| Some((lead.clone(), seat.program()?)));
        programs.collect()
    }

    /// What is known of those that work by themselves.
    pub(crate) fn wakes(&self) -> Arc<Wakes> {
        Arc::clone(&lock(&self.0).wakes)
    }

    /// Hears each time that a program has started or is over, or that a conversation was cleared.
    pub(crate) fn follow(&self) -> watch::Receiver<()> {
        lock(&self.0).changed.subscribe()
    }

    /// Tells that to everybody who follows it.
    pub(crate) fn tell(&self) {
        lock(&self.0).changed.send_replace(());
    }

    /// Takes in that `reader` waits for the repository of `project`, which does not answer.
    pub(crate) fn note_hang(&self, project: ProjectName, reader: JoinHandle<()>) {
        lock(&self.0).hanging.insert(project, reader);
    }

    /// Whether that one still waits, so that another one would only wait too.
    pub(crate) fn hangs(&self, project: &ProjectName) -> bool {
        let state = lock(&self.0);
        let reader = state.hanging.get(project);
        reader.is_some_and(|reader| !reader.is_finished())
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

    /// How long a lead waits with a message until all its copies are up to date.
    pub(crate) fn message_limit(&self) -> Duration {
        lock(&self.0).message_limit
    }

    #[cfg(test)]
    pub(crate) fn set_message_limit(&self, limit: Duration) {
        lock(&self.0).message_limit = limit;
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
