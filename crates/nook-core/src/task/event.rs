//! What is recorded about a task and its states.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::SystemTime;

use rusqlite::{Connection, named_params, params};
use serde::{Deserialize, Serialize};

use crate::event::{Decision, Event, RecordedEvent, Retry};
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::pattern::PathPattern;
use crate::status::TaskReport;
use crate::store::to_json;
use crate::subscription::TaskOverview;
use crate::task::{TaskId, TaskState, TaskTitle};

/// The data of [`Event::TaskCreated`]. The task was created. Always the first event of a
/// task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCreated {
    /// The branch the task works on.
    pub branch: String,
    /// The worktree directory of the task. Must be valid UTF-8.
    pub worktree: PathBuf,
    /// The state the task starts in.
    pub state: TaskState,
    /// Why the task starts in that state.
    pub reason: String,
    /// What the user wrote. `None` in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The name of the agent. `None` in events older than this
    /// field, whose tasks run with the default agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The files that the user expects the task to change. Empty if the user gave
    /// no scope, and in events older than this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// Whether the user talks to the agent on a terminal. Only then can a task
    /// that is newer than `prompt` have none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interactive: bool,
    /// The issue that the user started the task from, as they read it. `None` if there
    /// was none, and in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    /// The title that the user gave the task. `None` if they gave none, and in events
    /// older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
}

impl TaskCreated {
    /// Puts the overview of the new task `id`, created at `recorded_at`, into `tasks`.
    pub(crate) fn apply_to(
        self,
        tasks: &mut BTreeMap<TaskId, TaskOverview>,
        id: TaskId,
        recorded_at: SystemTime,
    ) {
        let overview = TaskOverview {
            task: TaskReport {
                id,
                branch: self.branch,
                state: self.state,
                reason: self.reason,
                waiting_check: None,
                activity: None,
            },
            prompt: self.prompt,
            interactive: self.interactive,
            state_since: recorded_at,
            runs: 1,
            previous_state: None,
            running_check: None,
            checks_passed: None,
            commit: None,
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            issue: self.issue,
            note: None,
        };
        tasks.insert(id, overview);
    }

    /// Inserts the row of the new task `id`, created at `recorded_at`. A column that is not
    /// named here is NULL until another event sets it.
    pub(crate) fn apply_to_table(
        &self,
        conn: &Connection,
        id: TaskId,
        recorded_at: i64,
    ) -> rusqlite::Result<()> {
        let issue = self.issue.as_ref().map(to_json).transpose()?;
        conn.execute(
            "INSERT INTO tasks (
                 id,
                 branch,
                 worktree,
                 state,
                 reason,
                 created_at,
                 prompt,
                 interactive,
                 issue,
                 title,
                 state_since
             ) VALUES (
                 :id,
                 :branch,
                 :worktree,
                 :state,
                 :reason,
                 :created_at,
                 :prompt,
                 :interactive,
                 :issue,
                 :title,
                 :state_since
             )",
            named_params! {
                ":id": id,
                ":branch": self.branch,
                ":worktree": self.worktree.to_str(),
                ":state": self.state,
                ":reason": self.reason,
                ":created_at": recorded_at,
                ":prompt": self.prompt,
                ":interactive": self.interactive,
                ":issue": issue,
                ":title": self.title.as_ref().map(TaskTitle::as_str),
                ":state_since": recorded_at,
            },
        )?;
        Ok(())
    }
}

/// The data of [`Event::StateChanged`]. The task moved to another state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateChanged {
    /// The state the task was in.
    pub from: TaskState,
    /// The state the task is now in.
    pub to: TaskState,
    /// Why the state changed.
    pub reason: String,
    /// The decision of a person that caused the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    /// What the agent runs with again, if the change starts or queues a retry, or
    /// starts a conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    /// Whether the user interrupted the task with this change. `false` in events older
    /// than this field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// The state from which the task once came to `to`, if this change brings it back
    /// there after a conversation in which nothing happened. The reason and the decision
    /// are then those of that time. `None` in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_from: Option<TaskState>,
    /// The new limits of the gates that did not finish, if the person let them go on
    /// with more time in a recheck. The other gates keep their results then. Each
    /// limit applies to the later runs of the task too. Empty in events older than
    /// this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_time: Vec<GateLimit>,
}

impl StateChanged {
    /// Whether this change starts a new run of the task: a task that had ended
    /// is active again, or is queued to be.
    #[must_use]
    pub fn starts_run(&self) -> bool {
        self.from.is_finished() && !self.to.is_finished()
    }

    /// Whether the user caused this change, so that it is no news to them: they decided,
    /// they interrupted the task, or they ended a conversation that changed nothing,
    /// after which the task is where it was. `talked` is whether the run was a
    /// conversation. A fix that changed nothing goes back the same way, and is news.
    #[must_use]
    pub fn is_by_user(&self, talked: bool) -> bool {
        let goes_back = talked && (self.from, self.to) == (TaskState::Running, TaskState::Passed);
        self.decision.is_some() || self.interrupted || self.back_from.is_some() || goes_back
    }

