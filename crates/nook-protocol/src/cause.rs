//! Why a task needs a person, where that can be seen, and what helps. This is decided only here,
//! from what is recorded and shown for the task. It starts no Git, reads no files, and asks nobody.
//!
//! An action is there only if the same rule accepts it that accepts or refuses it when a person
//! asks for it, see `Accepted`.
//!
//! The words in [`Cause::text`] and [`Action::does`] are from Nook. What an agent, Git, GitHub, or
//! a log said is only in [`Cause::detail`], in [`Cause::look_at`], and at the end of what a retry
//! does. It is not cleaned for a terminal there.

use std::time::SystemTime;

use nook_words::say;
use serde::{Deserialize, Serialize};

pub use self::action::{Action, ActionKind};
pub use self::place::Place;
use crate::dependency::describe_stuck;
use crate::event::{Signal, SignalKind, unix_millis};
use crate::pull_request::Problem;
use crate::task::{Need, StoppedBy, Task, TaskState};

pub mod action;
pub mod place;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedsYou {
    /// What matters most is first. Never empty.
    pub causes: Vec<Cause>,
    /// What helps best is first.
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cause {
    pub kind: CauseKind,
    pub text: String,
    /// What was recorded about it, whole. It can have words of an agent, Git, or GitHub.
    pub detail: Option<String>,
    /// When it is over by itself, if that is known: the limit of the plan of an agent.
    #[serde(rename = "over_at_ms", with = "unix_millis::optional")]
    pub over_at: Option<SystemTime>,
    /// What says the most is first. Only the daemon knows it.
    pub look_at: Vec<Place>,
}

/// The order says nothing.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, strum::VariantArray,
)]
#[serde(rename_all = "snake_case")]
pub enum CauseKind {
    /// A task that it waits for was dropped or cleaned.
    StuckBehind,
    StartConflict,
    /// An issue that blocks its own was closed as not planned.
    NotPlanned,
    /// Its agent waits for the user.
    Answer,
    /// There are signals, or nobody knows more than that it needs review.
    Review,
    /// The only signal is a note of the agent.
    NoteLeft,
    NothingChanged,
    /// A gate had another result on the same commit.
    ResultChanged,
    Rejected,
    ConversationGone,
    GateFailed,
    GateTimedOut,
    /// The agent reached a limit of its plan.
    LimitReached,
    PreparationFailed,
    AgentFailed,
    AgentTimedOut,
    StoppedByPerson,
    DaemonStopped,
    GitSettingsChanged,
    CommitFailed,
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
    /// Nook could not bring the base branch in, with which the pull request has to be up to date.
    BaseFailed,
    /// Nook brought it in again and again, and it moved before each merge.
    BaseMoves,
    /// Its pull request was closed without a merge.
    PullRequestClosed,
    /// Its pull request was merged, and Nook leaves it to a person to close the task.
    PullRequestMerged,
    /// Its pull request was merged, and Nook tries to close the task again and again.
    NotClosed,
    PullRequestConflict,
    ChangesRequested,
    CiFailed,
    /// GitHub took the pull request out of the merge queue.
    TakenOutOfQueue,
    /// Nook could not push it, or not open its pull request. This alone does not stop the task: it
    /// stays Ready on the board.
    PushFailed,
}

impl CauseKind {
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::StuckBehind => say!("a task that it waits for was dropped or cleaned"),
            Self::StartConflict => say!("the changes that it starts with conflict"),
            Self::NotPlanned => say!("an issue that blocks its issue was closed as not planned"),
            Self::Answer => say!("the agent waits for your answer"),
            Self::Review => say!("the changes need your decision"),
            Self::NoteLeft => say!("the agent left you a note"),
            Self::NothingChanged => say!("the agent changed nothing"),
            Self::ResultChanged => say!("a gate had another result on the same commit before"),
            Self::Rejected => say!("a person rejected the changes"),
            Self::ConversationGone => say!("the agent could not go on in its conversation"),
            Self::GateFailed => say!("a gate did not pass"),
            Self::GateTimedOut => say!("a gate ran out of time"),
            Self::LimitReached => say!("the agent reached a limit of its plan"),
            Self::PreparationFailed => say!("the worktree could not be prepared"),
            Self::AgentFailed => say!("the run failed before its gates"),
            Self::AgentTimedOut => say!("the agent ran out of time"),
            Self::StoppedByPerson => say!("a person stopped it"),
            Self::DaemonStopped => say!("the daemon stopped while the task ran"),
            Self::GitSettingsChanged => {
                say!("a Git setting or a branch changed while the task ran")
            }
            Self::CommitFailed => say!("the changes could not be committed"),
            Self::GateNotRun => say!("the gates came to no result"),
            Self::Unknown => say!("nook does not know for sure what stopped it"),
            Self::StartFailed => say!("nook could not start it again by itself"),
            Self::EarlierChanged => say!("an earlier task has other changes now"),
            Self::UpdateConflict => {
                say!("the last changes of an earlier task conflict with its own")
            }
            Self::UpdateFailed => {
                say!("the last changes of an earlier task could not be brought in")
            }
            Self::BaseFailed => {
                say!("nook could not bring the base branch into the pull request")
            }
            Self::BaseMoves => say!(
                "the base branch moved three times in a row before the merge, so merge the pull \
                 request on GitHub now if you may, update it again, or turn on a merge queue there"
            ),
            Self::PullRequestClosed => say!("the pull request was closed without a merge"),
            Self::PullRequestMerged => say!("the pull request was merged, but the task is open"),
            Self::NotClosed => {
                say!("the pull request was merged, but nook cannot close the task and tries again")
            }
            Self::PullRequestConflict => say!("the pull request conflicts with its base branch"),
            Self::ChangesRequested => say!("changes were requested on the pull request"),
            Self::CiFailed => say!("CI failed"),
            Self::TakenOutOfQueue => say!("GitHub took it out of the merge queue"),
            Self::PushFailed => say!("nook could not push the task or open its pull request"),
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

    #[must_use]
    pub fn of_signals(signals: &[Signal]) -> Self {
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

    /// Not cleaned for a terminal.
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
                    say!(
                        "with {tasks} in {files}",
                        tasks,
                        files = conflict.files.join(", ")
                    )
                });
                Self::new(CauseKind::UpdateConflict, detail)
            }
            Need::UpdateFailed => Self::new(CauseKind::UpdateFailed, task.why_not_pushed()),
            Need::BaseFailed => Self::new(CauseKind::BaseFailed, task.why_not_pushed()),
            Need::BaseMoves => Self::new(CauseKind::BaseMoves, None),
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
                Some(say!("by {people}", people = by.join(", "))),
            ),
            Problem::ChecksFailed(names) => (CauseKind::CiFailed, Some(names.join(", "))),
            Problem::TakenOutOfQueue(reason) => {
                (CauseKind::TakenOutOfQueue, reason.map(str::to_owned))
            }
        };
        Self::new(kind, detail)
    }
}

impl Task {
    /// What matters most is first, without where to look. Empty if the task needs nobody. It also
    /// has a push that failed for good, for which the task [stays Ready](CauseKind::PushFailed).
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
        let is_pushed_alone = { self.push_failed.as_ref() }
            .is_some_and(|failed| !failed.in_update && !failed.tries_again);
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

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{Action, ActionKind, Cause, CauseKind, NeedsYou, Place};
    use std::time::{Duration, UNIX_EPOCH};

    #[must_use]
    pub fn sample_needs_you() -> NeedsYou {
        let log = |run, file: &str| Place::Log {
            name: "test".to_owned(),
            run,
            files: vec![file.into()],
        };
        let look_at = vec![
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
