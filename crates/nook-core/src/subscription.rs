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
//!
//! What the agents and the gates do is not in the store ([`crate::activity`]). While a
//! task of the project is active, the subscription looks at it every [`INTERVAL`], and
//! hands out what is new after everything else.

mod error;

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::time::SystemTime;

pub use error::SubscriptionError;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::timeout;

use crate::Error;
use crate::activity::{Activity, INTERVAL};
use crate::event::{
    CheckStarted, CheckWaiting, Event, PullRequest, PushFailed, RecordedEvent, StateChanged,
    unix_millis,
};
use crate::issue::Issue;
use crate::project::ProjectName;
use crate::protocol::Response;
#[cfg(doc)]
use crate::pull_request::PullRequestError;
use crate::pull_request::{self, Problem, PullRequestStatus, PullRequestUnreachable, Readiness};
use crate::scheduler::Scheduler;
use crate::status::TaskReport;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};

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
    /// Whether the user talks to the agent on a terminal.
    pub interactive: bool,
    /// When the task entered its current state, in milliseconds since the
    /// epoch.
    #[serde(rename = "state_since_ms", with = "unix_millis")]
    pub state_since: SystemTime,
    /// How many runs the task has had, as in [`crate::status::TaskDetails::runs`].
    pub runs: u32,
    /// The state before the current one, or `None` for a task that has only
    /// been created. It tells where a task that ended in an error stopped.
    pub previous_state: Option<TaskState>,
    /// The check that runs now, if one does.
    pub running_check: Option<CheckStarted>,
    /// The commit with the changes of the task, or `None` as long as there is none
    /// and if nothing changed.
    pub commit: Option<String>,
    /// The pull request that Nook opened for the task, if it did.
    pub pull_request: Option<PullRequest>,
    /// What GitHub said about the pull request last, if it was asked already.
    pub pull_request_status: Option<PullRequestStatus>,
    /// Why that is old, if GitHub does not answer anymore.
    pub pull_request_unreachable: Option<PullRequestUnreachable>,
    /// Why Nook did not push the commit on its own, if it tried and failed.
    pub push_failed: Option<PushFailed>,
    /// The issue that the user started the task from, as they read it.
    pub issue: Option<Issue>,
    /// The first line of the last note that an agent left, until a person decides about
    /// the task.
    pub note: Option<String>,
}

impl TaskOverview {
    /// The overview of `task`, whose [`current_run`](crate::event::current_run) is `runs`.
    #[must_use]
    pub fn new(task: Task, runs: u32) -> Self {
        Self {
            prompt: task.prompt.clone(),
            interactive: task.interactive,
            state_since: task.state_since,
            runs,
            previous_state: task.previous_state,
            running_check: task.running_check.clone(),
            commit: task.commit.clone(),
            pull_request: task.pull_request.clone(),
            pull_request_status: task.pull_request_status.clone(),
            pull_request_unreachable: task.pull_request_unreachable.clone(),
            push_failed: task.push_failed.clone(),
            issue: task.issue.clone(),
            note: task.note.clone(),
            task: task.into(),
        }
    }

