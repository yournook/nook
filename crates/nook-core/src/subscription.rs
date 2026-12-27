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
//! that changed them. Whether the project is stopped, how far its issues are read, and whether
//! its queued tasks wait for room come after the first slots, in this order, and again whenever
//! they change. The events are handed out in batches, so that a client that is far behind
//! catches up without the daemon reading everything at once.
//!
//! What its worktrees take on the disk, as far as the daemon knows it, comes in a message of its own
//! once all of that is handed out, and again whenever it changes. Adding it up takes longer in a
//! project with many tasks, so nothing else waits for it.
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
use crate::disk_use::WorktreesDisk;
use crate::hold::Hold;
use crate::issue::known::IssueSync;
use crate::project::ProjectName;
use crate::protocol::{NoRoom, Response, Snapshot, TaskActivity};
use crate::scheduler::{Held, Measures, Scheduler, moves_worktree};
use crate::stop::Stop;
use crate::store::EventStore;
use crate::task::fold::fold;
use crate::task::{Task, TaskId, TaskState};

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
    issues: Option<IssueSync>,
    no_room: Option<Box<NoRoom>>,
    disk: Option<WorktreesDisk>,
}

impl LiveTasks {
    /// Takes in the next message of a subscription. A snapshot replaces the
    /// tasks, an event or an activity changes one, and `slots`, `project_stop`,
    /// `issue_sync`, `no_room`, and `worktrees_disk` replace what they are about. Any other message
    /// is ignored.
    pub fn apply(&mut self, message: Response) {
        match message {
            Response::Snapshot(Snapshot { tasks, .. }) => {
                self.tasks = tasks.into_iter().map(|task| (task.id, task)).collect();
            }
            Response::Event(recorded) => fold(&mut self.tasks, &recorded),
            Response::Slots(slots) => self.slots = Some(slots),
            Response::ProjectStop { stop } => self.stop = stop,
            Response::IssueSync { issues } => self.issues = issues,
            Response::Activity(TaskActivity { task, activity }) => {
                if let Some(task) = self.tasks.get_mut(&task) {
                    task.tell(Some(activity));
                }
            }
            Response::NoRoom { no_room } => self.no_room = no_room.map(Box::new),
            Response::WorktreesDisk(disk) => self.disk = Some(disk),
            _ => {}
        }
        // A conversation waits for no room.
        for task in self.tasks.values_mut() {
            let waits = task.state == TaskState::Queued && !task.talks;
            task.no_room = self.no_room.clone().filter(|_| waits);
        }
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
    /// The same about how far the issues are read.
    issues: Option<Box<Response>>,
    /// The projects whose queued tasks wait for room.
    held: watch::Receiver<Held>,
    /// The same as `stop` about whether this one is among them.
    no_room: Option<Box<Response>>,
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
            measures: scheduler.measures(),
            scheduler,
            project,
            recorded,
            after,
            slots: None,
            stop: None,
            issues: None,
            no_room: None,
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
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};
    use strum::VariantArray as _;

    use nook_test_support::TempHome;
    use proptest::prelude::*;
    use proptest::sample::select;

    use super::{LiveTasks, Slots};
    use crate::activity::Activity;
    use crate::event::{
        AgentNote, CheckOutcome, CheckResult, CheckStarted, CheckWaiting, CommitRecorded, Decider,
        Decision, DiffSummary, Event, FileChange, OtherTask, PullRequest, PushFailed, Retry,
        StateChanged, TaskCreated, Verdict, WaitsFor,
    };
    use crate::paths::NookDir;
    use crate::protocol::{Response, TaskActivity};
    use crate::pull_request::{
        Mergeability, PullRequestState, PullRequestStatus, PullRequestUnreachable, Rules,
    };
    use crate::queue::{Priority, Reschedule};
    use crate::store::EventStore;
    use crate::task::{Task, TaskId, TaskState};

