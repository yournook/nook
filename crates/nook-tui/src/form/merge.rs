use nook_client::text::one_line;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::pull_request::{MergeMethod, MergePlan, reviews_said};
use nook_protocol::task::{TaskId, TaskState};
use nook_words::say;

use super::{Form, Purpose};
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::form_view::chips;
use crate::form_view::says::{MISSING_ROWS, Says};
use crate::machine::ProjectKey;
use crate::preview::Preview;
use crate::text::beside;
use crate::text::{sentence, wrap_between_words};
use crate::theme::{Hue, Theme};
use crate::ui::{Does, Ui};

use ratatui::layout::Rect;

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForMerge {
    pub(crate) plan: Preview<MergePlan>,
    /// The user wants to see all of them from the first choice on.
    pub(crate) chosen: Option<MergeMethod>,
}

impl ForMerge {
    pub(crate) fn methods(&self) -> &[MergeMethod] {
        self.plan.plan().map_or(&[], |plan| &plan.methods)
    }

    pub(crate) fn at(&self) -> usize {
        let mut methods = self.methods().iter();
        let chosen = methods.position(|method| Some(*method) == self.chosen);
        chosen.unwrap_or(0)
    }

    pub(super) fn turn(&mut self, forward: bool) {
        let count = self.methods().len();
        let by = if forward { 1 } else { count.saturating_sub(1) };
        let next = (self.at() + by).checked_rem(count);
        self.chosen = next.map(|at| self.methods()[at]);
    }
}

impl App {
    pub(super) fn said_of_queue(
        &self,
        project: &ProjectKey,
        purpose: Purpose,
        response: &Response,
    ) -> Option<Bottom> {
        let (Purpose::Act(Action::Merge, _), Response::Task(task)) = (purpose, response) else {
            return None;
        };
        let status = self.told(project, task)?.pull_request_status?;
        let goes_there = status.has_merge_queue() && task.state != TaskState::Merged;
        goes_there.then(|| {
            Bottom::Message(say!("Put the pull request of task {id} into the merge queue. nook closes the task once GitHub has merged it.", id = task.id))
        })
    }
}

pub(super) fn request(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let plan = form.merge.plan.seen();
    let plan = plan.ok_or(say!("GitHub has just answered. Look at it first."))?;
    let method = plan.methods.get(form.merge.at()).copied();
    if method.is_none() && !plan.target.into_queue {
        return Err(say!("The repository allows no merge.").to_owned());
    }
    Ok(Request::MergePullRequest {
        project,
        task,
        target: plan.target.clone(),
        method,
    })
}

pub(crate) fn says(form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says::new(say!("Merge the pull request of task {task}?", task), room);
    let plan = match &form.merge.plan.said {
        None => {
            says.before.push((say!("Asking GitHub…").to_owned(), dim));
            return says;
        }
        Some(Err(why)) => {
            let lines = wrap_between_words(why, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            says.before
                .push((say!("Nothing was merged.").to_owned(), dim));
            return says;
        }
        Some(Ok(plan)) => plan,
    };
    let target = &plan.target;
    says.title = if target.into_queue {
        say!(
            "Put pull request #{number} into the merge queue?",
            number = target.number
        )
    } else {
        say!("Merge pull request #{number}?", number = target.number)
    };
    says.cut(&one_line(&plan.title), theme.bold(Hue::Text));
    says.line("", text);
    let commit = target.commit.get(..12).unwrap_or(&target.commit);
    let (base, repository) = (&target.base, &target.repository);
    let into = if target.into_queue {
        say!(
            "the merge queue of {base} of {repository}",
            base,
            repository
        )
    } else {
        say!("{base} of {repository}", base, repository)
    };
    let row = beside(
        8,
        [
            say!("Into"),
            say!("Commit"),
            say!("Checks"),
            say!("Review"),
            say!("How"),
        ],
    );
    says.cut(&row(say!("Into"), &into), text);
    says.cut(&row(say!("Commit"), commit), text);
    says.cut(&row(say!("Checks"), &plan.checks_said()), text);
    let reviews = sentence(&one_line(&reviews_said(&plan.reviews)));
    says.cut(&row(say!("Review"), &reviews), text);
    if let [only] = plan.methods[..] {
        says.cut(&row(say!("How"), method_name(only)), text);
    }
    says.line("", text);
    if target.into_queue {
        says.line(
            say!("GitHub merges it once it has passed there, as the settings of the queue say."),
            text,
        );
    }
    says.line(say!("A merge cannot be undone."), theme.bold(Hue::Text));
    says.line(&say!("nook then closes task {task}. It removes the worktree and deletes the branch here. The logs are kept.", task), text);
    if plan.methods.len() > 1 {
        says.line("", text);
    }
    says
}

fn method_name(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Merge => say!("Merge commit"),
        MergeMethod::Squash => say!("Squash"),
        MergeMethod::Rebase => say!("Rebase"),
    }
}

/// Most people never need another way than the first one, so the others come with the first key.
pub(crate) fn methods(form: &Form, ui: &mut Ui<'_>, area: Rect) {
    let methods = form.merge.methods();
    if form.merge.chosen.is_none() {
        if let Some(&first) = methods.first() {
            ui.hits.push((area, Does::Method(first)));
            ui.put(area, method_name(first), ui.theme().fg(Hue::Text));
        }
        return;
    }
    let names: Vec<&str> = methods.iter().map(|&method| method_name(method)).collect();
    let does = |at: usize| Does::Method(methods[at]);
    chips(ui, area, &names, Some(form.merge.at()), does);
}

#[cfg(test)]
mod tests;
