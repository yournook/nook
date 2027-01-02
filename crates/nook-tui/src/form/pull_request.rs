use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::pull_request::Plan;
use nook_protocol::task::TaskId;
use nook_words::say;

use super::Form;
use crate::app::App;
use crate::form_view::says::{MISSING_ROWS, Says};
use crate::preview::Preview;
use crate::text::beside;
use crate::text::{fit, wrap, wrap_between_words};
use crate::theme::{Hue, Theme};

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForPullRequest {
    pub(crate) plan: Preview<Plan>,
    pub(crate) draft: bool,
}

impl Form {
    pub(super) fn opens_one(&self) -> bool {
        let plan = self.pull_request.plan.plan();
        plan.is_some_and(|plan| plan.target.pull_request.is_none())
    }

    /// What the user wrote stays.
    pub(super) fn take_pull_request_plan(&mut self, plan: Box<Plan>) {
        if self.text.text() == self.first {
            self.fill(&plan.title);
        }
        self.pull_request.plan.take(plan);
    }
}

pub(super) fn request(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let plan = form.pull_request.plan.seen();
    let plan = plan.ok_or(say!("GitHub has just answered. Look at it first."))?;
    let title = form.text.text().trim();
    if form.opens_one() && title.is_empty() {
        return Err(say!("The title is empty.").to_owned());
    }
    Ok(Request::OpenPullRequest {
        project,
        task,
        target: plan.target.clone(),
        title: title.to_owned(),
        draft: form.pull_request.draft,
    })
}

/// Has what Nook writes into the pull request, or what is missing.
pub(crate) fn says(app: &App, form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let title = say!("Open a pull request for task {task}?", task);
    let mut says = Says::new(title, room);
    let plan = match &form.pull_request.plan.said {
        None => {
            says.before.push((say!("Asking GitHub…").to_owned(), dim));
            return says;
        }
        Some(Err(missing)) => {
            let lines = wrap(missing, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            let rest = say!("Nothing was pushed. Everything else in nook works without it.");
            says.before.push((fit(rest, room), dim));
            return says;
        }
        Some(Ok(plan)) => plan,
    };
    let target = &plan.target;
    let commits = match plan.commits {
        0 => say!("which has every commit already").to_owned(),
        count => say!(one "{count} commit", many "{count} commits", count = count),
    };
    let repository = &target.repository;
    let row = beside(10, [say!("Push"), say!("Into")]);
    says.cut(
        &row(
            say!("Push"),
            &say!(
                "{branch} to {repository}, {commits}",
                branch = plan.branch,
                repository,
                commits
            ),
        ),
        text,
    );
    match target.pull_request {
        Some(number) => says.cut(
            &row(say!("Into"), &format!("#{number} {}", plan.title)),
            text,
        ),
        None => says.cut(&row(say!("Into"), &target.base), text),
    }
    if plan.from_base > 0 {
        let (count, base) = (plan.from_base, &target.base);
        let more = say!(one "{count} of them is not from the task. It is on your {base} only.", many "{count} of them are not from the task. They are on your {base} only.", count = count, base);
        says.line(&more, theme.bold(Hue::Yellow));
    }
    if let Some(early) = &target.early {
        says.line("", text);
        let machine = &app.machines[form.project.machine].machine;
        let whole = say!("It is too early: {why}.", why = machine.commands_in(early));
        for row in wrap_between_words(&whole, room, MISSING_ROWS) {
            says.line(&row, theme.bold(Hue::Yellow));
        }
        says.title = say!("Open a pull request for task {task} all the same?", task);
    }
    says.line("", text);
    if let Some(number) = target.pull_request {
        says.line(say!("Nothing is forced, and nothing is merged."), dim);
        says.title = say!("Push task {task} to pull request #{number}?", task, number);
        return says;
    }
    says.line(say!("nook writes into it:"), text);
    for line in plan.body.trim_end().lines() {
        let rows = wrap(line, room.saturating_sub(2), usize::MAX);
        if rows.is_empty() {
            says.reasons.push((String::new(), dim));
        }
        let rows = rows.into_iter().map(|row| (format!("  {row}"), dim));
        says.reasons.extend(rows);
    }
    says.after.push((String::new(), text));
    says.after.push((say!("Title").to_owned(), text));
    says
}

#[cfg(test)]
mod tests;
