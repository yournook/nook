//! The dialog that opens an issue on GitHub from a note of an agent.

use nook_protocol::note_issue::IssueDraft;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::task::TaskId;

use super::{Form, Known, Purpose};
use crate::app::{App, Bottom};
use crate::field::Field;
use crate::form_view::says::Says;
use crate::preview::Preview;
use crate::theme::{Hue, Theme};

/// What only the dialog for an issue has. Its text is in [`Form::text`].
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForIssue {
    /// The run whose note it is from, or `None` for the last note without an issue.
    pub(crate) run: Option<u32>,
    /// What Nook drafted, or why there is nothing to draft, once the daemon has answered.
    pub(crate) draft: Preview<IssueDraft>,
    pub(crate) title: Field,
    /// What was in the title before the user changed it.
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
    /// Takes in what Nook drafted from the note. What the user wrote stays.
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
    /// Opens the dialog for an issue from the note of the agent in `run`, or by
    /// default from its last note without an issue. Says why not if the results that
    /// were read show that there is no such note.
    pub(crate) fn offer_issue(&mut self, run: Option<u32>) {
        let space = self.spaces.shown();
        let Some(overview) = self.current().and_then(|id| space.live.task(id)) else {
            self.bottom = Bottom::Wrong("There is no task here.".to_owned());
            return;
        };
        let id = overview.id;
        if overview.note.is_none() {
            self.bottom = Bottom::Wrong(format!("The agent of task {id} left no note."));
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
                (None, _) => Some(format!("The agent of task {id} left no note.")),
                (Some(report), None) => report.issue.as_ref().map(|issue| {
                    format!("Issue #{} was opened from this note already.", issue.number)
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

/// The issue exactly as the dialog shows it, to the repository that it names. Only
/// the spaces around the title go.
pub(super) fn request(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let draft = form.issue.draft.seen();
    let draft = draft.ok_or("The issue has just been drafted. Look at it first.")?;
    let title = form.issue.title.text().trim();
    if title.is_empty() {
        return Err("The title is empty.".to_owned());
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

/// Where the issue goes and who can read it, or why there is none. The title and the
/// text are in their fields, as they are sent.
pub(crate) fn says(app: &App, form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let title = format!("Open an issue from the note of task {task}?");
    let mut says = Says::new(title, room);
    let waits = "Drafting the issue from the note…";
    let rest = Some("Nothing was sent to GitHub.");
    let Some(draft) = says.plan(&form.issue.draft, waits, rest, theme) else {
        return says;
    };
    let repository = &draft.repository;
    says.line(&format!("In        {repository}"), text);
    let public = format!("Anyone who can read {repository} can read it. Enter sends it.");
    says.wrapped(&public, 2, dim);
    let sent = format!("{}\n{}", form.issue.title.text(), form.text.text());
    let on = &app.machines[form.project.machine];
    let paths = match on.home.as_deref() {
        Some(home) => nook_protocol::note_issue::home_paths(&sent, home),
        None => Vec::new(),
    };
    if let Some(first) = paths.first() {
        let more = match paths.len() {
            1 => String::new(),
            count => format!(" and {} more", count - 1),
        };
        let folder = on.machine.home_folder();
        let warning =
            format!("! It names a path in {folder}: {first}{more}. Change it if it is private.");
        says.wrapped(&warning, 2, theme.bold(Hue::Yellow));
    }
    says.line("", text);
    says.after("The text, as it is sent. ↑ ↓ go through all of it.", text);
    says
}

#[cfg(test)]
mod tests;
