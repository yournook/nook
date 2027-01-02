use nook_protocol::note_issue::IssueDraft;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::task::TaskId;
use nook_words::say;

use super::{Form, Known, Purpose};
use crate::app::{App, Bottom};
use crate::field::Field;
use crate::form_view::says::Says;
use crate::preview::Preview;
use crate::text::beside;
use crate::theme::{Hue, Theme};

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForIssue {
    pub(crate) run: Option<u32>,
    pub(crate) draft: Preview<IssueDraft>,
    pub(crate) title: Field,
    pub(super) first_title: String,
}

impl Default for ForIssue {
    fn default() -> Self {
        Self {
            run: None,
            draft: Preview::default(),
            title: Field::line(),
            first_title: String::new(),
        }
    }
}

impl Form {
    /// What the user wrote stays.
    pub(super) fn take_issue_draft(&mut self, draft: Box<IssueDraft>) {
        if self.text.text() == self.first {
            self.fill(&draft.body);
        }
        let issue = &mut self.issue;
        if issue.title.text() == issue.first_title {
            issue.title = Field::line().with(&draft.title);
            issue.title.text().clone_into(&mut issue.first_title);
        }
        issue.draft.take(draft);
    }
}

impl App {
    /// `run` is by default the last one with a note that has no issue. Says why not if the results
    /// that were read show that there is no such note.
    pub(crate) fn offer_issue(&mut self, run: Option<u32>) {
        let space = self.spaces.shown();
        let Some(overview) = self.current().and_then(|id| space.live.task(id)) else {
            self.bottom = Bottom::Wrong(say!("There is no task here.").to_owned());
            return;
        };
        let id = overview.id;
        if overview.note.is_none() {
            self.bottom = Bottom::Wrong(say!("The agent of task {id} left no note.", id));
            return;
        }
        if let Known::Results(results) = self.known(id) {
            let with_note =
                results.details.agent_runs.iter().filter(|report| {
                    report.note.is_some() && run.is_none_or(|run| report.run == run)
                });
            let notes: Vec<_> = with_note.collect();
            let without_issue = notes.iter().find(|report| report.issue.is_none());
            let why = match (notes.last(), without_issue) {
                (None, _) => Some(say!("The agent of task {id} left no note.", id)),
                (Some(report), None) => report.issue.as_ref().map(|issue| {
                    say!(
                        "Issue #{number} was opened from this note already.",
                        number = issue.number
                    )
                }),
                (Some(_), Some(_)) => None,
            };
            if let Some(why) = why {
                self.bottom = Bottom::Wrong(why);
                return;
            }
        }
        let project = space.project.clone();
        let mut form = Form::new(self.next_number(), project, Purpose::Issue(id), "", "");
        form.issue.run = run;
        self.ask_for_plan(&mut form);
        self.form = Some(form);
        self.bottom = Bottom::Keys;
    }
}

/// Sends exactly what the dialog shows, but for the spaces around the title.
pub(super) fn request(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let draft = form.issue.draft.seen();
    let draft = draft.ok_or(say!("The issue has just been drafted. Look at it first."))?;
    let title = form.issue.title.text().trim();
    if title.is_empty() {
        return Err(say!("The title is empty.").to_owned());
    }
    Ok(Request::OpenIssue {
        project,
        task,
        confirmed: IssueDraft {
            run: draft.run,
            repository: draft.repository.clone(),
            title: title.to_owned(),
            body: form.text.text().to_owned(),
        },
    })
}

/// The title and the text are not here, but in their fields, as they are sent.
pub(crate) fn says(app: &App, form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let title = say!("Open an issue from the note of task {task}?", task);
    let mut says = Says::new(title, room);
    let waits = say!("Drafting the issue from the note…");
    let rest = Some(say!("Nothing was sent to GitHub."));
    let Some(draft) = says.plan(&form.issue.draft, waits, rest, theme) else {
        return says;
    };
    let repository = &draft.repository;
    let row = beside(10, [say!("In")]);
    says.cut(&row(say!("In"), repository), text);
    let public = say!(
        "Anyone who can read {repository} can read it. Enter sends it.",
        repository
    );
    says.wrapped(&public, 2, dim);
    let sent = format!("{}\n{}", form.issue.title.text(), form.text.text());
    let on = &app.machines[form.project.machine];
    let paths = match on.home.as_deref() {
        Some(home) => nook_protocol::note_issue::home_paths(&sent, home),
        None => Vec::new(),
    };
    if let Some(first) = paths.first() {
        let paths = match paths.len() {
            1 => first.clone(),
            count => say!("{path} and {count} more", path = first, count = count - 1),
        };
        let folder = on.machine.home_folder();
        let warning = format!(
            "! {}",
            say!(
                "It names a path in {folder}: {paths}. Change it if it is private.",
                folder,
                paths
            )
        );
        says.wrapped(&warning, 2, theme.bold(Hue::Yellow));
    }
    says.line("", text);
    says.after(
        say!("The text, as it is sent. ↑ ↓ go through all of it."),
        text,
    );
    says
}

#[cfg(test)]
mod tests;