    /// Whether this change brings the task back to where it was before its last run,
    /// because the agent changed nothing. Only such an agent leads from Running to a
    /// verdict.
    #[must_use]
    pub fn goes_back(&self) -> bool {
        self.back_from.is_some()
            || (self.from == TaskState::Running
                && matches!(self.to, TaskState::Passed | TaskState::Failed))
    }

    /// The state that tells how the task came to `to`: the one before this change, or
    /// the one of the time that this change brings back.
    #[must_use]
    pub fn previous_state(&self) -> TaskState {
        self.back_from.unwrap_or(self.from)
    }

    /// Whether the user started a conversation about the task with this change. Every
    /// other run starts in another state than Running.
    #[must_use]
    pub fn starts_conversation(&self) -> bool {
        self.starts_run() && self.to == TaskState::Running
    }

    /// Whether the user talks to the agent from this change on, if it says so.
    pub(crate) fn interactive(&self) -> Option<bool> {
        self.retry.as_ref().and_then(|retry| retry.interactive)
    }

    /// Changes the overview of the task, if there is one.
    pub(crate) fn apply_to(self, overview: Option<&mut TaskOverview>, recorded_at: SystemTime) {
        if let Some(overview) = overview {
            overview.change_state(self, recorded_at);
        }
    }

    /// Changes the row of the task `id`.
    pub(crate) fn apply_to_table(
        &self,
        conn: &Connection,
        id: TaskId,
        recorded_at: i64,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "UPDATE tasks SET state = ?2, reason = ?3, state_since = ?4, running_check = NULL, \
             waiting_check = NULL, previous_state = ?5, \
             interactive = COALESCE(?6, interactive), push_failed = NULL, \
             note = CASE WHEN ?7 THEN NULL ELSE note END WHERE id = ?1",
            params![
                id,
                self.to,
                self.reason,
                recorded_at,
                self.previous_state(),
                self.interactive(),
                self.decision.is_some(),
            ],
        )?;
        Ok(())
    }
}

