//! What the agent of a task left as notes, and what it said last.

use std::time::SystemTime;

use nook_client::text::one_line;
use nook_protocol::event::{AgentNote, NoteIssue, Subject};
use nook_protocol::status::TaskDetails;

use super::item::{Item, ItemId, Show};
use super::{Details, of_run};
use crate::dialog::silence;
use crate::text::sentence;

impl Details {
    /// What is said above the text of the chosen item: what it says itself, and that GitHub
    /// does not answer, or that the history is old.
    pub(crate) fn note(&self, now: SystemTime) -> String {
        let mut said = Vec::new();
        if let Some(item) = self.current() {
            let silent = item.unreachable.as_ref();
            said.extend(item.note.clone());
            said.extend(silent.map(|unreachable| silence(unreachable, now)));
        }
        if said.is_empty() {
            said.extend(self.is_old_history());
        }
        said.join(" · ")
    }

    /// The run whose note is chosen, if one is.
    pub(crate) fn chosen_note(&self) -> Option<u32> {
        match &self.current()?.id {
            ItemId::Note(run) => Some(*run),
            ItemId::Signal(signal) => match signal.subject {
                Some(Subject::Note { run }) => Some(run),
                _ => None,
            },
            _ => None,
        }
    }
}

/// What is said above a note, and the issue that was opened from it.
pub(super) fn above_note(note: &AgentNote, issue: Option<&NoteIssue>) -> String {
    let caveat = note.caveat();
    let caveat = caveat.map_or_else(String::new, |caveat| format!(" ({caveat})"));
    let issue = issue.map_or_else(String::new, |issue| {
        format!(
            " Issue #{} was opened from it: {}",
            issue.number,
            one_line(&issue.url)
        )
    });
    format!("The agent wrote this, and it can be wrong.{caveat}{issue}")
}

/// What is at the right end of the line of a note.
pub(super) fn beside_note(issue: Option<&NoteIssue>, run: &str) -> String {
    let issue = issue.map_or_else(String::new, |issue| format!("issue #{}", issue.number));
    sentence(format!("{issue}  {run}").trim())
}

/// The notes that are not among the signals, because the task did not get that far or is
/// decided, the last one first.
pub(super) fn other_notes(details: &TaskDetails) -> Vec<Item> {
    let is_signal = |run: u32| {
        let mut signals = details.signals.iter();
        signals.any(|signal| signal.subject == Some(Subject::Note { run }))
    };
    let runs = details.agent_runs.iter().rev();
    runs.filter(|report| !is_signal(report.run))
        .filter_map(|report| {
            let note = report.note.as_ref()?;
            Some(Item {
                title: of_run(details, "Note of the agent", report.run),
                note: Some(above_note(note, report.issue.as_ref())),
                right: beside_note(report.issue.as_ref(), &of_run(details, "", report.run)),
                ..Item::new(
                    ItemId::Note(report.run),
                    note.first_line(),
                    Show::Text(note.text.clone()),
                )
            })
        })
        .collect()
}

/// The last message of the agent of each run, the last one first.
pub(super) fn last_messages(details: &TaskDetails) -> Vec<Item> {
    let runs = details.agent_runs.iter().rev();
    runs.filter_map(|report| {
        let message = report.last_message.as_ref()?;
        let more = "The agent printed more before this, which is in its log.";
        Some(Item {
            note: message.is_cut.then(|| more.to_owned()),
            ..Item::new(
                ItemId::Message(report.run),
                of_run(details, "Last message", report.run),
                Show::Text(message.text.clone()),
            )
        })
    })
    .collect()
}

#[cfg(test)]
mod tests;
