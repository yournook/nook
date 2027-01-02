//! The state of a task is stored nowhere: it is what comes out when its events are taken in one
//! after the other. This is the only place that does so, for the event store of the daemon and for
//! a client that follows a project alike.

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::earlier::{Earlier, Links, look};
use crate::event::{
    BuiltOn, CheckOutcome, CommitsFound, Event, HoldBy, IssueChange, MergeHeld, Origin,
    PullRequest, RecordedEvent, Rescheduled, StateChanged, TaskCreated, Verdict,
};
use crate::limit_wait::LimitWait;
use crate::pull_request::{Merging, PullRequestStatus};
use crate::queue::{PrioritySource, Turn, arrange};
use crate::refs;
use crate::retry::auto::AutoRetries;
use crate::task::{LimitStop, Task, TaskId, TaskState};

/// An event of a task whose creation is not known is left out.
pub fn fold(tasks: &mut BTreeMap<TaskId, Task>, recorded: &RecordedEvent) {
    let mut links = Links::of(tasks);
    if fold_unarranged(tasks, &mut links, recorded) {
        arrange(tasks);
    }
}

/// Like [`fold`], but returns whether the caller has to [`arrange`] the tasks. That goes through
/// all of them and depends only on what they are at the end, so once is enough after many events.
/// `links` are those of `tasks`, and the caller keeps both.
#[must_use]
pub fn fold_unarranged(
    tasks: &mut BTreeMap<TaskId, Task>,
    links: &mut Links,
    recorded: &RecordedEvent,
) -> bool {
    if let Some(task) = Task::after(tasks.remove(&recorded.task), recorded) {
        links.note(&task);
        tasks.insert(task.id, task);
    }
    // Later events use what this finds, so it cannot wait for the last one.
    if matches!(
        recorded.event,
        Event::StateChanged(_)
            | Event::CommitRecorded(_)
            | Event::DiffSummaryRecorded(_)
            | Event::PullRequestObserved(_)
            | Event::ChangesTaken(_)
    ) {
        look(tasks, links);
    }
    matches!(
        recorded.event,
        Event::TaskCreated(_)
            | Event::StateChanged(_)
            | Event::Rescheduled(_)
            | Event::BlockersChanged(_)
            | Event::PriorityChanged(_)
            | Event::StartConflicted(_)
            // It says whether a closed pull request keeps a task from its start.
            | Event::PullRequestObserved(_)
    )
}

/// An event of this `kind` cannot be read, for the `reason`. Returns the same as
/// [`fold_unarranged`].
#[must_use]
pub fn miss(
    tasks: &mut BTreeMap<TaskId, Task>,
    links: &mut Links,
    id: TaskId,
    kind: &str,
    reason: String,
) -> bool {
    tasks.get_mut(&id).is_some_and(|task| {
        let is_other = task.miss(kind, reason);
        links.note(task);
        is_other
    })
}

impl Task {
    /// `None` before the task was created.
    #[must_use]
    pub fn after(task: Option<Self>, recorded: &RecordedEvent) -> Option<Self> {
        if let Event::TaskCreated(created) = &recorded.event {
            return Some(Self::new(created.clone(), recorded));
        }
        let mut task = task?;
        task.apply(recorded);
        Some(task)
    }

