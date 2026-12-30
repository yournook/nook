//! The dialog that pushes a task and opens a pull request for it.

use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::pull_request::Plan;
use nook_protocol::task::TaskId;

use super::Form;
use crate::app::App;
use crate::field::Field;
use crate::form_view::{MISSING_ROWS, Says};
use crate::preview::Preview;
use crate::text::{fit, wrap, wrap_words};
use crate::theme::{Hue, Theme};

use ratatui::style::Style;

/// What only the dialog for a pull request has.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForPullRequest {
    /// What would be done, or what is missing for it, once GitHub has answered.
    pub(crate) plan: Preview<Plan>,
    pub(crate) draft: bool,
}

impl Form {
    /// Whether a new pull request is opened, as far as GitHub has answered.
    pub(super) fn opens_one(&self) -> bool {
        let plan = self.pull_request.plan.plan();
        plan.is_some_and(|plan| plan.target.pull_request.is_none())
    }

    /// Takes in what GitHub says. What the user wrote stays.
    pub(super) fn take_pull_request_plan(&mut self, plan: Result<Box<Plan>, String>) {
        if let Ok(plan) = &plan
            && self.text.text() == self.first
        {
            self.text = Field::line();
            self.text.insert(&plan.title);
            self.text.text().clone_into(&mut self.first);
        }
        self.pull_request.plan.take(plan);
        self.keep_a_row();
    }
}

pub(super) fn request_for_pull_request(
    form: &Form,
    project: ProjectName,
    task: TaskId,
) -> Result<Request, String> {
    let plan = form.pull_request.plan.seen();
    let plan = plan.ok_or("GitHub has just answered. Look at it first.")?;
    let title = form.text.text().trim();
    if form.opens_one() && title.is_empty() {
        return Err("The title is empty.".to_owned());
    }
    Ok(Request::OpenPullRequest {
        project,
        task,
        target: plan.target.clone(),
        title: title.to_owned(),
        draft: form.pull_request.draft,
    })
}

/// What is pushed where, and what Nook writes into the pull request, or what is missing.
pub(crate) fn pull_request(
    app: &App,
    form: &Form,
    task: TaskId,
    theme: Theme,
    room: usize,
) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says {
        title: format!("Open a pull request for task {task}?"),
        ..Says::default()
    };
    let plan = match &form.pull_request.plan.said {
        None => {
            says.before.push(("Asking GitHub…".to_owned(), dim));
            return says;
        }
        Some(Err(missing)) => {
            let lines = wrap(missing, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            let rest = "Nothing was pushed. Everything else in Nook works without it.";
            says.before.push((fit(rest, room), dim));
            return says;
        }
        Some(Ok(plan)) => plan,
    };
    let target = &plan.target;
    let mut line = |line: &str, style: Style| says.before.push((fit(line, room), style));
    let commits = match plan.commits {
        0 => "which has every commit already".to_owned(),
        1 => "1 commit".to_owned(),
        count => format!("{count} commits"),
    };
    let repository = &target.repository;
    line(
        &format!("push      {} to {repository}, {commits}", plan.branch),
        text,
    );
    match target.pull_request {
        Some(number) => line(&format!("into      #{number} {}", plan.title), text),
        None => line(&format!("into      {}", target.base), text),
    }
    if plan.from_base > 0 {
        let (count, base) = (plan.from_base, &target.base);
        let more = format!("{count} of them are not from the task. They are on your {base} only.");
        line(&more, theme.bold(Hue::Yellow));
    }
    if let Some(early) = &target.early {
        line("", text);
        let whole = format!("It is too early: {}.", app.machine.commands_in(early));
        for row in wrap_words(&whole, room, MISSING_ROWS) {
            line(&row, theme.bold(Hue::Yellow));
        }
        says.title = format!("Open a pull request for task {task} all the same?");
    }
    let mut line = |line: &str, style: Style| says.before.push((fit(line, room), style));
    line("", text);
    if let Some(number) = target.pull_request {
        line("Nothing is forced, and nothing is merged.", dim);
        says.title = format!("Push task {task} to pull request #{number}?");
        return says;
    }
    line("Nook writes into it:", text);
    for line in plan.body.trim_end().lines() {
        let rows = wrap(line, room.saturating_sub(2), usize::MAX);
        if rows.is_empty() {
            says.reasons.push((String::new(), dim));
        }
        let rows = rows.into_iter().map(|row| (format!("  {row}"), dim));
        says.reasons.extend(rows);
    }
    says.after.push((String::new(), text));
    says.after.push(("Title".to_owned(), text));
    says
}
