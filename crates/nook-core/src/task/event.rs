//! What is recorded about a task and its states.

use std::path::PathBuf;

use nook_agent::ReachedLimit;
use serde::{Deserialize, Serialize};

use crate::config::Failure;
use crate::dependency::Blocker;
use crate::event::{Decision, Retry};
use crate::file_plan::FromFile;
use crate::issue::Issue;
use crate::lead::event::ByLead;
use crate::limit::GateLimit;
use crate::limit_wait::LimitStep;
use crate::pattern::PathPattern;
use crate::pull_request::AppliedRule;
use crate::queue::Priority;
use crate::reach::Reach;
use crate::retry_stop::RunEnd;
use crate::task::{StoppedBy, TaskId, TaskState, TaskTitle};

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
    /// What the user wrote. `None` if they started a conversation without a prompt, and for a
    /// [trial](crate::trial) of the gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The name of the agent. `None` for a [trial](crate::trial) of the gates, which runs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The files that the user expects the task to change. Empty if the user gave
    /// no scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// Whether the user talks to the agent on a terminal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interactive: bool,
    /// The issue that the user started the task from, as they read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    /// The title that the user gave the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
    /// Whether the label of the issue made the task, so that the issue also changes and
    /// drops it until it starts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_label: bool,
    /// The tasks that the user wants done before this one starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    /// The issues that block that of the task on GitHub.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<Blocker>,
    /// The priority that the user gave the task, or that the labels of its issue did if
    /// `by_label`.
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
    /// The file that describes the task, if it was created with `nook run --file` and the file is
    /// in the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_file: Option<Box<FromFile>>,
    /// The projects that its agent can read, if it is not only its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<Reach>,
    /// The lead that made the task, if no person did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_lead: Option<Box<ByLead>>,
}

/// The data of [`Event::StateChanged`]. The task moved to another state.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own that few changes have"
)]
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
    /// Whether the user interrupted the task with this change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// Whether the agent goes on in the conversation that it had, because the user resumed the
    /// task with this change, or because it is an `auto_retry` that found one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resumes: bool,
    /// Whether the agent starts in a new conversation if the one in which it was to go on is gone
    /// by then, because the user asked for a retry in that case. Otherwise they are asked. Without
    /// `resumes`, it was gone already, and this is that retry. In both cases, the new conversation
    /// begins with everything that they asked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub or_anew: bool,
    /// Whether the state changed because the agent cannot go on in its conversation: that is gone,
    /// or a variable in the environment decides about the login, without which it goes on again.
    /// The task is Failed then, and the user is asked what to do.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conversation_gone: bool,
    /// Whether Nook lost sight of the agent, for example because the daemon was killed, and
    /// nothing says that it had begun. What it was told then counts as not delivered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_in_doubt: bool,
    /// The state from which the task once came to `to`, if this change brings it back
    /// there after a conversation in which nothing happened. The reason and the decision
    /// are then those of that time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_from: Option<TaskState>,
    /// The new limits of the gates that did not finish, if the person let them go on
    /// with more time in a recheck. The other gates keep their results then. Each
    /// limit applies to the later runs of the task too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_time: Vec<GateLimit>,
    /// The limit of the plan at which the agent stopped, if that is why the state changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limit: Option<ReachedLimit>,
    /// Why nothing came of what the agent was told, if that is so. It then counts as not
    /// delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unused: Option<Unused>,
    /// What went wrong, if the agent could fix that by itself. It is there whether or not
    /// `[retry]` lets it. It is only there if the Git settings were compared after the run, and a
    /// change of them is recorded before this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// Whether Nook started this run by itself, as `[retry]` says. The next change to a state
    /// that is finished says how the run ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_retry: bool,
    /// The rule about its closed pull request that dropped the task, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Box<AppliedRule>>,
    /// Whether the task waits for the end of `usage_limit` from this change on, Nook started this
    /// run by itself because a limit was over, or that run ended before its agent started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_step: Option<LimitStep>,
    /// How the run ended with this change, if that can say something about what is outside of its
    /// task. After an automatic retry it counts for the [stop](crate::retry_stop) of those of the
    /// project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_end: Option<RunEnd>,
    /// What stopped the task, if it is in Error since this change. An older Nook did not record it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
    /// Whether a person decided with this change while Nook could not tell which commits the branch
    /// has. What it finds there next can be from before that, so only a person lets its gates run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub branch_unread: bool,
}

/// Follows the reason of a run that ended before the user could stop it.
const STOPPED_TOO: &str = "; the user stopped the task";

/// Why nothing came of what an agent was told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unused {
    /// The agent did not start, and the task went back to where it was, or its checks ran at once.
    /// The reason of the change says why.
    NotStarted,
    /// The agent failed, told Nook of no operation, and changed nothing. Its kind often cannot
    /// tell Nook of what it does, so nobody knows whether it began.
    ///
    /// If the task goes on to its checks, they run only because of something else: nothing happened
    /// in the new conversation, or the agent was never heard and probably did not begin. As in a task
    /// that goes back, the conversation before that one is the last one again.
    DidNothing,
}

