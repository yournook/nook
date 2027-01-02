use nook_client::text::one_line;
use nook_protocol::fix::{Fault, FixPlan};
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::task::TaskId;
use nook_words::say;

use super::{Form, Row};
use crate::action::Action;
use crate::app::App;
use crate::field::Field;
use crate::form_view::says::Says;
use crate::parts::Button;
use crate::preview::Preview;
use crate::text::{fit, sentence, wrap_between_words};
use crate::theme::{Hue, Theme};

use ratatui::crossterm::event::KeyCode;

/// The most rows of what the agent gets for a fix.
const EVIDENCE_ROWS: usize = 3;

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForFix {
    pub(crate) plan: Preview<FixPlan>,
    pub(crate) edits: bool,
    pub(crate) is_old: bool,
    /// The last event of the task that the plan knew from which the text in the field is.
    pub(crate) as_of: u64,
}

impl Form {
    pub(super) fn take_fix_plan(&mut self, plan: Box<FixPlan>) {
        let is_new = Field::lines().with(&plan.prompt).text() != self.first;
        if self.text.text() == self.first {
            self.fill(&plan.prompt);
            self.fix.as_of = plan.as_of;
        } else if is_new {
            self.fix.is_old = true;
        }
        self.fix.plan.take(plan);
    }

    pub(crate) fn is_about_closed(&self) -> bool {
        let plan = self.fix.plan.plan();
        plan.is_some_and(|plan| plan.faults().contains(&Fault::Closed))
    }
}

impl App {
    /// Only as long as no field has the keys. Returns whether the dialog is done.
    pub(super) fn fix_key(&mut self, form: &mut Form, key: char) -> bool {
        match key {
            'e' if form.fix.plan.plan().is_some() => {
                form.fix.edits = true;
                form.row = Some(Row::Text);
                self.ask_for_agents(form);
                return false;
            }
            'i' => self.talk_to_current(),
            'f' if self.can_run_as_asked(form) => self.act(Action::Retry, ""),
            'D' if form.is_about_closed() => self.act(Action::Drop, ""),
            _ => return false,
        }
        true
    }

    /// Whether the dialog also leads to a run with the prompt of the task.
    pub(crate) fn can_run_as_asked(&self, form: &Form) -> bool {
        let task = form.task().and_then(|id| self.spaces.shown().live.task(id));
        task.is_some_and(|overview| Action::Retry.is_possible(overview))
    }
}

pub(super) fn request(
    form: &Form,
    project: ProjectName,
    task: TaskId,
    agent: Option<String>,
) -> Result<Request, String> {
    let plan = form.fix.plan.seen();
    let plan = plan.ok_or(say!("What is wrong has just been read. Look at it first."))?;
    let text = form.text.text();
    if text.trim().is_empty() {
        return Err(say!("The prompt is empty.").to_owned());
    }
    // The field does not keep every character as it was.
    let (prompt, as_of) = if text == form.first {
        (plan.prompt.clone(), plan.as_of)
    } else {
        (text.to_owned(), form.fix.as_of)
    };
    Ok(Request::FixTask {
        project,
        task,
        run: form.run,
        faults: plan.faults(),
        prompt,
        as_of,
        agent,
    })
}

pub(crate) fn says(form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says::new(say!("Fix task {task}?", task), room);
    let waits = say!("Looking at what is wrong…");
    let Some(plan) = says.plan(&form.fix.plan, waits, None, theme) else {
        return says;
    };
    if let Some(number) = plan.pull_request {
        says.title = if form.is_about_closed() {
            say!(
                "PR #{number} was closed. Do task {task} again?",
                number,
                task
            )
        } else {
            say!("Fix PR #{number}?", number)
        };
    }
    for report in &plan.faults {
        let fault = sentence(&one_line(&report.fault.to_string()));
        says.reasons
            .push((fit(&fault, room), theme.bold(Hue::Text)));
        // The field needs the room.
        for detail in report.details.iter().filter(|_| !form.fix.edits) {
            let detail = format!("  {}", one_line(detail));
            says.reasons.push((fit(&detail, room), dim));
        }
    }
    says.after("", text);
    if form.fix.edits {
        if form.fix.is_old {
            let line = say!("You wrote this before something else went wrong. It is not in it.");
            says.after(line, theme.bold(Hue::Yellow));
        }
        says.after(say!("What the agent is told"), text);
        return says;
    }

    let gets = evidence(plan);
    let told = match (
        form.is_about_closed(),
        plan.faults.len() > 1,
        gets.is_empty(),
    ) {
        (true, _, true) => say!("The agent does the task again in another way.").to_owned(),
        (true, _, false) => {
            say!(
                "The agent gets {gets} and does the task again in another way.",
                gets
            )
        }
        (_, true, true) => say!("The agent fixes all of it in one run.").to_owned(),
        (_, true, false) => say!(
            "The agent gets {gets} and fixes all of it in one run.",
            gets
        ),
        (_, false, true) => say!("The agent fixes it.").to_owned(),
        (_, false, false) => say!("The agent gets {gets} and fixes it.", gets),
    };
    for line in wrap_between_words(&told, room, EVIDENCE_ROWS) {
        says.after(&line, text);
    }
    let then = if form.is_about_closed() {
        say!("Then all gates run. The result needs a new pull request.")
    } else {
        say!("Then all gates run.")
    };
    says.after(then, text);
    if plan.ignored_comments > 0 {
        let line = say!(
            one "{count} comment is left out, from people outside the repository.",
            many "{count} comments are left out, from people outside the repository.",
            count = plan.ignored_comments
        );
        says.after(&line, theme.fg(Hue::Yellow));
    }
    says
}

fn evidence(plan: &FixPlan) -> String {
    let mut all: Vec<String> = Vec::new();
    for report in &plan.faults {
        let has_details = !report.details.is_empty();
        let one = match &report.fault {
            Fault::GateNotPassed { name } | Fault::CheckFailed { name } if has_details => {
                say!("the log of {name}", name = one_line(name))
            }
            Fault::Conflict { .. } => say!("the files in conflict").to_owned(),
            Fault::ChangesRequested { .. } | Fault::Closed if has_details => {
                say!("the comments").to_owned()
            }
            _ => continue,
        };
        if !all.contains(&one) {
            all.push(one);
        }
    }
    match all.split_last() {
        Some((last, rest)) if !rest.is_empty() => {
            nook_words::and([nook_words::list(rest), last.clone()])
        }
        _ => all.concat(),
    }
}

pub(crate) fn buttons(app: &App, form: &Form) -> Vec<Button> {
    let mut all = Vec::new();
    if form.fix.plan.plan().is_some() {
        all.push(Button::new(KeyCode::Char('e'), "e", say!("Edit")));
    }
    all.push(Button::new(KeyCode::Char('i'), "i", say!("Talk")));
    if app.can_run_as_asked(form) {
        all.push(Button::new(KeyCode::Char('f'), "f", say!("Run as asked")));
    }
    if form.is_about_closed() {
        all.push(Button::new(KeyCode::Char('D'), "D", say!("Drop")));
    }
    all
}

#[cfg(test)]
mod tests;
