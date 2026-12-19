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
//! that changed them. They are handed out in batches, so that a client that is
//! far behind catches up without the daemon reading everything at once.

use std::num::NonZeroUsize;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::Error;
use crate::event::{CheckStarted, unix_millis};
use crate::project::ProjectName;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::status::TaskReport;
use crate::store::EventStore;
use crate::task::Task;

/// The most events that one batch holds.
const BATCH: usize = 100;

/// A task as a client that follows a project shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOverview {
    /// The task in short.
    #[serde(flatten)]
    pub task: TaskReport,
    /// What the agent is asked to do. `None` for a task recorded without a
    /// prompt.
    pub prompt: Option<String>,
    /// When the task entered its current state, in milliseconds since the
    /// epoch.
    #[serde(rename = "state_since_ms", with = "unix_millis")]
    pub state_since: SystemTime,
    /// The check that runs now, if one does.
    pub running_check: Option<CheckStarted>,
}

impl From<Task> for TaskOverview {
    fn from(task: Task) -> Self {
        Self {
            prompt: task.prompt.clone(),
            state_since: task.state_since,
            running_check: task.running_check.clone(),
            task: task.into(),
        }
    }
}

/// How many tasks of a project may be active and how many are.
///
/// `used` is counted when the message is made. It can be ahead of the events
/// that the client has received, which then show the same tasks becoming
/// active or ending. A new `max_parallel` that was committed shows with the
/// next event, because nothing else makes the subscription read `nook.toml`
/// again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slots {
    /// The limit from `nook.toml` on the default branch, or `None` if it
    /// could not be read.
    pub max_parallel: Option<NonZeroUsize>,
    /// The number of tasks that are Preparing, Running, or Verifying.
    pub used: u32,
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
}

impl Subscription {
    pub(crate) fn new(
        scheduler: Scheduler,
        project: ProjectName,
        recorded: watch::Receiver<()>,
        after: Option<u64>,
    ) -> Self {
        Self {
            scheduler,
            project,
            recorded,
            after,
            slots: None,
        }
    }

    /// The next messages, which are never empty. Waits until there are some.
    ///
    /// # Errors
    ///
    /// Returns the errors of reading the event store. The client can then
    /// resume after the last event it received.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub(crate) async fn next(&mut self) -> Result<Vec<Response>, Error> {
        loop {
            // Marked as seen before anything is read, so that a commit after
            // the read wakes the wait below.
            self.recorded.borrow_and_update();
            let mut messages = match self.after {
                None => {
                    let snapshot = self
                        .scheduler
                        .with_store(&self.project, EventStore::snapshot)
                        .await?;
                    self.after = Some(snapshot.seq);
                    let tasks = snapshot.tasks.into_iter().map(TaskOverview::from).collect();
                    vec![Response::Snapshot {
                        seq: snapshot.seq,
                        tasks,
                    }]
                }
                Some(after) => {
                    let events = self
                        .scheduler
                        .with_store(&self.project, move |store| store.events_after(after, BATCH))
                        .await?;
                    if let Some(last) = events.last() {
                        self.after = Some(last.seq);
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
            if !messages.is_empty() {
                return Ok(messages);
            }
            self.recorded
                .changed()
                .await
                .expect("the scheduler keeps the sender");
        }
    }

    async fn current_slots(&self) -> Result<Slots, Error> {
        let used = self
            .scheduler
            .with_store(&self.project, EventStore::active_tasks)
            .await?;
        let max_parallel = self.scheduler.max_parallel(&self.project).await;
        Ok(Slots { max_parallel, used })
    }
}
