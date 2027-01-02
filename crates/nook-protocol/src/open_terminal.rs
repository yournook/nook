//! The terminal that a person opens in the worktree of a task, or in the clone of a project. Their
//! login shell runs in it, and not an agent: only a person may open one, type in it, or read it.

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::base::{BaseRefusal, WhyNotUpdated};
use crate::by_hand::ByHand;
use crate::project::ProjectName;
use crate::task::{TaskId, TaskState};
use crate::text::one_line;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TerminalOf {
    pub project: ProjectName,
    /// `None` for the clone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
}

impl TerminalOf {
    /// Where a person can do what the refusal says. `None` if no terminal helps.
    #[must_use]
    pub fn to_help_after(refusal: &BaseRefusal, project: ProjectName) -> Option<Self> {
        let task = match refusal.why {
            WhyNotUpdated::NoAnswer { .. } => return None,
            WhyNotUpdated::UsedByTask { task } => Some(task),
            WhyNotUpdated::NotOnGitHub
            | WhyNotUpdated::NoBranch
            | WhyNotUpdated::OwnCommits { .. }
            | WhyNotUpdated::InTheWay { .. }
            | WhyNotUpdated::WhomNookAsks
            | WhyNotUpdated::Git { .. }
            | WhyNotUpdated::Unfinished { .. } => None,
        };
        Some(Self { project, task })
    }

    /// For the top of the screen. `project` is its name as a person reads it.
    #[must_use]
    pub fn title(&self, project: &str) -> String {
        match self.task {
            Some(task) => say!("Terminal of task {task}", task),
            None => say!("Terminal of {project}", project = one_line(project)),
        }
    }

    /// Once the shell has ended, by `exit` or because somebody closed it.
    #[must_use]
    pub fn has_closed(&self, project: &str) -> String {
        match self.task {
            Some(task) => say!("The terminal of task {task} is closed.", task),
            None => say!(
                "The terminal of {project} is closed.",
                project = one_line(project)
            ),
        }
    }

    /// Once what it was opened in is not in nook anymore.
    #[must_use]
    pub fn is_gone(&self, project: &str) -> String {
        match self.task {
            Some(task) => say!("Task {task} is gone, and so its terminal is closed.", task),
            None => say!(
                "The project {label} is gone, and so its terminal is closed.",
                label = one_line(project)
            ),
        }
    }
}

/// The name of the action.
#[must_use]
pub fn open() -> &'static str {
    say!("Open terminal")
}

/// For the card of a task and the row of a project, where it can be the part of a sentence.
#[must_use]
pub fn is_open() -> &'static str {
    say!("terminal open")
}

/// What a list says about a task before the reason of its state, which was there first.
pub(crate) fn before_the_reason(by_hand: Option<&ByHand>, has_terminal: bool) -> Option<String> {
    let new = by_hand.and_then(ByHand::note);
    let open = has_terminal.then(|| is_open().to_owned());
    let all: Vec<_> = new.into_iter().chain(open).collect();
    (!all.is_empty()).then(|| all.join(" · "))
}

/// Whether an agent can change the worktree of a task in this state.
#[must_use]
pub fn agent_works(state: TaskState) -> bool {
    matches!(state, TaskState::Preparing | TaskState::Running)
}

/// What a person has to know before they type in a worktree where an [agent works](agent_works).
#[must_use]
pub fn agent_works_too() -> &'static str {
    say!("The agent works here too. What you change now counts as its work")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    /// The shell ran already.
    pub was_open: bool,
    /// An agent works in the same worktree.
    pub agent_works: bool,
}

/// The terminals of one project that are open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTerminals {
    pub clone: bool,
    /// Ordered by ID.
    pub tasks: Vec<TaskId>,
}

/// What goes on in an open terminal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalState {
    /// How many clients show it.
    pub clients: usize,
    /// The names of the programs that run in it, in front or in the background. That of the shell is
    /// there only if it works itself, for example in a loop.
    pub programs: Vec<String>,
}

/// Why nook does not end a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InUse {
    /// For who asks. It can have the name of a program of the person.
    pub now: String,
    /// For an event or a log.
    pub kept: &'static str,
}

impl InUse {
    /// An open terminal is always in use for a lead.
    #[must_use]
    pub fn for_a_lead() -> Self {
        let kept = say!("its terminal is open, and a lead never ends one");
        let now = kept.to_owned();
        Self { now, kept }
    }
}

impl TerminalState {
    /// Why nook does not end it by itself. `None` if nobody uses it: then only the shell is there,
    /// and waits for a command.
    #[must_use]
    pub fn in_use(&self) -> Option<InUse> {
        if let Some(now) = self.running() {
            let kept = say!("a program runs in its terminal");
            return Some(InUse { now, kept });
        }
        (self.clients > 0).then(|| {
            let kept = say!("its terminal is open on a screen");
            let now = kept.to_owned();
            InUse { now, kept }
        })
    }

    /// `None` if no program runs in it, also if a client shows it.
    #[must_use]
    pub fn running(&self) -> Option<String> {
        let program = one_line(self.programs.first()?);
        Some(match self.programs.len() - 1 {
            0 => say!("{program} runs in its terminal", program),
            others => say!(
                "{program} and {others} more run in its terminal",
                program,
                others
            ),
        })
    }
}

/// A terminal whose program a daemon waits for before it changes to another version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusyTerminal {
    #[serde(flatten)]
    pub of: TerminalOf,
    /// The name of one of its programs.
    pub program: String,
}

impl BusyTerminal {
    #[must_use]
    pub fn waits(&self) -> String {
        let (program, project) = (one_line(&self.program), &self.of.project);
        match self.of.task {
            Some(task) => say!(
                "nook waits for {program}, which runs in the terminal of task {task} in {project}",
                program,
                task,
                project
            ),
            None => say!(
                "nook waits for {program}, which runs in the terminal of {project}",
                program,
                project
            ),
        }
    }
}

#[cfg(test)]
mod tests;
