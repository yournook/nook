//! Why a task needs a person, where that can be seen, and what helps.
//!
//! This is decided only here, from what is recorded and shown for the task, and everything that
//! tells a person about it uses it. It starts no Git, reads no files, and asks nobody.
//!
//! [`Task::needs_from_person`] says whether there is a reason. [`Task::causes`] puts each into
//! words, also for a client that has only the [`Task`]. [`needs_you`] adds where to look, and the
//! [`Action`]s that help. An action is there only if the same rule accepts it that accepts or
//! refuses it when a person asks for it, see [`Accepted`].
//!
//! The words in [`Cause::text`] and [`Action::does`] are from Nook. What an agent, Git, GitHub, or
//! a log said is only in [`Cause::detail`], in [`Cause::look_at`], and at the end of what a retry
//! does. It is not cleaned for a terminal there, like the reason of a task.

mod action;
mod place;
pub(crate) mod small;

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

pub(crate) use self::action::{Accepted, InTheWay};
pub use self::action::{Action, ActionKind};
pub use self::place::Place;
pub use self::small::SmallStep;
use crate::dependency::describe_stuck;
use crate::event::{CheckOutcome, LeadActed, Signal, SignalKind, unix_millis};
use crate::fix;
use crate::pull_request::{Problem, cut_off};
use crate::status::TaskDetails;
use crate::task::{Need, StoppedBy, Task, TaskState};

/// Why a task needs a person, and what helps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedsYou {
    /// What happened, with what matters most first. Never empty.
    pub causes: Vec<Cause>,
    /// What a person can do, with what helps best first.
    pub actions: Vec<Action>,
}

/// Something because of which a task needs a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cause {
    /// What it is, for a program.
    pub kind: CauseKind,
    /// The same in a few words, for people.
    pub text: String,
    /// What was recorded about it, whole. It can have words of an agent, Git, or GitHub.
    pub detail: Option<String>,
    /// When it is over by itself, if that is known: the limit of the plan of an agent.
    #[serde(rename = "over_at_ms", with = "unix_millis::optional")]
    pub over_at: Option<SystemTime>,
    /// Where it can be seen, with what says the most first. Only the daemon knows it.
    pub look_at: Vec<Place>,
}

/// What a [`Cause`] is. The order says nothing.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, strum::VariantArray,
)]
#[serde(rename_all = "snake_case")]
pub enum CauseKind {
    /// A task that it waits for was dropped or cleaned.
    StuckBehind,
    /// The changes that it is to start with conflict.
    StartConflict,
    /// An issue that blocks its own was closed as not planned.
    NotPlanned,
    /// Its agent waits for the user.
    Answer,
    /// There are signals, or nobody knows more than that it needs review.
    Review,
    /// The only signal is a note of the agent.
    NoteLeft,
    /// The agent changed nothing.
    NothingChanged,
    /// A gate had another result on the same commit.
    ResultChanged,
    /// A person rejected it.
    Rejected,
    /// The agent could not go on in its conversation.
    ConversationGone,
    /// A gate did not pass.
    GateFailed,
    /// No gate failed, but at least one ran out of time.
    GateTimedOut,
    /// The agent reached a limit of its plan.
    LimitReached,
    /// See [`StoppedBy::Preparation`].
    PreparationFailed,
    /// See [`StoppedBy::Agent`].
    AgentFailed,
    /// See [`StoppedBy::AgentTimeout`].
    AgentTimedOut,
    /// See [`StoppedBy::Person`].
    StoppedByPerson,
    /// See [`StoppedBy::Daemon`].
    DaemonStopped,
    /// See [`StoppedBy::GitSettings`].
    GitSettingsChanged,
    /// See [`StoppedBy::Commit`].
    CommitFailed,
    /// See [`StoppedBy::Gate`].
    GateNotRun,
    /// Something stopped it, and Nook does not know what for sure.
    Unknown,
    /// Nook was to start it again by itself, and could not.
    StartFailed,
    /// An earlier task has other changes now.
    EarlierChanged,
    /// Those conflict with its own.
    UpdateConflict,
    /// Nook could not bring them in.
    UpdateFailed,
    /// Its pull request was closed without a merge.
    PullRequestClosed,
    /// Its pull request was merged, and Nook leaves it to a person to close the task.
    PullRequestMerged,
    /// Its pull request was merged, and Nook tries to close the task again and again.
    NotClosed,
    /// Its pull request conflicts with the base branch.
    PullRequestConflict,
    /// Somebody requested changes.
    ChangesRequested,
    /// Checks of the pull request failed.
    CiFailed,
    /// Checks of the pull request ended without a result.
    CiCutOff,
    /// Nook could not push it, or not open its pull request. This alone does not stop the task: it
    /// stays Ready on the board.
    PushFailed,
}

