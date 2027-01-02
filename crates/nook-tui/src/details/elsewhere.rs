//! Where else the file is named that a reason is about.

use nook_client::text::one_line;
use nook_protocol::event::Subject;
use nook_protocol::status::TaskDetails;
use nook_words::say;

use super::{Details, Item};

/// As much of a line as is before the name.
const BEFORE: usize = 20;

type Named = Vec<(&'static str, String)>;

impl Details {
    /// What was asked and what the agent said of the file, one line of each. `None` if the reason
    /// is about no file. It is a search for the name, and says nothing about what is right.
    pub(crate) fn named_elsewhere(&self) -> Option<Named> {
        let details = &self.reading.results.as_ref()?.details;
        let Some(Subject::File { path, .. }) = &self.current().and_then(Item::signal)?.subject
        else {
            return None;
        };
        Some(named_in(details, path))
    }
}

fn named_in(details: &TaskDetails, path: &str) -> Named {
    let name = path.rsplit('/').next().unwrap_or(path);
    let asked = details.asked.iter().map(|part| part.text.as_str());
    let said = details.agent_runs.iter().rev().flat_map(|run| {
        let note = run.note.as_ref().map(|note| note.text.as_str());
        let message = run.last_message.as_ref().map(|it| it.text.as_str());
        note.into_iter().chain(message)
    });
    let asked = (say!("Asked"), line_with(asked, name));
    let said = (say!("The agent", as "said it"), line_with(said, name));
    let all = [asked, said].into_iter();
    all.filter_map(|(whose, line)| Some((whose, line?)))
        .collect()
}

/// The first line that has the `name`, from a bit before it.
fn line_with<'a>(texts: impl Iterator<Item = &'a str>, name: &str) -> Option<String> {
    let mut lines = texts.flat_map(str::lines);
    let (before, after) = lines.find_map(|line| line.split_once(name))?;
    let hidden = before.chars().count().saturating_sub(BEFORE);
    let near: String = before.chars().skip(hidden).collect();
    let cut = if hidden > 0 { "…" } else { "" };
    Some(one_line(&format!(
        "{cut}{}{name}{after}",
        near.trim_start()
    )))
}

#[cfg(test)]
mod tests;
