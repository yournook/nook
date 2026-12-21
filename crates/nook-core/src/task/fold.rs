//! What an event does to a task.
//!
//! The state of a task is stored nowhere. It is what comes out when the events of the task
//! are taken in one after the other. This is the only place that does so, for the event
//! store of the daemon and for a client that follows a project alike.

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::event::{CheckOutcome, Event, RecordedEvent, StateChanged, TaskCreated};
use crate::task::{Task, TaskId, TaskState};

/// Takes `recorded` into the one of `tasks` that it belongs to. An event of a task whose
/// creation is not known is left out.
pub(crate) fn fold(tasks: &mut BTreeMap<TaskId, Task>, recorded: &RecordedEvent) {
    let after = Task::after(tasks.remove(&recorded.task), recorded);
    tasks.extend(after.map(|task| (task.id, task)));
}

impl Task {
    /// What `task` is after `recorded`, which is an event of it. It is `None` before the
    /// task was created.
    pub(crate) fn after(task: Option<Self>, recorded: &RecordedEvent) -> Option<Self> {
        if let Event::TaskCreated(created) = &recorded.event {
            return Some(Self::new(created.clone(), recorded));
        }
        let mut task = task?;
        task.apply(recorded);
        Some(task)
    }

    fn new(created: TaskCreated, recorded: &RecordedEvent) -> Self {
        Self {
            id: recorded.task,
            branch: created.branch,
            worktree: created.worktree,
            state: created.state,
            reason: created.reason,
            prompt: created.prompt,
            interactive: created.interactive,
            state_since: recorded.recorded_at,
            state_event: recorded.seq,
            runs: 1,
            previous_state: None,
            running_check: None,
            waiting_check: None,
            checks_passed: None,
            commit: None,
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            issue: created.issue,
            given_title: created.title,
            note: None,
            activity: None,
        }
    }

    fn apply(&mut self, recorded: &RecordedEvent) {
        match &recorded.event {
            Event::StateChanged(change) => {
                self.change_state(change, recorded.recorded_at);
                self.state_event = recorded.seq;
            }
            Event::CheckStarted(started) => {
                self.leave_check();
                self.running_check = Some(started.clone());
            }
            Event::CheckWaiting(waiting) => {
                self.leave_check();
                self.waiting_check = Some(Box::new(waiting.clone()));
            }
            Event::CheckResult(result) => {
                self.leave_check();
                let passed = result.outcome == CheckOutcome::Passed;
                self.checks_passed = Some(self.checks_passed != Some(false) && passed);
            }
            Event::CommitRecorded(recorded) => self.commit = Some(recorded.commit.clone()),
            Event::DiffSummaryRecorded(diff) if diff.files.is_empty() => self.commit = None,
            Event::NoteLeft(note) => self.note = Some(note.first_line()),
            Event::PullRequestRecorded(pull_request) => {
                self.pull_request = Some(pull_request.clone());
                self.pull_request_status = None;
                self.pull_request_unreachable = None;
                self.push_failed = None;
            }
            Event::PullRequestObserved(status) => {
                self.pull_request_status = Some((**status).clone());
                self.pull_request_unreachable = None;
            }
            Event::PullRequestUnreachable(unreachable) => {
                self.pull_request_unreachable = Some(unreachable.clone());
            }
            Event::PushFailed(failed) => self.push_failed = Some(failed.clone()),
            Event::TaskCreated(_)
            | Event::DiffSummaryRecorded(_)
            | Event::ProcessGroupStarted(_)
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

    /// Its state is not known anymore, because the event that changed it cannot be read.
    pub(crate) fn lose_state(&mut self, reason: String) {
        self.leave_check();
        self.previous_state = Some(self.state);
        self.state = TaskState::Error;
        self.reason = reason;
    }

    fn change_state(&mut self, change: &StateChanged, at: SystemTime) {
        self.leave_check();
        self.runs += u32::from(change.starts_run());
        self.interactive = change.interactive().unwrap_or(self.interactive);
        self.state = change.to;
        self.reason.clone_from(&change.reason);
        self.state_since = at;
        self.previous_state = Some(change.previous_state());
        self.push_failed = None;
        if change.to == TaskState::Verifying {
            self.checks_passed = None;
        }
        if change.decision.is_some() {
            self.note = None;
        }
    }

    /// The check that ran or waited does not anymore.
    fn leave_check(&mut self) {
        self.running_check = None;
        self.waiting_check = None;
        self.activity = None;
    }
}
