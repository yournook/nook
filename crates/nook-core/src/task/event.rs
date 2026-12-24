//! What is recorded about a task and its states.

use std::path::PathBuf;

use nook_agent::ReachedLimit;
use serde::{Deserialize, Serialize};

use crate::dependency::Blocker;
use crate::event::{Decision, Retry};
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::pattern::PathPattern;
use crate::queue::Priority;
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
    /// Whether the label of the issue made the task, so that the issue also changes and
    /// drops it until it starts. `false` in events older than this field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_label: bool,
    /// The tasks that the user wants done before this one starts. Empty in events older than
    /// this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    /// The issues that block that of the task on GitHub. Empty in events older than this
    /// field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<Blocker>,
    /// The priority that the user gave the task, or that the labels of its issue did if
    /// `by_label`. `normal` in events older than this field.
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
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
    /// The limit of the plan at which the agent stopped, if that is why the state changed.
    /// `None` in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limit: Option<ReachedLimit>,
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
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use nook_agent::{Kind, LimitKind, ReachedLimit};

    use super::{StateChanged, TaskCreated};
    use crate::event::{Decider, Decision, Event, Retry, Verdict};
    use crate::issue::event::samples::sample_blockers;
    use crate::limit::GateLimit;
    use crate::protocol::Response;
    use crate::protocol::samples::fix::sample_faults;
    use crate::protocol::samples::issue::sample_issue;
    use crate::protocol::samples::sample_recorded;
    use crate::queue::Priority;
    use crate::task::{TaskId, TaskState};

    pub(crate) fn sample_limit() -> ReachedLimit {
        ReachedLimit {
            agent: Kind::of_template(),
            kind: LimitKind::FiveHours,
            ends_at: UNIX_EPOCH + Duration::from_millis(1_700_010_000_123),
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(
                30,
                Event::StateChanged(StateChanged {
                    from: TaskState::Running,
                    to: TaskState::Error,
                    reason: "usage limit".to_owned(),
                    decision: None,
                    retry: None,
                    interrupted: false,
                    back_from: None,
                    more_time: Vec::new(),
                    usage_limit: Some(sample_limit()),
                }),
            ),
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
                    by_label: true,
                    after: vec![TaskId::new(5).unwrap(), TaskId::new(6).unwrap()],
                    blocked_by: sample_blockers(),
                    priority: Priority::Low,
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
                    usage_limit: None,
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
                    usage_limit: None,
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
                    usage_limit: None,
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
                    usage_limit: None,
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
                    usage_limit: None,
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
                    usage_limit: None,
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
                    usage_limit: None,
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
                    usage_limit: None,
                }),
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::StateChanged;
    use crate::event::{Event, RecordedEvent};
    use crate::store::fixture::{Fixture, created};
    use crate::task::TaskState::{
        self, Error, Failed, NeedsReview, Passed, Preparing, Queued, Running, Verifying,
    };
    use crate::task::{Task, TaskId};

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
            usage_limit: None,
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
    fn a_task_counts_its_runs() {
        let changes = [
            (Running, Verifying),
            (Verifying, Failed),
            (Failed, Verifying),
            (Verifying, NeedsReview),
            (NeedsReview, Verifying),
            (Verifying, Error),
        ];
        let changes = { changes.into_iter() }.map(|(from, to)| change(from, to));
        let created = Event::TaskCreated(created("nook/1"));
        let events = [created]
            .into_iter()
            .chain(changes.map(Event::StateChanged));

        let mut task = None;
        let runs: Vec<u32> = (1..)
            .zip(events)
            .map(|(seq, event)| {
                task = Task::after(task.take(), &recorded(seq, event));
                task.as_ref().unwrap().runs
            })
            .collect();

        assert_eq!(runs, [1, 1, 1, 2, 2, 3, 3]);
    }

    #[test]
    fn the_title_of_a_task_is_kept() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let title = Some("Fix \"it\"".parse().unwrap());
        let with_title = created("nook/1").with_title(title.clone());
        store.create_task(|_| with_title).unwrap();
        store.create_task(|_| created("nook/2")).unwrap();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].given_title, title);
        assert_eq!(tasks[1].given_title, None);
        assert_eq!(fixture.open().tasks().unwrap(), tasks);
    }
}
