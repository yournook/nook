//! What a person can do about a task. The [core](nook_protocol::cause) says what helps, in which
//! order, and what of it takes the task on, and [`Task::allows`] what is possible at all.

use nook_protocol::cause::{self, ActionKind, NeedsYou};
use nook_protocol::prompt::PromptEdit;
use nook_protocol::pull_request::PullRequestState;
use nook_protocol::task::Task;
use nook_words::{said_by_daemon, say};

use crate::clean::{one_line, sentence};

/// Each has a method of [`Machine`](crate::Machine), or opens something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Do {
    /// Opens the conversation, which [starts](crate::Machine::start_conversation) first unless the
    /// task [has an open one](Task::has_open_talk).
    Talk,
    Approve,
    Reject,
    Stop,
    Change,
    Fix,
    Resume,
    Retry,
    /// Before the start, or for the next run that nook starts by itself.
    EditPrompt,
    /// No automatic resume once the limit of a plan is over.
    DeclineResume,
    Update,
    /// Also with more time for the gates that ran out of it.
    Recheck,
    OpenPullRequest,
    Merge,
    ClosePullRequest,
    Clean,
    Drop,
}

impl Do {
    /// In the order in which they are offered.
    const ALL: [Self; 15] = [
        Self::Approve,
        Self::Reject,
        Self::Stop,
        Self::Change,
        Self::Fix,
        Self::Resume,
        Self::Retry,
        Self::EditPrompt,
        Self::DeclineResume,
        Self::Update,
        Self::Recheck,
        Self::OpenPullRequest,
        Self::Merge,
        Self::ClosePullRequest,
        Self::Drop,
    ];

    /// `None` for what a person does elsewhere.
    fn of(kind: ActionKind) -> Option<Self> {
        Some(match kind {
            ActionKind::Attach => Self::Talk,
            ActionKind::Approve => Self::Approve,
            ActionKind::Reject => Self::Reject,
            ActionKind::Fix => Self::Fix,
            ActionKind::Resume => Self::Resume,
            ActionKind::Retry => Self::Retry,
            ActionKind::Recheck | ActionKind::MoreTime => Self::Recheck,
            ActionKind::Update => Self::Update,
            ActionKind::OpenPullRequest => Self::OpenPullRequest,
            ActionKind::Merge => Self::Merge,
            ActionKind::Change => Self::Change,
            ActionKind::Clean => Self::Clean,
            ActionKind::Drop => Self::Drop,
            ActionKind::CorrectOther
            | ActionKind::CorrectSettings
            | ActionKind::Wait
            | ActionKind::OnGitHub => return None,
        })
    }

    /// `None` for what a task offers whether or not the core says that it helps.
    fn kind(self) -> Option<ActionKind> {
        Some(match self {
            Self::Approve => ActionKind::Approve,
            Self::Reject => ActionKind::Reject,
            Self::Change => ActionKind::Change,
            Self::Fix => ActionKind::Fix,
            Self::Resume => ActionKind::Resume,
            Self::Retry => ActionKind::Retry,
            Self::Update => ActionKind::Update,
            Self::Recheck => ActionKind::Recheck,
            Self::OpenPullRequest => ActionKind::OpenPullRequest,
            Self::Clean => ActionKind::Clean,
            Self::Drop => ActionKind::Drop,
            Self::Talk
            | Self::Stop
            | Self::EditPrompt
            | Self::DeclineResume
            | Self::Merge
            | Self::ClosePullRequest => return None,
        })
    }

    /// As far as the task alone says it. The daemon can still refuse it, and says why then.
    #[must_use]
    pub fn is_possible(self, task: &Task) -> bool {
        match self {
            Self::Talk => task.has_open_talk() || task.can_start_talk(),
            Self::Stop => task.state.is_active(),
            Self::EditPrompt => task.prompt_edit().is_some(),
            Self::DeclineResume => task.can_decline_resume(),
            Self::Merge => task.pull_request_to_merge().is_ok(),
            Self::ClosePullRequest => task.pull_request_to_close().is_ok(),
            _ => self.kind().is_some_and(|kind| task.allows(kind)),
        }
    }

