//! What a person writes on a line of the changes, see `docs/terminal-ui/review.md#notes-on-lines`.

use nook_client::text::one_line;
use nook_protocol::line_note::LinePlace;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::task::{Task, TaskId};
use nook_words::say;

use super::{Form, Purpose};
use crate::app::{App, Bottom};
use crate::asker::{Ask, Then};
use crate::details::{Pane, name_of_place};
use crate::form_view::says::Says;
use crate::theme::{Hue, Theme};

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForLineNote {
    place: LinePlace,
    code: String,
}

impl App {
    /// First a line is chosen, and then something is written on it.
    pub(crate) fn note_line(&mut self) {
        let Some(details) = &mut self.details else {
            return;
        };
        if let Some(place) = details.chosen_line() {
            return self.write_on(place);
        }
        let shows_lines = details.shows_lines();
        if let Some(pager) = details.pager().filter(|_| shows_lines) {
            pager.choose_a_line();
        }
        if details.chosen_line().is_some() {
            details.pane = Pane::Text;
        } else {
            let says = say!("A note is for a line of a change. Choose a file that changed first.");
            self.bottom = Bottom::Wrong(says.to_owned());
        }
    }

    fn write_on(&mut self, place: LinePlace) {
        let Some(details) = &mut self.details else {
            return;
        };
        let task = details.task;
        let code = { details.pager() }.map_or_default(|pager| pager.chosen_code());
        let space = self.spaces.shown();
        let note = { space.live.task(task) }.and_then(|task| task.note_on(&place));
        let before = note.map_or_else(String::new, |note| note.text.clone());
        let project = space.project.clone();
        let mut form = Form::new(
            self.next_number(),
            project,
            Purpose::NoteLine(task),
            &before,
            "",
        );
        form.run = self.run_on_screen(task);
        form.line_note = Some(ForLineNote { place, code });
        self.form = Some(form);
        self.bottom = Bottom::Keys;
    }

    /// Or opens it again.
    pub(crate) fn settle_line_note(&mut self) {
        let Some(details) = &self.details else {
            return;
        };
        let space = self.spaces.by_project(&details.project);
        let overview = space.and_then(|space| space.live.task(details.task));
        let note = overview.and_then(|overview| details.chosen_line_note(overview));
        let (project, task) = (details.project.clone(), details.task);
        let Some(note) = note else {
            let says = say!("There is no note here that you wrote on a line.");
            self.bottom = Bottom::Wrong(says.to_owned());
            return;
        };
        let request = Request::SettleNote {
            project: project.name.clone(),
            task,
            number: note.number,
            settled: !note.is_settled,
        };
        match self.ensure_same_version(&project) {
            Ok(()) => {
                let ask = Ask::daemon(project.machine, request, Then::Settled);
                self.asks.push(ask);
            }
            Err(why) => self.bottom = Bottom::Wrong(why),
        }
    }
}

/// An empty text takes the note away.
pub(super) fn request(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let note = { form.line_note.as_ref() }.ok_or(say!("There is no line."))?;
    let text = form.text.text().trim();
    if text.is_empty() && form.first.is_empty() {
        return Err(say!("Nothing is written yet.").to_owned());
    }
    Ok(Request::NoteLine {
        project,
        task,
        run: form.run,
        place: note.place.clone(),
        text: text.to_owned(),
    })
}

pub(crate) fn says(form: &Form, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let Some(note) = &form.line_note else {
        return Says::new(String::new(), room);
    };
    let place = name_of_place(&note.place);
    let mut says = Says::new(say!("Note on {place}", place), room);
    says.cut(one_line(&note.code).trim_start(), theme.bold(Hue::Text));
    says.line("", text);
    let then = if form.first.is_empty() {
        say!("The agent gets it with the next rejection.")
    } else {
        say!("The agent gets it with the next rejection. Without a text, it is taken away.")
    };
    says.line(then, dim);
    says
}

/// What goes along with a rejection of `overview`, for its dialog.
pub(crate) fn says_of_rejection(overview: &Task, says: &mut Says, theme: Theme) {
    let notes = overview.open_notes();
    if notes.is_empty() {
        return;
    }
    let count = notes.len();
    let along = say!(
        one "{count} note on a line goes along:",
        many "{count} notes on lines go along:",
        count = count
    );
    says.line(&along, theme.fg(Hue::Text));
    for note in notes {
        let said = format!("{}  {}", name_of_place(&note.place), one_line(&note.text));
        says.reason(&said, theme.fg(Hue::Yellow));
    }
    says.after("", theme.fg(Hue::Text));
}

#[cfg(test)]
mod tests;
