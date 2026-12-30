//! What a person can do about a task, with what helps best first.

use serde::{Deserialize, Serialize};

use super::CauseKind;
use super::place::Runs;
use crate::dependency::{Holder, issue_of};
use crate::event::{LeadActed, SignalKind};
use crate::queue::Reschedule;
use crate::status::{TaskDetails, did_not_finish};
use crate::task::history::History;
use crate::task::{NotClosed, Task, TaskId, TaskState};
use crate::transition::{Trigger, allows};
use crate::{decision, fix, recheck, retry, scheduler};

/// Something that a person can do about a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    /// What it is, for a program.
    pub kind: ActionKind,
    /// The command to type. `None` if there is none, because it is done outside of Nook or in
    /// another task.
    pub command: Option<String>,
    /// What it does, in a few words. It can have the text of an error, such as why the agent cannot
    /// go on in its conversation, which can name a file.
    pub does: String,
    /// Whether it takes the task on: the first one, and each decision right after it. The others
    /// can be done instead.
    #[serde(default)]
    pub goes_on: bool,
}

/// What an [`Action`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// Answers the agent in its terminal.
    Attach,
    Approve,
    Reject,
    /// Lets the agent fix what is wrong.
    Fix,
    /// Lets the agent go on in its conversation.
    Resume,
    /// Starts the agent in a new conversation.
    Retry,
    /// Runs the gates again.
    Recheck,
    /// Runs those that ran out of time again, with more of it.
    MoreTime,
    /// Brings in the last changes of the earlier tasks.
    Update,
    /// Runs the checks on GitHub again.
    RerunCi,
    /// Pushes the task, and opens a pull request if none is open.
    OpenPullRequest,
    /// Takes something away from what the task waits for.
    Change,
    /// Shows what can be done for all tasks that wait for one that was given up.
    Behind,
    /// Corrects another task.
    CorrectOther,
    /// Corrects the settings, without which Nook refuses what would help.
    CorrectSettings,
    /// Waits with a command that would help, because something holds it back for now.
    Wait,
    /// Changes something on GitHub.
    #[serde(rename = "on_github")]
    OnGitHub,
    /// Closes the task and removes its worktree.
    Clean,
    /// Gives the task up.
    Drop,
}

/// What only the history of a task says: which run a cause is from, and the rules that need it. The
/// other rules need only the task and its details, see [`is_accepted`].
#[expect(clippy::struct_excessive_bools, reason = "each is one rule")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Accepted {
    decision: bool,
    update: bool,
    /// The tasks that have to be done before an update.
    update_waits_for: Vec<Holder>,
    recheck: bool,
    more_time: bool,
    pub(super) runs: Runs,
    /// What a lead found out about the task, which it left to the person.
    pub(super) left_by_lead: Option<LeadActed>,
    in_the_way: InTheWay,
}

/// What refuses a command now although the task allows it, in the words of the refusal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InTheWay {
    /// Why the settings of the project cannot be read.
    pub(crate) settings: Option<String>,
    /// Why the agent that a fix would start cannot have the task, as the settings are. Whether a
    /// resume is possible says [`TaskDetails::if_resumed`].
    pub(crate) fix: Option<String>,
    /// The same for a retry.
    pub(crate) retry: Option<String>,
    /// Why no gate starts.
    pub(crate) room: Option<String>,
}

impl InTheWay {
    /// The action instead of `action`, if that would be refused.
    pub(super) fn instead_of(&self, action: Action) -> Action {
        use ActionKind::{
            Clean, Drop, Fix, MoreTime, OpenPullRequest, Recheck, Resume, Retry, Update,
        };
        let kind = action.kind;
        let reads_settings = matches!(
            kind,
            Fix | Resume | Retry | Recheck | MoreTime | Update | OpenPullRequest | Clean | Drop
        );
        let settings = self.settings.as_ref().filter(|_| reads_settings);
        let agent = match kind {
            Fix => &self.fix,
            Retry => &self.retry,
            _ => &None,
        };
        if let Some(why) = settings.or(agent.as_ref()) {
            return Action {
                kind: ActionKind::CorrectSettings,
                command: None,
                does: format!("correct the settings of Nook: {why}"),
                goes_on: false,
            };
        }
        // The others wait in the queue.
        let room = { self.room.as_ref() }.filter(|_| matches!(kind, Recheck | MoreTime | Update));
        match (room, &action.command) {
            (Some(why), Some(command)) => Action {
                kind: ActionKind::Wait,
                command: None,
                does: format!("wait with `{command}`, which {}: {why}", action.does),
                goes_on: false,
            },
            _ => action,
        }
    }
}