    /// What to say if a person asks for it although the `task` does not allow it now.
    #[must_use]
    pub fn why_not(self, task: &Task) -> Option<String> {
        if self.is_possible(task) {
            return None;
        }
        let (id, state) = (task.id, task.state.words());
        let missing = match self {
            Self::OpenPullRequest => task.commit_to_push().err().map(|it| it.to_string()),
            Self::Merge => task.pull_request_to_merge().err().map(|it| it.to_string()),
            Self::ClosePullRequest => task.pull_request_to_close().err().map(|it| it.to_string()),
            _ => None,
        };
        if let Some(missing) = missing {
            return Some(sentence(&one_line(&said_by_daemon(&missing))));
        }
        let is_rejected = task.rejection().is_some();
        Some(match self {
            Self::Fix => {
                say!(
                    "Nothing is wrong with task {id} that its agent could fix.",
                    id
                )
            }
            Self::EditPrompt if task.state.is_active() => {
                say!(
                    "Task {id} has started already, so what it is asked stays.",
                    id
                )
            }
            Self::EditPrompt => say!("nook does not start task {id} again by itself.", id),
            Self::DeclineResume => {
                say!("nook does not plan to resume task {id} by itself.", id)
            }
            Self::Update if !task.may_need_update() => {
                say!(
                    "Task {id} has the last changes of the tasks that it needs.",
                    id
                )
            }
            Self::Update if is_rejected => {
                say!("You rejected task {id}, so it cannot be updated.", id)
            }
            Self::Recheck if is_rejected => {
                say!("You rejected task {id}, so it cannot be checked again.", id)
            }
            Self::Talk => say!(
                "Task {id} is {state}, so you cannot talk about it with its agent.",
                id,
                state
            ),
            Self::Approve => say!("Task {id} is {state}, so it cannot be approved.", id, state),
            Self::Reject => say!("Task {id} is {state}, so it cannot be rejected.", id, state),
            Self::Stop => say!("Task {id} is {state}, so it cannot be stopped.", id, state),
            Self::Change => say!("Task {id} is {state}, so it cannot be changed.", id, state),
            Self::Resume => say!("Task {id} is {state}, so it cannot be resumed.", id, state),
            Self::Retry => say!(
                "Task {id} is {state}, so it cannot be run again.",
                id,
                state
            ),
            Self::Update => say!("Task {id} is {state}, so it cannot be updated.", id, state),
            Self::Recheck => say!(
                "Task {id} is {state}, so it cannot be checked again.",
                id,
                state
            ),
            Self::OpenPullRequest => say!(
                "Task {id} is {state}, so it cannot be put into a pull request.",
                id,
                state
            ),
            Self::Merge => say!("Task {id} is {state}, so it cannot be merged.", id, state),
            Self::ClosePullRequest => {
                say!("Task {id} is {state}, so it cannot be closed.", id, state)
            }
            Self::Clean => say!("Task {id} is {state}, so it cannot be cleaned.", id, state),
            Self::Drop => say!("Task {id} is {state}, so it cannot be dropped.", id, state),
        })
    }

    /// For a button. `reasons` is how many an approval is about.
    #[must_use]
    pub fn name(self, task: &Task, reasons: usize) -> String {
        let status = task.pull_request_status.as_ref();
        let is_open = status.is_none_or(|status| status.state == PullRequestState::Open);
        let name = match self {
            Self::Talk if task.has_open_talk() => say!("Go on talking"),
            Self::Talk => say!("Talk to the agent"),
            Self::Approve if reasons > 1 => return say!("Approve all {reasons}", reasons),
            Self::Approve => say!("Approve"),
            Self::Reject => say!("Reject"),
            Self::Stop => say!("Stop"),
            Self::Change => say!("Change"),
            Self::Fix => say!("Fix"),
            Self::Resume => say!("Resume"),
            Self::Retry => say!("Retry"),
            Self::EditPrompt if task.prompt_edit() == Some(PromptEdit::Add) => {
                say!("Add to the prompt")
            }
            Self::EditPrompt => say!("Edit the prompt"),
            Self::DeclineResume => say!("Do not resume"),
            Self::Update => say!("Update"),
            Self::Recheck => say!("Check again"),
            Self::OpenPullRequest if task.pull_request.is_some() && is_open => {
                say!("Push to the pull request")
            }
            Self::OpenPullRequest => say!("Open a pull request"),
            Self::Merge => say!("Merge"),
            Self::ClosePullRequest => say!("Close the pull request"),
            Self::Clean => say!("Clean up"),
            Self::Drop => say!("Drop"),
        };
        name.to_owned()
    }

