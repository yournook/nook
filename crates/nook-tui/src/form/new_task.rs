//! The dialog for a new task.

use nook_protocol::pattern::PathPattern;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::scheduler::{NewTask, Work};

use super::Form;
use crate::field::Field;
use crate::form_view::says::Says;
use crate::issues::Way;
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
            self.branch = Field::line().with(name);
        }
        name.clone_into(&mut self.suggested);
    }
}

/// What the dialog for a new task says.
pub(crate) fn says(form: &Form, theme: Theme, room: usize) -> Says {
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
    let text = theme.fg(Hue::Text);
    let mut says = Says::new(title, room);
    // The tabs are in the first row.
    says.lines(&["", "", &ask], text);
    says
}

/// `label` is the project, which is said if it does not have the `agent`.
pub(super) fn request(
    form: &Form,
    project: ProjectName,
    label: &str,
    agent: Option<String>,
) -> Result<Request, String> {
    let text = form.text.text();
    let is_empty = text.trim().is_empty();
    if is_empty && !form.talks {
        return Err("The prompt is empty.".to_owned());
    }
    let scope = form.scope.text().split_whitespace();
    let scope: Result<Vec<PathPattern>, _> = scope.map(str::parse).collect();
    let scope = scope.map_err(|error| error.to_string())?;
    form.ensure_agent(label)?;
    // Without one, the daemon makes the same name from the title of the issue
    // and adds a number if it is taken.
    let branch = form.own_branch().map(str::to_owned);
    let issue = match &form.way {
        Way::Issue(issue) => Some(issue.clone()),
        Way::Write | Way::Pick => None,
    };
    let work = if form.talks {
        Work::Conversation((!is_empty).then(|| text.to_owned()))
    } else {
        Work::Prompt(text.to_owned())
    };
    Ok(Request::Run(NewTask {
        project,
        branch,
        agent,
        scope,
        work,
        issue,
        title: None,
        after: form.schedule.after.iter().copied().collect(),
        priority: form.schedule.priority,
    }))
}
