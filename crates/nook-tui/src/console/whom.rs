//! What runs in the window, and the words about it.

use nook_client::text::one_line;
use nook_protocol::open_terminal::TerminalOf;
use nook_protocol::protocol::Request;
use nook_protocol::task::TaskId;
use nook_words::say;

use crate::machine::{MachineId, ProjectKey};
use crate::project_group::Entry;
use nook_client::ui_settings::Window;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Whom {
    Lead(Entry),
    Shell(ShellOf),
}

/// The terminal of the person in the worktree of a task, or in the clone of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellOf {
    pub(crate) project: ProjectKey,
    pub(crate) task: Option<TaskId>,
}

impl ShellOf {
    pub(crate) fn of(&self) -> TerminalOf {
        TerminalOf {
            project: self.project.name.clone(),
            task: self.task,
        }
    }
}

/// `label` is the name of the project or the group.
impl Whom {
    pub(crate) fn machine(&self) -> MachineId {
        match self {
            Self::Lead(of) => of.machine(),
            Self::Shell(of) => of.project.machine,
        }
    }

    pub(crate) fn window(&self) -> Window {
        match self {
            Self::Lead(_) => Window::Lead,
            Self::Shell(_) => Window::Terminal,
        }
    }

    /// If it runs already, the same one answers.
    pub(super) fn start(&self) -> Request {
        match self {
            Self::Lead(of) => Request::StartLead { of: of.lead() },
            Self::Shell(of) => Request::OpenTerminal {
                of: of.of(),
                device: None,
            },
        }
    }

    pub(super) fn end(&self) -> Request {
        match self {
            Self::Lead(of) => Request::ClearLead { of: of.lead() },
            Self::Shell(of) => Request::CloseTerminal { of: of.of() },
        }
    }

    pub(crate) fn title(&self, label: &str) -> String {
        match self {
            Self::Lead(_) => format!("◆  {}", say!("The lead of {name}", name = one_line(label))),
            Self::Shell(of) => format!(">_  {}", of.of().title(label)),
        }
    }

    pub(super) fn did_not_start(&self, label: &str, why: String) -> String {
        match self {
            Self::Lead(_) => say!(
                "The lead of {label} did not start: {why}",
                label = one_line(label),
                why
            ),
            // The daemon says already that no terminal was opened.
            Self::Shell(_) => why,
        }
    }

    pub(super) fn is_still_there(&self, label: &str) -> String {
        let label = one_line(label);
        match self {
            Self::Lead(_) => say!("The lead of {label} is still there.", label),
            Self::Shell(ShellOf { task: None, .. }) => {
                say!("The terminal of {project} is still open.", project = label)
            }
            Self::Shell(ShellOf {
                task: Some(task), ..
            }) => {
                say!("The terminal of task {task} is still open.", task)
            }
        }
    }

    pub(super) fn has_ended(&self, label: &str) -> String {
        let label = one_line(label);
        match self {
            Self::Lead(_) => say!(
                "The conversation with the lead of {label} is cleared.",
                label
            ),
            Self::Shell(of) => of.of().has_closed(&label),
        }
    }

    pub(super) fn is_gone_with(&self, label: &str) -> String {
        let label = one_line(label);
        match self {
            Self::Lead(Entry::Project(_)) => say!(
                "The project {label} is gone, and so the conversation with its lead is closed.",
                label
            ),
            Self::Lead(Entry::Group(_)) => say!(
                "The group {label} is gone, and so the conversation with its lead is closed.",
                label
            ),
            Self::Shell(of) => of.of().is_gone(&label),
        }
    }

    pub(super) fn does_not_end(&self, why: &str) -> String {
        match self {
            Self::Lead(_) => say!("It is not cleared: {why}", why),
            Self::Shell(_) => say!("It is not closed: {why}", why),
        }
    }

    pub(super) fn no_way(&self, why: &str) -> String {
        match self {
            Self::Lead(_) => say!("No way to the lead: {why}", why),
            Self::Shell(_) => say!("No way to the terminal: {why}", why),
        }
    }
}

macro_rules! words {
    ($($(#[$about:meta])* $name:ident $lead:expr, $shell:expr;)*) => {
        impl Whom {
            $($(#[$about])* pub(crate) fn $name(&self) -> &'static str {
                match self {
                    Self::Lead(_) => $lead,
                    Self::Shell(_) => $shell,
                }
            })*
        }
    };
}

words! {
    is_back say!("The lead is back."), say!("The terminal is back.");
    /// For what was typed while the way to it is lost.
    was_not_told
        say!("There is no way to the lead now, so it did not get this."),
        say!("There is no way to the terminal now, so it did not get this.");
    /// For what was typed before it was there.
    is_not_there_yet
        say!("The lead is not there yet, so it did not get this. esc goes back."),
        say!("The terminal is not open yet, so it did not get this. esc goes back.");
    /// For what was typed right after its end.
    is_gone
        say!("The lead is gone, so it did not get this."),
        say!("The terminal is closed, so it did not get this.");
    was_interrupted
        say!("ctrl+c went to the lead. ctrl+g stops typing."),
        say!("ctrl+c went to the terminal. ctrl+g stops typing.");
    got_ctrl_g say!("ctrl+g went to the lead."), say!("ctrl+g went to the terminal.");
    has_not_started
        say!("The lead has not started yet."),
        say!("The terminal is not open yet.");
    wait_for_the_end
        say!("Wait until the conversation is cleared."),
        say!("Wait until the terminal is closed.");
    ends say!("Clearing the conversation…"), say!("Closing the terminal…");
    /// On its frame.
    is_lost
        say!("No way to the lead, trying again"),
        say!("No way to the terminal, trying again");
    starts say!("The lead starts…"), say!("The terminal opens…");
    goes_on say!("The lead goes on"), say!("The terminal stays open");
    other_keys say!("Other keys go to the lead"), say!("Other keys go to the terminal");
}