    /// What the store is asked to do. A task is named by its position among
    /// the tasks, so that every operation makes sense after the ones before.
    #[derive(Debug, Clone)]
    enum Operation {
        Create(Option<String>),
        /// With whether the user talks to the agent from then on, if the change says so.
        Move {
            task: usize,
            to: TaskState,
            interactive: Option<bool>,
        },
        /// Moves the task as a person does who decides about it.
        Decide {
            task: usize,
        },
        /// Moves the task as the end of a conversation in which nothing happened does.
        GoBack {
            task: usize,
        },
        LeaveNote {
            task: usize,
        },
        StartCheck {
            task: usize,
            number: u32,
        },
        WaitWithCheck {
            task: usize,
            number: u32,
        },
        EndCheck {
            task: usize,
            passes: bool,
        },
        Commit {
            task: usize,
        },
        Diff {
            task: usize,
            files: usize,
        },
        OpenPullRequest {
            task: usize,
            number: u64,
        },
        FailToPush {
            task: usize,
        },
        /// With whether GitHub answers.
        AskAboutPullRequest {
            task: usize,
            answers: bool,
        },
        /// Adds the dependency on another task or takes it away.
        Change {
            task: usize,
            priority: Priority,
            on: usize,
            adds: bool,
        },
    }

    fn operation() -> impl Strategy<Value = Operation> {
        prop_oneof![
            2 => proptest::option::of("[a-z ]{0,12}").prop_map(Operation::Create),
            4 => (any::<usize>(), select(TaskState::VARIANTS.to_vec()), any::<Option<bool>>())
                .prop_map(|(task, to, interactive)| Operation::Move { task, to, interactive }),
            1 => any::<usize>().prop_map(|task| Operation::Decide { task }),
            1 => any::<usize>().prop_map(|task| Operation::GoBack { task }),
            2 => any::<usize>().prop_map(|task| Operation::LeaveNote { task }),
            2 => (any::<usize>(), 1..4u32)
                .prop_map(|(task, number)| Operation::StartCheck { task, number }),
            2 => (any::<usize>(), 1..4u32)
                .prop_map(|(task, number)| Operation::WaitWithCheck { task, number }),
            2 => (any::<usize>(), any::<bool>())
                .prop_map(|(task, passes)| Operation::EndCheck { task, passes }),
            1 => any::<usize>().prop_map(|task| Operation::Commit { task }),
            1 => (any::<usize>(), 0..2usize)
                .prop_map(|(task, files)| Operation::Diff { task, files }),
            1 => (any::<usize>(), 1..4u64)
                .prop_map(|(task, number)| Operation::OpenPullRequest { task, number }),
            2 => any::<usize>().prop_map(|task| Operation::FailToPush { task }),
            2 => (any::<usize>(), any::<bool>())
                .prop_map(|(task, answers)| Operation::AskAboutPullRequest { task, answers }),
            3 => (
                any::<usize>(),
                select(vec![Priority::Low, Priority::Normal, Priority::Urgent]),
                any::<usize>(),
                any::<bool>(),
            )
                .prop_map(|(task, priority, on, adds)| Operation::Change { task, priority, on, adds }),
        ]
    }

    fn opened(number: u64) -> PullRequest {
        PullRequest {
            number,
            url: format!("https://github.com/yournook/app/pull/{number}"),
            title: "Fix it".to_owned(),
            commit: "c0ffee".to_owned(),
        }
    }

    /// Records what GitHub says about the pull request of `task`, or that it does not answer.
    fn ask(store: &mut EventStore, task: &Task, answers: bool) {
        let Some(open) = &task.pull_request else {
            return;
        };
        let event = if answers {
            Event::PullRequestObserved(Box::new(PullRequestStatus {
                state: PullRequestState::Open,
                commit: "c0ffee".to_owned(),
                base: "main".to_owned(),
                base_commit: None,
                mergeability: Mergeability::Unknown,
                checks: Vec::new(),
                reviews: Vec::new(),
                comments: Vec::new(),
                has_more: false,
                is_draft: false,
                rules: Rules::Unknown,
                checks_registered: false,
            }))
        } else {
            Event::PullRequestUnreachable(PullRequestUnreachable {
                last_answer: UNIX_EPOCH,
                detail: "no answer".to_owned(),
            })
        };
        store
            .record_about_pull_request(task.id, open, event)
            .unwrap();
    }

