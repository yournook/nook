//! The dialog for a new task.

use super::Form;
use crate::field::Field;
use crate::form_view::Says;
use crate::issues::Way;
use crate::text::fit;
use crate::theme::{Hue, Theme};

impl Form {
    /// The name of the branch, if the user typed or changed it.
    pub(super) fn own_branch(&self) -> Option<&str> {
        let name = self.branch.text().trim();
        (!name.is_empty() && name != self.suggested).then_some(name)
    }

    /// Puts `name` into the field for the branch, unless the user has typed another one.
    pub(crate) fn suggest_branch(&mut self, name: &str) {
        if self.own_branch().is_none() {
            self.branch = Field::line();
            self.branch.insert(name);
        }
        name.clone_into(&mut self.suggested);
    }
}

/// What the dialog for a new task says.
pub(crate) fn new_task(form: &Form, theme: Theme, room: usize) -> Says {
    let (title, ask) = match &form.way {
        Way::Issue(issue) => (
            format!("New task for issue #{}", issue.number),
            format!("From issue #{}. Change the text as you like.", issue.number),
        ),
        Way::Write | Way::Pick => (
            "New task".to_owned(),
            "What should the agent do?".to_owned(),
        ),
    };
    // The tabs are in the first row.
    let rows = [String::new(), String::new(), fit(&ask, room)];
    Says {
        title,
        before: rows.map(|row| (row, theme.fg(Hue::Text))).into(),
        ..Says::default()
    }
}
