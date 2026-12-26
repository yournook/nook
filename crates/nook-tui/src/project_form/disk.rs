//! What the worktrees of a project take on the disk, in the dialog about it. The daemon tells it to
//! whoever follows the project, so nothing is asked for that.

use std::time::SystemTime;

use nook_client::text::project_disk_use;
use nook_core::disk_use::ProjectDiskUse;

use crate::text::wrap_words;

/// How many rows it has at least, so that nothing moves when the numbers come.
const ROWS: usize = 2;

/// How many it has at most. A narrow screen needs them for the age, which comes last.
const MOST_ROWS: usize = 3;

/// The rows about the disk, of at most `room` columns. `told` is `None` until the daemon has said
/// it.
pub(crate) fn rows(told: Option<&ProjectDiskUse>, room: usize, now: SystemTime) -> Vec<String> {
    let text = told.map_or_else(
        || "not known".to_owned(),
        |disk| project_disk_use(disk, now),
    );
    let mut rows = wrap_words(&text, room, MOST_ROWS);
    rows.resize(rows.len().max(ROWS), String::new());
    rows
}
