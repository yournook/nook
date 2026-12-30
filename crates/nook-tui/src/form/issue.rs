//! The dialog that opens an issue on GitHub from a note of an agent.

use nook_protocol::note_issue::IssueDraft;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::task::TaskId;

use super::{Form, Known, Purpose, Row};
use crate::app::{App, Bottom};
use crate::canvas::Canvas;
use crate::field::Field;
use crate::form_view::{MISSING_ROWS, Says, VALUE_AT, field};
use crate::preview::Preview;
use crate::text::{fit, wrap_words};
use crate::theme::{Hue, Theme};
use crate::ui::Does;

use ratatui::layout::Rect;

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
    pub(super) fn take_issue_draft(&mut self, draft: Result<Box<IssueDraft>, String>) {
        if let Ok(draft) = &draft {
            if self.text.text() == self.first {
                self.text = Field::lines();
                self.text.insert(&draft.body);
                self.text.text().clone_into(&mut self.first);
            }
            let title = &mut self.issue;
            if title.title.text() == title.first_title {
                title.title = Field::line();
                title.title.insert(&draft.title);
                title.title.text().clone_into(&mut title.first_title);
            }
        }
        self.issue.draft.take(draft);
        self.keep_a_row();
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
        let mut form = Form::new(self.next_number(), Purpose::Issue(id), "", "");
        form.issue.run = run;
        self.ask_for_plan(&mut form);
        self.form = Some(form);
        self.bottom = Bottom::Keys;
    }
}

/// The issue exactly as the dialog shows it, to the repository that it names. Only
/// the spaces around the title go.
pub(super) fn request_for_issue(
    form: &Form,
    project: ProjectName,
    task: TaskId,
) -> Result<Request, String> {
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
pub(crate) fn issue(app: &App, form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says {
        title: format!("Open an issue from the note of task {task}?"),
        ..Says::default()
    };
    let draft = match &form.issue.draft.said {
        None => {
            says.before
                .push(("Drafting the issue from the note…".to_owned(), dim));
            return says;
        }
        Some(Err(why)) => {
            let lines = wrap_words(why, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            let rest = "Nothing was sent to GitHub.";
            says.before.push((rest.to_owned(), dim));
            return says;
        }
        Some(Ok(draft)) => draft,
    };
    let repository = &draft.repository;
    says.before
        .push((fit(&format!("in        {repository}"), room), text));
    let public = format!("Anyone who can read {repository} can read it. Enter sends it.");
    let lines = wrap_words(&public, room, 2).into_iter();
    says.before.extend(lines.map(|line| (line, dim)));
    let sent = format!("{}\n{}", form.issue.title.text(), form.text.text());
    let paths = match app.home.as_deref() {
        Some(home) => nook_protocol::note_issue::home_paths(&sent, home),
        None => Vec::new(),
    };
    if let Some(first) = paths.first() {
        let more = match paths.len() {
            1 => String::new(),
            count => format!(" and {} more", count - 1),
        };
        let folder = app.machine.home_folder();
        let warning =
            format!("! It names a path in {folder}: {first}{more}. Change it if it is private.");
        let lines = wrap_words(&warning, room, 2).into_iter();
        says.before
            .extend(lines.map(|line| (line, theme.bold(Hue::Yellow))));
    }
    says.before.push((String::new(), text));
    let line = "The text, as it is sent. ↑ ↓ go through all of it.";
    says.after.push((fit(line, room), text));
    says
}

/// The title of an issue, above its text, in `area`. Returns where the cursor belongs,
/// if the title has the keys.
pub(crate) fn title_row(
    form: &mut Form,
    canvas: &mut Canvas<'_>,
    theme: Theme,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) -> Option<(u16, u16)> {
    hits.push((area, Does::Row(Row::Title)));
    let has_the_keys = form.row == Some(Row::Title);
    let style = if has_the_keys {
        theme.bold(Hue::Yellow)
    } else {
        theme.fg(Hue::Text)
    };
    canvas.put(area.x, area.y, "title", style);
    let value = Rect {
        x: area.x + VALUE_AT,
        width: area.width.saturating_sub(VALUE_AT),
        ..area
    };
    let at = field(canvas, theme, value, &mut form.issue.title, "");
    at.filter(|_| has_the_keys)
}