    /// What the core does not say, because it helps for no cause.
    fn does(self) -> &'static str {
        match self {
            Self::Talk => say!("Lets you talk with the agent about it"),
            Self::Approve => say!("Accepts the changes"),
            Self::Reject => say!("Sends your reason back to the agent"),
            Self::Stop => say!("Stops the agent or the gate that runs"),
            Self::Change => say!("Changes the priority, the agent, or what it waits for"),
            Self::Fix => say!("Lets the agent fix what is wrong"),
            Self::Resume => say!("Lets the agent go on in its conversation"),
            Self::Retry => say!("Starts the agent anew"),
            Self::EditPrompt => say!("Changes what the agent is asked"),
            Self::DeclineResume => say!("Keeps nook from resuming it by itself"),
            Self::Update => say!("Brings in the last changes of the earlier tasks"),
            Self::Recheck => say!("Runs the gates again"),
            Self::OpenPullRequest => say!("Pushes the branch to GitHub"),
            Self::Merge => say!("Merges the pull request on GitHub"),
            Self::ClosePullRequest => say!("Closes it on GitHub without a merge"),
            Self::Clean => say!("Removes the worktree"),
            Self::Drop => say!("Gives the task up and keeps its branch"),
        }
    }

    /// Whether it throws work away or stops it, so that an app asks before it does that.
    #[must_use]
    pub fn is_harsh(self) -> bool {
        matches!(
            self,
            Self::Stop | Self::ClosePullRequest | Self::Clean | Self::Drop
        )
    }

    /// Whether the person has decided then, and the task goes on or ends without them. An app
    /// closes the task, or opens the next one that needs them.
    #[must_use]
    pub fn ends_turn(self) -> bool {
        match self {
            Self::Approve
            | Self::Reject
            | Self::Stop
            | Self::Fix
            | Self::Resume
            | Self::Retry
            | Self::Update
            | Self::Recheck
            | Self::OpenPullRequest
            | Self::Merge
            | Self::ClosePullRequest
            | Self::Clean
            | Self::Drop => true,
            Self::Talk | Self::Change | Self::EditPrompt | Self::DeclineResume => false,
        }
    }

    /// Done less often, so an app shows it with less weight.
    fn is_small(self, task: &Task) -> bool {
        // Beside a decision about the result, a resume is not what it is about.
        let is_beside = self == Self::Resume && !Self::Retry.is_possible(task);
        matches!(
            self,
            Self::Change
                | Self::EditPrompt
                | Self::DeclineResume
                | Self::Recheck
                | Self::ClosePullRequest
                | Self::Clean
                | Self::Drop
        ) || is_beside
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// `None` if a person does it elsewhere, such as on GitHub. Then it is only a sentence.
    pub by: Option<Do>,
    /// For a button. Empty without a `by`.
    pub name: String,
    /// What happens then, in a sentence without its end.
    pub does: String,
    /// It takes the task on. The others can be done instead.
    pub goes_on: bool,
    pub is_small: bool,
}

impl Step {
    fn of(by: Do, task: &Task, reasons: usize) -> Self {
        Self {
            by: Some(by),
            name: by.name(task, reasons),
            does: by.does().to_owned(),
            goes_on: false,
            is_small: by.is_small(task),
        }
    }
}