    /// The commit that a pull request of the task lacks, as
    /// [`pull_request::commit_to_push`] decides it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`pull_request::commit_to_push`].
    pub fn commit_to_push(&self) -> Result<&str, Error> {
        pull_request::commit_to_push(
            (self.task.id, self.task.state),
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    /// What the user has to know about the commits of the pull request that Nook did not
    /// push, if it has some.
    #[must_use]
    pub fn about_other_commits(&self) -> Option<&'static str> {
        pull_request::about_other_commits(
            &self.pull_request_readiness(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    /// The pull request of the task if it can be merged now.
    ///
    /// # Errors
    ///
    /// Returns [`PullRequestError::NoOpenPullRequest`] if there is none, [`PullRequestError::OtherCommits`] if it
    /// has commits that Nook did not push, and [`PullRequestError::NotMergeable`] with the reason if it
    /// cannot be merged now.
    pub fn pull_request_to_merge(&self) -> Result<&PullRequest, Error> {
        pull_request::to_merge(
            (self.task.id, self.task.state),
            self.pull_request.as_ref(),
            &self.pull_request_readiness(),
        )
    }

    /// The pull request of the task if it can be closed without a merge.
    ///
    /// # Errors
    ///
    /// Returns [`PullRequestError::NoOpenPullRequest`] if there is none.
    pub fn pull_request_to_close(&self) -> Result<&PullRequest, Error> {
        pull_request::to_close(
            (self.task.id, self.task.state),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    /// Whether something is wrong with the task that its agent can fix: a gate, unless a
    /// person rejected the task, or its pull request. [`crate::fix`] says what.
    #[must_use]
    pub fn can_be_fixed(&self) -> bool {
        match self.task.state {
            TaskState::Failed => self.previous_state != Some(TaskState::NeedsReview),
            TaskState::Passed => {
                let problems = self.pull_request_problems();
                problems.iter().any(|problem| *problem != Problem::Merged)
            }
            _ => false,
        }
    }

    /// Why the pull request of the task needs the user, with the most important reason
    /// first. The verdict of the task is not one of them, and stays what it is.
    #[must_use]
    pub fn pull_request_problems(&self) -> Vec<Problem<'_>> {
        pull_request::problems(
            self.task.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    /// Whether the pull request of the task can be merged now, and if not, why.
    #[must_use]
    pub fn pull_request_readiness(&self) -> Readiness<'_> {
        pull_request::readiness(
            self.task.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    fn tell(&mut self, activity: Option<Activity>) {
        self.task.tell(activity, self.running_check.is_some());
    }

    fn change_state(&mut self, change: StateChanged, at: SystemTime) {
        let previous = change.previous_state();
        self.runs += u32::from(change.starts_run());
        self.interactive = change.interactive().unwrap_or(self.interactive);
        self.task.state = change.to;
        self.task.reason = change.reason;
        self.state_since = at;
        self.previous_state = Some(previous);
        self.running_check = None;
        self.task.waiting_check = None;
        self.task.activity = None;
        self.push_failed = None;
        if change.decision.is_some() {
            self.note = None;
        }
    }
}

/// How many tasks of a project may be active and how many are.
///
/// `used` is counted when the message is made. It can be ahead of the events
/// that the client has received, which then show the same tasks becoming
/// active or ending. A new `max_parallel` in a `nook.toml` shows with the
/// next event, because nothing else makes the subscription read the files again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slots {
    /// The limit from the settings of the project, or `None` if they could not be
    /// read.
    pub max_parallel: Option<NonZeroUsize>,
    /// The number of tasks that are Preparing, Running, or Verifying.
    pub used: u32,
}

/// What a client that follows a project knows: its tasks and its slots, kept
/// up to date from the messages of a [`Subscription`].
///
/// Folding an event in does what the event store does to its table of tasks, so
/// that after a snapshot and the events that follow, both hold the same tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveTasks {
    tasks: BTreeMap<TaskId, TaskOverview>,
    slots: Option<Slots>,
}

impl LiveTasks {
    /// Takes in the next message of a subscription. A snapshot replaces the
    /// tasks, an event or an activity changes one, and `slots` replaces the slots. Any
    /// other message is ignored.
    pub fn apply(&mut self, message: Response) {
        match message {
            Response::Snapshot { tasks, .. } => {
                self.tasks = tasks
                    .into_iter()
                    .map(|overview| (overview.task.id, overview))
                    .collect();
            }
            Response::Event(recorded) => self.fold(*recorded),
            Response::Slots(slots) => self.slots = Some(slots),
            Response::Activity { task, activity } => {
                if let Some(overview) = self.tasks.get_mut(&task) {
                    overview.tell(Some(activity));
                }
            }
            Response::Welcome { .. }
            | Response::Pong
            | Response::Task(_)
            | Response::InterruptRequested
            | Response::FinishRequested
            | Response::Changes { .. }
            | Response::Tasks { .. }
            | Response::TaskDetails(_)
            | Response::TaskCleaned { .. }
            | Response::OpenIssues(_)
            | Response::Issue(_)
            | Response::TaskDropped { .. }
            | Response::FixPlan(_)
            | Response::PullRequestPlan(_)
            | Response::PullRequest { .. }
            | Response::MergePlan(_)
            | Response::IssueDraft(_)
            | Response::IssueOpened { .. }
            | Response::LogsDeleted { .. }
            | Response::ProjectRemoved
            | Response::Usage(_)
            | Response::RefreshRequested
            | Response::SessionResized(_)
            | Response::SessionOutput { .. }
            | Response::SessionEnded
            | Response::Error { .. } => {}
        }
    }

    /// Every task, ordered by ID.
    pub fn tasks(&self) -> impl Iterator<Item = &TaskOverview> {
        self.tasks.values()
    }

    /// The task `id`, if the project has it.
    #[must_use]
    pub fn task(&self, id: TaskId) -> Option<&TaskOverview> {
        self.tasks.get(&id)
    }

    /// The slots, once the daemon has sent them.
    #[must_use]
    pub fn slots(&self) -> Option<Slots> {
        self.slots
    }

    /// Says which check of task `id` runs or waits now, if one does.
    fn set_check(
        &mut self,
        id: TaskId,
        running: Option<CheckStarted>,
        waiting: Option<CheckWaiting>,
    ) {
        if let Some(overview) = self.tasks.get_mut(&id) {
            overview.running_check = running;
            overview.task.waiting_check = waiting.map(Box::new);
            // It was that of the check before.
            overview.task.activity = None;
        }
    }

    fn fold(&mut self, recorded: RecordedEvent) {
        let RecordedEvent {
            task: id,
            recorded_at,
            event,
            ..
        } = recorded;
        match event {
            Event::TaskCreated(created) => {
                let overview = TaskOverview {
                    task: TaskReport {
                        id,
                        branch: created.branch,
                        state: created.state,
                        reason: created.reason,
                        waiting_check: None,
                        activity: None,
                    },
                    prompt: created.prompt,
                    interactive: created.interactive,
                    state_since: recorded_at,
                    runs: 1,
                    previous_state: None,
                    running_check: None,
                    commit: None,
                    pull_request: None,
                    pull_request_status: None,
                    pull_request_unreachable: None,
                    push_failed: None,
                    issue: created.issue,
                    note: None,
                };
                self.tasks.insert(id, overview);
            }
            Event::StateChanged(change) => {
                if let Some(overview) = self.tasks.get_mut(&id) {
                    overview.change_state(change, recorded_at);
                }
            }
            Event::NoteLeft(note) => {
                if let Some(overview) = self.tasks.get_mut(&id) {
                    overview.note = Some(note.first_line());
                }
            }
            Event::CheckStarted(started) => self.set_check(id, Some(started), None),
            Event::CheckWaiting(waiting) => self.set_check(id, None, Some(waiting)),
            Event::CheckResult(_) => self.set_check(id, None, None),
            Event::CommitRecorded(recorded) => {
                if let Some(overview) = self.tasks.get_mut(&id) {
                    overview.commit = Some(recorded.commit);
                }
            }
            Event::DiffSummaryRecorded(summary) => {
                if let Some(overview) = self.tasks.get_mut(&id)
                    && summary.files.is_empty()
                {
                    overview.commit = None;
                }
            }
            Event::PullRequestRecorded(pull_request) => {
                if let Some(overview) = self.tasks.get_mut(&id) {
                    overview.pull_request = Some(pull_request);
                    overview.pull_request_status = None;
                    overview.pull_request_unreachable = None;
                    overview.push_failed = None;
                }
            }
            Event::PullRequestObserved(status) => {
                if let Some(overview) = self.tasks.get_mut(&id) {
                    overview.pull_request_status = Some(*status);
                    overview.pull_request_unreachable = None;
                }
            }
            Event::PullRequestUnreachable(unreachable) => {
                if let Some(overview) = self.tasks.get_mut(&id) {
                    overview.pull_request_unreachable = Some(unreachable);
                }
            }
            Event::PushFailed(failed) => {
                if let Some(overview) = self.tasks.get_mut(&id) {
                    overview.push_failed = Some(failed);
                }
            }
            Event::ProcessGroupStarted(_)
            | Event::WorktreeCreated(_)
            | Event::WorktreePrepared(_)
            | Event::RefsChanged(_)
            | Event::AgentPrompted(_)
            | Event::ChecksPlanned(_)
            | Event::SignalsFound(_)
            | Event::RiskJudged(_)
            | Event::IssueOpened(_)
            | Event::ConfigRecorded(_) => {}
        }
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
            scheduler,
            project,
            recorded,
            after,
            slots: None,
            activities: BTreeMap::new(),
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
                    self.activities = self.scheduler.activities(&self.project).await;
                    let overview = |(task, runs)| {
                        let mut overview = TaskOverview::new(task, runs);
                        overview.tell(self.activities.get(&overview.task.id).copied());
                        overview
                    };
                    vec![Response::Snapshot {
                        seq: snapshot.seq,
                        tasks: snapshot.tasks.into_iter().map(overview).collect(),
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
            if !messages.is_empty() || self.slots.is_none() {
                let slots = self.current_slots().await?;
                if self.slots != Some(slots) {
                    self.slots = Some(slots);
                    messages.push(Response::Slots(slots));
                }
            }
            let activities = self.scheduler.activities(&self.project).await;
            for (&task, &activity) in &activities {
                if self.activities.get(&task) != Some(&activity) {
                    messages.push(Response::Activity { task, activity });
                }
            }
            self.activities = activities;
            if !messages.is_empty() {
                return Ok(messages);
            }
            let recorded = self.recorded.changed();
            if self.scheduler.runs_a_task(&self.project) {
                // Looks again then, also if nothing was recorded.
                let _ = timeout(INTERVAL, recorded).await;
            } else {
                recorded.await.expect("the scheduler keeps the sender");
            }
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_test_support::TempHome;
    use proptest::prelude::*;
    use proptest::sample::select;

    use super::{LiveTasks, Slots, TaskOverview};
    use crate::activity::Activity;
    use crate::event::{
        AgentNote, CheckOutcome, CheckResult, CheckStarted, CheckWaiting, CommitRecorded, Decider,
        Decision, DiffSummary, Event, FileChange, OtherTask, PullRequest, PushFailed, Retry,
        StateChanged, TaskCreated, Verdict,
    };
    use crate::paths::NookDir;
    use crate::protocol::Response;
    use crate::pull_request::{
        Mergeability, PullRequestState, PullRequestStatus, PullRequestUnreachable, Rules,
    };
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
    }

    fn operation() -> impl Strategy<Value = Operation> {
        prop_oneof![
            2 => proptest::option::of("[a-z ]{0,12}").prop_map(Operation::Create),
            4 => (any::<usize>(), select(TaskState::ALL.to_vec()), any::<Option<bool>>())
                .prop_map(|(task, to, interactive)| Operation::Move { task, to, interactive }),
            1 => any::<usize>().prop_map(|task| Operation::Decide { task }),
            1 => any::<usize>().prop_map(|task| Operation::GoBack { task }),
            2 => any::<usize>().prop_map(|task| Operation::LeaveNote { task }),
            2 => (any::<usize>(), 1..4u32)
                .prop_map(|(task, number)| Operation::StartCheck { task, number }),
            2 => (any::<usize>(), 1..4u32)
                .prop_map(|(task, number)| Operation::WaitWithCheck { task, number }),
            2 => any::<usize>().prop_map(|task| Operation::EndCheck { task }),
            1 => any::<usize>().prop_map(|task| Operation::Commit { task }),
            1 => (any::<usize>(), 0..2usize)
                .prop_map(|(task, files)| Operation::Diff { task, files }),
            1 => (any::<usize>(), 1..4u64)
                .prop_map(|(task, number)| Operation::OpenPullRequest { task, number }),
            2 => any::<usize>().prop_map(|task| Operation::FailToPush { task }),
            2 => (any::<usize>(), any::<bool>())
                .prop_map(|(task, answers)| Operation::AskAboutPullRequest { task, answers }),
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
                interactive: Some(interactive),
                fix: Vec::new(),
            }),
            interrupted: false,
            back_from: None,
            more_time: Vec::new(),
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
            back_from: Some(TaskState::Verifying),
            more_time: Vec::new(),
        };
        // As for any other move.
        let _ = store.change_state(id, change);
    }

    fn leave_note(store: &mut EventStore, id: TaskId) {
        let note = AgentNote {
            text: "look\nhere".to_owned(),
            is_cut: false,
            is_complete: true,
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
            back_from: None,
            more_time: Vec::new(),
        };
        // As for any other move.
        let _ = store.change_state(id, change);
    }

    fn fail_to_push(store: &mut EventStore, id: TaskId) {
        let failed = PushFailed {
            commit: "c0ffee".to_owned(),
            detail: "no remote".to_owned(),
        };
        store.record_push_failed(id, failed).unwrap();
    }

    fn waiting(number: u32, project: Option<&str>) -> CheckWaiting {
        CheckWaiting {
            name: format!("check {number}"),
            number,
            total: 3,
            waits_for: OtherTask {
                project: project.map(|name| name.parse().unwrap()),
                task: TaskId::new(19).unwrap(),
            },
        }
    }

    fn end_check(store: &mut EventStore, id: TaskId) {
        let result = CheckResult {
            name: "check".to_owned(),
            on_fail: crate::config::OnFail::Fail,
            outcome: CheckOutcome::Passed,
            exit_code: Some(0),
            duration: Duration::from_millis(5),
            commit: "c0ffee".to_owned(),
            config_commit: "ba5e".to_owned(),
            env_hash: "e1".to_owned(),
            timeout: None,
            taken_from: None,
        };
        store.record_check(id, result).unwrap();
    }

    fn create(store: &mut EventStore, prompt: Option<String>) {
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
        });
        created.unwrap();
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
            Operation::EndCheck { task } => {
                if let Some(id) = pick(*task) {
                    end_check(store, id);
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
                    let file = FileChange {
                        path: "a".to_owned(),
                        added: Some(1),
                        deleted: Some(0),
                    };
                    let summary = DiffSummary {
                        base_commit: "ba5e".to_owned(),
                        files: vec![file; *files],
                    };
                    store.record_diff_summary(id, summary).unwrap();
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
        }
    }

    fn snapshot_message(store: &EventStore) -> Response {
        let snapshot = store.snapshot().unwrap();
        Response::Snapshot {
            seq: snapshot.seq,
            tasks: { snapshot.tasks.into_iter() }
                .map(|(task, runs)| TaskOverview::new(task, runs))
                .collect(),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        #[test]
        fn a_snapshot_and_the_events_after_it_give_the_tasks_of_the_store(
            operations in prop::collection::vec(operation(), 0..40),
            cut in any::<prop::sample::Index>(),
        ) {
            let home = TempHome::new();
            let nook = NookDir::new(home.nook_dir());
            let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
            let cut = cut.index(operations.len() + 1);
            for operation in &operations[..cut] {
                run(&mut store, operation);
            }
            let mut live = LiveTasks::default();
            let snapshot = snapshot_message(&store);
            let Response::Snapshot { seq, .. } = snapshot else { unreachable!() };
            live.apply(snapshot);
            for operation in &operations[cut..] {
                run(&mut store, operation);
            }
            for recorded in store.events_after(seq, usize::MAX >> 1).unwrap() {
                live.apply(Response::Event(Box::new(recorded)));
            }

            let Response::Snapshot { tasks, .. } = snapshot_message(&store) else {
                unreachable!()
            };
            prop_assert_eq!(live.tasks().cloned().collect::<Vec<_>>(), tasks);
        }
    }

    #[test]
    fn a_task_has_the_first_line_of_its_note_until_a_person_decides() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let mut live = LiveTasks::default();
        live.apply(snapshot_message(&store));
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
        assert_eq!(checks_after(Operation::EndCheck { task: 0 }), (None, None));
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
                let task = &live.task(id).unwrap().task;
                assert_eq!(task.waits_for_user(), task.activity.is_some());
                task.activity.is_some()
            };
            let before = is_told(&live);
            live.apply(Response::Activity {
                task: id,
                activity: Activity {
                    last_output: None,
                    waits_for_user: true,
                },
            });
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
        assert_eq!(after(Operation::EndCheck { task: 0 }), (false, false));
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
