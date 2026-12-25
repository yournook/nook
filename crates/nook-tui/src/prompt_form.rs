//! The dialog with what a person writes for a task that no agent works on yet.
//!
//! It changes what a task is asked that has not started, or adds to what the next automatic retry
//! of a task is told. It sends what the person saw, so that the daemon refuses the text if the
//! task has gone on since. The text then stays in the dialog.

use std::time::SystemTime;

use nook_client::text::age;
use nook_core::project::ProjectName;
use nook_core::prompt::{Expected, NewPrompt, PromptEdit};
use nook_core::protocol::Request;
use nook_core::status::TaskReport;
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::text::plain;
use ratatui::style::Style;

use crate::action::Action;
use crate::form::Form;
use crate::text::{fit, wrap_between_words};
use crate::theme::{Hue, Theme};

/// What the dialog for `overview` sends as what the person saw, if there is one for it.
pub(crate) fn seen(overview: &Task) -> Option<Expected> {
    Some(match overview.prompt_edit()? {
        PromptEdit::Change => Expected::Unstarted(overview.prompt.clone()),
        PromptEdit::Add => Expected::AutoRetry,
    })
}

/// What is in the field when the dialog opens: the text to change, or nothing.
pub(crate) fn first(overview: &Task) -> String {
    match seen(overview) {
        Some(Expected::Unstarted(Some(prompt))) => prompt,
        _ => String::new(),
    }
}

/// The word on its button.
pub(crate) fn verb(edit: Option<PromptEdit>) -> &'static str {
    match edit {
        Some(PromptEdit::Add) => "add",
        Some(PromptEdit::Change) | None => "edit",
    }
}

/// What it does, in the list of the keys.
pub(crate) fn about(edit: Option<PromptEdit>) -> &'static str {
    match edit {
        Some(PromptEdit::Add) => "tell the next retry more",
        Some(PromptEdit::Change) | None => "change what it is asked",
    }
}

/// Why there is no dialog for `overview`, and what the person can do instead.
pub(crate) fn why_not(overview: &Task) -> String {
    let (id, state) = (overview.id, overview.state);
    if overview.never_ran() {
        format!("Task {id} has no agent that could be asked something.")
    } else if state.is_pending() {
        format!("Task {id} is {state} for the run that you asked for, so its text stays.")
    } else if state.is_active() {
        format!("Task {id} has started already, so what it is asked stays.")
    } else if Action::Resume.is_possible(overview) {
        format!("Nook does not retry task {id} by itself. t resumes it with what you write.")
    } else {
        format!("Task {id} is {state}, so no agent gets another text.")
    }
}

/// The dialog has the text of a task that has not started, and not one for a retry.
fn changes(form: &Form) -> bool {
    matches!(form.expects, Some(Expected::Unstarted(_)))
}

pub(crate) fn title(form: &Form, task: TaskId) -> String {
    if changes(form) {
        format!("Change what task {task} is asked")
    } else {
        format!("Add to the next retry of task {task}")
    }
}

/// The word on the button that sends the text.
pub(crate) fn main_verb(form: &Form) -> &'static str {
    if changes(form) { "change" } else { "add" }
}

/// What will happen with the text, in rows of `room` columns.
pub(crate) fn says(
    form: &Form,
    overview: &Task,
    now: SystemTime,
    theme: Theme,
    room: usize,
) -> Vec<(String, Style)> {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut all: Vec<(String, Style)> = Vec::new();
    let edit = if changes(form) {
        PromptEdit::Change
    } else {
        PromptEdit::Add
    };
    if overview.prompt_edit() != Some(edit) {
        let says = format!(
            "The task is {} by now, so it cannot take this text anymore. What you wrote stays \
             here until you close the dialog.",
            overview.state
        );
        all.push((says, text));
    } else if edit == PromptEdit::Change {
        // The field has the text without what a terminal does not show.
        if plain(&first(overview)) != form.first {
            let now = first(overview);
            let now = now.lines().find(|line| !line.trim().is_empty());
            let says = format!(
                "This text was changed while the dialog was open, and yours would replace it: {}",
                fit(now.unwrap_or("nothing"), room)
            );
            all.push((says, theme.fg(Hue::Yellow)));
        }
        all.push((
            "The agent has not started, and gets this text instead. The task keeps its place in \
             the queue."
                .to_owned(),
            text,
        ));
        if let Some(issue) = &overview.issue {
            let number = issue.number;
            let says = format!(
                "Only the task changes, and issue #{number} on GitHub stays as it is. If that \
                 text changes later, the task keeps yours."
            );
            all.push((says, text));
        }
        if overview.interactive {
            let says = "With an empty field, the agent waits for what you type.";
            all.push((says.to_owned(), dim));
        }
    } else {
        let next = overview.next_start().filter(|next| next.at > now);
        let next = next.map_or_else(String::new, |next| format!(" in {}", age(now, next.at)));
        let says = format!(
            "Nook retries the task by itself{next}. Its agent then gets your text once, after \
             what you asked before."
        );
        all.push((says, text));
        let says = "The retry does not start earlier, and it is no extra one.";
        all.push((says.to_owned(), text));
        let says = "If you resume, retry, or fix the task before that, your text goes with that \
                    run.";
        all.push((says.to_owned(), dim));
    }
    let rows = |(line, style): (String, Style)| {
        let rows = wrap_between_words(&line, room, usize::MAX);
        rows.into_iter().map(move |row| (row, style))
    };
    let mut shown: Vec<_> = all.into_iter().flat_map(rows).collect();
    shown.push((String::new(), text));
    shown
}

/// What `form` asks the daemon for, or what is missing.
pub(crate) fn request(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let text = form.text.text().to_owned();
    if changes(form) && !form.has_text() {
        return Err("Nothing is changed yet.".to_owned());
    }
    let expects = form.expects.clone();
    let new = NewPrompt { text, expects };
    Ok(Request::EditPrompt { project, task, new })
}

/// What is said once `task` has the text.
pub(crate) fn said(task: &TaskReport) -> String {
    let id = task.id;
    match (task.took_text(), task.state) {
        (PromptEdit::Change, TaskState::Waiting) => {
            format!("Changed what task {id} is asked. It still waits for other tasks.")
        }
        (PromptEdit::Change, _) => {
            format!("Changed what task {id} is asked. It still waits for a slot.")
        }
        (PromptEdit::Add, _) => format!("The next automatic retry of task {id} gets your text."),
    }
}