/// Before the details were read, or if the task needs nobody.
#[must_use]
pub fn possible(task: &Task) -> Vec<Step> {
    // Until the daemon has said what helps, it could refuse the rest.
    let asks = task.needs_person();
    let is_sure = |by: &Do| !asks || by.kind().is_none() || *by == Do::Change;
    let all = Do::ALL.into_iter().chain([Do::Talk]);
    let all = all.filter(|by| by.is_possible(task) && is_sure(by));
    let goes_on = |by| {
        let talks = by == Do::Talk && task.has_open_talk();
        !asks && (talks || matches!(by, Do::OpenPullRequest | Do::Merge))
    };
    let steps = all.map(|by| Step {
        goes_on: goes_on(by),
        ..Step::of(by, task, 0)
    });
    let mut steps: Vec<Step> = steps.collect();
    steps.sort_by_key(|step| !step.goes_on);
    steps
}

/// What the core says that helps comes first, in its order, and then what is possible besides.
/// `reasons` is how many an approval is about.
#[must_use]
pub fn that_help(task: &Task, needs_you: &NeedsYou, reasons: usize) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    for action in &needs_you.actions {
        let by = Do::of(action.kind);
        // The task has gone on since.
        if by.is_some_and(|by| !by.is_possible(task)) {
            continue;
        }
        let does = said(action, by);
        let same = |it: &&mut Step| by.is_some() && it.by == by;
        // Both are one button.
        match steps.iter_mut().find(same) {
            Some(step) if step.does == does => {}
            Some(step) => {
                let (first, second) = (&step.does, one_line(&said_by_daemon(&action.does)));
                step.does = say!("{first}, or {second}", first, second);
            }
            None => steps.push(Step {
                by,
                name: by.map_or_else(String::new, |by| by.name(task, reasons)),
                does,
                goes_on: action.goes_on,
                is_small: by.is_some_and(|by| by.is_small(task)),
            }),
        }
    }
    let has = |steps: &[Step], by| steps.iter().any(|step| step.by == Some(by));
    let helps = |kind| needs_you.actions.iter().any(|it| it.kind == kind);
    // A conversation reads the settings as a resume does.
    let can_talk = !helps(ActionKind::CorrectSettings) || helps(ActionKind::Resume);
    if can_talk && Do::Talk.is_possible(task) && !has(&steps, Do::Talk) {
        let at = steps.iter().take_while(|step| step.goes_on).count();
        steps.insert(at, Step::of(Do::Talk, task, reasons));
    }
    for by in Do::ALL {
        // What the core knows and does not name would be refused or does not help. Without any
        // name, it could not find out what helps.
        let is_left_out = by.kind().is_some() && by != Do::Change && !needs_you.actions.is_empty();
        if !is_left_out && by.is_possible(task) && !has(&steps, by) {
            steps.push(Step::of(by, task, reasons));
        }
    }
    if !steps.iter().any(|step| step.goes_on) {
        let nothing = Step {
            by: None,
            name: String::new(),
            does: say!("nook does not know what helps").to_owned(),
            goes_on: true,
            is_small: false,
        };
        steps.insert(0, nothing);
    }
    steps
}

/// What a person does elsewhere names the command, if there is one.
fn said(action: &cause::Action, by: Option<Do>) -> String {
    let does = one_line(&said_by_daemon(&action.does));
    match &action.command {
        Some(command) if by.is_none() => {
            say!("`{command}` {does}", command = one_line(command), does)
        }
        _ => sentence(&does),
    }
}

/// Why an open pull request cannot be merged now, or `None` if it can or there is none.
#[must_use]
pub fn why_no_merge(task: &Task) -> Option<String> {
    task.pull_request_to_close().ok()?;
    let refused = task.pull_request_to_merge().err()?;
    Some(sentence(&one_line(&said_by_daemon(&refused.to_string()))))
}

#[cfg(test)]
mod tests {
    use nook_protocol::task::TaskState;
    use nook_protocol::task::samples::task;

    use super::Do;

    #[test]
    fn an_action_that_is_not_possible_says_why() {
        let task = task(TaskState::Running);
        let why = Do::Approve.why_not(&task);
        let expected = "Task 1 is running, so it cannot be approved.";
        assert_eq!(why.as_deref(), Some(expected));
        assert_eq!(Do::Stop.why_not(&task), None);
    }
}
