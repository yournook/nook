//! Following the events of one project.
//!
//! A [`Subscription`] is a cursor into the event store of a project: the
//! sequence number of the last event that was handed out. The store is the
//! only source. After every commit it signals a channel, and the subscription
//! then reads the events after its cursor. Nothing is buffered for a client,
//! so a client that reads slowly holds up its own connection and nothing else,
//! and it can neither miss an event nor get one twice.
//!
//! A subscription yields messages in this order: the tasks as of a sequence
//! number, or nothing if the client resumes after an event it saw; then every
//! event after that number, in order; and the slots after each of these steps
//! that changed them. Whether the project is stopped, whether its automatic retries are, how far
//! its issues are read, whether its queued tasks wait for room, and what keeps the rules about
//! closed pull requests from deciding come after the first slots, in this order, and again whenever
//! they change. The events are handed out in batches, so that a client that is far behind catches
//! up without the daemon reading everything at once.
//!
//! The merged tasks that could not be closed come after these, and later before the events. The
//! daemon knows of a try that failed before it records the merge, so a client never
//! shows a task that needs a person only until the next try.
//!
//! What its worktrees take on the disk, as far as the daemon knows it, comes in a message of its own
//! once all of that is handed out, and again whenever it changes. Adding it up takes longer in a
//! project with many tasks, so nothing else waits for it.
//!
//! What was found about conflicts between the tasks comes last of the messages at the start, also if
//! nobody has looked yet, and again whenever somebody has looked.
//!
//! What the agents and the gates do is not in the store ([`crate::activity`]). While a
//! task of the project is active, the subscription looks at it every [`INTERVAL`], and
//! hands out what is new after everything else.

pub(crate) mod protocol;

use std::collections::BTreeMap;
use std::future::pending;
use std::num::NonZeroUsize;
use std::panic::resume_unwind;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::timeout;

use crate::Error;
use crate::activity::{Activity, INTERVAL};
use crate::conflicts::FoundConflicts;
use crate::disk_use::WorktreesDisk;
use crate::hold::Hold;
use crate::issue::known::IssueSync;
use crate::project::ProjectName;
use crate::protocol::{NoRoom, Response, Snapshot, TaskActivity};
use crate::retry_stop::RetryStop;
use crate::scheduler::conflicts::AllFound;
use crate::scheduler::{Held, Measures, PutOffs, Scheduler, Unclosed, moves_worktree};
use crate::stop::Stop;
use crate::store::EventStore;
use crate::task::fold::fold;
use crate::task::{NotClosed, Task, TaskId, TaskState};

/// The most events that one batch holds.
const BATCH: usize = 100;

/// How many slots a project has and how many are in use, in a subscription.
///
/// `used` is counted when the message is made. It can be ahead of the events
/// that the client has received, which then show the same tasks starting or
/// ending. A new `max_parallel` in a `nook.toml` shows with the
/// next event, because nothing else makes the subscription read the files again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slots {
    /// The limit from the settings of the project, or `None` if they could not be
    /// read.
    pub max_parallel: Option<NonZeroUsize>,
    /// The number of tasks that are Preparing, Running, or Verifying, without the
    /// conversations.
    pub used: u32,
}

/// What a client that follows a project knows: its tasks, its slots, whether it is stopped,
/// how far its issues are read, and what its worktrees take on the disk, kept up to date from the
/// messages of a [`Subscription`].
///
/// It takes in an event as the event store does, so that after a snapshot and the events
/// that follow, both know the same tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveTasks {
    tasks: BTreeMap<TaskId, Task>,
    slots: Option<Slots>,
    stop: Option<Stop>,
    retry_stop: Option<RetryStop>,
    issues: Option<IssueSync>,
    no_room: Option<Box<NoRoom>>,
    put_off: BTreeMap<TaskId, String>,
    /// Each with the event of the state that the task had.
    not_closed: BTreeMap<TaskId, (u64, NotClosed)>,
    disk: Option<WorktreesDisk>,
    conflicts: Option<FoundConflicts>,
}