impl CauseKind {
    fn text(self) -> &'static str {
        match self {
            Self::StuckBehind => "a task that it waits for was dropped or cleaned",
            Self::StartConflict => "the changes that it starts with conflict",
            Self::NotPlanned => "an issue that blocks its issue was closed as not planned",
            Self::Answer => "the agent waits for your answer",
            Self::Review => "the changes need your decision",
            Self::NoteLeft => "the agent left you a note",
            Self::NothingChanged => "the agent changed nothing",
            Self::ResultChanged => "a gate had another result on the same commit before",
            Self::Rejected => "a person rejected the changes",
            Self::ConversationGone => "the agent could not go on in its conversation",
            Self::GateFailed => "a gate did not pass",
            Self::GateTimedOut => "a gate ran out of time",
            Self::LimitReached => "the agent reached a limit of its plan",
            Self::PreparationFailed => "the worktree could not be prepared",
            Self::AgentFailed => "the run failed before its gates",
            Self::AgentTimedOut => "the agent ran out of time",
            Self::StoppedByPerson => "a person stopped it",
            Self::DaemonStopped => "the daemon stopped while the task ran",
            Self::GitSettingsChanged => "a Git setting or a branch changed while the task ran",
            Self::CommitFailed => "the changes could not be committed",
            Self::GateNotRun => "the gates came to no result",
            Self::Unknown => "Nook does not know for sure what stopped it",
            Self::StartFailed => "Nook could not start it again by itself",
            Self::EarlierChanged => "an earlier task has other changes now",
            Self::UpdateConflict => "the last changes of an earlier task conflict with its own",
            Self::UpdateFailed => "the last changes of an earlier task could not be brought in",
            Self::PullRequestClosed => "the pull request was closed without a merge",
            Self::PullRequestMerged => "the pull request was merged, but the task is open",
            Self::NotClosed => {
                "the pull request was merged, but Nook cannot close the task and tries again"
            }
            Self::PullRequestConflict => "the pull request conflicts with its base branch",
            Self::ChangesRequested => "changes were requested on the pull request",
            Self::CiFailed => "CI failed",
            // The detail says that it was cut off, and how many times.
            Self::CiCutOff => "CI did not finish",
            Self::PushFailed => "Nook could not push the task or open its pull request",
        }
    }

    fn stopped_by(what: Option<StoppedBy>) -> Self {
        match what {
            Some(StoppedBy::Preparation) => Self::PreparationFailed,
            Some(StoppedBy::Agent) => Self::AgentFailed,
            Some(StoppedBy::AgentTimeout) => Self::AgentTimedOut,
            Some(StoppedBy::Person) => Self::StoppedByPerson,
            Some(StoppedBy::Daemon) => Self::DaemonStopped,
            Some(StoppedBy::GitSettings) => Self::GitSettingsChanged,
            Some(StoppedBy::Commit) => Self::CommitFailed,
            Some(StoppedBy::Gate) => Self::GateNotRun,
            None => Self::Unknown,
        }
    }

    /// What `signals` say that a person has to decide about.
    fn of_signals(signals: &[Signal]) -> Self {
        let has = |kind| signals.iter().any(|signal| signal.kind == kind);
        if has(SignalKind::ResultChanged) {
            Self::ResultChanged
        } else if has(SignalKind::NothingChanged) {
            Self::NothingChanged
        } else if !signals.is_empty() && { signals.iter() }
            .all(|it| it.kind == SignalKind::NoteLeft)
        {
            Self::NoteLeft
        } else {
            Self::Review
        }
    }
}

