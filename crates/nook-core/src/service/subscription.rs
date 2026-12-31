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
//! that changed them, but not before the client has every event that there is. Whether the project
//! is stopped, whether its automatic retries are, how far its issues are read, and whether its
//! queued tasks wait for room come after the first of these, in this order, and again whenever they
//! change. The events are handed out in batches, so that a client that is far behind catches up
//! without the daemon reading everything at once.
//!
//! The merged tasks that could not be closed come after these, and later before the events. The
//! daemon knows of a try that failed before it records the merge, so a client never
//! shows a task that needs a person only until the next try.
//!
//! What the agents and the gates do is not in the store ([`crate::records::activity`]). While a
//! task of the project is active, the subscription looks at it every [`INTERVAL`], and
//! hands out what is new before the slots. So with the first slots, a client that resumes knows
//! all that a snapshot would have told it.

use std::collections::BTreeMap;

use tokio::sync::watch;
use tokio::time::timeout;

use crate::Error;
use crate::records::activity::{Activity, INTERVAL};
use crate::records::hold::Hold;
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::repository::project::ProjectName;
use crate::service::protocol::{Response, TaskActivity};
use crate::service::scheduler::{Held, Scheduler, Unclosed};

pub use nook_protocol::subscription::*;

/// The most events that one batch holds.
const BATCH: usize = 100;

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
    /// The same about how far the issues are read.
    issues: Option<Box<Response>>,
    /// The projects whose queued tasks wait for room.
    held: watch::Receiver<Held>,
    /// The same as `stop` about whether this one is among them.
    no_room: Option<Box<Response>>,
    /// The merged tasks that could not be closed, in every project.
    unclosed: watch::Receiver<Unclosed>,
    /// The same as `stop` about those of this one.
    not_closed: Option<Box<Response>>,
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
            unclosed: scheduler.unclosed(),
            scheduler,
            project,
            recorded,
            after,
            slots: None,
            stop: None,
            issues: None,
            no_room: None,
            not_closed: None,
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
                    }
                    events
                        .into_iter()
                        .map(|recorded| Response::Event(Box::new(recorded)))
                        .collect()
                }
            };
            let has_events = matches!(messages.first(), Some(Response::Event(_)));
            let is_behind = has_events && messages.len() == BATCH;
            let activities = self.scheduler.activities(&self.project).await;
            for (&task, &activity) in &activities {
                if self.activities.get(&task) != Some(&activity) {
                    messages.push(Response::Activity(TaskActivity { task, activity }));
                }
            }
            self.activities = activities;
            if is_behind {
                self.slots = None;
            } else if has_events || self.slots.is_none() {
                let slots = self.current_slots().await?;
                if self.slots != Some(slots) {
                    self.slots = Some(slots);
                    messages.push(Response::Slots(slots));
                }
            }
            let (stop, issues) = self
                .scheduler
                .with_store(&self.project, |store| {
                    Ok((store.stop()?, store.issue_sync()?))
                })
                .await?;
            let no_room = { self.held.borrow_and_update() }
                .of_queued(&self.project)
                .map(Hold::no_room);
            for (message, last) in [
                (Response::ProjectStop { stop }, &mut self.stop),
                (Response::IssueSync { issues }, &mut self.issues),
                (Response::NoRoom { no_room }, &mut self.no_room),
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
                messages.insert(if has_events { 0 } else { messages.len() }, message);
            }
            if !messages.is_empty() {
                return Ok(messages);
            }
            self.wait().await;
        }
    }

    /// Waits until something may be new.
    async fn wait(&mut self) {
        let news = async {
            let changed = tokio::select! {
                recorded = self.recorded.changed() => recorded,
                held = self.held.changed() => held,
                tried = self.unclosed.changed() => tried,
            };
            changed.expect("the scheduler keeps the senders");
        };
        if self.scheduler.runs_a_task(&self.project) {
            // Looks again then, also if nothing was recorded.
            let _ = timeout(INTERVAL, news).await;
        } else {
            news.await;
        }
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