impl LiveTasks {
    /// Takes in the next message of a subscription. A snapshot replaces the
    /// tasks, an event or an activity changes one, and `slots`, `project_stop`,
    /// `retry_stop`, `issue_sync`, `no_room`, `rules_put_off`, `tasks_not_closed`,
    /// `worktrees_disk`, and `conflicts` replace what they are about. Any other message is ignored.
    pub fn apply(&mut self, message: Response) {
        match message {
            Response::Snapshot(Snapshot { tasks, .. }) => {
                self.tasks = tasks.into_iter().map(|task| (task.id, task)).collect();
            }
            Response::Event(recorded) => fold(&mut self.tasks, &recorded),
            Response::Slots(slots) => self.slots = Some(slots),
            Response::ProjectStop { stop } => self.stop = stop,
            Response::RetryStop { stop } => self.retry_stop = stop,
            Response::IssueSync { issues } => self.issues = issues,
            Response::Activity(TaskActivity { task, activity }) => {
                if let Some(task) = self.tasks.get_mut(&task) {
                    task.tell(Some(activity));
                }
            }
            Response::NoRoom { no_room } => self.no_room = no_room.map(Box::new),
            Response::RulesPutOff { tasks } => {
                let tasks = tasks.into_iter();
                self.put_off = tasks.map(|put_off| (put_off.task, put_off.why)).collect();
            }
            Response::TasksNotClosed { tasks } => {
                let tasks = tasks.into_iter();
                let tasks = tasks.map(|it| (it.task, (it.state_event, NotClosed::from(it.why))));
                self.not_closed = tasks.collect();
            }
            Response::WorktreesDisk(disk) => self.disk = Some(disk),
            Response::Conflicts(found) => self.conflicts = Some(found),
            _ => {}
        }
        let hold = self.hold_of_queue();
        let mut conflicts =
            { self.conflicts.as_ref() }.map_or_default(|found| found.of_all(&self.tasks));
        for task in self.tasks.values_mut() {
            // One that only a person can go on with would not start without the stop either.
            let is_held_retry = self.retry_stop.is_some()
                && task.awaits_auto_retry()
                && !task.is_left_in_the_queue();
            // A conversation waits for no room, nor does a retry that would not start in it.
            let waits = task.state == TaskState::Queued && !task.talks && !is_held_retry;
            task.no_room = self.no_room.clone().filter(|_| waits);
            task.queue_hold = if is_held_retry {
                Some(Box::new(Hold::Retries))
            } else {
                hold.clone().filter(|_| waits)
            };
            // It can be from before a person decided. A conversation decides nothing.
            let put_off = self.put_off.get(&task.id);
            task.rule_put_off = put_off.filter(|_| task.closing.is_some()).cloned();
            // The task may have gone on since.
            let not_closed = self.not_closed.get(&task.id);
            let not_closed = not_closed.filter(|(state_event, _)| *state_event == task.state_event);
            task.not_closed = not_closed.map(|(_, why)| why.clone());
            task.conflicts = conflicts.remove(&task.id).map(Box::new);
        }
    }

    /// What holds back every queued task, as far as the daemon has said so.
    fn hold_of_queue(&self) -> Option<Box<Hold>> {
        if self.stop.is_some() {
            return Some(Box::new(Hold::Stopped));
        }
        let Slots { max_parallel, used } = self.slots?;
        let limit = max_parallel?;
        let is_full = usize::try_from(used).is_ok_and(|used| used >= limit.get());
        is_full.then(|| Box::new(Hold::Slots { limit }))
    }

    /// Every task, ordered by ID.
    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values()
    }

    /// The task `id`, if the project has it.
    #[must_use]
    pub fn task(&self, id: TaskId) -> Option<&Task> {
        self.tasks.get(&id)
    }

    /// The slots, once the daemon has sent them.
    #[must_use]
    pub fn slots(&self) -> Option<Slots> {
        self.slots
    }

    /// Why the project is stopped, if the daemon has said that it is.
    #[must_use]
    pub fn stop(&self) -> Option<&Stop> {
        self.stop.as_ref()
    }

    /// Why its automatic retries are stopped, if the daemon has said that they are.
    #[must_use]
    pub fn retry_stop(&self) -> Option<RetryStop> {
        self.retry_stop
    }

    /// How far the issues are read, if the daemon has said that Nook reads them.
    #[must_use]
    pub fn issues(&self) -> Option<&IssueSync> {
        self.issues.as_ref()
    }

    /// What the worktrees take on the disk, once the daemon has said it.
    #[must_use]
    pub fn disk(&self) -> Option<&WorktreesDisk> {
        self.disk.as_ref()
    }
}