impl Accepted {
    /// `not_done` are the tasks that `task` needs and that are [not done](crate::start::not_done).
    pub(crate) fn of(
        task: &Task,
        history: &History,
        not_done: Vec<Holder>,
        in_the_way: InTheWay,
    ) -> Self {
        let slow = did_not_finish(&history.checks, history.found.run);
        let is_checkable = |more_time: &[_]| {
            recheck::ensure_checkable(task, history, more_time).is_ok()
                && (task.by_hand.is_some() || recheck::verified(task.id, history).is_ok())
        };
        Self {
            decision: decision::ensure_decidable(task, history).is_ok(),
            update: scheduler::ensure_updatable(task, history).is_ok()
                && recheck::verified(task.id, history).is_ok(),
            update_waits_for: not_done,
            recheck: is_checkable(&[]),
            more_time: !slow.is_empty() && is_checkable(&slow),
            runs: Runs::of(history),
            left_by_lead: history.left_by_lead.clone(),
            in_the_way,
        }
    }
}

/// Whether the task allows it, as far as that is known without Git and GitHub. What refuses it all
/// the same is [`InTheWay`].
fn is_accepted(kind: ActionKind, task: &Task, by: &Accepted, details: &TaskDetails) -> bool {
    // Git refuses to approve, to update, or to push a branch that has other commits.
    let is_as_recorded = task.by_hand.is_none();
    match kind {
        ActionKind::Attach => task.waits_for_user(),
        ActionKind::Approve => by.decision && is_as_recorded,
        ActionKind::Reject => by.decision,
        ActionKind::Fix => task.can_be_fixed() && fix::has_faults(details),
        ActionKind::Resume => details.if_resumed.is_some(),
        ActionKind::Retry => retry::ensure_retryable(task).is_ok(),
        ActionKind::Recheck => by.recheck,
        ActionKind::MoreTime => by.more_time,
        ActionKind::Update => {
            by.update_waits_for.is_empty() && has_to_update(task, by) && is_as_recorded
        }
        ActionKind::RerunCi => task.checks_to_run_again().is_ok(),
        ActionKind::OpenPullRequest => {
            task.commit_to_push().is_ok() && task.too_early().is_none() && is_as_recorded
        }
        ActionKind::Clean => allows(task.state, Trigger::Clean),
        // What keeps the task from being closed keeps it from being dropped too, unless that is about
        // what was merged. A drop does not ask for it.
        ActionKind::Drop => {
            let fails = matches!(task.not_closed, Some(NotClosed::Fails(_)));
            allows(task.state, Trigger::Drop) && !fails
        }
        // They are named only where they help.
        ActionKind::Change
        | ActionKind::Behind
        | ActionKind::CorrectOther
        | ActionKind::CorrectSettings
        | ActionKind::Wait
        | ActionKind::OnGitHub => true,
    }
}

/// Whether an update helps as soon as every task that it needs is done.
fn has_to_update(task: &Task, by: &Accepted) -> bool {
    // It would find the same conflict again.
    by.update && task.may_need_update() && task.update_conflict.is_none()
}

/// What has to come first if `kind` would help, but is not accepted yet.
fn before(kind: ActionKind, task: &Task, by: &Accepted) -> Vec<Action> {
    let is_about_the_commit = matches!(
        kind,
        ActionKind::Approve | ActionKind::Update | ActionKind::OpenPullRequest
    );
    if is_about_the_commit && task.by_hand.is_some() {
        let recheck = by.recheck.then(|| Action {
            kind: ActionKind::Recheck,
            command: command(ActionKind::Recheck, task.id),
            does: "runs the gates on the commits that a person made".to_owned(),
            goes_on: false,
        });
        return recheck.into_iter().collect();
    }
    if kind != ActionKind::Update || !has_to_update(task, by) {
        return Vec::new();
    }
    // One that a person has closed does not get done.
    let open = { by.update_waits_for.iter() }.filter(|other| !other.state.is_closed());
    open.map(|other| Action {
        kind: ActionKind::CorrectOther,
        command: None,
        does: format!(
            "let task {} pass, so that this one can get its changes",
            other.task
        ),
        goes_on: false,
    })
    .collect()
}

