//! The dialog that lets the agent fix what is wrong with a task or its pull request.

use nook_client::text::one_line;
use nook_protocol::fix::{Fault, FixPlan};
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::task::TaskId;

use super::{Form, Row, sentence};
use crate::action::Action;
use crate::app::App;
use crate::field::Field;
use crate::form_view::{MISSING_ROWS, Says};
use crate::parts::Button;
use crate::preview::Preview;
use crate::text::{fit, wrap_words};
use crate::theme::{Hue, Theme};

use ratatui::crossterm::event::KeyCode;

/// How many rows what the agent gets for a fix has at most.
const EVIDENCE_ROWS: usize = 3;

/// What only the dialog for a fix has.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForFix {
    /// What is wrong, or why nothing can be fixed, once the daemon has answered.
    pub(crate) plan: Preview<FixPlan>,
    /// Whether the user changes what the agent is told.
    pub(crate) edits: bool,
    /// Whether the text of the user is about what was wrong before.
    pub(crate) is_old: bool,
    /// The last event of the task that the plan knew from which the text in the field is.
    pub(crate) as_of: u64,
}

impl Form {
    /// Takes in what is wrong with the task. A text that the user changed stays.
    pub(super) fn take_fix_plan(&mut self, plan: Result<Box<FixPlan>, String>) {
        if let Ok(plan) = &plan {
            let mut prompt = Field::lines();
            prompt.insert(&plan.prompt);
            let is_new = prompt.text() != self.first;
            if self.text.text() == self.first {
                prompt.text().clone_into(&mut self.first);
                self.text = prompt;
                self.fix.as_of = plan.as_of;
            } else if is_new {
                self.fix.is_old = true;
            }
        }
        self.fix.plan.take(plan);
    }

    /// Whether a pull request that was closed is to be done again.
    pub(crate) fn is_about_closed(&self) -> bool {
        let plan = self.fix.plan.plan();
        plan.is_some_and(|plan| plan.faults().contains(&Fault::Closed))
    }
}

impl App {
    /// Does what `key` does in the dialog for a fix, as long as no field has the keys.
    /// Returns whether the dialog is done.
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

    /// Whether the dialog for a fix also leads to a run with the prompt of the task.
    pub(crate) fn can_run_as_asked(&self, form: &Form) -> bool {
        let task = form.task().and_then(|id| self.spaces.shown().live.task(id));
        task.is_some_and(|overview| Action::Retry.is_possible(overview))
    }
}

pub(super) fn request_for_fix(
    form: &Form,
    project: ProjectName,
    task: TaskId,
    agent: Option<String>,
) -> Result<Request, String> {
    let plan = form.fix.plan.seen();
    let plan = plan.ok_or("What is wrong has just been read. Look at it first.")?;
    let text = form.text.text();
    if text.trim().is_empty() {
        return Err("The prompt is empty.".to_owned());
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
        faults: plan.faults(),
        prompt,
        as_of,
        agent,
    })
}

/// What is wrong with a task, and what its agent gets to fix it.
pub(crate) fn fix(form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says {
        title: format!("Fix task {task}?"),
        ..Says::default()
    };
    let plan = match &form.fix.plan.said {
        None => {
            let line = "Looking at what is wrong…".to_owned();
            says.before.push((line, dim));
            return says;
        }
        Some(Err(why)) => {
            let lines = wrap_words(why, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            return says;
        }
        Some(Ok(plan)) => plan,
    };
    if let Some(number) = plan.pull_request {
        says.title = if form.is_about_closed() {
            format!("PR #{number} was closed. Do task {task} again?")
        } else {
            format!("Fix PR #{number}?")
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
    let mut after = |line: &str, style| says.after.push((fit(line, room), style));
    after("", text);
    if form.fix.edits {
        if form.fix.is_old {
            let line = "You wrote this before something else went wrong. It is not in it.";
            after(line, theme.bold(Hue::Yellow));
        }
        after("What the agent is told", text);
        return says;
    }
    let does = if form.is_about_closed() {
        "does the task again in another way"
    } else if plan.faults.len() > 1 {
        "fixes all of it in one run"
    } else {
        "fixes it"
    };
    let gets = evidence(plan);
    let told = if gets.is_empty() {
        format!("The agent {does}.")
    } else {
        format!("The agent gets {gets} and {does}.")
    };
    for line in wrap_words(&told, room, EVIDENCE_ROWS) {
        after(&line, text);
    }
    let then = if form.is_about_closed() {
        "Then all gates run. The result needs a new pull request."
    } else {
        "Then all gates run."
    };
    after(then, text);
    if plan.ignored_comments > 0 {
        let count = match plan.ignored_comments {
            1 => "1 comment is".to_owned(),
            count => format!("{count} comments are"),
        };
        let line = format!("{count} left out, from people outside the repository.");
        after(&line, theme.fg(Hue::Yellow));
    }
    says
}

/// What the agent gets about the faults of `plan`, as a list in words.
fn evidence(plan: &FixPlan) -> String {
    let mut all: Vec<String> = Vec::new();
    for report in &plan.faults {
        let has_details = !report.details.is_empty();
        let one = match &report.fault {
            Fault::GateNotPassed { name } | Fault::CheckFailed { name } if has_details => {
                format!("the log of {}", one_line(name))
            }
            Fault::Conflict { .. } => "the files in conflict".to_owned(),
            Fault::ChangesRequested { .. } | Fault::Closed if has_details => {
                "the comments".to_owned()
            }
            _ => continue,
        };
        if !all.contains(&one) {
            all.push(one);
        }
    }
    match all.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => all.concat(),
    }
}

/// What else the dialog for a fix leads to.
pub(crate) fn fix_buttons(app: &App, form: &Form) -> Vec<Button> {
    let mut all = Vec::new();
    if form.fix.plan.plan().is_some() {
        all.push(Button::new(KeyCode::Char('e'), "e", "edit"));
    }
    all.push(Button::new(KeyCode::Char('i'), "i", "talk"));
    if app.can_run_as_asked(form) {
        all.push(Button::new(KeyCode::Char('f'), "f", "run as asked"));
    }
    if form.is_about_closed() {
        all.push(Button::new(KeyCode::Char('D'), "D", "drop"));
    }
    all
}