impl Cause {
    fn new(kind: CauseKind, detail: Option<String>) -> Self {
        Self {
            kind,
            text: kind.text().to_owned(),
            detail,
            over_at: None,
            look_at: Vec::new(),
        }
    }

    /// What happened with what was recorded about it. That is not cleaned for a terminal.
    #[must_use]
    pub fn describe(&self) -> String {
        match &self.detail {
            Some(detail) if !detail.is_empty() => format!("{}: {detail}", self.text),
            _ => self.text.clone(),
        }
    }

    fn of(need: &Need<'_>, task: &Task) -> Self {
        let because = |kind| Self::new(kind, Some(task.reason.clone()));
        match need {
            Need::StuckBehind => {
                Self::new(CauseKind::StuckBehind, Some(task.describe_what_holds_it()))
            }
            Need::StartConflict => {
                let conflict = task.open_conflict().map(ToString::to_string);
                Self::new(CauseKind::StartConflict, conflict)
            }
            Need::NotPlanned => {
                Self::new(CauseKind::NotPlanned, Some(task.describe_what_holds_it()))
            }
            Need::Answer => Self::new(CauseKind::Answer, None),
            Need::Review => because(CauseKind::Review),
            Need::Rejected => because(CauseKind::Rejected),
            Need::ConversationGone => because(CauseKind::ConversationGone),
            Need::CheckFailed => because(CauseKind::GateFailed),
            Need::LimitReached => Self {
                over_at: task.stopped_at_limit.and_then(|stop| stop.limit.ends_at),
                ..because(CauseKind::LimitReached)
            },
            Need::Error => because(CauseKind::stopped_by(task.stopped_by)),
            Need::EarlierChanged => Self::new(CauseKind::EarlierChanged, task.about_earlier()),
            Need::UpdateConflict => {
                let conflict = task.update_conflict.as_ref();
                let detail = conflict.map(|conflict| {
                    let tasks = conflict.built_on.tasks();
                    format!("with {tasks} in {}", conflict.files.join(", "))
                });
                Self::new(CauseKind::UpdateConflict, detail)
            }
            Need::UpdateFailed => Self::new(CauseKind::UpdateFailed, task.why_not_pushed()),
            Need::NotClosed(why) => Self::new(CauseKind::NotClosed, Some((*why).to_owned())),
            Need::PullRequest(problem) => Self::of_problem(problem),
        }
    }

    fn of_problem(problem: &Problem<'_>) -> Self {
        let (kind, detail) = match problem {
            Problem::Closed => (CauseKind::PullRequestClosed, None),
            Problem::Merged => (CauseKind::PullRequestMerged, None),
            Problem::Conflict(base) => (CauseKind::PullRequestConflict, Some(base.to_string())),
            Problem::ChangesRequested(by) => (
                CauseKind::ChangesRequested,
                Some(format!("by {}", by.join(", "))),
            ),
            Problem::ChecksFailed(names) => (CauseKind::CiFailed, Some(names.join(", "))),
            Problem::ChecksCutOff(names, times) => {
                let detail = format!("{}: {}", cut_off(*times), names.join(", "));
                (CauseKind::CiCutOff, Some(detail))
            }
        };
        Self::new(kind, detail)
    }
}

impl Task {
    /// Why the task needs a person, with what matters most first, without where to look. Empty if
    /// it needs nobody. It also has a push that failed, for which the task
    /// [stays Ready](CauseKind::PushFailed).
    #[must_use]
    pub fn causes(&self) -> Vec<Cause> {
        let needs = self.needs_from_person();
        let mut causes: Vec<_> = needs.iter().map(|need| Cause::of(need, self)).collect();
        // After a merge, nothing else about the task matters as much.
        causes.sort_by_key(|cause| {
            !matches!(
                cause.kind,
                CauseKind::PullRequestMerged | CauseKind::NotClosed
            )
        });
        let failed = self.start_failed.as_ref().filter(|_| !causes.is_empty());
        let failed = failed.map(|failed| failed.detail.clone());
        causes.extend(failed.map(|why| Cause::new(CauseKind::StartFailed, Some(why))));
        let is_pushed_alone = { self.push_failed.as_ref() }.is_some_and(|failed| !failed.in_update);
        if self.state == TaskState::Passed && is_pushed_alone {
            causes.push(Cause::new(CauseKind::PushFailed, self.why_not_pushed()));
        }
        causes
    }

