//! The dialog that runs the gates again, and gives those more time that did not finish.

use nook_protocol::limit::{self, GateLimit};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::TaskId;

use super::{Form, Known, Purpose};
use crate::action::Action;
use crate::app::App;
use crate::by_hand;
use crate::form_view::says::Says;
use crate::text::sentence;
use crate::theme::{Hue, Theme};

impl Form {
    fn take_more_time(&mut self, gates: &str) {
        if self.sending || gates == self.first || self.text.text() != self.first {
            return;
        }
        self.fill(gates);
        self.more_time = !gates.is_empty();
        self.row = self.rows().first().copied();
        self.error = None;
    }
}

impl App {
    /// Puts the gates that did not finish into the dialog of a recheck, each in a line
    /// with the limit that Nook suggests, once the results are read. What the user wrote
    /// stays.
    pub(crate) fn offer_more_time(&mut self) {
        let Some(Purpose::Act(Action::Recheck, task)) = self.form.as_ref().map(|it| it.purpose)
        else {
            return;
        };
        let Known::Results(results) = self.known(task) else {
            return;
        };
        // Every gate has to run on new commits.
        let is_same = results.details.task.by_hand.is_none();
        let gates = results.details.did_not_finish().into_iter();
        let lines: Vec<String> = gates
            .filter(|_| is_same)
            .map(|gate| format!("{} {}", gate.name, limit::show(gate.timeout)))
            .collect();
        if let Some(form) = &mut self.form {
            form.take_more_time(&lines.join("\n"));
        }
    }
}

/// The limits in the field of a recheck: a gate in each line, its name and then its
/// limit. An empty field asks for a recheck of every gate.
pub(super) fn more_time(text: &str) -> Result<Vec<GateLimit>, String> {
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    lines
        .map(|line| {
            let mut words = line.split_whitespace();
            let (Some(name), Some(given), None) = (words.next(), words.next(), words.next()) else {
                return Err(format!(
                    "Write a gate and its limit in each line, such as \"mutants 90m\", not {:?}.",
                    line.trim()
                ));
            };
            let timeout = limit::parse(given)
                .map_err(|error| sentence(&format!("{error}, in the line of {name}.")))?;
            Ok(GateLimit {
                name: name.to_owned(),
                timeout,
            })
        })
        .collect()
}

/// What the dialog says: how much more time the gates get, or that it takes over the commits of a
/// person, or that they just run again.
pub(crate) fn says(app: &App, form: &Form, task: TaskId, theme: Theme, says: &mut Says) {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let known = app.known(task);
    if form.more_time {
        says.title = format!("Give task {task} more time?");
        if let Known::Results(results) = known {
            for gate in unfinished(&results.details) {
                says.line(&gate, text);
            }
        }
        let does = [
            "They run again on the same commit with these limits,",
            "and go on from where they stopped if they can.",
            "The other gates keep their results. nook.toml stays.",
        ];
        says.lines(&does, text);
        says.line("An empty field runs every gate again instead.", dim);
    } else if let Some(found) = app.takes_over(form) {
        says.title = by_hand::title(task);
        for (said, hue) in by_hand::says(found, app.worktree_now(form)) {
            says.line(&said, theme.fg(hue));
        }
    } else {
        says.title = format!("Check task {task} again?");
        says.line("The gates run again on the same commit.", text);
        says.line("The agent does not run.", text);
        match known {
            Known::Reading => says.line("Reading which gates did not finish…", dim),
            Known::Failed(why) => {
                let why = format!("The gates that did not finish could not be read: {why}");
                says.line(&why, theme.bold(Hue::Red));
            }
            Known::Results(_) => {}
        }
    }
}

/// A sentence for each gate of the run that decides the state of the task that did not
/// finish within its limit.
pub(super) fn unfinished(details: &TaskDetails) -> Vec<String> {
    let run = details.checked_run();
    let checks = details.checks.iter().filter(|check| check.run == run);
    checks
        .filter_map(|check| {
            let why = check.result.did_not_finish()?;
            Some(format!("{} {why}.", check.result.name))
        })
        .collect()
}

#[cfg(test)]
mod tests;
