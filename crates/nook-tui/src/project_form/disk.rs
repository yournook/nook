//! What the worktrees of a project take on the disk, in the dialog about it. The daemon is asked
//! once, when the dialog opens. It answers with the last numbers and measures nothing for that.

use std::time::SystemTime;

use nook_client::text::{one_line, project_disk_use};
use nook_core::disk_use::ProjectDiskUse;
use nook_core::project::ProjectName;
use nook_core::protocol::Request;

use crate::app::App;
use crate::asker::{Ask, Then};
use crate::text::wrap_words;

/// How many rows it has at least, so that nothing moves when the answer comes.
const ROWS: usize = 2;

/// How many it has at most. A narrow screen needs them for the age, which comes last.
const MOST_ROWS: usize = 3;

/// What the daemon said. `Ok(None)` is that it does not know.
pub(crate) type Said = Result<Option<Box<ProjectDiskUse>>, String>;

/// The rows about the disk, of at most `room` columns. `said` is `None` until the daemon answers.
pub(crate) fn rows(said: Option<&Said>, room: usize, now: SystemTime) -> Vec<String> {
    let text = match said {
        None => "asking…".to_owned(),
        Some(Ok(Some(disk))) => project_disk_use(disk, now),
        Some(Ok(None)) => "not known".to_owned(),
        Some(Err(error)) => format!("not known, {}", one_line(error)),
    };
    let mut rows = wrap_words(&text, room, MOST_ROWS);
    rows.resize(rows.len().max(ROWS), String::new());
    rows
}

impl App {
    /// Asks what the worktrees of `project` take, for the dialog `form`.
    pub(super) fn ask_disk(&mut self, form: u64, project: ProjectName) {
        let request = Request::ListTasks { project };
        self.asks.push(Ask::daemon(request, Then::Disk { form }));
    }

    /// Takes in what the daemon said, if the dialog `form` is still open.
    pub(crate) fn disk_answered(&mut self, form: u64, said: Said) {
        let open = self.project_form.as_mut();
        if let Some(open) = open.filter(|open| open.number == form) {
            open.disk = Some(said);
        }
    }
}
