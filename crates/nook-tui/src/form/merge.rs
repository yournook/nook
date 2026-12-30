//! The dialog that merges the pull request of a task.

use nook_client::text::one_line;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::pull_request::{MergeMethod, MergePlan, reviews_said};
use nook_protocol::task::{TaskId, TaskState};

use super::{Form, Purpose};
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::canvas::Canvas;
use crate::form_view::{MISSING_ROWS, Says, draw_chip};
use crate::parts::{Look, columns};
use crate::preview::Preview;
use crate::text::{fit, wrap_words};
use crate::theme::{Hue, Theme};
use crate::ui::Does;

use ratatui::layout::Rect;
use ratatui::style::Style;

/// What only the dialog for a merge has.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForMerge {
    /// What would be merged, or why nothing can be, once GitHub has answered.
    pub(crate) plan: Preview<MergePlan>,
    /// How the user wants it merged, if they chose that.
    pub(crate) chosen: Option<MergeMethod>,
}

impl ForMerge {
    /// How the repository allows a merge, with the default first.
    pub(crate) fn methods(&self) -> &[MergeMethod] {
        self.plan.plan().map_or(&[], |plan| &plan.methods)
    }

    /// The place of the method that is marked, among [`Self::methods`].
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

impl Form {
    /// Takes in what would be merged. The method that the user chose stays.
    pub(super) fn take_merge_plan(&mut self, plan: Result<Box<MergePlan>, String>) {
        self.merge.plan.take(plan);
        self.row = self.rows().first().copied();
    }
}

impl App {
    /// What is said if the confirmed pull request went into a merge queue.
    pub(super) fn said_of_queue(
        &self,
        project: &ProjectName,
        purpose: Purpose,
        response: &Response,
    ) -> Option<Bottom> {
        let (Purpose::Act(Action::Merge, _), Response::Task(task)) = (purpose, response) else {
            return None;
        };
        let status = self.told(project, task)?.pull_request_status?;
        let goes_there = status.has_merge_queue() && task.state != TaskState::Merged;
        goes_there.then(|| {
            Bottom::Message(format!(
                "Put the pull request of task {} into the merge queue. Nook closes the task once \
                 GitHub has merged it.",
                task.id
            ))
        })
    }
}

pub(super) fn request_for_merge(
    form: &Form,
    project: ProjectName,
    task: TaskId,
) -> Result<Request, String> {
    let plan = form.merge.plan.seen();
    let plan = plan.ok_or("GitHub has just answered. Look at it first.")?;
    let method = plan.methods.get(form.merge.at()).copied();
    if method.is_none() && !plan.target.into_queue {
        return Err("The repository allows no merge.".to_owned());
    }
    Ok(Request::MergePullRequest {
        project,
        task,
        target: plan.target.clone(),
        method,
    })
}

/// What is merged where, and what that means for the task, or why it cannot be merged.
pub(crate) fn merge(form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says {
        title: format!("Merge the pull request of task {task}?"),
        ..Says::default()
    };
    let plan = match &form.merge.plan.said {
        None => {
            says.before.push(("Asking GitHub…".to_owned(), dim));
            return says;
        }
        Some(Err(why)) => {
            let lines = wrap_words(why, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            says.before.push(("Nothing was merged.".to_owned(), dim));
            return says;
        }
        Some(Ok(plan)) => plan,
    };
    let target = &plan.target;
    says.title = if target.into_queue {
        format!("Put pull request #{} into the merge queue?", target.number)
    } else {
        format!("Merge pull request #{}?", target.number)
    };
    let mut line = |line: &str, style: Style| says.before.push((fit(line, room), style));
    line(&one_line(&plan.title), theme.bold(Hue::Text));
    line("", text);
    let commit = target.commit.get(..12).unwrap_or(&target.commit);
    let queue = if target.into_queue {
        "the merge queue of "
    } else {
        ""
    };
    line(
        &format!("into    {queue}{} of {}", target.base, target.repository),
        text,
    );
    line(&format!("commit  {commit}"), text);
    line(&format!("checks  {}", plan.checks_said()), text);
    let reviews = one_line(&reviews_said(&plan.reviews));
    line(&format!("review  {reviews}"), text);
    if let [only] = plan.methods[..] {
        line(&format!("how     {}", method_name(only)), text);
    }
    line("", text);
    if target.into_queue {
        line("GitHub merges it once it has passed there, as the", text);
        line("settings of the queue say.", text);
    }
    line("A merge cannot be undone.", theme.bold(Hue::Text));
    line(
        &format!("Nook then closes task {task}. It removes the worktree"),
        text,
    );
    line("and deletes the branch here. The logs are kept.", text);
    if plan.methods.len() > 1 {
        line("", text);
    }
    says
}

/// How a pull request is merged, as GitHub calls it.
fn method_name(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Merge => "merge commit",
        MergeMethod::Squash => "squash",
        MergeMethod::Rebase => "rebase",
    }
}

/// The ways to merge to choose from, which fit into every dialog.
pub(crate) fn methods(
    form: &Form,
    canvas: &mut Canvas<'_>,
    look: Look,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) {
    let marked = form.merge.at();
    let mut x = area.x;
    for (index, &method) in form.merge.methods().iter().enumerate() {
        let chip = format!(" {} ", method_name(method));
        let chip_area = Rect {
            x,
            width: columns(&chip),
            ..area
        };
        draw_chip(canvas, look, chip_area, &chip, index == marked);
        hits.push((chip_area, Does::Method(method)));
        x += chip_area.width + 1;
    }
}