    fn move_to(store: &mut EventStore, id: TaskId, to: TaskState, interactive: Option<bool>) {
        let from = store.task(id).unwrap().state;
        let change = StateChanged {
            from,
            to,
            reason: format!("{from} to {to}"),
            decision: None,
            retry: interactive.map(|interactive| Retry {
                prompt: None,
                agent: "plain".to_owned(),
                interactive,
                fix: Vec::new(),
            }),
            interrupted: false,
            resumes: false,
            or_anew: false,
            conversation_gone: false,
            agent_in_doubt: false,
            back_from: None,
            more_time: Vec::new(),
            usage_limit: None,
            unused: None,
            failure: None,
            auto_retry: false,
            limit_step: None,
        };
        // Moving a closed task back may find its branch taken.
        let _ = store.change_state(id, change);
    }

    /// Brings the task back to Failed, where it came to from Verifying.
    fn go_back(store: &mut EventStore, id: TaskId) {
        let change = StateChanged {
            from: store.task(id).unwrap().state,
            to: TaskState::Failed,
            reason: "a gate failed".to_owned(),
            decision: None,
            retry: None,
            interrupted: false,
            resumes: false,
            or_anew: false,
            conversation_gone: false,
            agent_in_doubt: false,
            back_from: Some(TaskState::Verifying),
            more_time: Vec::new(),
            usage_limit: None,
            unused: None,
            failure: None,
            auto_retry: false,
            limit_step: None,
        };
        // As for any other move.
        let _ = store.change_state(id, change);
    }

    fn leave_note(store: &mut EventStore, id: TaskId) {
        let note = AgentNote {
            text: "look\nhere".to_owned(),
            is_cut: false,
            is_complete: true,
            before_sent_back: false,
        };
        store.record_note(id, note).unwrap();
    }