/// What helps for each of `causes`, with what helps for the first one first. To give the task up
/// is always last.
pub(super) fn for_causes(
    causes: &[CauseKind],
    task: &Task,
    accepted: &Accepted,
    details: &TaskDetails,
) -> Vec<Action> {
    let mut actions: Vec<Action> = Vec::new();
    // An earlier task can change after this one stopped, whatever it stopped for. If one was only
    // merged, there is often nothing to bring in.
    let update = ActionKind::Update;
    let has_news = task.is_behind() && is_accepted(update, task, accepted, details);
    let update = has_news.then_some(update);
    for &cause in causes {
        let best = best_for(cause, task, details).into_iter().chain(update);
        let best = best.flat_map(|kind| {
            if !is_accepted(kind, task, accepted, details) {
                return before(kind, task, accepted);
            }
            vec![Action {
                kind,
                command: command(kind, task.id),
                does: does(kind, cause, causes, details),
                goes_on: false,
            }]
        });
        let best = best.map(|action| accepted.in_the_way.instead_of(action));
        for action in ways_on(cause, task).into_iter().chain(best) {
            let is_same = |it: &Action| {
                (it.kind, &it.command) == (action.kind, &action.command)
                    && (it.command.is_some() || it.does == action.does)
            };
            if !actions.iter().any(is_same) {
                actions.push(action);
            }
        }
    }
    actions.sort_by_key(|action| action.kind == ActionKind::Drop);
    let mut is_next = true;
    for (at, action) in actions.iter_mut().enumerate() {
        let decides = matches!(action.kind, ActionKind::Approve | ActionKind::Reject);
        is_next &= at == 0 || decides;
        action.goes_on = is_next;
    }
    actions
}

/// What helps for `cause`, the best first, whether or not it is accepted now.
fn best_for(cause: CauseKind, task: &Task, details: &TaskDetails) -> Vec<ActionKind> {
    use ActionKind::{
        Approve, Attach, Clean, Drop, Fix, MoreTime, OpenPullRequest, Recheck, Reject, RerunCi,
        Resume, Retry, Update,
    };
    match cause {
        // The rest of what helps names other tasks.
        CauseKind::StuckBehind | CauseKind::StartConflict | CauseKind::NotPlanned => vec![Drop],
        CauseKind::Answer => vec![Attach],
        CauseKind::NoteLeft | CauseKind::NothingChanged => vec![Approve, Resume, Reject, Drop],
        CauseKind::Review | CauseKind::ResultChanged => {
            let has_changed_earlier = { details.signals.iter() }
                .any(|signal| signal.kind == SignalKind::EarlierTaskChanged);
            let first = if task.update_conflict.is_some() {
                vec![Fix]
            } else if has_changed_earlier {
                vec![Update]
            } else {
                vec![MoreTime]
            };
            [first, vec![Approve, Reject, Resume, Recheck, Drop]].concat()
        }
        CauseKind::Rejected => vec![Resume, Retry, Drop],
        CauseKind::ConversationGone => vec![Retry, Resume, Recheck, Fix, Drop],
        CauseKind::GateFailed => vec![Fix, MoreTime, Resume, Retry, Recheck, Drop],
        CauseKind::GateTimedOut => vec![MoreTime, Fix, Resume, Retry, Recheck, Drop],
        CauseKind::PreparationFailed => vec![Retry, Resume, Drop],
        CauseKind::LimitReached
        | CauseKind::AgentFailed
        | CauseKind::AgentTimedOut
        | CauseKind::StoppedByPerson
        | CauseKind::DaemonStopped
        | CauseKind::CommitFailed
        | CauseKind::Unknown => vec![Resume, Retry, Recheck, Drop],
        CauseKind::GitSettingsChanged | CauseKind::GateNotRun => {
            vec![Recheck, Resume, Retry, Drop]
        }
        // What it was to do is named by the cause before it.
        CauseKind::StartFailed => vec![],
        CauseKind::EarlierChanged | CauseKind::UpdateFailed => vec![Update, Resume, Drop],
        CauseKind::PullRequestClosed => vec![Fix, OpenPullRequest, Drop],
        CauseKind::PullRequestMerged => vec![OpenPullRequest, Clean, Drop],
        // Another pull request could show again what was merged already.
        CauseKind::NotClosed => vec![Clean, Drop],
        CauseKind::UpdateConflict
        | CauseKind::PullRequestConflict
        | CauseKind::ChangesRequested => vec![Fix, Resume, Drop],
        CauseKind::CiFailed | CauseKind::CiCutOff if task.runs_ci_again_first() => {
            vec![RerunCi, Fix, Resume, Drop]
        }
        CauseKind::CiFailed | CauseKind::CiCutOff => vec![Fix, RerunCi, Resume, Drop],
        CauseKind::PushFailed => vec![OpenPullRequest, Drop],
    }
}

