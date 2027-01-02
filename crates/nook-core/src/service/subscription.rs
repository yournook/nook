//! A [`Subscription`] is a cursor into the event store of a project. After every commit the store
//! signals a channel, and the subscription reads the events after its cursor. Nothing is buffered
//! for a client, so a slow one holds up only itself, and can neither miss an event nor get one
//! twice.
//!
//! The order: the tasks as of a sequence number, or nothing if the client resumes; then every event
//! after that number; and the slots after each of these steps that changed them, but not before the
//! client has every event that there is. Whether the project is stopped, whether its automatic
//! retries are, how far its issues are read, how far its base branch is behind GitHub, whether its
//! queued tasks wait for room, and which terminals are open come after the first of these, in this
//! order, and again whenever they change.
//!
//! The merged tasks that could not be closed come after these, and later before the events. The
//! daemon knows of a try that failed before it records the merge, so a client never shows a task
//! that needs a person only until the next try. The tasks that Nook could not merge by itself come
//! last.
//!
//! What the agents and the gates do is not in the store ([`crate::records::activity`]). The
//! subscription looks at it every [`INTERVAL`], and hands out what is new before the slots. So with
//! the first slots, a client that resumes knows all that a snapshot would have told it.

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
use crate::service::scheduler::{Held, Scheduler, Unclosed, Unmerged};

pub use nook_protocol::subscription::*;

const BATCH: usize = 100;

#[derive(Debug)]
pub struct Subscription {
    scheduler: Scheduler,
    project: ProjectName,
    recorded: watch::Receiver<()>,
    /// The number of the last event handed out. `None` while the tasks have not been.
    after: Option<u64>,
    slots: Option<Slots>,
    stop: Option<Box<Response>>,
    base: Option<Box<Response>>,
    base_changes: watch::Receiver<()>,
    issues: Option<Box<Response>>,
    held: watch::Receiver<Held>,
    no_room: Option<Box<Response>>,
    unclosed: watch::Receiver<Unclosed>,
    not_closed: Option<Box<Response>>,
    terminals: Option<Box<Response>>,
    terminal_changes: watch::Receiver<()>,
    unmerged: watch::Receiver<Unmerged>,
    not_merged: Option<Box<Response>>,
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
            base_changes: scheduler.base_changes(),
            terminal_changes: scheduler.terminal_changes(),
            unmerged: scheduler.unmerged(),
            scheduler,
            project,
            recorded,
            after,
            slots: None,
            stop: None,
            base: None,
            issues: None,
            no_room: None,
            not_closed: None,
            terminals: None,
            not_merged: None,
            activities: BTreeMap::new(),
        }
    }

    /// The messages are never empty. If this fails, the client can resume after the last event it
    /// received.
    pub(crate) async fn next(&mut self) -> Result<Vec<Response>, Error> {
        loop {
            // This is before anything is read, so that a later commit wakes the wait below.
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
            self.base_changes.borrow_and_update();
            let base = self.scheduler.base_status(&self.project).await;
            self.terminal_changes.borrow_and_update();
            let terminals = self.scheduler.open_terminals(&self.project);
            let no_room = { self.held.borrow_and_update() }
                .of_queued(&self.project)
                .map(Hold::no_room);
            for (message, last) in [
                (Response::ProjectStop { stop }, &mut self.stop),
                (Response::IssueSync { issues }, &mut self.issues),
                (Response::ProjectBase { base }, &mut self.base),
                (Response::NoRoom { no_room }, &mut self.no_room),
                (Response::OpenTerminals(terminals), &mut self.terminals),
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
            let tasks = self.unmerged.borrow_and_update().of(&self.project);
            let message = Response::TasksNotMerged { tasks };
            if self.not_merged.as_deref() != Some(&message) {
                self.not_merged = Some(Box::new(message.clone()));
                messages.push(message);
            }
            if !messages.is_empty() {
                return Ok(messages);
            }
            self.wait().await;
        }
    }

    async fn wait(&mut self) {
        let news = async {
            let changed = tokio::select! {
                recorded = self.recorded.changed() => recorded,
                held = self.held.changed() => held,
                tried = self.unclosed.changed() => tried,
                moved = self.base_changes.changed() => moved,
                opened = self.terminal_changes.changed() => opened,
                tried = self.unmerged.changed() => tried,
            };
            changed.expect("the scheduler keeps the senders");
        };
        if self.scheduler.runs_a_task(&self.project) {
            // Looks again then, also if nothing was recorded.
            let _ = timeout(INTERVAL, news).await;
        } else {
            let base = match self.base.as_deref() {
                Some(Response::ProjectBase { base }) => base.as_ref(),
                _ => None,
            };
            tokio::select! {
                () = news => {}
                () = self.scheduler.until_base_moves(&self.project, base) => {}
            }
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
