//! What an event does to a task.
//!
//! The state of a task is stored nowhere. It is what comes out when the events of the task
//! are taken in one after the other. This is the only place that does so, for the event
//! store of the daemon and for a client that follows a project alike.

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::earlier::{Earlier, look};
use crate::event::{
    CheckOutcome, Event, IssueChange, PullRequest, RecordedEvent, Replanned, Rescheduled,
    StateChanged, TaskCreated, Verdict,
};
use crate::limit_wait::LimitWait;
use crate::queue::{PrioritySource, Turn, arrange};
use crate::refs;
use crate::retry::auto::AutoRetries;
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
    }
    matches!(
        recorded.event,
        Event::TaskCreated(_)
            | Event::StateChanged(_)
            | Event::Rescheduled(_)
            | Event::BlockersChanged(_)
            | Event::PriorityChanged(_)
            | Event::StartConflicted(_)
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
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            issue: created.issue,
            by_label: created.by_label,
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
            Event::CommitRecorded(recorded) => {
                self.update_conflict
                    .take_if(|conflict| conflict.commit != recorded.commit);
                self.commit = Some(recorded.commit.clone());
            }
            Event::ChangesTaken(built_on) => {
                self.earlier = { built_on.of.iter().cloned() }.map(Earlier::from).collect();
                self.update_conflict = None;
            }
            Event::UpdateConflicted(conflict) => self.update_conflict = Some(conflict.clone()),
            Event::DiffSummaryRecorded(diff) if diff.files.is_empty() => self.commit = None,
            Event::NoteLeft(note) => self.note = Some(note.first_line()),
            Event::AgentSentBack(sent) => {
                if let Some(note) = &sent.note {
                    self.note = Some(note.first_line());
                }
            }
            Event::PullRequestRecorded(pull_request) => self.record_pull_request(pull_request),
            Event::PullRequestObserved(status) => {
                self.pull_request_status = Some((**status).clone());
                self.pull_request_unreachable = None;
            }
            Event::PullRequestUnreachable(unreachable) => {
                self.pull_request_unreachable = Some(unreachable.clone());
            }
            Event::ChecksRunAgain(asked) => self.ask_checks_again(asked),
            Event::ChecksNotRunAgain(refused) => self.refuse_checks_again(refused),
            Event::PushFailed(failed) => self.push_failed = Some(failed.clone()),
            Event::ConfigRecorded(config) => self.retries.keep_rule(&config.retry),
            Event::StartFailed(failed) => self.start_failed = Some(failed.clone()),
            Event::ResumeDeclined(_) => self.keep_from_resuming(),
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
            Event::TaskCreated(_)
            | Event::DiffSummaryRecorded(_)
            | Event::ProcessGroupStarted(_)
            | Event::ProcessesLeft(_)
            | Event::StartFound(_)
            | Event::WorktreePrepared(_)
            | Event::AgentPrompted(_)
            | Event::AgentExtended(_)
            | Event::ChecksPlanned(_)
            | Event::SignalsFound(_)
            | Event::RiskJudged(_)
            | Event::IssueOpened(_)
            | Event::OperationRefused(_)
            | Event::SessionReported(_)
            | Event::AgentUnheard(_)
            | Event::GateWithoutResult(_)
            | Event::ReposGiven(_)
            | Event::ConversationLeft(_)
            | Event::UpdatePrepared(_)
            | Event::PromptAdded(_) => {}
        }
    }

    fn record_pull_request(&mut self, pull_request: &PullRequest) {
        self.pull_request = Some(pull_request.clone());
        self.pull_request_status = None;
        self.pull_request_unreachable = None;
        self.push_failed = None;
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
        self.retries.lose_state();
        self.limit_wait.lose_state();
    }

    fn change_state(&mut self, change: &StateChanged, at: SystemTime) {
        self.leave_check();
        self.keep_before_resume(change);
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
        self.state = change.to;
        self.reason.clone_from(&change.reason);
        // A task that still waits, or whose checks run again, has not entered its state anew.
        if change.from != change.to {
            self.state_since = at;
            self.previous_state = Some(change.previous_state());
        }
        self.push_failed = None;
        self.start_failed = None;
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
        if change.to == TaskState::Running {
            self.account = None;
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
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use crate::account::event::samples::sample_account;
    use crate::activity::Activity;
    use crate::check::event::samples::{sample_result, sample_waiting};
    use crate::commit::event::samples::sample_diff;
    use crate::earlier::event::samples::sample_conflict;
    use crate::event::{
        AccountTaken, CheckOutcome, CheckResult, CheckStarted, CommitRecorded, Decider, Decision,
        DiffSummary, Event, RecordedEvent, Rescheduled, Retry, StateChanged, TaskCreated, Verdict,
    };
    use crate::pull_request::PullRequestStatus;
    use crate::pull_request::event::samples::{
        sample_pull_request, sample_push_failed, sample_status, sample_unreachable,
    };
    use crate::queue::{Priority, Turn};
    use crate::store::fixture::{created, recorded};
    use crate::task::event::samples::sample_limit;
    use crate::task::history::History;
    use crate::task::samples::task;
    use crate::task::{LimitStop, Task, TaskState};
    use crate::transition::Trigger;

    /// A task in `state` of which everything is known that an event can take away.
    fn known(state: TaskState) -> Task {
        Task {
            running_check: Some(started("lint")),
            waiting_check: Some(Box::new(sample_waiting(None))),
            checks_passed: Some(true),
            commit: Some("c1".to_owned()),
            pull_request: Some(sample_pull_request()),
            pull_request_status: Some(sample_status()),
            pull_request_unreachable: Some(sample_unreachable()),
            push_failed: Some(sample_push_failed()),
            note: Some("look at the docs".to_owned()),
            account: Some(sample_account().id),
            activity: Some(Activity {
                last_output: None,
                last_operation: None,
                waits_for_user: true,
            }),
            ..task(state)
        }
    }

    fn started(name: &str) -> CheckStarted {
        CheckStarted {
            name: name.to_owned(),
            number: 1,
            total: 2,
        }
    }

    fn after(before: &Task, event: Event) -> Task {
        let recorded = RecordedEvent {
            seq: 9,
            task: before.id,
            recorded_at: UNIX_EPOCH + Duration::from_secs(9),
            event,
        };
        Task::after(Some(before.clone()), &recorded).unwrap()
    }

    fn at_rest(task: Task) -> Task {
        Task {
            running_check: None,
            waiting_check: None,
            activity: None,
            ..task
        }
    }

    #[test]
    fn a_change_of_state_ends_what_was_said_about_the_state_before() {
        let changed = |from, trigger, decision| {
            let mut change = StateChanged::new(from, trigger, "why".to_owned()).unwrap();
            change.decision = decision;
            let before = known(from);
            let expected = Task {
                state: change.to,
                reason: "why".to_owned(),
                state_since: UNIX_EPOCH + Duration::from_secs(9),
                state_event: 9,
                previous_state: Some(from),
                push_failed: None,
                ..at_rest(before.clone())
            };
            (after(&before, Event::StateChanged(change)), expected)
        };

        let (dropped, expected) = changed(TaskState::Passed, Trigger::Drop, None);
        assert_eq!(dropped, expected);

        let (verifying, expected) = changed(TaskState::Running, Trigger::AgentSucceeded, None);
        let expected = Task {
            checks_passed: None,
            ..expected
        };
        assert_eq!(verifying, expected);

        let decision = Decision {
            by: Decider::User,
            commit: "c1".to_owned(),
            verdict: Verdict::Approved { reason: None },
        };
        let approve = Trigger::Approve;
        let (approved, expected) = changed(TaskState::NeedsReview, approve, Some(decision));
        assert_eq!(
            approved,
            Task {
                note: None,
                ..expected
            }
        );

        let (again, expected) = changed(TaskState::Failed, Trigger::Retry, None);
        assert_eq!(
            again,
            Task {
                runs: 2,
                run_event: 9,
                ..expected
            }
        );
    }

    #[test]
    fn a_task_that_stays_in_its_state_has_been_there_as_long_as_before() {
        for (state, trigger, before_that) in [
            (TaskState::Queued, Trigger::ResourcesLow, TaskState::Failed),
            (
                TaskState::Verifying,
                Trigger::ChecksRestarted,
                TaskState::Running,
            ),
        ] {
            let before = Task {
                previous_state: Some(before_that),
                turn: (state.is_pending()).then(|| Box::new(Turn::new(UNIX_EPOCH))),
                ..known(state)
            };
            let change = StateChanged::new(state, trigger, "why".to_owned()).unwrap();
            let expected = Task {
                reason: "why".to_owned(),
                state_event: 9,
                push_failed: None,
                // The checks begin anew, and what the earlier ones said does not count.
                checks_passed: before.checks_passed.filter(|_| state.is_pending()),
                ..at_rest(before.clone())
            };
            assert_eq!(after(&before, Event::StateChanged(change)), expected);
        }
    }

    #[test]
    fn a_limit_is_known_until_an_agent_of_the_task_ends_in_another_way() {
        let change = |from, trigger| StateChanged::new(from, trigger, "why".to_owned()).unwrap();
        let limit = Some(sample_limit());
        let stop = change(TaskState::Running, Trigger::AgentFailed).with_usage_limit(limit);
        let stopped = after(&task(TaskState::Running), Event::StateChanged(stop.clone()));
        let known = Some(LimitStop {
            limit: sample_limit(),
            account: None,
            at: UNIX_EPOCH + Duration::from_secs(9),
            is_last_end: true,
        });
        assert_eq!(stopped.stopped_at_limit, known);

        // The other changes come later, and must not make the stop look newer.
        let earlier = Some(LimitStop {
            limit: sample_limit(),
            account: Some(sample_account().id),
            at: UNIX_EPOCH,
            is_last_end: true,
        });
        // The task ended in another way since.
        let before_that = earlier.map(|stop| LimitStop {
            is_last_end: false,
            ..stop
        });
        let left = |change: StateChanged| {
            let before = Task {
                stopped_at_limit: earlier,
                ..task(change.from)
            };
            after(&before, Event::StateChanged(change)).stopped_at_limit
        };
        for (from, trigger) in [
            (TaskState::Error, Trigger::Retry),
            (TaskState::Error, Trigger::Talk),
            (TaskState::Preparing, Trigger::PreparationSucceeded),
        ] {
            assert_eq!(left(change(from, trigger)), earlier, "{trigger}");
        }
        for (from, trigger) in [
            (TaskState::Error, Trigger::Drop),
            (TaskState::Preparing, Trigger::PreparationFailed),
            (TaskState::Verifying, Trigger::DaemonCrashed),
            // No agent ran.
            (TaskState::Preparing, Trigger::ConversationGone),
            (TaskState::Running, Trigger::ConversationGone),
        ] {
            assert_eq!(left(change(from, trigger)), before_that, "{trigger}");
        }
        assert_eq!(left(StateChanged::back_to(stop)), earlier);
        let mut lost = stopped;
        lost.lose_state("not readable".to_owned());
        assert!(!lost.stopped_at_limit.unwrap().is_last_end);
        for trigger in [Trigger::AgentSucceeded, Trigger::AgentFailed] {
            assert_eq!(left(change(TaskState::Running, trigger)), None, "{trigger}");
        }
    }

    #[test]
    fn a_limit_is_that_of_the_account_that_the_run_took() {
        let work = sample_account();
        let taken = |account| Event::AccountTaken(AccountTaken { account });
        let starts = Trigger::PreparationSucceeded;
        let running = StateChanged::new(TaskState::Preparing, starts, "why".to_owned()).unwrap();
        let stop = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "why".to_owned());
        let stop = stop.unwrap().with_usage_limit(Some(sample_limit()));
        let stopped_with = |task: &Task| {
            let stopped = after(task, Event::StateChanged(stop.clone()));
            stopped.stopped_at_limit.unwrap().account
        };

        let first = after(&task(TaskState::Running), taken(Some(work.clone())));
        assert_eq!(first.account, Some(work.id));
        assert_eq!(stopped_with(&first), Some(work.id));

        let preparing = Task {
            account: Some(work.id),
            ..task(TaskState::Preparing)
        };
        let next = after(&preparing, Event::StateChanged(running));
        assert_eq!((next.account, stopped_with(&next)), (None, None));
        assert_eq!(after(&first, taken(None)).account, None);
    }

    #[test]
    fn only_one_check_runs_or_waits_and_none_after_a_result() {
        let before = known(TaskState::Verifying);
        let none = at_rest(before.clone());
        let running = Task {
            running_check: Some(started("test")),
            ..none.clone()
        };
        let waiting = Task {
            waiting_check: Some(Box::new(sample_waiting(None))),
            ..none.clone()
        };
        assert_eq!(
            after(&before, Event::CheckStarted(started("test"))),
            running
        );
        assert_eq!(
            after(&before, Event::CheckWaiting(sample_waiting(None))),
            waiting
        );

        for (earlier, outcome, passed) in [
            (None, CheckOutcome::Passed, true),
            (Some(true), CheckOutcome::Passed, true),
            (Some(true), CheckOutcome::Failed, false),
            (Some(false), CheckOutcome::Passed, false),
        ] {
            let before = Task {
                checks_passed: earlier,
                ..before.clone()
            };
            let result = CheckResult {
                outcome,
                ..sample_result()
            };
            let mut expected = Task {
                checks_passed: Some(passed),
                ..none.clone()
            };
            expected.retries.note_result(&result);
            assert_eq!(after(&before, Event::CheckResult(result)), expected);
        }
    }

    #[test]
    fn the_agent_of_a_task_is_that_of_its_last_run_that_has_one() {
        let step = |from, trigger| StateChanged::new(from, trigger, "why".to_owned()).unwrap();
        let named = |agent: Option<&str>| {
            Event::Rescheduled(Rescheduled {
                priority: Priority::Normal,
                after: Vec::new(),
                sets_priority: false,
                agent: agent.map(str::to_owned),
            })
        };
        let retry = step(TaskState::Error, Trigger::Retry).with_retry(Retry {
            prompt: None,
            agent: "third".to_owned(),
            interactive: false,
            fix: Vec::new(),
        });
        let fails = || Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed));
        let new = TaskCreated {
            agent: Some("first".to_owned()),
            ..created("nook/1")
        };
        let events = [
            (Event::TaskCreated(new), "first"),
            (named(None), "first"),
            (named(Some("second")), "second"),
            (fails(), "second"),
            (Event::StateChanged(retry), "third"),
            (fails(), "third"),
            // The checks alone have no agent.
            (
                Event::StateChanged(step(TaskState::Error, Trigger::Recheck)),
                "third",
            ),
        ];
        let mut task = None;
        let mut so_far = Vec::new();
        for (event, agent) in events {
            so_far.push(event);
            let recorded = recorded(so_far.clone());
            task = Task::after(task, recorded.last().unwrap());
            assert_eq!(task.as_ref().unwrap().agent.as_deref(), Some(agent));
            // The history says the same.
            assert_eq!(History::read(recorded).agent(), Some(agent));
        }
    }

    #[test]
    fn a_task_whose_last_diff_is_empty_has_no_commit() {
        let before = known(TaskState::Running);
        let diff = sample_diff();
        assert_eq!(
            after(&before, Event::DiffSummaryRecorded(diff.clone())),
            before
        );
        let empty = DiffSummary {
            files: Vec::new(),
            ..diff
        };
        let expected = Task {
            commit: None,
            ..before.clone()
        };
        assert_eq!(after(&before, Event::DiffSummaryRecorded(empty)), expected);
    }

    #[test]
    fn a_conflict_with_newer_changes_ends_with_another_commit_or_an_approval() {
        let conflict = sample_conflict();
        let found = Event::UpdateConflicted(Box::new(conflict.clone()));
        let before = after(&task(TaskState::NeedsReview), found);
        assert_eq!(before.update_conflict, Some(Box::new(conflict.clone())));
        let is_known = |event| after(&before, event).update_conflict.is_some();

        let recorded = |commit: &str| {
            Event::CommitRecorded(CommitRecorded {
                commit: commit.to_owned(),
                created: true,
            })
        };
        assert!(is_known(recorded(&conflict.commit)));
        assert!(!is_known(recorded("another")));
        assert!(!is_known(Event::ChangesTaken(conflict.built_on)));
        let decided = |verdict| {
            let decision = Decision {
                by: Decider::User,
                commit: "c1".to_owned(),
                verdict,
            };
            Event::StateChanged(StateChanged::decided(TaskState::NeedsReview, decision).unwrap())
        };
        assert!(!is_known(decided(Verdict::Approved { reason: None })));
        let reason = "wrong".to_owned();
        assert!(is_known(decided(Verdict::Rejected { reason })));
    }

    #[test]
    fn a_new_pull_request_and_an_answer_of_github_take_the_place_of_what_was_known() {
        let before = known(TaskState::Passed);
        let status = PullRequestStatus {
            commit: "c2".to_owned(),
            ..sample_status()
        };
        let answered = Task {
            pull_request_status: Some(status.clone()),
            pull_request_unreachable: None,
            ..before.clone()
        };
        let observed = Event::PullRequestObserved(Box::new(status));
        assert_eq!(after(&before, observed), answered);
        let unreachable = Event::PullRequestUnreachable(sample_unreachable());
        let expected = Task {
            pull_request_unreachable: Some(sample_unreachable()),
            ..answered.clone()
        };
        assert_eq!(after(&answered, unreachable), expected);

        let mut pull_request = sample_pull_request();
        pull_request.number += 1;
        let expected = Task {
            pull_request: Some(pull_request.clone()),
            pull_request_status: None,
            push_failed: None,
            ..answered
        };
        assert_eq!(
            after(&before, Event::PullRequestRecorded(pull_request)),
            expected
        );
    }
}