/// The events of one project, from a point on. See the module documentation.
#[derive(Debug)]
pub struct Subscription {
    scheduler: Scheduler,
    project: ProjectName,
    recorded: watch::Receiver<()>,
    /// The sequence number of the last event handed out, or `None` while the
    /// tasks have not been.
    after: Option<u64>,
    /// The slots that were handed out last, or `None` while none were.
    slots: Option<Slots>,
    /// The message about the stop, or that there is none, that was handed out last. It is
    /// boxed, so that a subscription stays small.
    stop: Option<Box<Response>>,
    /// The same about the stop of the automatic retries.
    retry_stop: Option<Box<Response>>,
    /// The same about how far the issues are read.
    issues: Option<Box<Response>>,
    /// The projects whose queued tasks wait for room.
    held: watch::Receiver<Held>,
    /// The same as `stop` about whether this one is among them.
    no_room: Option<Box<Response>>,
    /// What keeps the rules about closed pull requests from deciding, in every project.
    put_offs: watch::Receiver<PutOffs>,
    /// The same as `stop` about the tasks of this one that are put off.
    rules_put_off: Option<Box<Response>>,
    /// The merged tasks that could not be closed, in every project.
    unclosed: watch::Receiver<Unclosed>,
    /// The same as `stop` about those of this one.
    not_closed: Option<Box<Response>>,
    /// What was found about conflicts between tasks, in every project.
    found: watch::Receiver<AllFound>,
    /// That of this one, as it was handed out last.
    conflicts: Option<Arc<FoundConflicts>>,
    /// What is known about the worktrees of all projects.
    measures: watch::Receiver<Measures>,
    /// Its revision for this project when the sum was asked for last, or `None` if an event since
    /// then has made that one old.
    revision: Option<u64>,
    /// The sum that was asked for. It goes on while other messages are handed out.
    adding: Option<JoinHandle<Result<Arc<WorktreesDisk>, Error>>>,
    /// The one that was handed out last.
    disk: Option<Arc<WorktreesDisk>>,
    /// The activities that the client knows.
    activities: BTreeMap<TaskId, Activity>,
}

impl Subscription {
    pub(crate) fn new(
        scheduler: Scheduler,
        project: ProjectName,
        recorded: watch::Receiver<()>,
        after: Option<u64>,
    ) -> Self {
        Self {
            held: scheduler.held(),
            put_offs: scheduler.put_offs(),
            unclosed: scheduler.unclosed(),
            found: scheduler.found_conflicts(),
            measures: scheduler.measures(),
            scheduler,
            project,
            recorded,
            after,
            slots: None,
            stop: None,
            retry_stop: None,
            issues: None,
            no_room: None,
            rules_put_off: None,
            not_closed: None,
            conflicts: None,
            revision: None,
            adding: None,
            disk: None,
            activities: BTreeMap::new(),
        }
    }

