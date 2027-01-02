//! How many tokens the agents used, as far as they told it.

use nook_protocol::status::TaskDetails;
use nook_protocol::tokens::{Tokens, amount, rows};
use nook_words::say;

use super::{Item, Section, section};
use crate::clean::sentence;

/// The sum comes first if there is more than one run, and then the last run. `None` if no agent
/// told anything.
pub(super) fn tokens(details: &TaskDetails) -> Option<Section> {
    let sum = { details.task.tokens.as_deref() }.filter(|sum| !sum.is_unknown())?;
    let runs = { details.agent_runs.iter().rev() }.filter_map(|run| Some((run, run.tokens?)));
    let mut items: Vec<Item> = runs
        .map(|(run, used)| Item {
            more: Some(say!("run {run}", run = run.run)),
            ..item(&sentence(run.purpose.words()), &used)
        })
        .collect();
    if items.len() > 1 {
        items.insert(0, item(say!("All runs"), sum));
    }
    section(say!("Tokens"), Some(amount(sum.total)), items)
}

fn item(name: &str, used: &Tokens) -> Item {
    let rows = rows(used).into_iter();
    let lines = rows.map(|(name, number)| format!("{}  {number}\n", sentence(name)));
    let why =
        say!("This is what the agent said, with its subagents. What it did not say is unknown.");
    Item {
        right: Some(amount(used.total)),
        ..Item::text(name, &(lines.collect::<String>() + "\n" + why))
    }
}

#[cfg(test)]
mod tests;
