//! How many tokens the agents used, as far as they told it.

use nook_protocol::status::TaskDetails;
use nook_protocol::tokens::{Tokens, amount, rows};
use nook_words::say;

use super::{Item, ItemId, Section, Show, Tone, heading, section};
use crate::text::{sentence, width};

/// The sum comes first if there is more than one run, and then the last run. `None` if no agent
/// told anything.
pub(super) fn tokens(details: &TaskDetails) -> Option<Section> {
    let sum = { details.task.tokens.as_deref() }.filter(|sum| !sum.is_unknown())?;
    let runs = { details.agent_runs.iter().rev() }.filter_map(|run| Some((run, run.tokens?)));
    let mut items: Vec<Item> = runs
        .map(|(run, used)| {
            let purpose = sentence(run.purpose.words());
            let id = ItemId::Tokens(Some(run.run));
            Item {
                beside: say!("run {run}", run = run.run),
                ..item(id, &purpose, &used)
            }
        })
        .collect();
    if items.len() > 1 {
        items.insert(0, item(ItemId::Tokens(None), say!("All runs"), sum));
    }
    let title = heading(say!("Tokens"), Some(amount(sum.total)));
    Some(section(&title, Tone::Busy, items))
}

fn item(id: ItemId, name: &str, used: &Tokens) -> Item {
    Item {
        right: amount(used.total),
        title: say!("Tokens: {what}", what = name),
        ..Item::new(id, name, Show::Text(text(used)))
    }
}

fn text(used: &Tokens) -> String {
    let rows = rows(used);
    let names = rows.iter().map(|(name, _)| width(name));
    let longest = names.max().unwrap_or_default();
    let lines = rows.iter().map(|(name, number)| {
        let space = " ".repeat(longest - width(name) + 2);
        format!("{}{space}{number}\n", sentence(name))
    });
    let why =
        say!("This is what the agent said, with its subagents. What it did not say is unknown.");
    lines.collect::<String>() + "\n" + why
}

#[cfg(test)]
mod tests;
