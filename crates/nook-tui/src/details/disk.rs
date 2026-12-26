//! What the worktree of a task takes on the disk, as the details show it.
//!
//! Nook measures after a run has ended, and it removes output that nobody needs. Nothing happens to
//! the task then that would make the UI read its results again. The daemon tells the numbers to
//! whoever follows the project, and those are newer than the ones in the results.

use std::path::PathBuf;

use nook_client::text::{KEPT_ADVICE, one_line};
use nook_core::disk_use::{DiskUse, TaskDisk};

use super::{Details, Item, ItemId, Section, Show, Tone, section, sections};

const WHAT_IT_MEANS: &str = "\
This is what the files take on the disk. What can go is what [worktree] reclaim names, and Nook \
removes it by itself when nobody has used the task for a while. The files can be clones of others, \
such as those of a cache, and then much less comes free.

Nook measures a worktree after a run, after it has removed output, and once a day, not because you \
look.";

/// What the worktree takes, if it was measured.
pub(super) fn disk(disk: Option<&DiskUse>) -> Option<Section> {
    let disk = disk?;
    let said = disk.describe();
    let text = format!("{said}\n\n{WHAT_IT_MEANS}");
    let item = Item {
        title: "what the worktree takes on the disk".to_owned(),
        found_at: Some(disk.measured_at),
        ..Item::new(ItemId::Disk, said, Show::Text(text))
    };
    Some(section("disk", Tone::Busy, vec![item]))
}

/// What Nook has moved out of the worktree and does not delete, if there is any.
pub(super) fn kept(places: &[PathBuf]) -> Option<Section> {
    let paths: Vec<_> = { places.iter() }
        .map(|place| one_line(&place.to_string_lossy()))
        .collect();
    let first = paths.first()?;
    let item = Item {
        right: paths.len().to_string(),
        title: "what Nook took out of the worktree and kept".to_owned(),
        ..Item::new(
            ItemId::KeptOutput,
            first.clone(),
            Show::Text(format!("{}\n\n{KEPT_ADVICE}\n", paths.join("\n"))),
        )
    };
    Some(section(
        "taken out of the worktree and kept",
        Tone::Waits,
        vec![item],
    ))
}

impl Details {
    /// Takes in what the daemon told last about the worktree of the task. The results are not read
    /// again for that, or a dialog about them would take them for new ones.
    pub(crate) fn take_disk(&mut self, told: TaskDisk) {
        let TaskDisk {
            disk, kept_output, ..
        } = told;
        if let Some(results) = &mut self.reading.results {
            let details = &mut results.details;
            if (&details.disk, &details.kept_output) != (&disk, &kept_output) {
                (details.disk, details.kept_output) = (disk, kept_output);
                self.sections = sections(results, self.names_accounts);
            }
        }
    }
}
