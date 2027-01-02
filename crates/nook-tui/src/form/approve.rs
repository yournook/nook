use nook_protocol::event::SignalKind;
use nook_protocol::protocol::Response;
use nook_protocol::task::TaskId;
use nook_words::say;

use super::recheck::unfinished;
use super::{Form, Known, Purpose};
use crate::action::Action;
use crate::app::App;
use crate::details::{fit_about, kind_of, was_looked_at};
use crate::form_view::says::Says;
use crate::keys::fill;
use crate::machine::ProjectKey;
use crate::text::{fit, fit_end, width};
use crate::theme::{Hue, Theme};

/// What a dialog has to have shown before it can be answered.
#[derive(Clone, Copy)]
pub(super) enum Seen {
    Reasons,
    Results,
}

impl Seen {
    fn is_read(self) -> &'static str {
        match self {
            Self::Reasons => say!("The reasons are still being read."),
            Self::Results => say!("The results are still being read."),
        }
    }

    fn was_read(self) -> &'static str {
        match self {
            Self::Reasons => say!("The reasons have just been read. Look at them first."),
            Self::Results => say!("The results have just been read. Look at them first."),
        }
    }
}

impl App {
    /// Refuses as long as the dialog has not shown the results of `task`, unless they cannot be
    /// read.
    pub(super) fn ensure_seen(&self, form: &Form, task: TaskId, what: Seen) -> Result<(), String> {
        match self.known(task) {
            Known::Reading => Err(what.is_read().to_owned()),
            Known::Results(_)
                if form.shown != self.reading_of(task).map(|reading| reading.revision) =>
            {
                Err(what.was_read().to_owned())
            }
            Known::Results(_) | Known::Failed(_) => Ok(()),
        }
    }

    /// The daemon may answer before the event of the approval comes.
    pub(super) fn can_be_pushed_after(
        &self,
        project: &ProjectKey,
        purpose: Purpose,
        response: &Response,
    ) -> bool {
        let (Purpose::Act(Action::Approve, _), Response::TaskDecided { task, .. }) =
            (purpose, response)
        else {
            return false;
        };
        self.told(project, task)
            .is_some_and(|overview| overview.commit_to_push().is_ok())
    }
}

/// Every reason why the task needs the user, and how many they have not looked at.
pub(crate) fn says(app: &App, task: TaskId, theme: Theme, says: &mut Says) {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    says.title = say!("Approve task {task}?", task);
    let room = says.room;
    match app.known(task) {
        Known::Reading => says.after(say!("Reading the reasons…"), dim),
        Known::Failed(failure) => {
            let line = say!("The reasons could not be read: {why}", why = failure);
            says.after(&line, theme.bold(Hue::Red));
        }
        Known::Results(results) => {
            let details = &results.details;
            let signals = &details.signals;
            let kinds: Vec<String> = signals.iter().map(kind_of).collect();
            let widest = kinds.iter().map(|kind| width(kind)).max().unwrap_or(0);
            let mut left = 0;
            for (signal, kind) in signals.iter().zip(&kinds) {
                let (mark, style) = if was_looked_at(details, signal, &app.spaces.shown().looked) {
                    ("○", dim)
                } else {
                    left += 1;
                    ("●", theme.fg(Hue::Yellow))
                };
                let gap = " ".repeat(widest - width(kind));
                let room_for_about = room.saturating_sub(widest + 4);
                let about = fit_about(signal, room_for_about)
                    .unwrap_or_else(|| fit_end(&signal.detail, room_for_about));
                let line = format!("{mark} {kind}{gap}  {about}");
                says.reasons.push((fit(&line, room), style));
            }
            let count = signals.len();
            if count > 1 {
                says.title = say!(
                    "Approve task {id} with all {count} reasons?",
                    id = task,
                    count
                );
            }
            match (count, left) {
                (0, _) => {}
                (_, 0) => says.after(say!("You have looked at every reason."), text),
                _ => {
                    let line = say!("You have not looked at {left} of {count} (●).", left, count);
                    says.after(&line, theme.bold(Hue::Text));
                }
            }
            if signals
                .iter()
                .any(|signal| signal.kind == SignalKind::NoteLeft)
            {
                says.after(
                    say!("This says that you have read the note of the agent."),
                    text,
                );
            }
            let unfinished = unfinished(details);
            for gate in &unfinished {
                says.after(gate, theme.bold(Hue::Text));
            }
            if !unfinished.is_empty() {
                let more = say!("It was not checked to its end. <recheck> gives it more time.");
                says.after(&fill(&app.keys(), more), text);
            }
        }
    }
    says.after(say!("Nothing is merged. Merging stays with you."), dim);
    says.after("", text);
    says.after(say!("Note, if you want to keep one"), text);
}

#[cfg(test)]
mod tests;