    /// The next messages, which are never empty. Waits until there are some.
    ///
    /// # Errors
    ///
    /// Returns the errors of reading the event store. The client can then
    /// resume after the last event it received.
    pub(crate) async fn next(&mut self) -> Result<Vec<Response>, Error> {
        loop {
            // Marked as seen before anything is read, so that a commit after
            // the read wakes the wait below.
            self.recorded.borrow_and_update();
            let mut messages = match self.after {
                None => {
                    let mut snapshot = self
                        .scheduler
                        .with_store(&self.project, EventStore::snapshot)
                        .await?;
                    self.after = Some(snapshot.seq);
                    self.activities = self.scheduler.activities(&self.project).await;
                    for task in &mut snapshot.tasks {
                        task.tell(self.activities.get(&task.id).copied());
                    }
                    vec![Response::Snapshot(snapshot)]
                }
                Some(after) => {
                    let events = self
                        .scheduler
                        .with_store(&self.project, move |store| store.events_after(after, BATCH))
                        .await?;
                    if let Some(last) = events.last() {
                        self.after = Some(last.seq);
                    }
                    // The client may have dropped what it knew.
                    for recorded in &events {
                        self.activities.remove(&recorded.task);
                        if moves_worktree(&recorded.event) {
                            self.revision = None;
                        }
                    }
                    events
                        .into_iter()
                        .map(|recorded| Response::Event(Box::new(recorded)))
                        .collect()
                }
            };
            if !messages.is_empty() || self.slots.is_none() {
                let slots = self.current_slots().await?;
                if self.slots != Some(slots) {
                    self.slots = Some(slots);
                    messages.push(Response::Slots(slots));
                }
            }
            let (stop, retry_stop, issues) = self
                .scheduler
                .with_store(&self.project, |store| {
                    Ok((store.stop()?, store.retry_stop()?, store.issue_sync()?))
                })
                .await?;
            let no_room = { self.held.borrow_and_update() }
                .of_queued(&self.project)
                .map(Hold::no_room);
            let tasks = self.put_offs.borrow_and_update().of(&self.project);
            for (message, last) in [
                (Response::ProjectStop { stop }, &mut self.stop),
                (
                    Response::RetryStop { stop: retry_stop },
                    &mut self.retry_stop,
                ),
                (Response::IssueSync { issues }, &mut self.issues),
                (Response::NoRoom { no_room }, &mut self.no_room),
                (Response::RulesPutOff { tasks }, &mut self.rules_put_off),
            ] {
                if last.as_deref() != Some(&message) {
                    *last = Some(Box::new(message.clone()));
                    messages.push(message);
                }
            }
            // Read after the events, so it knows at least of the tries before them.
            let tasks = self.unclosed.borrow_and_update().of(&self.project);
            let message = Response::TasksNotClosed { tasks };
            if self.not_closed.as_deref() != Some(&message) {
                self.not_closed = Some(Box::new(message.clone()));
                let has_events = matches!(messages.first(), Some(Response::Event(_)));
                messages.insert(if has_events { 0 } else { messages.len() }, message);
            }
            let found = self.found.borrow_and_update().get(&self.project).cloned();
            let found = found.unwrap_or_default();
            if self.conflicts.as_ref() != Some(&found) {
                messages.push(Response::Conflicts(FoundConflicts::clone(&found)));
                self.conflicts = Some(found);
            }
            let activities = self.scheduler.activities(&self.project).await;
            for (&task, &activity) in &activities {
                if self.activities.get(&task) != Some(&activity) {
                    messages.push(Response::Activity(TaskActivity { task, activity }));
                }
            }
            self.activities = activities;
            if !messages.is_empty() {
                return Ok(messages);
            }
            if let Some(disk) = self.wait().await? {
                return Ok(vec![disk]);
            }
        }
    }

    /// Waits until something may be new, and adds up meanwhile what the worktrees take if that is
    /// old. Returns the message about that once it is done, if it is another one than before.
    async fn wait(&mut self) -> Result<Option<Response>, Error> {
        let revision = self.measures.borrow().revision(&self.project);
        if self.adding.is_none() && self.revision != Some(revision) {
            self.revision = Some(revision);
            let (scheduler, project) = (self.scheduler.clone(), self.project.clone());
            self.adding = Some(spawn_blocking(move || scheduler.worktrees_disk(&project)));
        }
        let news = async {
            let is_new = |measures: &Measures| measures.revision(&self.project) != revision;
            let added = async {
                match &mut self.adding {
                    Some(adding) => adding.await,
                    None => pending().await,
                }
            };
            let changed = tokio::select! {
                recorded = self.recorded.changed() => recorded,
                held = self.held.changed() => held,
                put_off = self.put_offs.changed() => put_off,
                tried = self.unclosed.changed() => tried,
                looked = self.found.changed() => looked,
                measured = self.measures.wait_for(is_new) => measured.map(drop),
                added = added => return Some(added),
            };
            changed.expect("the scheduler keeps the senders");
            None
        };
        let added = if self.scheduler.runs_a_task(&self.project) {
            // Looks again then, also if nothing was recorded.
            timeout(INTERVAL, news).await.ok().flatten()
        } else {
            news.await
        };
        let Some(added) = added else {
            return Ok(None);
        };
        self.adding = None;
        let disk = added.unwrap_or_else(|error| resume_unwind(error.into_panic()))?;
        if self.disk.as_ref() == Some(&disk) {
            return Ok(None);
        }
        self.disk = Some(Arc::clone(&disk));
        Ok(Some(Response::WorktreesDisk((*disk).clone())))
    }

    async fn current_slots(&self) -> Result<Slots, Error> {
        let used = self
            .scheduler
            .with_store(&self.project, EventStore::used_slots)
            .await?;
        let max_parallel = self.scheduler.max_parallel(&self.project).await;
        Ok(Slots { max_parallel, used })
    }
}

#[cfg(test)]
mod tests;