/// The command that does it. `None` for what [`ways_on`] names, which says more than the kind.
fn command(kind: ActionKind, id: TaskId) -> Option<String> {
    let words = match kind {
        ActionKind::Attach => format!("attach {id}"),
        ActionKind::Approve => format!("approve {id}"),
        ActionKind::Reject => format!("reject {id} --reason TEXT"),
        ActionKind::Fix => format!("fix {id}"),
        ActionKind::Resume => format!("resume {id}"),
        ActionKind::Retry => format!("retry {id}"),
        ActionKind::Recheck => format!("recheck {id}"),
        ActionKind::MoreTime => format!("recheck {id} --more-time"),
        ActionKind::Update => format!("update {id}"),
        ActionKind::RerunCi => format!("rerun-ci {id}"),
        ActionKind::OpenPullRequest => format!("pr {id}"),
        ActionKind::Clean => format!("clean {id}"),
        ActionKind::Drop => format!("drop {id}"),
        ActionKind::Change
        | ActionKind::Behind
        | ActionKind::CorrectOther
        | ActionKind::CorrectSettings
        | ActionKind::Wait
        | ActionKind::OnGitHub => return None,
    };
    Some(format!("nook task {words}"))
}

/// What a fix does for all of `causes`, because the agent gets all that is wrong at once. Only
/// gates and checks have logs.
fn fix_does(causes: &[CauseKind]) -> &'static str {
    const WITH_LOGS: &str = "gives the agent what is wrong, with the end of the logs";
    let each = causes.iter().filter_map(|cause| match cause {
        CauseKind::GateFailed
        | CauseKind::GateTimedOut
        | CauseKind::CiFailed
        | CauseKind::CiCutOff => Some(WITH_LOGS),
        CauseKind::ChangesRequested => Some("gives the review to the agent"),
        CauseKind::PullRequestConflict => Some("lets the agent merge the base branch"),
        // A review names a fix only after an update that found a conflict.
        CauseKind::UpdateConflict | CauseKind::Review | CauseKind::ResultChanged => {
            Some("lets the agent merge the new changes")
        }
        CauseKind::PullRequestClosed => Some("lets the agent do it another way"),
        _ => None,
    });
    let mut each: Vec<_> = each.collect();
    each.dedup();
    match each[..] {
        [only] => only,
        _ if each.contains(&WITH_LOGS) => WITH_LOGS,
        _ => "gives the agent what is wrong",
    }
}

/// What it does for `cause`, which is one of `causes`.
fn does(kind: ActionKind, cause: CauseKind, causes: &[CauseKind], details: &TaskDetails) -> String {
    let words = match (kind, cause) {
        (ActionKind::Attach, _) => "shows the agent, so that you can answer it",
        (ActionKind::Approve, CauseKind::NoteLeft) => "says that you have read it",
        (ActionKind::Approve, CauseKind::NothingChanged) => "accepts that nothing was to change",
        (ActionKind::Approve, _) => "accepts the changes as they are",
        (ActionKind::Reject, _) => "says that the result is not good, and why",
        (ActionKind::Fix, _) => fix_does(causes),
        (ActionKind::Resume, CauseKind::LimitReached) => {
            "once the limit is over, lets the agent go on in its conversation"
        }
        (ActionKind::Resume, CauseKind::PreparationFailed) => {
            "once what failed is corrected outside of Nook, lets the agent go on in its conversation"
        }
        (ActionKind::Resume, _) => "lets the agent go on in its conversation",
        (ActionKind::Retry, _) => return retry_does(cause, details),
        (ActionKind::Recheck, _) => "runs the gates again, without the agent",
        (ActionKind::MoreTime, _) => "runs the gates that ran out of time again, with more of it",
        (ActionKind::Update, _) => "brings the changes in and runs the gates again",
        (ActionKind::RerunCi, _) => "runs the checks on GitHub again",
        (ActionKind::OpenPullRequest, CauseKind::PushFailed) => "tries the push again",
        (ActionKind::OpenPullRequest, _) => "opens a new pull request",
        (ActionKind::Clean, CauseKind::NotClosed) => "tries at once to close the task",
        (ActionKind::Clean, _) => "closes the task and removes its worktree",
        (ActionKind::Drop, _) => "gives the task up, and keeps its branch",
        (
            ActionKind::Change
            | ActionKind::Behind
            | ActionKind::CorrectOther
            | ActionKind::CorrectSettings
            | ActionKind::Wait
            | ActionKind::OnGitHub,
            _,
        ) => "",
    };
    words.to_owned()
}