impl StateChanged {
    /// Whether this change starts a new run of the task: a task that had ended
    /// is active again, or is queued to be, or its agent is [asked](Self::asks_to_solve) to solve a
    /// conflict.
    #[must_use]
    pub fn starts_run(&self) -> bool {
        (self.from.is_finished() && !self.to.is_finished()) || self.asks_to_solve()
    }

    /// Whether Nook asks the agent with this change to solve a conflict with the base branch before
    /// the gates. That is a run of its own, but it goes on with the one before: nobody began it, so
    /// whatever counts the runs of a person or those of Nook leaves it out.
    #[must_use]
    pub fn asks_to_solve(&self) -> bool {
        (self.from, self.to) == (TaskState::Verifying, TaskState::Running)
    }

    /// Whether Nook starts the agent with this change by itself, so that nobody wrote anything for
    /// the run: an automatic retry, or a resume after a limit.
    #[must_use]
    pub fn is_by_nook(&self) -> bool {
        self.auto_retry || self.limit_step == Some(LimitStep::Over)
    }

    /// Whether Nook may start the task again by itself after this end of a run: a retry, or a resume
    /// once the limit of the plan is over. If an agent ran, both need the Git settings to be
    /// compared.
    pub(crate) fn lets_nook_go_on(&self) -> bool {
        let waits = [LimitStep::Waits, LimitStep::StillWaits].map(Some);
        self.failure.is_some() || waits.contains(&self.limit_step)
    }

    /// Makes this the end of a run whose task the user stopped before it was recorded. What came of
    /// the run stays as it is, but Nook does not start the task again by itself.
    pub(crate) fn stop_by_user(&mut self) {
        (self.failure, self.limit_step) = (None, None);
        self.interrupted = true;
        self.reason.push_str(STOPPED_TOO);
    }

    /// Whether only a person lets the gates run on what was pushed before this end of a run: they
    /// stopped it, or something in it changed the settings of Git, so that Nook cannot tell what else
    /// that did.
    pub(crate) fn leaves_pushes_to_person(&self) -> bool {
        // A gate can have failed before the stop. Then only `interrupted` says it.
        let by_what = [StoppedBy::Person, StoppedBy::GitSettings].map(Some);
        self.interrupted || by_what.contains(&self.stopped_by)
    }

    /// Why the run ended by itself, if the user stopped the task [only before that was
    /// recorded](Self::stop_by_user). What went wrong after that can follow it.
    pub(crate) fn end_before_stop(&self) -> Option<String> {
        let (before, after) = self.reason.rsplit_once(STOPPED_TOO)?;
        self.interrupted.then(|| format!("{before}{after}"))
    }

    /// Whether the user caused this change, so that it is no news to them: they decided,
    /// they interrupted the task, or they ended a conversation that changed nothing,
    /// after which the task is where it was. `talked` is whether the run was a
    /// conversation. A fix that changed nothing goes back the same way, and is news, and so is
    /// a conversation that never began.
    #[must_use]
    pub fn is_by_user(&self, talked: bool) -> bool {
        if self.unused == Some(Unused::NotStarted) {
            return false;
        }
        let goes_back = talked && (self.from, self.to) == (TaskState::Running, TaskState::Passed);
        self.decision.is_some() || self.interrupted || self.back_from.is_some() || goes_back
    }

    /// Whether this change brings the task back to where it was before its last run,
    /// because the agent changed nothing. Only such an agent leads from Running to a
    /// verdict, and from Preparing only one whose conversation is gone.
    #[must_use]
    pub fn goes_back(&self) -> bool {
        self.back_from.is_some()
            || (matches!(self.from, TaskState::Preparing | TaskState::Running)
                && matches!(self.to, TaskState::Passed | TaskState::Failed))
    }

    /// Whether the task stopped with this change without having done what it should. A decision of
    /// a person is no stop, nor is the end of a run that changed nothing.
    pub(crate) fn is_stop(&self) -> bool {
        let is_end = matches!(self.to, TaskState::Failed | TaskState::Error);
        self.conversation_gone || (is_end && self.decision.is_none() && !self.goes_back())
    }

    /// The state that tells how the task came to `to`: the one before this change, or
    /// the one of the time that this change brings back.
    #[must_use]
    pub fn previous_state(&self) -> TaskState {
        self.back_from.unwrap_or(self.from)
    }

    /// Whether the user started a conversation about the task with this change. Every
    /// other run of a task that had ended starts in another state than Running.
    #[must_use]
    pub fn starts_conversation(&self) -> bool {
        self.from.is_finished() && self.to == TaskState::Running
    }

