//! What a task conflicts with, as its details show it.

use nook_client::conflicts::{count, describe};
use nook_core::conflicts::TaskConflicts;
use nook_core::subscription::LiveTasks;
use nook_core::ui_settings::{KeyAction, Keys};

use super::{Details, Item, ItemId, LOGS, Show, Tone, section};
use crate::keys::name;

impl Details {
    /// Shows what the task conflicts with now. That changes with other tasks, so it is not taken
    /// from the results of this one.
    pub(crate) fn show_conflicts(&mut self, live: &LiveTasks, keys: &Keys) {
        // Until the results were read, the list says so.
        if self.reading.results.is_none() {
            return;
        }
        let is_other = |item: &Item| item.id != ItemId::Conflicts;
        self.sections.retain(|it| it.items.iter().all(is_other));
        let task = live.task(self.task);
        let known = task.and_then(|task| task.conflicts.as_deref());
        let item = known.and_then(|known| item(known, keys));
        let item = item.map(|item| section("conflicts", Tone::Busy, vec![item]));
        // The log of the agent stays at the end, where one key finds it.
        let logs = self.sections.iter().position(|it| it.title == LOGS);
        let at = logs.unwrap_or(self.sections.len());
        self.sections.splice(at..at, item);
    }
}

fn item(known: &TaskConflicts, keys: &Keys) -> Option<Item> {
    Some(Item {
        title: "conflicts".to_owned(),
        found_at: known.looked_at,
        ..Item::new(
            ItemId::Conflicts,
            count(known)?,
            Show::Text(describe(known, &name(keys, KeyAction::Fix))),
        )
    })
}