    fn new(created: TaskCreated, recorded: &RecordedEvent) -> Self {
        let is_pending = created.state.is_pending();
        let number = recorded.seq;
        let mut merging = Merging::new(number, created.started_by, created.by_label);
        if created.holds_merge {
            let by_person = MergeHeld {
                held: true,
                by: HoldBy::Person,
                what: None,
                ends: None,
            };
            merging.change_hold(number, &by_person);
        }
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
            after: created.after,
            blocked_by: created.blocked_by,
            held_back_by: Vec::new(),
            earlier: Vec::new(),
            update_conflict: None,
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
            unasked_runs: 0,
            previous_state: None,
            before_resume: None,
            running_check: None,
            waiting_check: None,
            checks_passed: None,
            gate_cut_off: false,
            commit: None,
            by_hand: None,
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            closed_undecided: false,
            merging: Box::new(merging),
            issue: created.issue,
            by_label: created.by_label,
            issue_change: IssueChange::default(),
            given_title: created.title,
            agent: created.agent,
            note: None,
            account: None,
            stopped_at_limit: None,
            retries: AutoRetries::default(),
            tried: None,
            limit_wait: LimitWait::default(),
            start_failed: None,
            activity: None,
            no_room: None,
            queue_hold: None,
            stopped_by: None,
            not_closed: None,
            not_merged: None,
            line_notes: Vec::new(),
            seen_reasons: Vec::new(),
            project_is_stopped: false,
        }
    }

    fn apply(&mut self, recorded: &RecordedEvent) {
        match &recorded.event {
            Event::StateChanged(change) => {
                self.change_state(recorded.seq, change, recorded.recorded_at);
            }
            Event::CheckStarted(started) => {
                self.leave_check();
                self.running_check = Some(started.clone());
                self.gate_cut_off = true;
            }
            Event::CheckWaiting(waiting) => {
                self.leave_check();
                self.waiting_check = Some(Box::new(waiting.clone()));
            }
            Event::CheckResult(result) => {
                self.leave_check();
                self.gate_cut_off = false;
                let passed = result.outcome == CheckOutcome::Passed;
                self.checks_passed = Some(self.checks_passed != Some(false) && passed);
                self.retries.note_result(result);
            }
            Event::CommitRecorded(recorded) => self.record_commit(&recorded.commit),
            Event::ChangesTaken(built_on) => self.take_changes(built_on),
            Event::UpdatePrepared(update) => self.note_update(update),
            Event::UpdateConflicted(conflict) => self.update_conflict = Some(conflict.clone()),
            Event::DiffSummaryRecorded(diff) => {
                if diff.files.is_empty() {
                    self.has_no_changes();
                }
                self.merging.note_changes(diff);
            }
            Event::NoteLeft(note) => self.note = Some(note.first_line()),
            Event::PullRequestRecorded(pull_request) => self.record_pull_request(pull_request),
            Event::PullRequestObserved(status) => self.observe_pull_request(status),
            Event::PullRequestUnreachable(unreachable) => {
                self.pull_request_unreachable = Some(unreachable.clone());
            }
            Event::PushFailed(failed) => self.push_failed = Some(failed.clone()),
            Event::MergeHeld(change) => self.change_merge_hold(recorded.seq, change),
            Event::MergeStarted(started) => self.merging.start(started),
            Event::MergeFailed(failed) => self.merging.fail(recorded.seq, failed),
            Event::ConfigRecorded(config) => {
                self.retries.keep_rule(&config.retry);
                self.merging.take_config(config);
            }
            Event::StartFailed(failed) => self.start_failed = Some(failed.clone()),
            Event::ResumeDeclined(_) => self.keep_from_resuming(),
            Event::RefsChanged(changed) => {
                if changed.changes.iter().any(|it| refs::stops(it, self)) {
                    self.retries.note_changed_settings();
                }
            }
            Event::Rescheduled(rescheduled) => self.reschedule(rescheduled),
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
                self.merging.hold_because(recorded.seq, Origin::Issue);
            }
            Event::PromptChanged(changed) => {
                self.prompt.clone_from(&changed.prompt);
                self.has_own_prompt = true;
            }
            Event::AccountTaken(taken) => self.account = taken.account.as_ref().map(|it| it.id),
            // Whose they are has to be found out anew.
            Event::BranchLeft(_) => self.by_hand = None,
            Event::CommitsFound(found) => self.find_commits(recorded.seq, found),
            Event::CommitsTaken(_) => self.retries.note_commits_taken(),
            Event::LineNoted(noted) => self.note_line(recorded.seq, noted),
            Event::LineNoteSettled(change) => self.settle_note(change),
            Event::LineNotesFollowed(followed) => self.follow_lines(followed),
            Event::ReasonsSeen(seen) => self.seen_reasons.extend_from_slice(&seen.reasons),
            Event::TaskCreated(_)
            | Event::ProcessGroupStarted(_)
            | Event::ProcessesLeft(_)
            | Event::StartFound(_)
            | Event::WorktreeCreated(_)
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
            | Event::EndAnnounced(_)
            | Event::DoneSaid(_)
            | Event::ConversationLeft(_)
            | Event::PromptAdded(_) => {}
        }
    }

    fn take_changes(&mut self, built_on: &BuiltOn) {
        self.earlier = { built_on.of.iter().cloned() }.map(Earlier::from).collect();
        self.update_conflict = None;
    }

    fn find_commits(&mut self, number: u64, found: &CommitsFound) {
        // A run that prepares goes on with them, so there is nothing to take over.
        self.by_hand = found.by_hand.clone().filter(|_| self.takes_commits());
        if let Some(by_hand) = &found.by_hand {
            self.merging.find_commits(number, by_hand);
        }
    }

    fn has_no_changes(&mut self) {
        (self.commit, self.update_conflict) = (None, None);
    }

    fn record_commit(&mut self, commit: &str) {
        // Whether what Nook found before the gates still conflicts is not known until it is merged
        // again. If the commit has it, that is recorded as taken.
        self.update_conflict
            .take_if(|conflict| !conflict.is_before_gates() && conflict.commit != commit);
        self.commit = Some(commit.to_owned());
    }

    fn record_pull_request(&mut self, pull_request: &PullRequest) {
        self.merging
            .note_push(self.pull_request.as_ref(), pull_request);
        self.pull_request = Some(pull_request.clone());
        self.pull_request_status = None;
        self.pull_request_unreachable = None;
        self.push_failed = None;
        self.closed_undecided = false;
    }

    fn observe_pull_request(&mut self, status: &PullRequestStatus) {
        self.note_closing(status);
        self.merging.note_status(status);
        self.pull_request_status = Some(status.clone());
        self.pull_request_unreachable = None;
    }

    fn reschedule(&mut self, rescheduled: &Rescheduled) {
        self.priority = rescheduled.priority;
        if rescheduled.sets_priority {
            self.priority_from = PrioritySource::Person;
        }
        self.after.clone_from(&rescheduled.after);
        if rescheduled.agent.is_some() {
            self.agent.clone_from(&rescheduled.agent);
        }
    }

    /// Returns whether the task has another state because an event of this `kind` cannot be read.
    pub fn miss(&mut self, kind: &str, reason: String) -> bool {
        let is_change = kind == "state_changed";
        if is_change {
            self.lose_state(reason);
        }
        is_change
    }

    pub fn lose_state(&mut self, reason: String) {
        self.leave_check();
        self.end_without_limit();
        self.held_back_by.clear();
        self.turn = None;
        self.previous_state = Some(self.state);
        self.state = TaskState::Error;
        self.reason = reason;
        self.stopped_by = None;
        self.retries.lose_state();
        // Whether it was that the task needs a person is not known.
        self.merging.note_need();
        self.limit_wait.lose_state();
    }

    fn change_state(&mut self, number: u64, change: &StateChanged, at: SystemTime) {
        self.leave_check();
        self.keep_before_resume(change);
        self.keep_what_is_tried(change);
        self.end_closing(change);
        self.held_back_by.clear();
        self.state_event = number;
        self.runs += u32::from(change.starts_run());
        self.interactive = change.interactive().unwrap_or(self.interactive);
        if change.starts_run() {
            self.run_event = number;
            self.seen_reasons.clear();
            self.unasked_runs = if change.is_unasked() {
                self.unasked_runs + 1
            } else {
                0
            };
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
        self.limit_wait.change_state(change, at);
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
        // An agent has run since.
        if change.from == TaskState::Running {
            self.merging.end_agent(did_nothing);
            self.gate_cut_off = false;
        }
        if change.to == TaskState::Running {
            self.account = None;
            self.merging.start_agent(number);
        }
        if change.to == TaskState::NeedsReview || change.decision.is_some() {
            self.merging.note_need();
        }
        if let Some(decision) = &change.decision {
            self.note = None;
            if matches!(decision.verdict, Verdict::Approved { .. }) {
                self.update_conflict = None;
                for earlier in &mut self.earlier {
                    earlier.had.clone_from(&earlier.now);
                }
            }
        }
    }

    fn end_without_limit(&mut self) {
        if let Some(stop) = &mut self.stopped_at_limit {
            stop.is_last_end = false;
        }
    }

    /// Nobody can tell whether a gate left the files, unless the gates have not begun.
    fn change_merge_hold(&mut self, number: u64, change: &MergeHeld) {
        let is_interrupted = self.gate_cut_off;
        let in_gates =
            is_interrupted || (self.state == TaskState::Verifying && self.checks_passed.is_some());
        let (mut change, held) = (change.clone(), change.held);
        if let Some(Origin::Files { names, more }) = change.what.take_if(|_| in_gates && held) {
            change.what = Some(Origin::InGates {
                names,
                more,
                is_interrupted,
            });
        }
        self.merging.change_hold(number, &change);
    }

    fn leave_check(&mut self) {
        self.running_check = None;
        self.waiting_check = None;
        self.activity = None;
    }
}

#[cfg(test)]
mod tests;
