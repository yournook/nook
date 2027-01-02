//! The dialog with what a person writes for a task that no agent works on yet.
//!
//! It sends what the person saw, so that the daemon refuses the text if the task has gone on since.
//! The text then stays in the dialog.

use nook_client::clock::Now;
use nook_client::text::{age, at};
use nook_protocol::next_start::StartReason;
use nook_protocol::project::ProjectName;
use nook_protocol::prompt::{Expected, NewPrompt, PromptEdit};
use nook_protocol::protocol::Request;
use nook_protocol::status::TaskReport;
use nook_protocol::task::{Task, TaskId};
use nook_protocol::text::plain;
use nook_words::say;

use crate::action::Action;
use crate::form::Form;
use crate::form::said::what_it_waits_for;
use crate::keys::fill;
use crate::text::{fit, wrap_between_words};
use crate::theme::{Hue, Theme};
use nook_client::ui_settings::Keys;

use ratatui::style::Style;

pub(crate) fn seen(overview: &Task) -> Option<Expected> {
    Some(match overview.prompt_edit()? {
        PromptEdit::Change => Expected::Unstarted(overview.prompt.clone()),
        PromptEdit::Add => Expected::AutoRetry,
    })
}

pub(crate) fn first(overview: &Task) -> String {
    match seen(overview) {
        Some(Expected::Unstarted(Some(prompt))) => prompt,
        _ => String::new(),
    }
}

pub(crate) fn verb(edit: Option<PromptEdit>) -> &'static str {
    match edit {
        Some(PromptEdit::Add) => say!("Add"),
        Some(PromptEdit::Change) | None => say!("Edit"),
    }
}

pub(crate) fn about(overview: &Task) -> &'static str {
    match overview.prompt_edit() {
        Some(PromptEdit::Add) if overview.resumes_after_limit() => say!("Add to what it is told"),
        Some(PromptEdit::Add) => say!("Tell the next retry more"),
        Some(PromptEdit::Change) | None => say!("Change what it is asked"),
    }
}

pub(crate) fn why_not(overview: &Task, keys: &Keys) -> String {
    let (id, state) = (overview.id, overview.state);
    if state.is_pending() {
        say!(
            "Task {id} is {state} for the run that you asked for, so its text stays.",
            id,
            state = state.words()
        )
    } else if state.is_active() {
        say!(
            "Task {id} has started already, so what it is asked stays.",
            id
        )
    } else if Action::Resume.is_possible(overview) {
        let resumes = fill(keys, say!("<resume> resumes it with what you write."));
        say!(
            "nook does not start task {id} again by itself. {resumes}",
            id,
            resumes
        )
    } else {
        say!(
            "Task {id} is {state}, so no agent gets another text.",
            id,
            state = state.words()
        )
    }
}

/// Whether it has the text of a task that has not started, not of a run that Nook starts by itself.
fn changes(form: &Form) -> bool {
    matches!(form.expects, Some(Expected::Unstarted(_)))
}

pub(crate) fn title(form: &Form, overview: &Task) -> String {
    let task = overview.id;
    if changes(form) {
        say!("Change what task {id} is asked", id = task)
    } else if overview.resumes_after_limit() {
        say!("Add to what task {id} is told when it resumes", id = task)
    } else {
        say!("Add to the next retry of task {id}", id = task)
    }
}

pub(crate) fn main_verb(form: &Form) -> &'static str {
    if changes(form) {
        say!("Change")
    } else {
        say!("Add")
    }
}

pub(crate) fn says(
    form: &Form,
    overview: &Task,
    now: Now<'_>,
    theme: Theme,
    room: usize,
    keys: &Keys,
) -> Vec<(String, Style)> {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut all: Vec<(String, Style)> = Vec::new();
    let edit = if changes(form) {
        PromptEdit::Change
    } else {
        PromptEdit::Add
    };
    if overview.prompt_edit() != Some(edit) {
        let says = say!(
            "The task is {state} by now, so it cannot take this text anymore. What you wrote stays here until you close the dialog.",
            state = overview.state.words()
        );
        all.push((says, text));
    } else if edit == PromptEdit::Change {
        // The field has the text without what a terminal does not show.
        if plain(&first(overview)) != form.first {
            let now = first(overview);
            let now = now.lines().find(|line| !line.trim().is_empty());
            let says = say!(
                "This text was changed while the dialog was open, and yours would replace it: {text}",
                text = fit(now.unwrap_or(say!("nothing", as "instead of a text")), room)
            );
            all.push((says, theme.fg(Hue::Yellow)));
        }
        all.push((
            say!("The agent has not started, and gets this text instead. The task keeps its place in the queue.")
                .to_owned(),
            text,
        ));
        if let Some(issue) = &overview.issue {
            let number = issue.number;
            let says = say!(
                "Only the task changes, and issue #{number} on GitHub stays as it is. If that text changes later, the task keeps yours.",
                number
            );
            all.push((says, text));
        }
        if overview.interactive {
            let says = say!("With an empty field, the agent waits for what you type.");
            all.push((says.to_owned(), dim));
        }
    } else {
        let next = overview.next_start().filter(|next| next.at > now.at);
        let [starts, no_earlier] = if overview.resumes_after_limit() {
            // If its last start failed, the limit is over already.
            let at_limit = overview
                .stopped_at_limit
                .is_some_and(|stop| stop.is_last_end);
            let at = next.map_or_else(String::new, |next| at(next.at, now));
            let starts = if at_limit && !at.is_empty() {
                say!(
                    "nook resumes the task by itself{at}, once the usage limit is over. Its agent then gets your text.",
                    at
                )
            } else {
                say!(
                    "nook resumes the task by itself{at}. Its agent then gets your text.",
                    at
                )
            };
            [
                starts,
                fill(
                    keys,
                    say!("The task does not resume earlier. <resume> does that."),
                ),
            ]
        } else {
            let next = next.map_or_else(String::new, |next| {
                say!(" in {time}", time = age(now.at, next.at))
            });
            [
                say!(
                    "nook retries the task by itself{at}. Its agent then gets your text once, after what you asked before.",
                    at = next
                ),
                say!("The retry does not start earlier, and it is no extra one.").to_owned(),
            ]
        };
        all.push((starts, text));
        all.push((no_earlier, text));
        let says = say!(
            "If you resume, retry, or fix the task before that, your text goes with that run."
        );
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

pub(crate) fn request(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let text = form.text.text().to_owned();
    if changes(form) && !form.has_text() {
        return Err(say!("Nothing is changed yet.").to_owned());
    }
    let expects = form.expects.clone();
    let new = NewPrompt { text, expects };
    Ok(Request::EditPrompt {
        project,
        task,
        run: form.run,
        new,
    })
}

pub(crate) fn said(task: &TaskReport) -> String {
    let id = task.id;
    match (task.took_text(), task.state) {
        (PromptEdit::Change, _) => {
            let for_what = what_it_waits_for(task);
            say!(
                "Changed what task {id} is asked. It still waits for {for_what}.",
                id,
                for_what
            )
        }
        (PromptEdit::Add, _) if task.started_by_nook() == Some(StartReason::LimitOver) => {
            say!(
                "The agent of task {id} gets your text when nook resumes it.",
                id
            )
        }
        (PromptEdit::Add, _) => say!("The next automatic retry of task {id} gets your text.", id),
    }
}
