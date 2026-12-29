//! What an event does to a task.
//!
//! The state of a task is stored nowhere. It is what comes out when the events of the task
//! are taken in one after the other. This is the only place that does so, for the event
//! store of the daemon and for a client that follows a project alike.

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::earlier::{Earlier, look};
use crate::event::{
    BuiltOn, CheckOutcome, CommitsFound, Event, IssueChange, PullRequest, RecordedEvent, Replanned,
    Rescheduled, StateChanged, TaskCreated, Verdict,
};
use crate::limit_wait::LimitWait;
use crate::pull_request::PullRequestStatus;
use crate::queue::{PrioritySource, Turn, arrange};
use crate::refs;
use crate::retry::auto::AutoRetries;
use crate::taken_in;
use crate::task::{LimitStop, Task, TaskId, TaskState, Worktrees};

/// Takes `recorded` into the one of `tasks` that it belongs to. An event of a task whose
/// creation is not known is left out.
pub(crate) fn fold(tasks: &mut BTreeMap<TaskId, Task>, recorded: &RecordedEvent) {
    if fold_unarranged(tasks, recorded) {
        arrange(tasks);
    }
}

/// Takes in `recorded` like [`fold`], but returns whether the caller has to [`arrange`] the
/// tasks instead of doing it. That goes through all of them and depends only on what they
/// are at the end, so once is enough after many events.
#[must_use]
pub(crate) fn fold_unarranged(
    tasks: &mut BTreeMap<TaskId, Task>,
    recorded: &RecordedEvent,
) -> bool {
    let after = Task::after(tasks.remove(&recorded.task), recorded);
    tasks.extend(after.map(|task| (task.id, task)));
    // Later events use what this finds, so it cannot wait for the last one.
    if matches!(
        recorded.event,
        Event::StateChanged(_)
            | Event::CommitRecorded(_)
            | Event::DiffSummaryRecorded(_)
            | Event::PullRequestObserved(_)
            | Event::ChangesTaken(_)
    ) {
        look(tasks);
        taken_in::look(tasks);
    }
    matches!(
        recorded.event,
        Event::TaskCreated(_)
            | Event::StateChanged(_)
            | Event::Rescheduled(_)
            | Event::BlockersChanged(_)
            | Event::PriorityChanged(_)
            | Event::StartConflicted(_)
            // They say whether a closed pull request keeps a task from its start for good.
            | Event::PullRequestObserved(_)
            | Event::NotDropped(_)
    )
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
        let is_pending = created.state.is_pending();
        Self {
            id: recorded.task,
            branch: created.branch,
            worktree: created.worktree,
            state: created.state,
            reason: created.reason,
            prompt: created.prompt,
            has_own_prompt: false,
            interactive: created.interactive,
            talks: created.interactive,
            scope: created.scope,
            reach: created.reach,
            after: created.after,
            blocked_by: created.blocked_by,
            held_back_by: Vec::new(),
            earlier: Vec::new(),
            update_conflict: None,
            taken_in: Vec::new(),
            priority: created.priority,
            priority_from: if created.by_label {
                PrioritySource::Labels
            } else {
                PrioritySource::Person
            },
            turn: is_pending.then(|| Box::new(Turn::new(recorded.recorded_at))),
            state_since: recorded.recorded_at,
            state_event: recorded.seq,
            run_event: recorded.seq,
            runs: 1,
            previous_state: None,
            before_resume: None,
            running_check: None,
            waiting_check: None,
            checks_passed: None,
            commit: None,
            is_uncommitted: false,
            was_uncommitted: false,
            by_hand: None,
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            closing: None,
            dropped_by: None,
            rule_retries: Box::default(),
            issue: created.issue,
            by_label: created.by_label,
            by_lead: created.by_lead,
            issue_change: IssueChange::default(),
            given_title: created.title,
            from_file: created.from_file,
            agent: created.agent,
            note: None,
            account: None,
            stopped_at_limit: None,
            retries: AutoRetries::default(),
            limit_wait: LimitWait::default(),
            start_failed: None,
            activity: None,
            no_room: None,
            queue_hold: None,
            rule_put_off: None,
            stopped_by: None,
            not_closed: None,
            conflicts: None,
            worktrees: Worktrees::default(),
        }
    }

    fn apply(&mut self, recorded: &RecordedEvent) {
        match &recorded.event {
            Event::StateChanged(change) => {
                self.change_state(change, recorded.recorded_at);
                self.state_event = recorded.seq;
                if change.starts_run() {
                    self.run_event = recorded.seq;
                }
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
                self.retries.note_result(result);
            }
            Event::CommitRecorded(recorded) => self.record_commit(&recorded.commit),
            Event::ChangesTaken(built_on) => self.take_changes(built_on),
            Event::UpdateConflicted(conflict) => self.update_conflict = Some(conflict.clone()),
            Event::TaskTakenIn(taken) => self.note_taken_in(taken),
            Event::DiffSummaryRecorded(diff) if diff.files.is_empty() => self.has_no_changes(),
            Event::NoteLeft(note) => self.note = Some(note.first_line()),
            Event::AgentSentBack(sent) => {
                if let Some(note) = &sent.note {
                    self.note = Some(note.first_line());
                }
            }
            Event::PullRequestRecorded(pull_request) => self.record_pull_request(pull_request),
            Event::PullRequestObserved(status) => self.observe_pull_request(status),
            Event::PullRequestUnreachable(unreachable) => {
                self.pull_request_unreachable = Some(unreachable.clone());
            }
            Event::NotDropped(left) => self.note_not_dropped(left),
            Event::ChecksRunAgain(asked) => self.ask_checks_again(asked),
            Event::ChecksNotRunAgain(refused) => self.refuse_checks_again(refused),
            Event::PushFailed(failed) => self.push_failed = Some(failed.clone()),
            Event::ConfigRecorded(config) => self.retries.keep_rule(&config.retry),
            Event::StartFailed(failed) => self.start_failed = Some(failed.clone()),
            Event::ResumeDeclined(_) => self.keep_from_resuming(),
            Event::RetryTakenOver(_) => self.take_over_retry(),
            Event::RefsChanged(changed) => {
                if changed.changes.iter().any(|it| refs::stops(it, self)) {
                    self.retries.note_changed_settings();
                }
            }
            Event::Rescheduled(rescheduled) => self.reschedule(rescheduled),
            Event::Replanned(replanned) => self.replan(replanned),
            Event::StartConflicted(conflict) => {
                if let Some(turn) = &mut self.turn {
                    turn.conflict = Some(Box::new(conflict.clone()));
                }
            }
            Event::BlockersChanged(changed) => self.blocked_by.clone_from(&changed.blocked_by),
            Event::PriorityChanged(changed) => self.priority = changed.priority,
            Event::IssueChanged(change) => self.issue_change = change.clone(),
            Event::IssueUpdated(issue) => {
                self.prompt = Some(issue.text());
                self.issue = Some(issue.clone());
            }
            Event::PromptChanged(changed) => {
                self.prompt.clone_from(&changed.prompt);
                self.has_own_prompt = true;
            }
            Event::AccountTaken(taken) => self.account = taken.account.as_ref().map(|it| it.id),
            Event::WorktreeCreated(_) => self.worktrees.note_made(),
            // Whose they are has to be found out anew.
            Event::BranchLeft(_) => self.by_hand = None,
            Event::CommitsFound(found) => self.find_commits(found),
            Event::CommitsTaken(_) => self.retries.note_commits_taken(),
            Event::LeadActed(acted) if acted.step.is_some() => self.retries.note_lead(),
            Event::TaskCreated(_)
            | Event::DiffSummaryRecorded(_)
            | Event::ProcessGroupStarted(_)
            | Event::ProcessesLeft(_)
            | Event::StartFound(_)
            | Event::WorktreePrepared(_)
            | Event::AgentPrompted(_)
            | Event::AgentExtended(_)
            | Event::AgentStarted(_)
            | Event::ChecksPlanned(_)
            | Event::SignalsFound(_)
            | Event::RiskJudged(_)
            | Event::IssueOpened(_)
            | Event::OperationRefused(_)
            | Event::SessionReported(_)
            | Event::AgentUnheard(_)
            | Event::GateWithoutResult(_)
            | Event::ReposGiven(_)
            | Event::ReposCompared(_)
            | Event::ConversationLeft(_)
            | Event::UpdatePrepared(_)
            | Event::PromptAdded(_)
            | Event::RetriesAllowed(_)
            | Event::LeadActed(_) => {}
        }
    }

    fn take_changes(&mut self, built_on: &BuiltOn) {
        self.earlier = { built_on.of.iter().cloned() }.map(Earlier::from).collect();
        self.update_conflict = None;
        self.note_changes_of_taken(built_on);
    }

    /// The run is the same as any other that a person begins.
    fn take_over_retry(&mut self) {
        self.retries.take_over();
        self.limit_wait.begin_by_person();
        // No rule decides about the task anymore.
        self.closing = None;
    }

    fn find_commits(&mut self, found: &CommitsFound) {
        // A run that prepares goes on with them, so there is nothing to take over.
        self.by_hand = found.by_hand.clone().filter(|_| self.takes_commits());
    }

    /// Takes in that the task has nothing of its own, so nothing can conflict with that.
    fn has_no_changes(&mut self) {
        (self.commit, self.update_conflict) = (None, None);
        self.is_uncommitted = false;
    }

    fn record_commit(&mut self, commit: &str) {
        // Whether what Nook found before the gates still conflicts is not known until it is merged
        // again, and nothing else says that it did. If the commit has it, that is recorded as taken.
        self.update_conflict
            .take_if(|conflict| !conflict.is_before_gates() && conflict.commit != commit);
        self.commit = Some(commit.to_owned());
        self.is_uncommitted = false;
    }

    fn record_pull_request(&mut self, pull_request: &PullRequest) {
        self.pull_request = Some(pull_request.clone());
        self.pull_request_status = None;
        self.pull_request_unreachable = None;
        self.push_failed = None;
        self.closing = None;
    }

    fn observe_pull_request(&mut self, status: &PullRequestStatus) {
        self.note_closing(status);
        self.pull_request_status = Some(status.clone());
        self.pull_request_unreachable = None;
    }

    fn reschedule(&mut self, rescheduled: &Rescheduled) {
        self.priority = rescheduled.priority;
        if rescheduled.sets_priority {
            self.priority_from = PrioritySource::Person;
        }
        self.after.clone_from(&rescheduled.after);
        self.forget_taken_in();
        if rescheduled.agent.is_some() {
            self.agent.clone_from(&rescheduled.agent);
        }
    }

    fn replan(&mut self, replanned: &Replanned) {
        let replanned = replanned.clone();
        let number = replanned.issue.as_ref().map(|issue| issue.number);
        if self.issue_number() != number {
            // It is about the issue that the task was from.
            self.issue_change = IssueChange::default();
        }
        // The text of a person is gone once the task gets another one.
        self.has_own_prompt &= self.prompt == replanned.prompt;
        self.from_file = replanned.from_file;
        self.prompt = replanned.prompt;
        self.issue = replanned.issue;
        self.given_title = replanned.title;
        self.scope = replanned.scope;
        self.branch = replanned.branch;
        self.worktree = replanned.worktree;
    }

    /// An event of this `kind` cannot be read, for the `reason`. Returns whether the task has another
    /// state because of that.
    pub(crate) fn miss(&mut self, kind: &str, reason: String) -> bool {
        match kind {
            "state_changed" => {
                self.lose_state(reason);
                true
            }
            "worktree_created" => {
                self.worktrees.note_made();
                false
            }
            _ => false,
        }
    }

    /// Its state is not known anymore, because the event that changed it cannot be read.
    pub(crate) fn lose_state(&mut self, reason: String) {
        self.leave_check();
        self.end_without_limit();
        self.held_back_by.clear();
        self.turn = None;
        self.previous_state = Some(self.state);
        self.state = TaskState::Error;
        self.reason = reason;
        self.stopped_by = None;
        self.retries.lose_state();
        self.limit_wait.lose_state();
    }

    fn change_state(&mut self, change: &StateChanged, at: SystemTime) {
        self.leave_check();
        self.keep_before_resume(change);
        self.end_closing(change);
        self.rule_retries.change_state(change);
        self.dropped_by = { change.rule.clone() }.filter(|_| change.to == TaskState::Dropped);
        self.held_back_by.clear();
        self.runs += u32::from(change.starts_run());
        self.interactive = change.interactive().unwrap_or(self.interactive);
        if change.starts_run() {
            // Nobody talks in a recheck, also not in one after a conversation.
            self.talks = self.interactive && change.to != TaskState::Verifying;
            if let Some(retry) = &change.retry {
                self.agent = Some(retry.agent.clone());
            }
        }
        if !change.to.is_pending() {
            self.turn = None;
        } else if change.starts_run() || change.from == TaskState::Preparing {
            self.turn = Some(Box::new(Turn::new(at)));
        } else if let Some(turn) = &mut self.turn {
            turn.conflict = None;
        }
        if change.to == TaskState::Dropped {
            self.worktrees.note_dropped();
        }
        if change.to == TaskState::Running {
            self.was_uncommitted = self.is_uncommitted;
            self.is_uncommitted = true;
        } else if change.to == TaskState::Dropped {
            self.is_uncommitted = false;
        } else if change.from == TaskState::Running && change.goes_back() {
            // Nothing happened. What an earlier agent left is still there.
            self.is_uncommitted = self.was_uncommitted;
        }
        self.state = change.to;
        self.reason.clone_from(&change.reason);
        self.stopped_by = change.stopped_by;
        // A task that still waits, or whose checks run again, has not entered its state anew.
        if change.from != change.to {
            self.state_since = at;
            self.previous_state = Some(change.previous_state());
        }
        self.push_failed = None;
        self.start_failed = None;
        self.by_hand = None;
        self.retries.change_state(change);
        let by_lead = self.retries.by_lead();
        self.limit_wait.change_state(change, by_lead, at);
        // Only the end of an agent says something about the limit, unless nothing happened.
        let did_nothing = change.back_from.is_some() || change.conversation_gone;
        if change.from == TaskState::Running && !did_nothing {
            self.stopped_at_limit = change.usage_limit.map(|limit| LimitStop {
                limit,
                account: self.account,
                at,
                is_last_end: true,
            });
        } else if change.to.is_finished() && change.back_from.is_none() {
            self.end_without_limit();
        }
        if change.to == TaskState::Verifying {
            self.checks_passed = None;
        }
        if change.to == TaskState::Running {
            self.account = None;
        }
        if let Some(decision) = &change.decision {
            self.note = None;
            if matches!(decision.verdict, Verdict::Approved { .. }) {
                self.leave_conflict();
                for earlier in &mut self.earlier {
                    earlier.had.clone_from(&earlier.now);
                }
            }
        }
    }

    /// It ended for another reason than the limit that is still known.
    fn end_without_limit(&mut self) {
        if let Some(stop) = &mut self.stopped_at_limit {
            stop.is_last_end = false;
        }
    }

    /// The check that ran or waited does not anymore.
    fn leave_check(&mut self) {
        self.running_check = None;
        self.waiting_check = None;
        self.activity = None;
    }
}

#[cfg(test)]
mod tests;