    fn decide(store: &mut EventStore, id: TaskId) {
        let change = StateChanged {
            from: store.task(id).unwrap().state,
            to: TaskState::Passed,
            reason: "approved".to_owned(),
            decision: Some(Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict: Verdict::Approved { reason: None },
            }),
            retry: None,
            interrupted: false,
            resumes: false,
            or_anew: false,
            conversation_gone: false,
            agent_in_doubt: false,
            back_from: None,
            more_time: Vec::new(),
            usage_limit: None,
            unused: None,
            failure: None,
            auto_retry: false,
            limit_step: None,
        };
        // As for any other move.
        let _ = store.change_state(id, change);
    }

    fn fail_to_push(store: &mut EventStore, id: TaskId) {
        let failed = PushFailed {
            commit: "c0ffee".to_owned(),
            detail: "no remote".to_owned(),
            in_update: false,
        };
        store.record_push_failed(id, failed).unwrap();
    }

    fn waiting(number: u32, project: Option<&str>) -> CheckWaiting {
        CheckWaiting {
            name: format!("check {number}"),
            number,
            total: 3,
            waits_for: WaitsFor::Task(OtherTask {
                project: project.map(|name| name.parse().unwrap()),
                task: TaskId::new(19),
            }),
        }
    }

    fn end_check(store: &mut EventStore, id: TaskId, passes: bool) {
        let result = CheckResult {
            name: "check".to_owned(),
            on_fail: crate::config::OnFail::Fail,
            outcome: if passes {
                CheckOutcome::Passed
            } else {
                CheckOutcome::Failed
            },
            exit_code: Some(i32::from(!passes)),
            duration: Duration::from_millis(5),
            commit: "c0ffee".to_owned(),
            config_commit: "ba5e".to_owned(),
            env_hash: "e1".to_owned(),
            timeout: Duration::from_secs(60),
            taken_from: None,
            went_on: false,
        };
        store.record_check(id, result).unwrap();
    }

    /// Creates a task that needs the first one, if there is one.
    fn create(store: &mut EventStore, prompt: Option<String>) {
        let first = store.tasks().unwrap().first().map(|task| task.id);
        let created = store.create_task(|id| TaskCreated {
            branch: format!("nook/{id}"),
            worktree: PathBuf::from(format!("/w/{id}")),
            state: TaskState::Queued,
            reason: "waits".to_owned(),
            prompt,
            agent: None,
            scope: Vec::new(),
            interactive: false,
            issue: None,
            title: None,
            by_label: false,
            after: first.into_iter().collect(),
            blocked_by: Vec::new(),
            priority: Priority::Urgent,
            from_file: None,
            reach: None,
        });
        created.unwrap();
    }

    fn reschedule(store: &mut EventStore, id: TaskId, priority: Priority, on: TaskId, adds: bool) {
        let (after, not_after) = if adds {
            (vec![on], Vec::new())
        } else {
            (Vec::new(), vec![on])
        };
        let change = Reschedule {
            priority: Some(priority),
            after,
            not_after,
            agent: None,
        };
        // It is refused if the task has started, or would wait for itself.
        let _ = store.reschedule(id, &change);
    }

    fn record_diff(store: &mut EventStore, id: TaskId, files: usize) {
        let file = FileChange {
            path: "a".to_owned(),
            is_new: false,
            added: Some(1),
            deleted: Some(0),
        };
        let summary = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: vec![file; files],
        };
        store.record_diff_summary(id, summary).unwrap();
    }

    fn run(store: &mut EventStore, operation: &Operation) {
        let tasks = store.tasks().unwrap();
        let pick = |task: usize| tasks.get(task % tasks.len().max(1)).map(|task| task.id);
        match operation {
            Operation::Create(prompt) => create(store, prompt.clone()),
            Operation::Move {
                task,
                to,
                interactive,
            } => {
                if let Some(id) = pick(*task) {
                    move_to(store, id, *to, *interactive);
                }
            }
            Operation::Decide { task } => {
                if let Some(id) = pick(*task) {
                    decide(store, id);
                }
            }
            Operation::GoBack { task } => {
                if let Some(id) = pick(*task) {
                    go_back(store, id);
                }
            }
            Operation::LeaveNote { task } => {
                if let Some(id) = pick(*task) {
                    leave_note(store, id);
                }
            }
            Operation::StartCheck { task, number } => {
                if let Some(id) = pick(*task) {
                    let started = CheckStarted {
                        name: format!("check {number}"),
                        number: *number,
                        total: 3,
                    };
                    store.record_check_started(id, started).unwrap();
                }
            }
            Operation::WaitWithCheck { task, number } => {
                if let Some(id) = pick(*task) {
                    store
                        .record_check_waiting(id, waiting(*number, None))
                        .unwrap();
                }
            }
            Operation::EndCheck { task, passes } => {
                if let Some(id) = pick(*task) {
                    end_check(store, id, *passes);
                }
            }
            Operation::Commit { task } => {
                if let Some(id) = pick(*task) {
                    let commit = CommitRecorded {
                        commit: "c0ffee".to_owned(),
                        created: true,
                    };
                    store.record_commit(id, commit).unwrap();
                }
            }
            Operation::Diff { task, files } => {
                if let Some(id) = pick(*task) {
                    record_diff(store, id, *files);
                }
            }
            Operation::OpenPullRequest { task, number } => {
                if let Some(id) = pick(*task) {
                    store.record_pull_request(id, opened(*number)).unwrap();
                }
            }
            Operation::FailToPush { task } => {
                if let Some(id) = pick(*task) {
                    fail_to_push(store, id);
                }
            }
            Operation::AskAboutPullRequest { task, answers } => {
                let task = tasks.get(task % tasks.len().max(1));
                if let Some(task) = task {
                    ask(store, task, *answers);
                }
            }
            Operation::Change {
                task,
                priority,
                on,
                adds,
            } => {
                if let (Some(id), Some(on)) = (pick(*task), pick(*on)) {
                    reschedule(store, id, *priority, on, *adds);
                }
            }
        }
    }

    /// A client that follows the store, over the wire.
    struct Client {
        live: LiveTasks,
        after: u64,
    }

    impl Client {
        fn connect(store: &EventStore) -> Self {
            let snapshot = store.snapshot().unwrap();
            let after = snapshot.seq;
            let mut client = Self {
                live: LiveTasks::default(),
                after,
            };
            client.receive(&Response::Snapshot(snapshot));
            client
        }

        /// Gets what was recorded since it last did, as after a connection that was lost.
        fn catch_up(&mut self, store: &EventStore) {
            for recorded in store.events_after(self.after, usize::MAX >> 1).unwrap() {
                self.after = recorded.seq;
                self.receive(&Response::Event(Box::new(recorded)));
            }
        }

        fn receive(&mut self, message: &Response) {
            let line = serde_json::to_string(message).unwrap();
            self.live.apply(serde_json::from_str(&line).unwrap());
        }

        fn tasks(&self) -> Vec<Task> {
            self.live.tasks().cloned().collect()
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        #[test]
        fn every_client_ends_with_the_tasks_of_the_store_whenever_it_connects(
            operations in prop::collection::vec(operation(), 0..40),
            lost in any::<prop::sample::Index>(),
            late in any::<prop::sample::Index>(),
        ) {
            let home = TempHome::new();
            let nook = NookDir::new(home.nook_dir());
            let project = "app".parse().unwrap();
            let mut store = EventStore::open(&nook, &project).unwrap();
            let lost = lost.index(operations.len() + 1);
            let late = late.index(operations.len() + 1);
            let mut always = Client::connect(&store);
            let mut reconnects = Client::connect(&store);
            let mut connects_late = (late == 0).then(|| Client::connect(&store));
            for (done, operation) in (1..).zip(&operations) {
                run(&mut store, operation);
                always.catch_up(&store);
                if done <= lost {
                    reconnects.catch_up(&store);
                }
                if done == late {
                    connects_late = Some(Client::connect(&store));
                }
            }
            reconnects.catch_up(&store);
            let mut connects_late = connects_late.expect("it connects after one of them");
            connects_late.catch_up(&store);

            // Another store reads every event again.
            let tasks = EventStore::open(&nook, &project).unwrap().tasks().unwrap();
            prop_assert_eq!(&store.tasks().unwrap(), &tasks);
            prop_assert_eq!(&always.tasks(), &tasks);
            prop_assert_eq!(&reconnects.tasks(), &tasks);
            prop_assert_eq!(&connects_late.tasks(), &tasks);
        }
    }

    #[test]
    fn a_task_has_the_first_line_of_its_note_until_a_person_decides() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let mut live = LiveTasks::default();
        let mut seq = 0;
        let mut note_after = |operation| {
            run(&mut store, &operation);
            for recorded in store.events_after(seq, usize::MAX >> 1).unwrap() {
                seq = recorded.seq;
                live.apply(Response::Event(Box::new(recorded)));
            }
            live.tasks().next().unwrap().note.clone()
        };
        let look = Some("look".to_owned());
        let failed = Operation::Move {
            task: 0,
            to: TaskState::Failed,
            interactive: None,
        };

        assert_eq!(note_after(Operation::Create(None)), None);
        assert_eq!(note_after(Operation::LeaveNote { task: 0 }), look);
        assert_eq!(note_after(failed), look);
        assert_eq!(note_after(Operation::Decide { task: 0 }), None);
    }

    #[test]
    fn an_event_that_starts_a_run_counts_also_if_nothing_happens_in_it() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let mut live = LiveTasks::default();
        let mut seq = 0;
        let mut runs_after = |operation| {
            run(&mut store, &operation);
            for recorded in store.events_after(seq, usize::MAX >> 1).unwrap() {
                seq = recorded.seq;
                live.apply(Response::Event(Box::new(recorded)));
            }
            live.tasks().next().unwrap().runs
        };
        let to = |to| Operation::Move {
            task: 0,
            to,
            interactive: None,
        };

        assert_eq!(runs_after(Operation::Create(None)), 1);
        assert_eq!(runs_after(to(TaskState::Verifying)), 1);
        assert_eq!(runs_after(to(TaskState::Failed)), 1);
        // A retry that waits is a run already, and still the same one when it starts.
        assert_eq!(runs_after(to(TaskState::Queued)), 2);
        assert_eq!(runs_after(to(TaskState::Preparing)), 2);
        assert_eq!(runs_after(to(TaskState::Failed)), 2);
        // A conversation in which nothing happened.
        assert_eq!(runs_after(to(TaskState::Running)), 3);
        assert_eq!(runs_after(Operation::GoBack { task: 0 }), 3);
        assert_eq!(runs_after(to(TaskState::Dropped)), 3);
    }

    #[test]
    fn a_check_that_did_not_pass_counts_until_the_checks_begin_again() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let mut passed_after = |operation| {
            run(&mut store, &operation);
            store.snapshot().unwrap().tasks[0].checks_passed
        };
        let to = |to| Operation::Move {
            task: 0,
            to,
            interactive: None,
        };
        let end = |passes| Operation::EndCheck { task: 0, passes };

        assert_eq!(passed_after(Operation::Create(None)), None);
        assert_eq!(passed_after(to(TaskState::Verifying)), None);
        assert_eq!(passed_after(end(true)), Some(true));
        assert_eq!(passed_after(end(false)), Some(false));
        assert_eq!(passed_after(end(true)), Some(false));
        assert_eq!(passed_after(to(TaskState::NeedsReview)), Some(false));
        assert_eq!(passed_after(Operation::Decide { task: 0 }), Some(false));
        // A conversation in which nothing happened has no checks of its own.
        assert_eq!(passed_after(to(TaskState::Running)), Some(false));
        assert_eq!(passed_after(Operation::GoBack { task: 0 }), Some(false));
        assert_eq!(passed_after(to(TaskState::Verifying)), None);
        assert_eq!(passed_after(end(true)), Some(true));
    }

    #[test]
    fn a_check_waits_until_it_starts_or_the_task_is_in_another_state() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        run(&mut store, &Operation::Create(None));
        let mut checks_after = |operation| {
            run(&mut store, &operation);
            let task = store.tasks().unwrap().remove(0);
            let waits = task.waiting_check.map(|waiting| waiting.to_string());
            (waits, task.running_check.map(|running| running.name))
        };
        let wait = |number| Operation::WaitWithCheck { task: 0, number };
        let waits = |number| (Some(format!("check {number} waits for task 19")), None);

        assert_eq!(checks_after(wait(1)), waits(1));
        let start = Operation::StartCheck { task: 0, number: 1 };
        assert_eq!(checks_after(start), (None, Some("check 1".to_owned())));
        let end = Operation::EndCheck {
            task: 0,
            passes: true,
        };
        assert_eq!(checks_after(end), (None, None));
        assert_eq!(checks_after(wait(2)), waits(2));
        let stop = Operation::Move {
            task: 0,
            to: TaskState::Error,
            interactive: None,
        };
        assert_eq!(checks_after(stop), (None, None));

        assert_eq!(
            waiting(1, Some("web")).to_string(),
            "check 1 waits for task 19 of web"
        );
    }

    #[test]
    fn an_activity_holds_until_the_task_or_its_check_goes_on() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let mut live = LiveTasks::default();
        let id = TaskId::new(1).unwrap();
        let mut seq = 0;
        // Whether there is an activity before and after the client is told one.
        let mut after = |operation| {
            run(&mut store, &operation);
            for recorded in store.events_after(seq, usize::MAX >> 1).unwrap() {
                seq = recorded.seq;
                live.apply(Response::Event(Box::new(recorded)));
            }
            let is_told = |live: &LiveTasks| {
                let task = live.task(id).unwrap();
                assert_eq!(task.waits_for_user(), task.activity.is_some());
                task.activity.is_some()
            };
            let before = is_told(&live);
            live.apply(Response::Activity(TaskActivity {
                task: id,
                activity: Activity {
                    last_output: None,
                    last_operation: None,
                    waits_for_user: true,
                },
            }));
            (before, is_told(&live))
        };
        let to = |to| Operation::Move {
            task: 0,
            to,
            interactive: None,
        };
        let start = |number| Operation::StartCheck { task: 0, number };

        assert_eq!(after(Operation::Create(None)), (false, false));
        assert_eq!(after(to(TaskState::Preparing)), (false, false));
        assert_eq!(after(to(TaskState::Running)), (false, true));
        assert_eq!(after(Operation::Commit { task: 0 }), (true, true));
        assert_eq!(after(to(TaskState::Verifying)), (false, false));
        assert_eq!(after(start(1)), (false, true));
        assert_eq!(after(start(2)), (false, true));
        let end = Operation::EndCheck {
            task: 0,
            passes: true,
        };
        assert_eq!(after(end), (false, false));
        assert_eq!(after(to(TaskState::Failed)), (false, false));
    }

    #[test]
    fn slots_are_replaced_and_other_messages_are_ignored() {
        let mut live = LiveTasks::default();
        assert_eq!(live.slots(), None);
        let slots = |used| Slots {
            max_parallel: std::num::NonZeroUsize::new(2),
            used,
        };

        live.apply(Response::Slots(slots(1)));
        live.apply(Response::Slots(slots(2)));
        live.apply(Response::Pong);

        assert_eq!(live.slots(), Some(slots(2)));
        assert_eq!(live.tasks().count(), 0);
    }
}