/// A retry begins a new conversation, so it says why the agent cannot go on in the last one.
fn retry_does(cause: CauseKind, details: &TaskDetails) -> String {
    let first = match cause {
        CauseKind::PreparationFailed => "once what failed is corrected outside of Nook, ",
        CauseKind::LimitReached => "once the limit is over, ",
        _ => "",
    };
    let why = { details.cannot_resume.as_ref() }.map_or_else(String::new, |why| {
        format!(", because it cannot go on: {why}")
    });
    format!("{first}starts the agent in a new conversation{why}")
}

/// What helps a task that does not start because of others.
fn ways_on(cause: CauseKind, task: &Task) -> Vec<Action> {
    let id = task.id;
    let outside = |kind, does| Action {
        kind,
        command: None,
        does,
        goes_on: false,
    };
    let not_after = |others: &[TaskId], does| {
        let change = Reschedule {
            not_after: others.to_vec(),
            ..Reschedule::default()
        };
        let options = others.iter().map(|on| format!(" --not-after {on}"));
        let command = format!("nook task change {id}{}", options.collect::<String>());
        let is_accepted = !others.is_empty() && change.of(task).is_ok();
        is_accepted.then_some(Action {
            kind: ActionKind::Change,
            command: Some(command),
            does,
            goes_on: false,
        })
    };
    let unblock = |issue| {
        let does = format!("remove {issue} from what blocks the issue on GitHub");
        outside(ActionKind::OnGitHub, does)
    };
    match cause {
        CauseKind::StuckBehind => {
            let (direct, through): (Vec<_>, Vec<_>) = { task.stuck_behind().iter() }
                .map(|holder| holder.task)
                .partition(|other| task.needs().contains(other));
            // Only GitHub ends what comes from there.
            let (by_issue, by_user): (Vec<_>, Vec<_>) = { direct.into_iter() }
                .partition(|&other| issue_of(other, &task.blocked_by).is_some());
            let does = "does not let it wait for what was given up".to_owned();
            let mut ways: Vec<_> = not_after(&by_user, does).into_iter().collect();
            let issues = { by_issue.iter() }.filter_map(|&on| issue_of(on, &task.blocked_by));
            ways.extend(issues.map(unblock));
            if !through.is_empty() {
                let between = { task.held_back_by.iter() }
                    .filter(|holder| holder.state == TaskState::Waiting)
                    .map(|holder| format!("task {}", holder.task));
                let between = between.collect::<Vec<_>>().join(" and ");
                let does = format!("free {between}, which this one waits for");
                ways.push(outside(ActionKind::CorrectOther, does));
            }
            ways.extend(task.stuck_behind().iter().map(|holder| Action {
                kind: ActionKind::Behind,
                command: Some(format!("nook task behind {}", holder.task)),
                does: format!("shows what helps all that wait for task {}", holder.task),
                goes_on: false,
            }));
            ways
        }
        CauseKind::StartConflict => {
            let Some(conflict) = task.open_conflict() else {
                return Vec::new();
            };
            let open = { conflict.tasks.iter() }.filter(|it| it.state != TaskState::Merged);
            let open = open.map(|it| format!("task {}", it.task));
            let open = open.collect::<Vec<_>>().join(" or ");
            let does = format!("correct {open}, and this one starts by itself");
            let without = { conflict.tasks.iter() }.filter_map(|it| {
                let does = format!("starts it without the changes of task {}", it.task);
                not_after(&[it.task], does)
            });
            let correct = (!open.is_empty()).then(|| outside(ActionKind::CorrectOther, does));
            correct.into_iter().chain(without).collect()
        }
        CauseKind::NotPlanned => {
            let blockers = { task.blocked_by.iter() }.filter(|it| it.is_not_planned());
            blockers.map(|it| unblock(&it.issue)).collect()
        }
        // The task waits in the queue, and nothing but this and a drop is left.
        CauseKind::PullRequestClosed if task.is_left_in_the_queue() => {
            vec![outside(
                ActionKind::OnGitHub,
                "reopen the pull request on GitHub".to_owned(),
            )]
        }
        _ => Vec::new(),
    }
}