    fn describe_what_holds_it(&self) -> String {
        describe_stuck(&self.held_back_by, &self.blocked_by, self.stuck_behind())
    }

    fn why_not_pushed(&self) -> Option<String> {
        { self.push_failed.as_ref() }.map(|failed| failed.detail.clone())
    }
}

/// Why `task` needs a person and what helps, or `None` if it needs nobody. `accepted` says what the
/// rules allow now, and `details` are of the same moment, with whether the task can be resumed.
pub(crate) fn needs_you(
    task: &Task,
    accepted: &Accepted,
    details: &TaskDetails,
) -> Option<NeedsYou> {
    let mut causes = task.causes();
    for cause in &mut causes {
        let kind = match cause.kind {
            CauseKind::Review => CauseKind::of_signals(&details.signals),
            CauseKind::GateFailed if only_ran_out_of_time(details) => CauseKind::GateTimedOut,
            kind => kind,
        };
        cause.kind = kind;
        kind.text().clone_into(&mut cause.text);
        cause.look_at = place::of(kind, details, &accepted.runs);
    }
    let kinds: Vec<_> = causes.iter().map(|cause| cause.kind).collect();
    // What a lead found out about other causes says nothing about these.
    let described: Vec<_> = causes.iter().map(Cause::describe).collect();
    let is_same = |left: &&LeadActed| left.causes == described;
    let found = accepted.left_by_lead.as_ref().filter(is_same);
    if let (Some(left), Some(first)) = (found, causes.first_mut()) {
        // First, because a client can show only a few places.
        first.look_at.insert(0, left.place());
    }
    (!causes.is_empty()).then(|| NeedsYou {
        actions: action::for_causes(&kinds, task, accepted, details),
        causes,
    })
}

/// Whether more time can be enough for each gate that did not pass.
fn only_ran_out_of_time(details: &TaskDetails) -> bool {
    let mut outcomes = fix::failed_gates(details).map(|gate| gate.result.outcome);
    let first = outcomes.next();
    first == Some(CheckOutcome::TimedOut) && outcomes.all(|it| it == CheckOutcome::TimedOut)
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{Action, ActionKind, Cause, CauseKind, NeedsYou, Place};

    /// One with every place, and an action with and without a command.
    pub(crate) fn sample_needs_you() -> NeedsYou {
        let log = |run, file: &str| Place::Log {
            name: "test".to_owned(),
            run,
            files: vec![file.into()],
        };
        let look_at = vec![
            Place::FromLead {
                label: "app".to_owned(),
                text: "the network was away".to_owned(),
            },
            log(Some(2), "/n/projects/app/logs/7/run-2/check-1.stdout"),
            log(None, "/n/projects/app/logs/7/pull-request/2.log"),
            Place::File {
                path: "src/lib.rs".to_owned(),
                line: Some(12),
            },
            Place::Message { run: 2 },
            Place::Diff,
            Place::Page {
                url: "https://github.com/yournook/app/pull/40".to_owned(),
            },
            Place::Worktree {
                path: "/n/worktrees/app/nook-7".into(),
            },
        ];
        NeedsYou {
            causes: vec![Cause {
                over_at: Some(UNIX_EPOCH + Duration::from_millis(1_700_010_000_123)),
                look_at,
                ..Cause::new(CauseKind::LimitReached, Some("exit code 1".to_owned()))
            }],
            actions: vec![
                Action {
                    kind: ActionKind::Resume,
                    command: Some("nook task resume 7".to_owned()),
                    does: "lets the agent go on in its conversation".to_owned(),
                    goes_on: true,
                },
                Action {
                    kind: ActionKind::OnGitHub,
                    command: None,
                    does: "reopen the pull request on GitHub".to_owned(),
                    goes_on: false,
                },
            ],
        }
    }
}

#[cfg(test)]
mod tests;
