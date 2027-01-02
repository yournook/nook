//! The terminal that a person opens in the worktree of a task, or in the clone of a project.

use nook_protocol::open_terminal::{TerminalOf, agent_works, agent_works_too};

use crate::snapshot::{MachineId, ProjectKey, ProjectView, Snapshot, TaskKey};

/// The terminal of a person on one machine.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TerminalKey {
    pub machine: MachineId,
    pub of: TerminalOf,
}

impl TerminalKey {
    #[must_use]
    pub fn of_project(&self) -> ProjectKey {
        ProjectKey {
            machine: self.machine.clone(),
            project: self.of.project.clone(),
        }
    }
}

impl ProjectKey {
    /// The one in the clone.
    #[must_use]
    pub fn terminal(&self) -> TerminalKey {
        TerminalKey {
            machine: self.machine.clone(),
            of: TerminalOf {
                project: self.project.clone(),
                task: None,
            },
        }
    }
}

impl TaskKey {
    #[must_use]
    pub fn terminal(&self) -> TerminalKey {
        let mut key = self.of_project().terminal();
        key.of.task = Some(self.task);
        key
    }
}

impl ProjectView {
    /// Whether the terminal in the clone is open.
    #[must_use]
    pub fn has_terminal(&self) -> bool {
        { self.live.as_ref() }.is_some_and(|live| live.has_terminal())
    }
}

impl Snapshot {
    /// Whether the app offers to open the terminal in the worktree of a task.
    #[must_use]
    pub fn offers_terminal(&self, key: &TaskKey) -> bool {
        let knows = { self.project(&key.project) }.is_some_and(|it| it.knows_terminals);
        knows && { self.task(key) }.is_some_and(|task| task.why_no_terminal().is_none())
    }

    /// Why the terminal is closed although nobody closed it, if that is so. The `name` is the last
    /// one that the project had.
    #[must_use]
    pub fn terminal_is_gone(&self, of: &TerminalOf, name: &str) -> Option<String> {
        // Without the daemon, nobody knows.
        if !self.link.is_online() {
            return None;
        }
        let Some(project) = self.project(&of.project) else {
            let of_clone = TerminalOf {
                project: of.project.clone(),
                task: None,
            };
            return Some(of_clone.is_gone(name));
        };
        let (id, live) = (of.task?, project.live.as_ref()?);
        live.task(id).is_none().then(|| of.is_gone(name))
    }

    /// What a person has to know before they type in it.
    #[must_use]
    pub fn note_about_terminal(&self, of: &TerminalOf) -> Option<&'static str> {
        let task = self.project(&of.project)?.task(of.task?)?;
        agent_works(task.state).then(agent_works_too)
    }
}

#[cfg(test)]
mod tests;