    /// Whether the user talks to the agent from this change on, if it runs one again.
    pub(crate) fn interactive(&self) -> Option<bool> {
        self.retry.as_ref().map(|retry| retry.interactive)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use nook_agent::{Kind, LimitKind, ReachedLimit};

    use super::{StateChanged, TaskCreated, Unused};
    use crate::config::Failure;
    use crate::event::{Decider, Decision, Event, Retry, Verdict};
    use crate::file_plan::event::samples::sample_from_file;
    use crate::issue::event::samples::sample_blockers;
    use crate::lead::event::samples::sample_by_lead;
    use crate::limit::GateLimit;
    use crate::protocol::Response;
    use crate::protocol::samples::fix::sample_faults;
    use crate::protocol::samples::issue::sample_issue;
    use crate::protocol::samples::sample_recorded;
    use crate::queue::Priority;
    use crate::reach::event::samples::sample_reach;
    use crate::store::fixture::change;
    use crate::task::{TaskId, TaskState};

    pub(crate) fn sample_limit() -> ReachedLimit {
        ReachedLimit {
            agent: Kind::of_template(),
            kind: LimitKind::FiveHours,
            ends_at: Some(UNIX_EPOCH + Duration::from_millis(1_700_010_000_123)),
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
                    resumes: false,
                    or_anew: false,
                    conversation_gone: false,
                    agent_in_doubt: false,
                    back_from: None,
                    more_time: Vec::new(),
                    usage_limit: Some(sample_limit()),
                    unused: None,
                    failure: None,
                    auto_retry: false,
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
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
                    from_file: Some(sample_from_file()),
                    reach: Some(sample_reach()),
                    by_lead: Some(Box::new(sample_by_lead())),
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
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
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
                    resumes: false,
                    or_anew: false,
                    conversation_gone: false,
                    agent_in_doubt: false,
                    back_from: None,
                    more_time: vec![GateLimit {
                        name: "mutants".to_owned(),
                        timeout: Duration::from_mins(90),
                    }],
                    usage_limit: None,
                    unused: None,
                    failure: None,
                    auto_retry: false,
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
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
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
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
                        interactive: false,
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
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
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
                        interactive: true,
                        fix: sample_faults(),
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
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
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
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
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
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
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
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
                }),
            ),
            sample_recorded(
                31,
                Event::StateChanged(StateChanged {
                    from: TaskState::Passed,
                    to: TaskState::Queued,
                    reason: "the user resumed the task".to_owned(),
                    decision: None,
                    retry: Some(Retry {
                        prompt: Some("add a test".to_owned()),
                        agent: "plain".to_owned(),
                        interactive: false,
                        fix: Vec::new(),
                    }),
                    interrupted: false,
                    resumes: true,
                    or_anew: false,
                    conversation_gone: false,
                    agent_in_doubt: false,
                    back_from: None,
                    more_time: Vec::new(),
                    usage_limit: None,
                    unused: None,
                    failure: None,
                    auto_retry: false,
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
                }),
            ),
            sample_recorded(
                32,
                Event::StateChanged(StateChanged {
                    from: TaskState::Running,
                    to: TaskState::Failed,
                    reason: "its conversation is gone".to_owned(),
                    decision: None,
                    retry: None,
                    interrupted: false,
                    resumes: false,
                    or_anew: false,
                    conversation_gone: true,
                    agent_in_doubt: false,
                    back_from: None,
                    more_time: Vec::new(),
                    usage_limit: None,
                    unused: None,
                    failure: None,
                    auto_retry: false,
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
                }),
            ),
            sample_recorded(
                33,
                Event::StateChanged(StateChanged {
                    from: TaskState::Running,
                    to: TaskState::Error,
                    reason: "daemon stopped unexpectedly".to_owned(),
                    decision: None,
                    retry: None,
                    interrupted: false,
                    resumes: false,
                    or_anew: false,
                    conversation_gone: false,
                    agent_in_doubt: true,
                    back_from: None,
                    more_time: Vec::new(),
                    usage_limit: None,
                    unused: None,
                    failure: None,
                    auto_retry: false,
                    rule: None,
                    limit_step: None,
                    run_end: None,
                    stopped_by: None,
                    branch_unread: false,
                }),
            ),
            sample_recorded(
                34,
                Event::StateChanged(StateChanged {
                    unused: Some(Unused::DidNothing),
                    failure: Some(Failure::Agent),
                    ..change(TaskState::Running, TaskState::Error, "exited with code 1")
                }),
            ),
            sample_recorded(
                35,
                Event::StateChanged(StateChanged {
                    back_from: Some(TaskState::Verifying),
                    unused: Some(Unused::NotStarted),
                    ..change(TaskState::Running, TaskState::Failed, "it did not start")
                }),
            ),
            sample_recorded(
                35,
                Event::StateChanged(StateChanged {
                    failure: Some(Failure::Timeout),
                    ..change(TaskState::Running, TaskState::Error, "it timed out")
                }),
            ),
            sample_recorded(
                36,
                Event::StateChanged(StateChanged {
                    resumes: true,
                    auto_retry: true,
                    ..change(TaskState::Error, TaskState::Queued, "retried automatically")
                }),
            ),
            sample_recorded(
                37,
                Event::StateChanged(StateChanged {
                    resumes: true,
                    or_anew: true,
                    ..change(TaskState::Error, TaskState::Queued, "the user resumed it")
                }),
            ),
        ]
    }
}

#[cfg(test)]
mod tests;