impl TaskOverview {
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

/// The run that the last of `events` belongs to, counted from 1. A run starts
/// with the task and with every change that makes a finished task active or queued
/// again: a recheck, a retry, or a conversation, also one in which nothing happened. It is
/// how many runs the task has had, as the board and `nook status` show it. Only the
/// changes of the state count, so the other events may be left out.
#[must_use]
pub fn current_run(events: &[RecordedEvent]) -> u32 {
    let starts = events.iter().filter(
        |recorded| matches!(&recorded.event, Event::StateChanged(change) if change.starts_run()),
    );
    1 + u32::try_from(starts.count()).unwrap_or(u32::MAX - 1)
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::Duration;

    use super::{StateChanged, TaskCreated};
    use crate::event::{Decider, Decision, Event, Retry, Verdict};
    use crate::fix::protocol::samples::sample_faults;
    use crate::issue::protocol::samples::sample_issue;
    use crate::limit::GateLimit;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskState;

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(
                1,
                Event::TaskCreated(TaskCreated {
                    branch: "nook/7".to_owned(),
                    worktree: "/n/worktrees/app/nook-7".into(),
                    state: TaskState::Queued,
                    reason: "waiting for one of 1 slots".to_owned(),
                    agent: Some("plain".to_owned()),
                    prompt: Some("fix \"it\"".to_owned()),
                    scope: vec!["src/**".parse().unwrap()],
                    interactive: true,
                    issue: Some(sample_issue()),
                    title: Some("Fix \"it\"".parse().unwrap()),
                }),
            ),
            sample_recorded(
                2,
                Event::StateChanged(StateChanged {
                    from: TaskState::Queued,
                    to: TaskState::Preparing,
                    reason: "a slot became free".to_owned(),
                    decision: None,
                    retry: None,
                    interrupted: false,
                    back_from: None,
                    more_time: Vec::new(),
                }),
            ),
            sample_recorded(
                3,
                Event::StateChanged(StateChanged {
                    from: TaskState::NeedsReview,
                    to: TaskState::Verifying,
                    reason: "the user gave more time: \"mutants\" 90m".to_owned(),
                    decision: None,
                    retry: None,
                    interrupted: false,
                    back_from: None,
                    more_time: vec![GateLimit {
                        name: "mutants".to_owned(),
                        timeout: Duration::from_mins(90),
                    }],
                }),
            ),
            sample_recorded(
                17,
                Event::StateChanged(StateChanged {
                    from: TaskState::NeedsReview,
                    to: TaskState::Passed,
                    reason: "the empty change is intended".to_owned(),
                    decision: Some(Decision {
                        by: Decider::User,
                        commit: "c0ffee".to_owned(),
                        verdict: Verdict::Approved {
                            reason: Some("the empty change is intended".to_owned()),
                        },
                    }),
                    retry: None,
                    interrupted: false,
                    back_from: None,
                    more_time: Vec::new(),
                }),
            ),
            sample_recorded(
                21,
                Event::StateChanged(StateChanged {
                    from: TaskState::Failed,
                    to: TaskState::Preparing,
                    reason: "the user asked for a retry".to_owned(),
                    decision: None,
                    retry: Some(Retry {
                        prompt: Some("fix the lint".to_owned()),
                        agent: "plain".to_owned(),
                        interactive: None,
                        fix: Vec::new(),
                    }),
                    interrupted: false,
                    back_from: None,
                    more_time: Vec::new(),
                }),
            ),
            sample_recorded(
                22,
                Event::StateChanged(StateChanged {
                    from: TaskState::Passed,
                    to: TaskState::Running,
                    reason: "the user started a conversation".to_owned(),
                    decision: None,
                    retry: Some(Retry {
                        prompt: None,
                        agent: "plain".to_owned(),
                        interactive: Some(true),
                        fix: sample_faults(),
                    }),
                    interrupted: false,
                    back_from: None,
                    more_time: Vec::new(),
                }),
            ),
            sample_recorded(
                27,
                Event::StateChanged(StateChanged {
                    from: TaskState::Passed,
                    to: TaskState::Merged,
                    reason: "PR #40".to_owned(),
                    decision: None,
                    retry: None,
                    interrupted: false,
                    back_from: None,
                    more_time: Vec::new(),
                }),
            ),
            sample_recorded(
                28,
                Event::StateChanged(StateChanged {
                    from: TaskState::Running,
                    to: TaskState::Error,
                    reason: "the agent was interrupted by the user".to_owned(),
                    decision: None,
                    retry: None,
                    interrupted: true,
                    back_from: None,
                    more_time: Vec::new(),
                }),
            ),
            sample_recorded(
                29,
                Event::StateChanged(StateChanged {
                    from: TaskState::Running,
                    to: TaskState::Failed,
                    reason: "\"test\" exited with code 1".to_owned(),
                    decision: None,
                    retry: None,
                    interrupted: false,
                    back_from: Some(TaskState::Verifying),
                    more_time: Vec::new(),
                }),
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::{Event, RecordedEvent, StateChanged, current_run};
    use crate::store::fixture::{Fixture, created};
    use crate::task::TaskId;
    use crate::task::TaskState::{
        self, Error, Failed, NeedsReview, Passed, Preparing, Queued, Running, Verifying,
    };

    fn change(from: TaskState, to: TaskState) -> StateChanged {
        StateChanged {
            from,
            to,
            reason: "test".to_owned(),
            decision: None,
            retry: None,
            interrupted: false,
            back_from: None,
            more_time: Vec::new(),
        }
    }

    #[test]
    fn a_change_that_brings_a_task_back_is_by_the_user_and_has_the_state_from_before() {
        let failed = change(Verifying, Failed);
        assert!(!failed.is_by_user(true));
        assert_eq!(failed.previous_state(), Verifying);

        let back = StateChanged {
            back_from: Some(NeedsReview),
            ..change(Running, Failed)
        };
        assert!(back.is_by_user(true));
        assert_eq!(back.previous_state(), NeedsReview);
    }

    fn recorded(seq: u64, event: Event) -> RecordedEvent {
        RecordedEvent {
            seq,
            task: TaskId::new(1).unwrap(),
            recorded_at: UNIX_EPOCH,
            event,
        }
    }

    #[test]
    fn a_run_starts_when_a_task_that_has_ended_is_active_again() {
        for (from, to, starts) in [
            (Running, Verifying, false),
            (Verifying, Failed, false),
            (Failed, Verifying, true),
            (NeedsReview, Verifying, true),
            (Error, Verifying, true),
            (NeedsReview, Passed, false),
            (Failed, Preparing, true),
            (Error, Queued, true),
            (Queued, Preparing, false),
        ] {
            assert_eq!(change(from, to).starts_run(), starts, "{from} to {to}");
        }
    }

    #[test]
    fn the_run_is_counted_from_the_events_alone() {
        let changes = [
            (Running, Verifying),
            (Verifying, Failed),
            (Failed, Verifying),
            (Verifying, NeedsReview),
            (NeedsReview, Verifying),
            (Verifying, Error),
        ];
        let events: Vec<RecordedEvent> = changes
            .into_iter()
            .zip(1..)
            .map(|((from, to), seq)| recorded(seq, Event::StateChanged(change(from, to))))
            .collect();

        let runs: Vec<u32> = (0..=events.len())
            .map(|end| current_run(&events[..end]))
            .collect();

        assert_eq!(runs, [1, 1, 1, 2, 2, 3, 3]);
    }

    #[test]
    fn the_title_of_a_task_is_kept_and_rebuilt() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let title = Some("Fix \"it\"".parse().unwrap());
        let with_title = created("nook/1").with_title(title.clone());
        store.create_task(|_| with_title).unwrap();
        store.create_task(|_| created("nook/2")).unwrap();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].given_title, title);
        assert_eq!(tasks[1].given_title, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
    }
}
